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

use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use rand::Rng;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use unseen_common::{
    delivery_log::{DeliveryLogEntry, Stage},
    job::{Event, WebhookPayload},
    queue::{LeasedJob, Queue, QueueError},
    signing::{EVENT_HEADER, IDEMPOTENCY_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, sign},
    ssrf::{SsrfPolicy, validate_and_resolve},
};
use uuid::Uuid;

/// Extra safety margin added on top of `Config::request_timeout` for the default lease.
pub const LEASE_MARGIN: Duration = Duration::from_secs(20);
/// Minimum margin required above `Config::request_timeout` when reading `WORKER_LEASE_MS`.
const MIN_LEASE_MARGIN: Duration = Duration::from_secs(10);
/// How often the background reaper checks for expired in-flight leases.
pub const DEFAULT_REAP_INTERVAL: Duration = Duration::from_secs(5);
/// Maximum expired jobs recovered per Redis call.
const REAP_BATCH_SIZE: usize = 100;
/// Default consecutive failures before opening a partner's circuit breaker.
pub const DEFAULT_CIRCUIT_THRESHOLD: u32 = 5;
/// Default cooldown before a `half_open` probe is permitted.
pub const DEFAULT_CIRCUIT_COOLDOWN: Duration = Duration::from_secs(60);
/// Short in-memory TTL for fetched partner delivery configs (never stored in Redis).
pub const DEFAULT_CONFIG_TTL: Duration = Duration::from_secs(60);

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

/// Send one signed webhook with outbound SSRF validation, DNS IP pinning, and HTTP redirects
/// disabled. Returns `(outcome, was_unauthorized)` so callers can flush cached secrets on `401`.
pub async fn deliver_ssrf_safe(
    webhook_url: &str,
    secret: &[u8],
    request_timeout: Duration,
    ssrf_policy: &SsrfPolicy,
    payload: &WebhookPayload,
) -> (Outcome, bool) {
    let target = match validate_and_resolve(webhook_url, ssrf_policy).await {
        Ok(t) => t,
        Err(e) => return (Outcome::Fail(format!("blocked webhook target: {e}")), false),
    };
    let client = match reqwest::Client::builder()
        .timeout(request_timeout)
        .redirect(reqwest::redirect::Policy::none())
        .resolve(&target.host, target.pinned_addr)
        .build()
    {
        Ok(c) => c,
        Err(e) => return (Outcome::Retry(format!("HTTP client error: {e}")), false),
    };
    let body = serde_json::to_vec(payload).expect("a payload always turns into JSON");
    let timestamp = Utc::now().timestamp();
    let signature = sign(secret, timestamp, &body);

    let result = client
        .post(&target.url)
        .header("content-type", "application/json")
        .header(SIGNATURE_HEADER, signature)
        .header(TIMESTAMP_HEADER, timestamp.to_string())
        .header(IDEMPOTENCY_HEADER, payload.id.to_string())
        .header(EVENT_HEADER, payload.event.as_str())
        .body(body)
        .send()
        .await;

    match result {
        Ok(response) => {
            let status = response.status().as_u16();
            if (300..=399).contains(&status) {
                return (
                    Outcome::Fail(format!("redirect refused (HTTP {status})")),
                    false,
                );
            }
            (classify_status(status), status == 401)
        }
        Err(e) => (
            Outcome::Retry(format!("could not reach the platform: {e}")),
            false,
        ),
    }
}

// ---------- Multi-partner federation worker ----------

#[derive(Debug, Clone, Deserialize)]
pub struct PartnerSummary {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub is_sandbox: bool,
    pub protocol_version: String,
    pub circuit_state: String,
    pub circuit_opened_at: Option<DateTime<Utc>>,
    pub consecutive_failures: i32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PartnerDeliveryConfig {
    pub partner_id: Uuid,
    pub slug: String,
    pub webhook_url: String,
    pub signing_secret: String,
    pub protocol_version: String,
    pub circuit_state: String,
    pub circuit_opened_at: Option<DateTime<Utc>>,
    pub consecutive_failures: i32,
}

#[derive(Debug, Clone, Serialize)]
struct StatusReport<'a> {
    state: &'a str,
    attempt: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'a str>,
    failure_threshold: i32,
}

