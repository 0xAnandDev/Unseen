//! A small job queue on top of Redis.
//!
//! The Redis keys (with a prefix, `unseen` by default):
//! - `unseen:jobs`  a list. The API's outbox dispatcher pushes new jobs on the left, the worker takes them from the right (first in, first out).
//! - `unseen:retry` a sorted set. Jobs that failed wait here, scored by the time (in ms) they may be tried again.
//! - `unseen:dead`  a list of jobs that gave up, kept so a person can look at them.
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
    pub prefix: String,
    pub pending: String,
    pub retry: String,
    pub dead: String,
}

impl QueueKeys {
    pub fn new(prefix: &str) -> Self {
        QueueKeys {
            prefix: prefix.to_string(),
            pending: format!("{prefix}:jobs"),
            retry: format!("{prefix}:retry"),
            dead: format!("{prefix}:dead"),
        }
    }

    /// Where one case's delivery history is kept.
    pub fn log(&self, case_id: Uuid) -> String {
        format!("{}:log:{case_id}", self.prefix)
    }

    /// Where the newest version queued for one case is kept.
    pub fn version(&self, case_id: Uuid) -> String {
        format!("{}:version:{case_id}", self.prefix)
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

    /// Delete the three job lists. Used by tests.
    pub async fn clear(&self) -> Result<(), QueueError> {
        let mut c = self.conn.clone();
        let _: () = c
            .del(&[&self.keys.pending, &self.keys.retry, &self.keys.dead])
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
}
