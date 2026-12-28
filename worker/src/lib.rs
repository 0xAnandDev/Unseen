//! The webhook worker.
//!
//! In a loop it:
//! 1. moves any failed jobs whose wait is over back into the queue,
//! 2. takes one job out of Redis,
//! 3. drops it if it is a `hash.added` that a newer change to the case (a withdrawal) has
//!    overtaken, otherwise sends it to the platform as a signed webhook,
//! 4. on a temporary failure (HTTP 5xx, 408, 429, network error) parks it for a
//!    while (1s, 2s, 4s, 8s ... "exponential backoff") and tries again later;
//!    on a permanent failure (other 4xx) or after too many tries, moves it to
//!    the dead-letter list for a person to look at.

use std::time::Duration;

use chrono::Utc;
use rand::Rng;
use tokio::sync::watch;
use unseen_common::{
    delivery_log::{DeliveryLogEntry, Stage},
    job::{Event, Job, WebhookPayload},
    queue::{Queue, QueueError},
    signing::{EVENT_HEADER, IDEMPOTENCY_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, sign},
};

#[derive(Debug, Clone)]
pub struct Config {
    pub webhook_url: String,
    pub secret: Vec<u8>,
    /// Total tries, including the first one.
    pub max_attempts: u32,
    /// Wait after the first failure. Doubles after each further failure.
    pub base_delay: Duration,
    /// The wait never grows beyond this.
    pub max_delay: Duration,
    /// Give up on a single request after this long.
    pub request_timeout: Duration,
    /// How long to rest when the queue is empty.
    pub idle_wait: Duration,
}

impl Config {
    /// Read settings from environment variables (see .env.example).
    pub fn from_env() -> Self {
        fn num(name: &str, default: u64) -> u64 {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(default)
        }
        Config {
            webhook_url: std::env::var("PLATFORM_WEBHOOK_URL")
                .unwrap_or_else(|_| "http://localhost:9000/webhooks/unseen".into()),
            secret: std::env::var("WEBHOOK_SECRET")
                .expect("WEBHOOK_SECRET must be set (see .env.example)")
                .into_bytes(),
            max_attempts: num("WORKER_MAX_ATTEMPTS", 6).max(1) as u32,
            base_delay: Duration::from_millis(num("WORKER_BASE_DELAY_MS", 1_000)),
            max_delay: Duration::from_millis(num("WORKER_MAX_DELAY_MS", 60_000)),
            request_timeout: Duration::from_secs(10),
            idle_wait: Duration::from_millis(250),
        }
    }
}

/// What happened when we tried to deliver a webhook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Delivered,
    /// Worth trying again later.
    Retry(String),
    /// Trying again won't help.
    Fail(String),
}

/// Decide what an HTTP status code from the platform means for us.
pub fn classify_status(status: u16) -> Outcome {
    match status {
        200..=299 => Outcome::Delivered,
        // Timeout, "slow down", and server errors are usually temporary.
        408 | 429 | 500..=599 => Outcome::Retry(format!("platform answered HTTP {status}")),
        // Other answers (e.g. 400 bad request, 401 bad signature) mean the request itself is wrong.
        _ => Outcome::Fail(format!("platform rejected the webhook with HTTP {status}")),
    }
}

/// How long to wait after `failures` failed tries: base, 2x base, 4x base, ... capped at `max`.
pub fn backoff_delay(failures: u32, base: Duration, max: Duration) -> Duration {
    let doublings = failures.saturating_sub(1).min(20);
    base.saturating_mul(1u32 << doublings).min(max)
}

/// Add up to 20% random extra wait, so many failed jobs don't all retry at the same instant.
pub fn add_jitter(delay: Duration) -> Duration {
    let extra_ms = (delay.as_millis() / 5) as u64;
    delay + Duration::from_millis(rand::rng().random_range(0..=extra_ms))
}

/// Send one signed webhook.
pub async fn deliver(
    client: &reqwest::Client,
    config: &Config,
    payload: &WebhookPayload,
) -> Outcome {
    let body = serde_json::to_vec(payload).expect("a payload always turns into JSON");
    let timestamp = Utc::now().timestamp();
    let signature = sign(&config.secret, timestamp, &body);

    let result = client
        .post(&config.webhook_url)
        .header("content-type", "application/json")
        .header(SIGNATURE_HEADER, signature)
        .header(TIMESTAMP_HEADER, timestamp.to_string())
        .header(IDEMPOTENCY_HEADER, payload.id.to_string())
        .header(EVENT_HEADER, payload.event.as_str())
        .body(body)
        .send()
        .await;

    match result {
        Ok(response) => classify_status(response.status().as_u16()),
        Err(e) => Outcome::Retry(format!("could not reach the platform: {e}")),
    }
}

pub struct Worker {
    pub queue: Queue,
    pub client: reqwest::Client,
    pub config: Config,
}

impl Worker {
    pub fn new(queue: Queue, config: Config) -> Self {
        let client = reqwest::Client::builder()
            .timeout(config.request_timeout)
            .build()
            .expect("HTTP client settings are valid");
        Worker {
            queue,
            client,
            config,
        }
    }

