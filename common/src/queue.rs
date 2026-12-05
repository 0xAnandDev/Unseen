//! A small job queue on top of Redis.
//!
//! Three Redis keys (with a prefix, `unseen` by default):
//! - `unseen:jobs`  a list. The API pushes new jobs on the left, the worker takes them from the right (first in, first out).
//! - `unseen:retry` a sorted set. Jobs that failed wait here, scored by the time (in ms) they may be tried again.
//! - `unseen:dead`  a list of jobs that gave up, kept so a person can look at them.

use std::sync::Arc;

use chrono::Utc;
use redis::{AsyncCommands, aio::ConnectionManager};
use serde_json::json;

use crate::job::Job;

#[derive(Debug, thiserror::Error)]
pub enum QueueError {
    #[error("redis error: {0}")]
    Redis(#[from] redis::RedisError),
    #[error("job is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct QueueKeys {
    pub pending: String,
    pub retry: String,
    pub dead: String,
}

impl QueueKeys {
    pub fn new(prefix: &str) -> Self {
        QueueKeys {
            pending: format!("{prefix}:jobs"),
            retry: format!("{prefix}:retry"),
            dead: format!("{prefix}:dead"),
        }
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

    /// Delete all three keys. Used by tests.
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
