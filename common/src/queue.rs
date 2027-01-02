//! A small job queue on top of Redis.
//!
//! The Redis keys (with a prefix, `unseen` by default):
//! - `unseen:jobs`       a list. The API's outbox dispatcher pushes new jobs on the left, the worker moves them from the right (first in, first out).
//! - `unseen:processing` a list of in-flight claims stored as `<claim_id>:<job JSON>`.
//! - `unseen:leases`     a sorted set of those exact claim entries, scored by lease expiry time (in ms).
//! - `unseen:retry`      a sorted set. Jobs that failed wait here, scored by the time (in ms) they may be tried again.
//! - `unseen:dead`       a list of jobs that gave up, kept so a person can look at them.
//! - `unseen:log:<case_id>` a short history of each case's deliveries (see `delivery_log`).
//! - `unseen:version:<case_id>` the newest `event_version` queued for a case, so that an older
//!   job that comes back late can be recognised.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use redis::{AsyncCommands, aio::ConnectionManager};
use serde_json::json;
use uuid::Uuid;

use crate::delivery_log::{DeliveryLogEntry, LOG_MAX_ENTRIES, LOG_TTL_SECS, Stage};
use crate::job::Job;

/// How long a case's newest version is remembered after its last job was queued. Far longer
/// than any retry takes.
const VERSION_TTL_SECS: i64 = 30 * 24 * 60 * 60;

/// Remember a case's newest version. Never lowers it: a dispatcher that was held up may
/// queue an old job after a newer one.
const RAISE_VERSION: &str = r#"
if tonumber(ARGV[1]) >= tonumber(redis.call('GET', KEYS[1]) or '0') then
    redis.call('SET', KEYS[1], ARGV[1], 'EX', ARGV[2])
end
"#;

/// Atomically move the oldest waiting job into the processing list as `<claim_id>:<raw>`
/// and record its lease expiry. Using a unique per-claim prefix guarantees that duplicate
/// raw payloads (e.g. if the outbox dispatcher crashed after `LPUSH`) never collide in
/// `leases` or orphan in `processing`.
const CLAIM_JOB: &str = r#"
local raw = redis.call('RPOP', KEYS[1])
if not raw then
    return nil
end
local entry = ARGV[2] .. ':' .. raw
redis.call('LPUSH', KEYS[2], entry)
redis.call('ZADD', KEYS[3], ARGV[1], entry)
return raw
"#;

/// Finish a leased claim if and only if this caller still owns its unique claim entry.
const ACK_LEASE: &str = r#"
if redis.call('ZREM', KEYS[2], ARGV[1]) == 0 then
    return 0
end
return redis.call('LREM', KEYS[1], 1, ARGV[1])
"#;

/// Move a leased claim into the retry sorted set only if this caller still owns it.
const RETRY_LEASE: &str = r#"
if redis.call('ZREM', KEYS[2], ARGV[1]) == 0 then
    return 0
end
if redis.call('LREM', KEYS[1], 1, ARGV[1]) == 0 then
    return 0
end
redis.call('ZADD', KEYS[3], ARGV[3], ARGV[2])
return 1
"#;

/// Move a leased claim into the dead-letter list only if this caller still owns it.
const DEAD_LETTER_LEASE: &str = r#"
if redis.call('ZREM', KEYS[2], ARGV[1]) == 0 then
    return 0
end
if redis.call('LREM', KEYS[1], 1, ARGV[1]) == 0 then
    return 0
end
redis.call('LPUSH', KEYS[3], ARGV[2])
return 1
"#;

/// Move expired in-flight claims back onto the main queue as plain raw job JSON
/// (`LPUSH` avoids head-of-line blocking).
const REQUEUE_EXPIRED: &str = r#"
local expired = redis.call('ZRANGEBYSCORE', KEYS[3], '-inf', ARGV[1], 'LIMIT', 0, tonumber(ARGV[2]))
local moved = 0
for _, entry in ipairs(expired) do
    redis.call('ZREM', KEYS[3], entry)
    if redis.call('LREM', KEYS[2], 1, entry) > 0 then
        local sep = string.find(entry, ':', 1, true)
        local raw = sep and string.sub(entry, sep + 1) or entry
        redis.call('LPUSH', KEYS[1], raw)
        moved = moved + 1
    end