/// Per-partner circuit breaker state machine (`closed -> open -> half_open -> closed`).
#[derive(Debug, Clone)]
pub struct CircuitBreaker {
    pub state: CircuitState,
    pub consecutive_failures: u32,
    pub opened_at: Option<Instant>,
    pub threshold: u32,
    pub cooldown: Duration,
    pub probe_in_flight: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    Closed,
    Open,
    HalfOpen,
}

impl CircuitBreaker {
    pub fn new(threshold: u32, cooldown: Duration) -> Self {
        CircuitBreaker {
            state: CircuitState::Closed,
            consecutive_failures: 0,
            opened_at: None,
            threshold: threshold.max(1),
            cooldown,
            probe_in_flight: false,
        }
    }

    /// Whether a delivery attempt is allowed right now. Returns `true` if this call begins a
    /// single `half_open` probe.
    pub fn allow_request(&mut self, now: Instant) -> (bool, bool) {
        match self.state {
            CircuitState::Closed => (true, false),
            CircuitState::Open => {
                if self
                    .opened_at
                    .is_some_and(|t| now.saturating_duration_since(t) >= self.cooldown)
                {
                    self.state = CircuitState::HalfOpen;
                    self.probe_in_flight = true;
                    (true, true)
                } else {
                    (false, false)
                }
            }
            CircuitState::HalfOpen => {
                if self.probe_in_flight {
                    (false, false)
                } else {
                    self.probe_in_flight = true;
                    (true, true)
                }
            }
        }
    }

    pub fn record_success(&mut self) {
        self.state = CircuitState::Closed;
        self.consecutive_failures = 0;
        self.opened_at = None;
        self.probe_in_flight = false;
    }

    pub fn record_failure(&mut self, now: Instant) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.probe_in_flight = false;
        if self.state == CircuitState::HalfOpen || self.consecutive_failures >= self.threshold {
            self.state = CircuitState::Open;
            self.opened_at = Some(now);
        }
    }
}

struct CachedConfig {
    config: PartnerDeliveryConfig,
    fetched_at: Instant,
}

#[derive(Debug, Clone)]
pub struct FederationConfig {
    pub api_internal_url: String,
    pub internal_token: String,
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub request_timeout: Duration,
    pub idle_wait: Duration,
    pub lease_duration: Duration,
    pub reap_interval: Duration,
    pub circuit_threshold: u32,
    pub circuit_cooldown: Duration,
    pub config_ttl: Duration,
    pub partner_poll_interval: Duration,
    pub ssrf_policy: SsrfPolicy,
}

impl FederationConfig {
    pub fn from_env() -> Option<Self> {
        let api_internal_url = std::env::var("API_INTERNAL_URL")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())?;
        let internal_token = std::env::var("INTERNAL_TOKEN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        fn num(name: &str, default: u64) -> u64 {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(default)
        }
        let request_timeout = Duration::from_secs(num("WORKER_TIMEOUT_SECS", 10).max(1));
        let default_lease = request_timeout.saturating_add(LEASE_MARGIN);
        let min_lease = request_timeout.saturating_add(MIN_LEASE_MARGIN);
        Some(FederationConfig {
            api_internal_url,
            internal_token,
            max_attempts: num("WORKER_MAX_ATTEMPTS", 6).max(1) as u32,
            base_delay: Duration::from_millis(num("WORKER_BASE_DELAY_MS", 1_000)),
            max_delay: Duration::from_millis(num("WORKER_MAX_DELAY_MS", 60_000)),
            request_timeout,
            idle_wait: Duration::from_millis(250),
            lease_duration: Duration::from_millis(num(
                "WORKER_LEASE_MS",
                default_lease.as_millis() as u64,
            ))
            .max(min_lease),
            reap_interval: Duration::from_millis(num(
                "WORKER_REAP_INTERVAL_MS",
                DEFAULT_REAP_INTERVAL.as_millis() as u64,
            ))
            .max(Duration::from_millis(100)),
            circuit_threshold: num("WORKER_CIRCUIT_THRESHOLD", DEFAULT_CIRCUIT_THRESHOLD as u64)
                .max(1) as u32,
            circuit_cooldown: Duration::from_secs(num(
                "WORKER_CIRCUIT_COOLDOWN_SECS",
                DEFAULT_CIRCUIT_COOLDOWN.as_secs(),
            )),
            config_ttl: DEFAULT_CONFIG_TTL,
            partner_poll_interval: Duration::from_secs(5),
            ssrf_policy: SsrfPolicy::from_env(),
        })
    }
}

