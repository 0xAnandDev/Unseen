//! The webhook worker.
//!
//! In a loop it:
//! 1. on startup and periodically, returns any in-flight jobs whose visibility lease expired
//!    (e.g. from a crashed worker) back to the main queue,
//! 2. moves any failed jobs whose wait is over back into the queue,
//! 3. atomically moves one job from the main queue into the `processing` list with a lease,
//! 4. drops it if it is a `hash.added` that a newer change to the case (a withdrawal) has
//!    overtaken, otherwise sends it to the platform as a signed webhook,
//! 5. removes the job from `processing` and clears its lease only after it is delivered,
//!    dropped as stale, moved to retry backoff (1s, 2s, 4s, 8s ... capped), or moved to the
//!    dead-letter list for a person to look at.

use std::time::{Duration, Instant};

use chrono::Utc;
use rand::Rng;
use tokio::sync::watch;
use unseen_common::{
    delivery_log::{DeliveryLogEntry, Stage},
    job::{Event, WebhookPayload},
    queue::{LeasedJob, Queue, QueueError},
    signing::{EVENT_HEADER, IDEMPOTENCY_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, sign},
};

/// Extra safety margin added on top of `Config::request_timeout` for the default lease.
pub const LEASE_MARGIN: Duration = Duration::from_secs(20);
/// Minimum margin required above `Config::request_timeout` when reading `WORKER_LEASE_MS`.
const MIN_LEASE_MARGIN: Duration = Duration::from_secs(10);
/// How often the background reaper checks for expired in-flight leases.
pub const DEFAULT_REAP_INTERVAL: Duration = Duration::from_secs(5);
/// Maximum expired jobs recovered per Redis call.
const REAP_BATCH_SIZE: usize = 100;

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

/// Read optional lease and reaper settings from the environment, keeping the lease
/// comfortably longer than `config.request_timeout`.
pub fn lease_settings_from_env(config: &Config) -> (Duration, Duration) {
    fn num(name: &str, default: u64) -> u64 {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    }
    let default_lease = config.request_timeout.saturating_add(LEASE_MARGIN);
    let min_lease = config.request_timeout.saturating_add(MIN_LEASE_MARGIN);
    let lease = Duration::from_millis(num("WORKER_LEASE_MS", default_lease.as_millis() as u64))
        .max(min_lease);
    let reap = Duration::from_millis(num(
        "WORKER_REAP_INTERVAL_MS",
        DEFAULT_REAP_INTERVAL.as_millis() as u64,
    ))
    .max(Duration::from_millis(100));
    (lease, reap)
}

pub struct Worker {
    pub queue: Queue,
    pub client: reqwest::Client,
    pub config: Config,
    pub lease_duration: Duration,
    pub reap_interval: Duration,
}

impl Worker {
    pub fn new(queue: Queue, config: Config) -> Self {
        let client = reqwest::Client::builder()
            .timeout(config.request_timeout)
            .build()
            .expect("HTTP client settings are valid");
        let lease_duration = config.request_timeout.saturating_add(LEASE_MARGIN);
        Worker {
            queue,
            client,
            config,
            lease_duration,
            reap_interval: DEFAULT_REAP_INTERVAL,
        }
    }

    pub fn with_lease_duration(mut self, lease_duration: Duration) -> Self {
        self.lease_duration = lease_duration;
        self
    }

    pub fn with_reap_interval(mut self, reap_interval: Duration) -> Self {
        self.reap_interval = reap_interval;
        self
    }

    /// Return all in-flight jobs whose visibility lease has expired back to the main queue.
    pub async fn reap_expired(&self) -> Result<usize, QueueError> {
        let now_ms = Utc::now().timestamp_millis();
        let mut total = 0;
        loop {
            let moved = self.queue.requeue_expired(now_ms, REAP_BATCH_SIZE).await?;
            total += moved;
            if moved < REAP_BATCH_SIZE {
                break;
            }
        }
        Ok(total)
    }