end
return moved
"#;

/// A job that has been moved to `processing` with a unique visibility lease.
#[derive(Debug, Clone, PartialEq)]
pub struct LeasedJob {
    pub job: Job,
    claim_id: String,
    entry: String,
    raw: String,
    lease_until_ms: i64,
}

impl LeasedJob {
    /// The unique token assigned to this specific claim.
    pub fn claim_id(&self) -> &str {
        &self.claim_id
    }

    /// The plain raw job JSON payload (without the `<claim_id>:` prefix).
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// When this lease expires (Unix time in milliseconds).
    pub fn lease_until_ms(&self) -> i64 {
        self.lease_until_ms
    }
}

#[derive(Debug, thiserror::Error)]
pub enum QueueError {
    #[error("redis error: {0}")]
    Redis(#[from] redis::RedisError),
    #[error("redis did not answer within {0:?}")]
    TimedOut(Duration),
    #[error("job is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct QueueKeys {
    /// Root prefix shared across partners for delivery logs and `event_version` tracking.
    pub root_prefix: String,
    pub prefix: String,
    pub pending: String,
    pub processing: String,
    pub leases: String,
    pub retry: String,
    pub dead: String,
}

impl QueueKeys {
    pub fn new(prefix: &str) -> Self {
        Self::with_root(prefix, prefix)
    }

    pub fn with_root(root_prefix: &str, prefix: &str) -> Self {
        QueueKeys {
            root_prefix: root_prefix.to_string(),
            prefix: prefix.to_string(),
            pending: format!("{prefix}:jobs"),
            processing: format!("{prefix}:processing"),
            leases: format!("{prefix}:leases"),
            retry: format!("{prefix}:retry"),
            dead: format!("{prefix}:dead"),
        }
    }

    /// Where one case's delivery history is kept.
    pub fn log(&self, case_id: Uuid) -> String {
        format!("{}:log:{case_id}", self.root_prefix)
    }

    /// Where the newest version queued for one case is kept.
    pub fn version(&self, case_id: Uuid) -> String {
        format!("{}:version:{case_id}", self.root_prefix)
    }
}

/// Cheap to clone: every clone shares one auto-reconnecting Redis connection.
#[derive(Clone)]
pub struct Queue {
    conn: ConnectionManager,
    keys: Arc<QueueKeys>,
}

/// How many jobs are in each place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueSizes {
    pub pending: usize,
    pub retry: usize,
    pub dead: usize,
}

impl Queue {
    pub async fn connect(redis_url: &str, prefix: &str) -> Result<Self, QueueError> {
        let client = redis::Client::open(redis_url)?;
        let conn = ConnectionManager::new(client).await?;
        Ok(Queue {
            conn,
            keys: Arc::new(QueueKeys::new(prefix)),
        })
    }

    pub fn keys(&self) -> &QueueKeys {
        &self.keys
    }

    /// A queue handle isolated to one partner (`<root>:partner:<partner_id>`), sharing the
    /// same Redis connection, delivery logs, and case `event_version` keys.
    pub fn for_partner(&self, partner_id: Uuid) -> Self {
        let root = &self.keys.root_prefix;
        Queue {
            conn: self.conn.clone(),
            keys: Arc::new(QueueKeys::with_root(
                root,
                &format!("{root}:partner:{partner_id}"),
            )),
        }
    }

    pub async fn ping(&self) -> Result<(), QueueError> {
        let mut c = self.conn.clone();
        let _: String = redis::cmd("PING").query_async(&mut c).await?;
        Ok(())
    }

    /// Add a new job to the back of the line.
    pub async fn push(&self, job: &Job) -> Result<(), QueueError> {
        let mut c = self.conn.clone();
        let _: () = c
            .lpush(&self.keys.pending, serde_json::to_string(job)?)
            .await?;
        Ok(())
    }