/// Multi-partner worker: isolates queues per partner, fetches secrets from the API internal
/// endpoint (never Redis), enforces SSRF defenses, and trips per-partner circuit breakers.
pub struct FederationWorker {
    pub root_queue: Queue,
    pub config: FederationConfig,
    api_client: reqwest::Client,
    partners: Vec<PartnerSummary>,
    config_cache: HashMap<Uuid, CachedConfig>,
    breakers: HashMap<Uuid, CircuitBreaker>,
    last_partner_poll: Option<Instant>,
    last_reap: Instant,
}

impl FederationWorker {
    pub fn new(root_queue: Queue, config: FederationConfig) -> Self {
        let api_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .expect("API client settings are valid");
        FederationWorker {
            root_queue,
            config,
            api_client,
            partners: Vec::new(),
            config_cache: HashMap::new(),
            breakers: HashMap::new(),
            last_partner_poll: None,
            last_reap: Instant::now(),
        }
    }

    pub fn breaker_state(&self, partner_id: Uuid) -> Option<CircuitState> {
        self.breakers.get(&partner_id).map(|b| b.state)
    }

    pub fn invalidate_config(&mut self, partner_id: Uuid) {
        self.config_cache.remove(&partner_id);
    }

    pub async fn refresh_partners(&mut self) -> Result<usize, String> {
        let url = format!("{}/internal/partners", self.config.api_internal_url);
        let list: Vec<PartnerSummary> = self
            .api_client
            .get(&url)
            .bearer_auth(&self.config.internal_token)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        for p in &list {
            let breaker = self.breakers.entry(p.id).or_insert_with(|| {
                let mut b = CircuitBreaker::new(
                    self.config.circuit_threshold,
                    self.config.circuit_cooldown,
                );
                b.consecutive_failures = p.consecutive_failures.max(0) as u32;
                b.state = match p.circuit_state.as_str() {
                    "open" => {
                        b.opened_at = Some(Instant::now());
                        CircuitState::Open
                    }
                    "half_open" => CircuitState::HalfOpen,
                    _ => CircuitState::Closed,
                };
                b
            });
            // Reflect manual `reset-circuit` from the API.
            if p.circuit_state == "closed"
                && p.consecutive_failures == 0
                && breaker.state != CircuitState::Closed
            {
                breaker.record_success();
            }
        }
        let count = list.len();
        self.partners = list;
        self.last_partner_poll = Some(Instant::now());
        Ok(count)
    }

    async fn fetch_config(&mut self, partner_id: Uuid) -> Result<PartnerDeliveryConfig, String> {
        if let Some(entry) = self.config_cache.get(&partner_id)
            && entry.fetched_at.elapsed() < self.config.config_ttl
        {
            return Ok(entry.config.clone());
        }
        let url = format!(
            "{}/internal/partners/{partner_id}/delivery-config",
            self.config.api_internal_url
        );
        let cfg: PartnerDeliveryConfig = self
            .api_client
            .get(&url)
            .bearer_auth(&self.config.internal_token)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        self.config_cache.insert(
            partner_id,
            CachedConfig {
                config: cfg.clone(),
                fetched_at: Instant::now(),
            },
        );
        Ok(cfg)
    }

    async fn report_status(
        &self,
        delivery_id: Option<Uuid>,
        state: &str,
        attempt: u32,
        error: Option<&str>,
    ) {
        let Some(delivery_id) = delivery_id else {
            return;
        };
        let url = format!(
            "{}/internal/deliveries/{delivery_id}/status",
            self.config.api_internal_url
        );
        let report = StatusReport {
            state,
            attempt: attempt as i32,
            error,
            failure_threshold: self.config.circuit_threshold as i32,
        };
        if let Err(e) = self
            .api_client
            .post(&url)
            .bearer_auth(&self.config.internal_token)
            .json(&report)
            .send()
            .await
            .and_then(|r| r.error_for_status())
        {
            tracing::warn!(%delivery_id, state, error = %e, "could not report delivery status");
        }
    }