    /// Do one round of work. Returns `true` if a job was handled, `false` if the queue was empty.
    pub async fn tick(&self) -> Result<bool, QueueError> {
        self.queue
            .promote_due(Utc::now().timestamp_millis())
            .await?;

        let Some(mut job) = self.queue.pop().await? else {
            return Ok(false);
        };
        if self.is_overtaken(&job).await? {
            tracing::info!(id = %job.payload.id, case_id = %job.payload.case_id,
                "dropped a hash.added that a newer change to the case has overtaken");
            return Ok(true);
        }
        job.attempt += 1;
        let id = job.payload.id;
        let event = job.payload.event.as_str();

        let entry = |stage| DeliveryLogEntry::new(job.payload.event, stage, job.attempt);
        let log_entry = match deliver(&self.client, &self.config, &job.payload).await {
            Outcome::Delivered => {
                tracing::info!(%id, event, attempt = job.attempt, "webhook delivered");
                entry(Stage::Delivered)
            }
            Outcome::Fail(reason) => {
                tracing::error!(%id, event, %reason, "webhook failed for good, moved to dead letters");
                self.queue.dead_letter(&job, &reason).await?;
                entry(Stage::Failed).detail(reason)
            }
            Outcome::Retry(reason) if job.attempt >= self.config.max_attempts => {
                let reason = format!(
                    "gave up after {} attempts, last error: {reason}",
                    job.attempt
                );
                tracing::error!(%id, event, %reason, "moved to dead letters");
                self.queue.dead_letter(&job, &reason).await?;
                entry(Stage::Failed).detail(reason)
            }
            Outcome::Retry(reason) => {
                let wait = add_jitter(backoff_delay(
                    job.attempt,
                    self.config.base_delay,
                    self.config.max_delay,
                ));
                let wait_ms = wait.as_millis() as u64;
                tracing::warn!(%id, event, attempt = job.attempt, %reason, wait_ms, "will retry");
                let due = Utc::now().timestamp_millis() + wait_ms as i64;
                self.queue.schedule_retry(&job, due).await?;
                entry(Stage::Retrying).detail(reason).retry_in_ms(wait_ms)
            }
        };

        // The history is only for showing progress, so a failure to write it
        // must never stop a delivery.
        if let Err(e) = self
            .queue
            .log_delivery(job.payload.case_id, &log_entry)
            .await
        {
            tracing::warn!(%id, error = %e, "could not record delivery history");
        }
        Ok(true)
    }

    /// Whether this would block a fingerprint that has been withdrawn since. Checked before
    /// every try, because a withdrawal can be delivered while an older job waits for its
    /// retry. A `hash.removed` is always sent: it can only unblock.
    async fn is_overtaken(&self, job: &Job) -> Result<bool, QueueError> {
        let WebhookPayload {
            event,
            event_version,
            case_id,
            ..
        } = job.payload;
        if event != Event::HashAdded {
            return Ok(false);
        }
        match self.queue.newest_version(case_id).await {
            Ok(newest) => Ok(event_version < newest),
            Err(e) => {
                // Already taken off the queue, so put it back rather than lose it.
                self.queue
                    .schedule_retry(job, Utc::now().timestamp_millis())
                    .await?;
                Err(e)
            }
        }
    }

    /// Keep working until `shutdown` turns true. A job being delivered is always
    /// finished first, so stopping never loses a job mid-way.
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) {
        while !*shutdown.borrow() {
            let rest = match self.tick().await {
                Ok(true) => continue,
                Ok(false) => self.config.idle_wait,
                Err(e) => {
                    tracing::error!(error = %e, "queue problem, waiting a moment");
                    Duration::from_secs(2)
                }
            };
            tokio::select! {
                _ = tokio::time::sleep(rest) => {}
                _ = shutdown.changed() => {}
            }
        }
        tracing::info!("worker stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn success_codes_are_delivered() {
        assert_eq!(classify_status(200), Outcome::Delivered);
        assert_eq!(classify_status(204), Outcome::Delivered);
    }

    #[test]
    fn temporary_problems_are_retried() {
        for code in [408, 429, 500, 502, 503, 504] {
            assert!(
                matches!(classify_status(code), Outcome::Retry(_)),
                "HTTP {code}"
            );
        }
    }

    #[test]
    fn rejections_are_not_retried() {
        for code in [400, 401, 403, 404, 422] {
            assert!(
                matches!(classify_status(code), Outcome::Fail(_)),
                "HTTP {code}"
            );
        }
    }

    #[test]
    fn backoff_doubles_each_time() {
        let max = Duration::from_secs(60);
        let waits: Vec<u64> = (1..=6)
            .map(|n| backoff_delay(n, S, max).as_secs())
            .collect();
        assert_eq!(waits, vec![1, 2, 4, 8, 16, 32]);
    }

    #[test]
    fn backoff_stops_growing_at_the_cap() {
        let max = Duration::from_secs(60);
        assert_eq!(backoff_delay(7, S, max), max);
        assert_eq!(backoff_delay(1_000, S, max), max);
    }

    #[test]
    fn jitter_adds_at_most_twenty_percent() {
        for _ in 0..200 {
            let d = add_jitter(Duration::from_millis(1_000));
            assert!(
                d >= Duration::from_millis(1_000) && d <= Duration::from_millis(1_200),
                "{d:?}"
            );
        }
        assert_eq!(add_jitter(Duration::ZERO), Duration::ZERO);
    }
}