    /// Add several jobs to the back of the line, in order, in one Redis transaction: either
    /// all of them are queued or none is. Also starts each one's delivery history with
    /// "queued", and remembers the newest version of each case.
    pub async fn push_all(&self, jobs: &[Job]) -> Result<(), QueueError> {
        if jobs.is_empty() {
            return Ok(());
        }
        let texts = jobs
            .iter()
            .map(serde_json::to_string)
            .collect::<Result<Vec<_>, _>>()?;
        let mut pipe = redis::pipe();
        pipe.atomic();
        for Job { payload, .. } in jobs {
            pipe.cmd("EVAL")
                .arg(RAISE_VERSION)
                .arg(1)
                .arg(self.keys.version(payload.case_id))
                .arg(payload.event_version)
                .arg(VERSION_TTL_SECS);
            let queued = DeliveryLogEntry::new(payload.event, Stage::Queued, 0);
            self.add_log(&mut pipe, payload.case_id, &queued)?;
        }
        pipe.lpush(&self.keys.pending, texts);
        let mut c = self.conn.clone();
        let _: () = pipe.query_async(&mut c).await?;
        Ok(())
    }

    /// The newest version queued for a case; 0 if unknown.
    pub async fn newest_version(&self, case_id: Uuid) -> Result<i64, QueueError> {
        let mut c = self.conn.clone();
        let version: Option<i64> = c.get(self.keys.version(case_id)).await?;
        Ok(version.unwrap_or(0))
    }

    /// Take the oldest waiting job, if there is one. Doesn't wait.
    pub async fn pop(&self) -> Result<Option<Job>, QueueError> {
        let mut c = self.conn.clone();
        let text: Option<String> = c.rpop(&self.keys.pending, None).await?;
        match text {
            Some(text) => Ok(Some(serde_json::from_str(&text)?)),
            None => Ok(None),
        }
    }

    /// Atomically move the oldest waiting job into `processing` under a unique claim ID and
    /// record its lease expiry. Returns `None` if no job is waiting.
    pub async fn claim(&self, lease_until_ms: i64) -> Result<Option<LeasedJob>, QueueError> {
        let mut c = self.conn.clone();
        let claim_id = Uuid::new_v4().to_string();
        let text: Option<String> = redis::cmd("EVAL")
            .arg(CLAIM_JOB)
            .arg(3)
            .arg(&self.keys.pending)
            .arg(&self.keys.processing)
            .arg(&self.keys.leases)
            .arg(lease_until_ms)
            .arg(&claim_id)
            .query_async(&mut c)
            .await?;
        match text {
            Some(raw) => {
                let entry = format!("{claim_id}:{raw}");
                let job = match serde_json::from_str(&raw) {
                    Ok(job) => job,
                    Err(e) => {
                        // Do not leave unparseable poison bytes trapped in `processing`.
                        let dead = json!({
                            "raw": &raw,
                            "reason": format!("job is not valid JSON: {e}"),
                            "failed_at": Utc::now(),
                        });
                        let _: i64 = redis::cmd("EVAL")
                            .arg(DEAD_LETTER_LEASE)
                            .arg(3)
                            .arg(&self.keys.processing)
                            .arg(&self.keys.leases)
                            .arg(&self.keys.dead)
                            .arg(&entry)
                            .arg(dead.to_string())
                            .query_async(&mut c)
                            .await?;
                        return Err(QueueError::Json(e));
                    }
                };
                Ok(Some(LeasedJob {
                    job,
                    claim_id,
                    entry,
                    raw,
                    lease_until_ms,
                }))
            }
            None => Ok(None),
        }
    }

    /// Acknowledge a leased job after successful delivery or dropping a stale event.
    /// Returns `false` if the lease had already expired and been recovered.
    pub async fn ack(&self, leased: &LeasedJob) -> Result<bool, QueueError> {
        let mut c = self.conn.clone();
        let removed: i64 = redis::cmd("EVAL")
            .arg(ACK_LEASE)
            .arg(2)
            .arg(&self.keys.processing)
            .arg(&self.keys.leases)
            .arg(&leased.entry)
            .query_async(&mut c)
            .await?;
        Ok(removed > 0)
    }