    /// Do one round of work. Returns `true` if a job was handled, `false` if the queue was empty.
    pub async fn tick(&self) -> Result<bool, QueueError> {
        self.queue
            .promote_due(Utc::now().timestamp_millis())
            .await?;

        let lease_until_ms = Utc::now().timestamp_millis() + self.lease_duration.as_millis() as i64;
        let Some(leased) = self.queue.claim(lease_until_ms).await? else {
            return Ok(false);
        };
        if self.is_overtaken(&leased).await? {
            let acked = self.queue.ack(&leased).await?;
            if acked {
                tracing::info!(
                    id = %leased.job.payload.id,
                    case_id = %leased.job.payload.case_id,
                    "dropped a hash.added that a newer change to the case has overtaken"
                );
            } else {
                tracing::warn!(
                    id = %leased.job.payload.id,
                    "lease expired before stale hash.added could be acknowledged"
                );
            }
            return Ok(true);
        }
        let mut job = leased.job.clone();
        job.attempt += 1;
        let id = job.payload.id;
        let event = job.payload.event.as_str();

        let entry = |stage| DeliveryLogEntry::new(job.payload.event, stage, job.attempt);
        let (log_entry, owned) = match deliver(&self.client, &self.config, &job.payload).await {
            Outcome::Delivered => {
                let owned = self.queue.ack(&leased).await?;
                if owned {
                    tracing::info!(%id, event, attempt = job.attempt, "webhook delivered");
                }
                (entry(Stage::Delivered), owned)
            }
            Outcome::Fail(reason) => {
                let owned = self
                    .queue
                    .dead_letter_leased(&leased, &job, &reason)
                    .await?;
                if owned {
                    tracing::error!(%id, event, %reason, "webhook failed for good, moved to dead letters");
                }
                (entry(Stage::Failed).detail(reason), owned)
            }
            Outcome::Retry(reason) if job.attempt >= self.config.max_attempts => {
                let reason = format!(
                    "gave up after {} attempts, last error: {reason}",
                    job.attempt
                );
                let owned = self
                    .queue
                    .dead_letter_leased(&leased, &job, &reason)
                    .await?;
                if owned {
                    tracing::error!(%id, event, %reason, "moved to dead letters");
                }
                (entry(Stage::Failed).detail(reason), owned)
            }
            Outcome::Retry(reason) => {
                let wait = add_jitter(backoff_delay(
                    job.attempt,
                    self.config.base_delay,
                    self.config.max_delay,
                ));
                let wait_ms = wait.as_millis() as u64;
                let due = Utc::now().timestamp_millis() + wait_ms as i64;
                let owned = self.queue.retry_leased(&leased, &job, due).await?;
                if owned {
                    tracing::warn!(%id, event, attempt = job.attempt, %reason, wait_ms, "will retry");
                }
                (
                    entry(Stage::Retrying).detail(reason).retry_in_ms(wait_ms),
                    owned,
                )
            }
        };

        if !owned {
            tracing::warn!(
                %id,
                event,
                "lease expired before job completion was recorded; reaper already re-queued it"
            );
            return Ok(true);
        }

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
    async fn is_overtaken(&self, leased: &LeasedJob) -> Result<bool, QueueError> {
        let WebhookPayload {
            event,
            event_version,
            case_id,
            ..
        } = leased.job.payload;
        if event != Event::HashAdded {
            return Ok(false);
        }
        match self.queue.newest_version(case_id).await {
            Ok(newest) => Ok(event_version < newest),
            Err(e) => {
                // Hand it back right away if Redis still answers; otherwise the lease expiry
                // guarantees the reaper recovers it.
                if let Err(requeue_err) = self
                    .queue
                    .retry_leased(leased, &leased.job, Utc::now().timestamp_millis())
                    .await
                {
                    tracing::warn!(
                        id = %leased.job.payload.id,
                        error = %requeue_err,
                        "could not release leased job immediately; lease reaper will recover it"
                    );
                }
                Err(e)
            }
        }
    }

    /// Keep working until `shutdown` turns true. Sweeps expired leases on startup and
    /// periodically thereafter. A job being delivered is always finished first, so stopping
    /// never loses a job mid-way.
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) {
        match self.reap_expired().await {
            Ok(0) => {}
            Ok(n) => tracing::info!(recovered = n, "recovered expired in-flight jobs on startup"),
            Err(e) => tracing::error!(error = %e, "startup lease sweep failed"),
        }
        let mut last_reap = Instant::now();

        while !*shutdown.borrow() {
            if last_reap.elapsed() >= self.reap_interval {
                match self.reap_expired().await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(recovered = n, "recovered expired in-flight jobs"),
                    Err(e) => tracing::error!(error = %e, "lease sweep failed"),
                }
                last_reap = Instant::now();
            }

            let rest = match self.tick().await {
                Ok(true) => continue,
                Ok(false) => {
                    let until_reap = self.reap_interval.saturating_sub(last_reap.elapsed());
                    self.config.idle_wait.min(until_reap)
                }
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

    #[test]
    fn default_lease_exceeds_request_timeout_with_margin() {
        let cfg = Config {
            webhook_url: "http://localhost:9000/webhooks/unseen".into(),
            secret: b"secret".to_vec(),
            max_attempts: 4,
            base_delay: S,
            max_delay: Duration::from_secs(60),
            request_timeout: Duration::from_secs(10),
            idle_wait: Duration::from_millis(250),
        };
        let default_lease = cfg.request_timeout.saturating_add(LEASE_MARGIN);
        assert!(default_lease >= cfg.request_timeout + MIN_LEASE_MARGIN);
        assert_eq!(default_lease, Duration::from_secs(30));
    }
}