    /// Recover expired in-flight jobs across every active partner queue.
    pub async fn reap_all(&self) -> Result<usize, QueueError> {
        let now_ms = Utc::now().timestamp_millis();
        let mut total = 0;
        let ids: Vec<Uuid> = self.partners.iter().map(|p| p.id).collect();
        for partner_id in ids {
            let pq = self.root_queue.for_partner(partner_id);
            loop {
                let moved = pq.requeue_expired(now_ms, REAP_BATCH_SIZE).await?;
                total += moved;
                if moved < REAP_BATCH_SIZE {
                    break;
                }
            }
        }
        Ok(total)
    }

    /// Attempt one unit of work across active partners. Returns `true` if any job was handled.
    pub async fn tick(&mut self) -> Result<bool, QueueError> {
        if self
            .last_partner_poll
            .is_none_or(|t| t.elapsed() >= self.config.partner_poll_interval)
            && let Err(e) = self.refresh_partners().await
        {
            tracing::warn!(error = %e, "could not refresh partner list from API");
        }

        if self.last_reap.elapsed() >= self.config.reap_interval {
            if let Err(e) = self.reap_all().await {
                tracing::warn!(error = %e, "partner lease sweep failed");
            }
            self.last_reap = Instant::now();
        }

        let partner_ids: Vec<Uuid> = self.partners.iter().map(|p| p.id).collect();
        let mut worked = false;
        for partner_id in partner_ids {
            if self.tick_partner(partner_id).await? {
                worked = true;
            }
        }
        Ok(worked)
    }

    /// Handle at most one job for `partner_id`, respecting its isolated queue and circuit breaker.
    pub async fn tick_partner(&mut self, partner_id: Uuid) -> Result<bool, QueueError> {
        let pq = self.root_queue.for_partner(partner_id);
        pq.promote_due(Utc::now().timestamp_millis()).await?;

        let (allowed, started_probe) = {
            let breaker = self.breakers.entry(partner_id).or_insert_with(|| {
                CircuitBreaker::new(self.config.circuit_threshold, self.config.circuit_cooldown)
            });
            breaker.allow_request(Instant::now())
        };
        if !allowed {
            return Ok(false);
        }

        let lease_until_ms =
            Utc::now().timestamp_millis() + self.config.lease_duration.as_millis() as i64;
        let Some(leased) = pq.claim(lease_until_ms).await? else {
            if started_probe && let Some(b) = self.breakers.get_mut(&partner_id) {
                // No job to probe with; stay half_open until the next job arrives.
                b.probe_in_flight = false;
            }
            return Ok(false);
        };

        let mut job = leased.job.clone();
        if job.payload.event == Event::HashAdded {
            match self.root_queue.newest_version(job.payload.case_id).await {
                Ok(newest) if job.payload.event_version < newest => {
                    let _ = pq.ack(&leased).await?;
                    self.report_status(job.delivery_id, "skipped_stale", job.attempt, None)
                        .await;
                    if started_probe && let Some(b) = self.breakers.get_mut(&partner_id) {
                        b.probe_in_flight = false;
                    }
                    return Ok(true);
                }
                Ok(_) => {}
                Err(e) => {
                    let _ = pq
                        .retry_leased(&leased, &job, Utc::now().timestamp_millis())
                        .await;
                    if started_probe && let Some(b) = self.breakers.get_mut(&partner_id) {
                        b.probe_in_flight = false;
                    }
                    return Err(e);
                }
            }
        }

        if started_probe {
            self.report_status(job.delivery_id, "half_open_probe", job.attempt, None)
                .await;
        }

        job.attempt += 1;
        let delivery_cfg = match self.fetch_config(partner_id).await {
            Ok(c) => c,
            Err(e) => {
                let wait = add_jitter(backoff_delay(
                    job.attempt,
                    self.config.base_delay,
                    self.config.max_delay,
                ));
                let due = Utc::now().timestamp_millis() + wait.as_millis() as i64;
                let _ = pq.retry_leased(&leased, &job, due).await?;
                if let Some(b) = self.breakers.get_mut(&partner_id) {
                    b.record_failure(Instant::now());
                }
                self.report_status(job.delivery_id, "failed", job.attempt, Some(&e))
                    .await;
                return Ok(true);
            }
        };

        let (outcome, unauthorized) = deliver_ssrf_safe(
            &delivery_cfg.webhook_url,
            delivery_cfg.signing_secret.as_bytes(),
            self.config.request_timeout,
            &self.config.ssrf_policy,
            &job.payload,
        )
        .await;
        if unauthorized {
            // Flush cache immediately so rotated secrets are picked up on the next attempt.
            self.invalidate_config(partner_id);
        }

        let entry = |stage| DeliveryLogEntry::new(job.payload.event, stage, job.attempt);
        let log_entry = match outcome {
            Outcome::Delivered => {
                let owned = pq.ack(&leased).await?;
                if owned {
                    if let Some(b) = self.breakers.get_mut(&partner_id) {
                        b.record_success();
                    }
                    self.report_status(job.delivery_id, "dispatched", job.attempt, None)
                        .await;
                }
                entry(Stage::Delivered)
            }
            Outcome::Fail(reason) => {
                let owned = pq.dead_letter_leased(&leased, &job, &reason).await?;
                if owned {
                    if let Some(b) = self.breakers.get_mut(&partner_id) {
                        b.record_failure(Instant::now());
                    }
                    self.report_status(
                        job.delivery_id,
                        "dead_lettered",
                        job.attempt,
                        Some(&reason),
                    )
                    .await;
                }
                entry(Stage::Failed).detail(reason)
            }
            Outcome::Retry(reason) if job.attempt >= self.config.max_attempts => {
                let full = format!(
                    "gave up after {} attempts, last error: {reason}",
                    job.attempt
                );
                let owned = pq.dead_letter_leased(&leased, &job, &full).await?;
                if owned {
                    if let Some(b) = self.breakers.get_mut(&partner_id) {
                        b.record_failure(Instant::now());
                    }
                    self.report_status(job.delivery_id, "dead_lettered", job.attempt, Some(&full))
                        .await;
                }
                entry(Stage::Failed).detail(full)
            }
            Outcome::Retry(reason) => {
                let wait = add_jitter(backoff_delay(
                    job.attempt,
                    self.config.base_delay,
                    self.config.max_delay,
                ));
                let wait_ms = wait.as_millis() as u64;
                let due = Utc::now().timestamp_millis() + wait_ms as i64;
                let owned = pq.retry_leased(&leased, &job, due).await?;
                if owned {
                    if let Some(b) = self.breakers.get_mut(&partner_id) {
                        b.record_failure(Instant::now());
                    }
                    self.report_status(job.delivery_id, "failed", job.attempt, Some(&reason))
                        .await;
                }
                entry(Stage::Retrying).detail(reason).retry_in_ms(wait_ms)
            }
        };

        let _ = self
            .root_queue
            .log_delivery(job.payload.case_id, &log_entry)
            .await;
        Ok(true)
    }