    /// Move a leased job into the retry sorted set until `due_ms` (Unix time in milliseconds).
    /// Returns `false` if the lease had already expired and been recovered.
    pub async fn retry_leased(
        &self,
        leased: &LeasedJob,
        updated_job: &Job,
        due_ms: i64,
    ) -> Result<bool, QueueError> {
        let mut c = self.conn.clone();
        let updated_raw = serde_json::to_string(updated_job)?;
        let moved: i64 = redis::cmd("EVAL")
            .arg(RETRY_LEASE)
            .arg(3)
            .arg(&self.keys.processing)
            .arg(&self.keys.leases)
            .arg(&self.keys.retry)
            .arg(&leased.entry)
            .arg(&updated_raw)
            .arg(due_ms)
            .query_async(&mut c)
            .await?;
        Ok(moved > 0)
    }

    /// Move a leased job into the dead-letter list with `reason`.
    /// Returns `false` if the lease had already expired and been recovered.
    pub async fn dead_letter_leased(
        &self,
        leased: &LeasedJob,
        updated_job: &Job,
        reason: &str,
    ) -> Result<bool, QueueError> {
        let mut c = self.conn.clone();
        let dead = json!({ "job": updated_job, "reason": reason, "failed_at": Utc::now() });
        let moved: i64 = redis::cmd("EVAL")
            .arg(DEAD_LETTER_LEASE)
            .arg(3)
            .arg(&self.keys.processing)
            .arg(&self.keys.leases)
            .arg(&self.keys.dead)
            .arg(&leased.entry)
            .arg(dead.to_string())
            .query_async(&mut c)
            .await?;
        Ok(moved > 0)
    }

    /// Move up to `limit` in-flight jobs whose lease expired at or before `now_ms` back to
    /// the main queue. Safe with several workers running at once.
    pub async fn requeue_expired(&self, now_ms: i64, limit: usize) -> Result<usize, QueueError> {
        let mut c = self.conn.clone();
        let moved: i64 = redis::cmd("EVAL")
            .arg(REQUEUE_EXPIRED)
            .arg(3)
            .arg(&self.keys.pending)
            .arg(&self.keys.processing)
            .arg(&self.keys.leases)
            .arg(now_ms)
            .arg(limit as i64)
            .query_async(&mut c)
            .await?;
        Ok(moved as usize)
    }

    /// How many jobs are currently leased in `processing`.
    pub async fn processing_len(&self) -> Result<usize, QueueError> {
        let mut c = self.conn.clone();
        Ok(c.llen(&self.keys.processing).await?)
    }

    /// Park a failed job until `due_ms` (Unix time in milliseconds).
    pub async fn schedule_retry(&self, job: &Job, due_ms: i64) -> Result<(), QueueError> {
        let mut c = self.conn.clone();
        let _: () = c
            .zadd(&self.keys.retry, serde_json::to_string(job)?, due_ms)
            .await?;
        Ok(())
    }

    /// Move every parked job whose time has come back into the main line.
    /// Returns how many moved. Safe with several workers: ZREM only succeeds for one of them.
    pub async fn promote_due(&self, now_ms: i64) -> Result<usize, QueueError> {
        let mut c = self.conn.clone();
        let due: Vec<String> = c
            .zrangebyscore_limit(&self.keys.retry, "-inf", now_ms, 0, 100)
            .await?;
        let mut moved = 0;
        for member in due {
            let removed: i64 = c.zrem(&self.keys.retry, &member).await?;
            if removed == 1 {
                let _: () = c.lpush(&self.keys.pending, &member).await?;
                moved += 1;
            }
        }
        Ok(moved)
    }

    /// Give up on a job, keeping it (and why) in the dead-letter list.
    pub async fn dead_letter(&self, job: &Job, reason: &str) -> Result<(), QueueError> {
        let mut c = self.conn.clone();
        let entry = json!({ "job": job, "reason": reason, "failed_at": Utc::now() });
        let _: () = c.lpush(&self.keys.dead, entry.to_string()).await?;
        Ok(())
    }

    pub async fn sizes(&self) -> Result<QueueSizes, QueueError> {
        let mut c = self.conn.clone();
        let pending: usize = c.llen(&self.keys.pending).await?;
        let retry: usize = c.zcard(&self.keys.retry).await?;
        let dead: usize = c.llen(&self.keys.dead).await?;
        Ok(QueueSizes {
            pending,
            retry,
            dead,
        })
    }

    /// The raw dead-letter entries, newest first.
    pub async fn dead_entries(&self) -> Result<Vec<serde_json::Value>, QueueError> {
        let mut c = self.conn.clone();
        let items: Vec<String> = c.lrange(&self.keys.dead, 0, -1).await?;
        Ok(items
            .iter()
            .filter_map(|s| serde_json::from_str(s).ok())
            .collect())
    }

    /// Add a line to a case's delivery history (kept 24 hours, last 50 lines).
    pub async fn log_delivery(
        &self,
        case_id: Uuid,
        entry: &DeliveryLogEntry,
    ) -> Result<(), QueueError> {
        let mut pipe = redis::pipe();
        pipe.atomic();
        self.add_log(&mut pipe, case_id, entry)?;
        let mut c = self.conn.clone();
        let _: () = pipe.query_async(&mut c).await?;
        Ok(())
    }

    fn add_log(
        &self,
        pipe: &mut redis::Pipeline,
        case_id: Uuid,
        entry: &DeliveryLogEntry,
    ) -> Result<(), QueueError> {
        let key = self.keys.log(case_id);
        pipe.rpush(&key, serde_json::to_string(entry)?)
            .ltrim(&key, -LOG_MAX_ENTRIES, -1)
            .expire(&key, LOG_TTL_SECS);
        Ok(())
    }

    /// A case's delivery history, oldest first. Empty if unknown or expired.
    pub async fn delivery_log(&self, case_id: Uuid) -> Result<Vec<DeliveryLogEntry>, QueueError> {
        let mut c = self.conn.clone();
        let items: Vec<String> = c.lrange(self.keys.log(case_id), 0, -1).await?;
        Ok(items
            .iter()
            .filter_map(|s| serde_json::from_str(s).ok())
            .collect())
    }

    /// Delete the queue lists and sorted sets. Used by tests.
    pub async fn clear(&self) -> Result<(), QueueError> {
        let mut c = self.conn.clone();
        let _: () = c
            .del(&[
                &self.keys.pending,
                &self.keys.processing,
                &self.keys.leases,
                &self.keys.retry,
                &self.keys.dead,
            ])
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::Event;
    use uuid::Uuid;

    #[test]
    fn key_names_use_the_prefix() {
        let k = QueueKeys::new("demo");
        assert_eq!(k.pending, "demo:jobs");
        assert_eq!(k.processing, "demo:processing");
        assert_eq!(k.leases, "demo:leases");
        assert_eq!(k.retry, "demo:retry");
        assert_eq!(k.dead, "demo:dead");
        assert_eq!(
            k.log(Uuid::nil()),
            "demo:log:00000000-0000-0000-0000-000000000000"
        );
        assert_eq!(
            k.version(Uuid::nil()),
            "demo:version:00000000-0000-0000-0000-000000000000"
        );
    }

    fn redis_url() -> String {
        std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into())
    }

    async fn fresh_queue() -> Queue {
        let q = Queue::connect(&redis_url(), &format!("unseen-test-{}", Uuid::new_v4()))
            .await
            .expect("Redis must be running: docker compose up -d");
        q.clear().await.unwrap();
        q
    }