    pub async fn run(&mut self, mut shutdown: watch::Receiver<bool>) {
        if let Err(e) = self.refresh_partners().await {
            tracing::warn!(error = %e, "initial partner fetch failed; will retry");
        }
        if let Err(e) = self.reap_all().await {
            tracing::warn!(error = %e, "initial partner lease sweep failed");
        }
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
        tracing::info!("federation worker stopped");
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

    #[test]
    fn circuit_breaker_cycles_closed_open_half_open_closed() {
        let mut cb = CircuitBreaker::new(3, Duration::from_secs(60));
        let t0 = Instant::now();
        assert_eq!(cb.state, CircuitState::Closed);
        assert_eq!(cb.allow_request(t0), (true, false));

        cb.record_failure(t0);
        cb.record_failure(t0);
        assert_eq!(cb.state, CircuitState::Closed);

        // 3rd failure opens the circuit.
        cb.record_failure(t0);
        assert_eq!(cb.state, CircuitState::Open);
        assert_eq!(
            cb.allow_request(t0 + Duration::from_secs(59)),
            (false, false)
        );

        // After cooldown, exactly one half-open probe is allowed.
        let t_probe = t0 + Duration::from_secs(60);
        assert_eq!(cb.allow_request(t_probe), (true, true));
        assert_eq!(cb.state, CircuitState::HalfOpen);
        assert_eq!(cb.allow_request(t_probe), (false, false));

        // Failed probe re-opens immediately.
        cb.record_failure(t_probe);
        assert_eq!(cb.state, CircuitState::Open);

        // Next probe succeeds and closes the circuit.
        let t_probe2 = t_probe + Duration::from_secs(60);
        assert_eq!(cb.allow_request(t_probe2), (true, true));
        cb.record_success();
        assert_eq!(cb.state, CircuitState::Closed);
        assert_eq!(cb.consecutive_failures, 0);
    }
}