    #[tokio::test]
    #[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
    async fn jobs_come_out_in_the_order_they_went_in() {
        let q = fresh_queue().await;
        let a = Job::new(Event::HashAdded, Uuid::new_v4(), "a");
        let b = Job::new(Event::HashAdded, Uuid::new_v4(), "b");
        q.push(&a).await.unwrap();
        q.push(&b).await.unwrap();
        assert_eq!(q.pop().await.unwrap(), Some(a));
        assert_eq!(q.pop().await.unwrap(), Some(b));
        assert_eq!(q.pop().await.unwrap(), None);
        q.clear().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
    async fn jobs_pushed_together_keep_their_order() {
        let q = fresh_queue().await;
        q.push_all(&[]).await.unwrap();
        assert_eq!(q.sizes().await.unwrap().pending, 0);
        let jobs = ["a", "b", "c"].map(|h| Job::new(Event::HashAdded, Uuid::new_v4(), h));
        q.push_all(&jobs).await.unwrap();
        for job in jobs {
            assert_eq!(q.pop().await.unwrap(), Some(job));
        }
        q.clear().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
    async fn the_newest_version_never_goes_down() {
        let q = fresh_queue().await;
        let case = Uuid::new_v4();
        assert_eq!(q.newest_version(case).await.unwrap(), 0, "unknown");
        for (queued, newest) in [(1, 1), (10, 10), (9, 10), (0, 10), (11, 11)] {
            let job = Job::new(Event::HashAdded, case, "a").with_version(queued);
            q.push_all(&[job]).await.unwrap();
            assert_eq!(q.newest_version(case).await.unwrap(), newest);
        }
        let log = q.delivery_log(case).await.unwrap();
        assert_eq!(log.len(), 5);
        assert!(log.iter().all(|e| e.stage == Stage::Queued));
        let keys = [q.keys.log(case), q.keys.version(case)];
        let _: () = q.conn.clone().del(&keys).await.unwrap();
        q.clear().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
    async fn retries_wait_until_they_are_due() {
        let q = fresh_queue().await;
        let job = Job::new(Event::HashAdded, Uuid::new_v4(), "a");
        q.schedule_retry(&job, 2_000).await.unwrap();

        assert_eq!(q.promote_due(1_999).await.unwrap(), 0);
        assert_eq!(q.pop().await.unwrap(), None);

        assert_eq!(q.promote_due(2_000).await.unwrap(), 1);
        assert_eq!(q.pop().await.unwrap(), Some(job));
        assert_eq!(
            q.sizes().await.unwrap(),
            QueueSizes {
                pending: 0,
                retry: 0,
                dead: 0
            }
        );
        q.clear().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
    async fn delivery_log_keeps_entries_in_order() {
        let q = fresh_queue().await;
        let case = Uuid::new_v4();
        assert!(q.delivery_log(case).await.unwrap().is_empty());
        q.log_delivery(
            case,
            &DeliveryLogEntry::new(Event::HashAdded, Stage::Queued, 0),
        )
        .await
        .unwrap();
        q.log_delivery(
            case,
            &DeliveryLogEntry::new(Event::HashAdded, Stage::Retrying, 1).retry_in_ms(1000),
        )
        .await
        .unwrap();
        q.log_delivery(
            case,
            &DeliveryLogEntry::new(Event::HashAdded, Stage::Delivered, 2),
        )
        .await
        .unwrap();
        let stages: Vec<Stage> = q
            .delivery_log(case)
            .await
            .unwrap()
            .iter()
            .map(|e| e.stage)
            .collect();
        assert_eq!(
            stages,
            vec![Stage::Queued, Stage::Retrying, Stage::Delivered]
        );
        let _: () = q.conn.clone().del(q.keys.log(case)).await.unwrap();
    }

    #[tokio::test]
    #[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
    async fn dead_letters_keep_the_reason() {
        let q = fresh_queue().await;
        let job = Job::new(Event::HashRemoved, Uuid::new_v4(), "a");
        q.dead_letter(&job, "gave up").await.unwrap();
        let dead = q.dead_entries().await.unwrap();
        assert_eq!(dead.len(), 1);
        assert_eq!(dead[0]["reason"], "gave up");
        assert_eq!(dead[0]["job"]["id"], job.payload.id.to_string());
        q.clear().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
    async fn claim_moves_to_processing_with_lease_and_ack_clears_both() {
        let q = fresh_queue().await;
        let job = Job::new(Event::HashAdded, Uuid::new_v4(), "a");
        q.push(&job).await.unwrap();

        let leased = q.claim(10_000).await.unwrap().unwrap();
        assert_eq!(leased.job, job);
        assert_eq!(leased.lease_until_ms(), 10_000);
        assert_eq!(q.sizes().await.unwrap().pending, 0);
        assert_eq!(q.processing_len().await.unwrap(), 1);
        assert_eq!(q.claim(10_000).await.unwrap(), None);

        assert!(q.ack(&leased).await.unwrap());
        assert_eq!(q.processing_len().await.unwrap(), 0);
        let lease_count: usize = q.conn.clone().zcard(&q.keys.leases).await.unwrap();
        assert_eq!(lease_count, 0);
        // Acking twice is a no-op.
        assert!(!q.ack(&leased).await.unwrap());
        q.clear().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
    async fn expired_lease_is_requeued_and_stale_owner_cannot_clobber_new_lease() {
        let q = fresh_queue().await;
        let job = Job::new(Event::HashAdded, Uuid::new_v4(), "a");
        q.push(&job).await.unwrap();

        let first = q.claim(2_000).await.unwrap().unwrap();
        assert_eq!(q.requeue_expired(1_999, 100).await.unwrap(), 0);
        assert_eq!(q.processing_len().await.unwrap(), 1);

        assert_eq!(q.requeue_expired(2_000, 100).await.unwrap(), 1);
        assert_eq!(q.processing_len().await.unwrap(), 0);
        assert_eq!(q.sizes().await.unwrap().pending, 1);

        let second = q.claim(9_000).await.unwrap().unwrap();
        assert_eq!(second.job, job);
        // The old worker wakes up late and must not ack, retry, or dead-letter the new lease.
        assert!(!q.ack(&first).await.unwrap());
        let mut bumped = job.clone();
        bumped.attempt = 1;
        assert!(!q.retry_leased(&first, &bumped, 5_000).await.unwrap());
        assert!(!q.dead_letter_leased(&first, &bumped, "late").await.unwrap());
        assert_eq!(q.processing_len().await.unwrap(), 1);
        assert_eq!(q.sizes().await.unwrap().retry, 0);
        assert_eq!(q.sizes().await.unwrap().dead, 0);

        assert!(q.ack(&second).await.unwrap());
        assert_eq!(q.processing_len().await.unwrap(), 0);
        q.clear().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
    async fn duplicate_raw_payloads_keep_independent_leases() {
        let q = fresh_queue().await;
        let job = Job::new(Event::HashAdded, Uuid::new_v4(), "dup");
        let raw = serde_json::to_string(&job).unwrap();

        // Simulate an outbox crash that re-pushed the exact same raw JSON twice.
        let mut c = q.conn.clone();
        let _: () = c.lpush(&q.keys.pending, &raw).await.unwrap();
        let _: () = c.lpush(&q.keys.pending, &raw).await.unwrap();

        // Claim both concurrently with the same expiry timestamp.
        let first = q.claim(5_000).await.unwrap().unwrap();
        let second = q.claim(5_000).await.unwrap().unwrap();
        assert_eq!(first.raw(), raw);
        assert_eq!(second.raw(), raw);
        assert_ne!(first.claim_id(), second.claim_id());
        assert_eq!(q.processing_len().await.unwrap(), 2);
        let lease_count: usize = c.zcard(&q.keys.leases).await.unwrap();
        assert_eq!(lease_count, 2);

        // Acking the first must leave the second's lease intact and expirable.
        assert!(q.ack(&first).await.unwrap());
        assert_eq!(q.processing_len().await.unwrap(), 1);
        let lease_count: usize = c.zcard(&q.keys.leases).await.unwrap();
        assert_eq!(lease_count, 1);

        assert_eq!(q.requeue_expired(4_999, 100).await.unwrap(), 0);
        assert_eq!(q.requeue_expired(5_000, 100).await.unwrap(), 1);
        assert_eq!(q.processing_len().await.unwrap(), 0);

        // The recovered queue entry must be the plain raw job JSON (no claim ID prefix).
        let pending_raw: String = c.lindex(&q.keys.pending, 0).await.unwrap();
        assert_eq!(pending_raw, raw);

        let recovered = q.claim(9_000).await.unwrap().unwrap();
        assert_eq!(recovered.job, job);
        assert_eq!(recovered.raw(), raw);
        assert_ne!(recovered.claim_id(), second.claim_id());
        assert!(q.ack(&recovered).await.unwrap());
        assert_eq!(q.processing_len().await.unwrap(), 0);
        let lease_count: usize = c.zcard(&q.keys.leases).await.unwrap();
        assert_eq!(lease_count, 0);
        q.clear().await.unwrap();
    }
}
