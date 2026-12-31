//! Worker tests.
//!
//! - `deliver_*` tests start the real mock platform on a free port and send it
//!   webhooks. They need no Redis, so plain `cargo test` runs them.
//! - `pipeline_*` tests also use Redis for the queue. Start it first
//!   (`docker compose up -d`) and run `cargo test -- --ignored`.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{Router, http::StatusCode, routing::post};
use chrono::Utc;
use mock_platform::Config as PlatformConfig;
use unseen_common::{
    job::{Event, Job},
    queue::{Queue, QueueSizes},
};
use unseen_worker::{Config, Outcome, Worker, deliver};
use uuid::Uuid;

const SECRET: &[u8] = b"shared-test-secret";
const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// Serve a router on 127.0.0.1 with a random free port. Returns its base URL.
async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

fn config(url: String) -> Config {
    Config {
        webhook_url: url,
        secret: SECRET.to_vec(),
        max_attempts: 4,
        base_delay: Duration::from_millis(20),
        max_delay: Duration::from_millis(200),
        request_timeout: Duration::from_secs(5),
        idle_wait: Duration::from_millis(10),
    }
}

async fn real_platform(secret: &[u8]) -> String {
    let platform = mock_platform::app(PlatformConfig {
        secret: secret.to_vec(),
        failure_rate: 0.0,
        tolerance_secs: 300,
    });
    format!("{}/webhooks/unseen", serve(platform).await)
}

#[tokio::test]
async fn deliver_reaches_the_real_platform_and_its_signature_is_accepted() {
    let base = real_platform(SECRET).await;
    let client = reqwest::Client::new();
    let job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);

    assert_eq!(
        deliver(&client, &config(base.clone()), &job.payload).await,
        Outcome::Delivered
    );

    let list: serde_json::Value = client
        .get(base.replace("/webhooks/unseen", "/blocklist"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list[0]["case_id"], job.payload.case_id.to_string());
}

#[tokio::test]
async fn deliver_with_the_wrong_secret_is_a_permanent_failure() {
    let base = real_platform(b"platform-has-another-secret").await;
    let job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);
    let outcome = deliver(&reqwest::Client::new(), &config(base), &job.payload).await;
    assert!(
        matches!(outcome, Outcome::Fail(ref r) if r.contains("401")),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn deliver_to_a_closed_port_is_retried() {
    // Bind then drop a listener so the port is very likely closed.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/webhooks/unseen", listener.local_addr().unwrap());
    drop(listener);
    let job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);
    let outcome = deliver(&reqwest::Client::new(), &config(url), &job.payload).await;
    assert!(matches!(outcome, Outcome::Retry(_)), "{outcome:?}");
}

// ---------- with Redis ----------

/// A fake platform that answers with the given status codes in order (the last one repeats),
/// and remembers every idempotency key it was sent.
async fn scripted_platform(
    codes: Vec<u16>,
) -> (String, Arc<AtomicU32>, Arc<std::sync::Mutex<Vec<String>>>) {
    let calls = Arc::new(AtomicU32::new(0));
    let keys = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (c, k) = (calls.clone(), keys.clone());
    let router = Router::new().route(
        "/hook",
        post(move |headers: axum::http::HeaderMap| {
            let (c, k, codes) = (c.clone(), k.clone(), codes.clone());
            async move {
                let n = c.fetch_add(1, Ordering::SeqCst) as usize;
                let key = headers
                    .get("idempotency-key")
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_string();
                k.lock().unwrap().push(key);
                StatusCode::from_u16(codes[n.min(codes.len() - 1)]).unwrap()
            }
        }),
    );
    (format!("{}/hook", serve(router).await), calls, keys)
}

async fn test_queue() -> Queue {
    let url = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into());
    Queue::connect(&url, &format!("unseen-test-{}", Uuid::new_v4()))
        .await
        .expect("Redis must be running: docker compose up -d")
}

/// Run the worker until the queue, processing list, and retry set are empty (or 10 seconds pass).
async fn drain(worker: &Worker) -> QueueSizes {
    let start = Instant::now();
    loop {
        if !worker.tick().await.unwrap() {
            let sizes = worker.queue.sizes().await.unwrap();
            let in_flight = worker.queue.processing_len().await.unwrap();
            if sizes.pending == 0 && sizes.retry == 0 && in_flight == 0 {
                return sizes;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "worker did not finish in time"
        );
    }
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
async fn pipeline_retries_until_the_platform_recovers() {
    let (url, calls, keys) = scripted_platform(vec![500, 503, 200]).await;
    let worker = Worker::new(test_queue().await, config(url));
    let job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);
    worker.queue.push(&job).await.unwrap();

    let start = Instant::now();
    let sizes = drain(&worker).await;

    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "two failures, then success"
    );
    assert_eq!(sizes.dead, 0);
    // Every try carried the same idempotency key.
    assert!(
        keys.lock()
            .unwrap()
            .iter()
            .all(|k| *k == job.payload.id.to_string())
    );
    // Backoff waited at least 20ms + 40ms between tries.
    assert!(
        start.elapsed() >= Duration::from_millis(60),
        "{:?}",
        start.elapsed()
    );
    worker.queue.clear().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
async fn pipeline_gives_up_after_max_attempts() {
    let (url, calls, _) = scripted_platform(vec![500]).await;
    let worker = Worker::new(test_queue().await, config(url));
    worker
        .queue
        .push(&Job::new(Event::HashAdded, Uuid::new_v4(), HASH))
        .await
        .unwrap();

    let sizes = drain(&worker).await;
    assert_eq!(calls.load(Ordering::SeqCst), 4, "max_attempts is 4");
    assert_eq!(sizes.dead, 1);
    let dead = worker.queue.dead_entries().await.unwrap();
    assert!(
        dead[0]["reason"]
            .as_str()
            .unwrap()
            .contains("gave up after 4 attempts")
    );
    assert_eq!(dead[0]["job"]["attempt"], 4);
    worker.queue.clear().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
async fn pipeline_does_not_retry_a_rejection() {
    let (url, calls, _) = scripted_platform(vec![400]).await;
    let worker = Worker::new(test_queue().await, config(url));
    worker
        .queue
        .push(&Job::new(Event::HashRemoved, Uuid::new_v4(), HASH))
        .await
        .unwrap();

    let sizes = drain(&worker).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(sizes.dead, 1);
    worker.queue.clear().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
async fn pipeline_end_to_end_with_a_flaky_platform() {
    // The real mock platform failing half the time: everything still arrives, exactly once.
    let platform = mock_platform::app(PlatformConfig {
        secret: SECRET.to_vec(),
        failure_rate: 0.5,
        tolerance_secs: 300,
    });
    let base = serve(platform).await;
    let mut cfg = config(format!("{base}/webhooks/unseen"));
    cfg.max_attempts = 30; // 0.5^30: effectively never gives up
    let worker = Worker::new(test_queue().await, cfg);

    let cases: Vec<Uuid> = (0..5).map(|_| Uuid::new_v4()).collect();
    for c in &cases {
        worker
            .queue
            .push(&Job::new(Event::HashAdded, *c, HASH))
            .await
            .unwrap();
    }
    let sizes = drain(&worker).await;
    assert_eq!(sizes.dead, 0);

    let client = reqwest::Client::new();
    let list: serde_json::Value = client
        .get(format!("{base}/blocklist"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list.as_array().unwrap().len(), 5);
    let stats: serde_json::Value = client
        .get(format!("{base}/stats"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(stats["accepted"], 5);
    worker.queue.clear().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
async fn pipeline_recovers_expired_in_flight_job_and_preserves_fresh_lease() {
    let platform = mock_platform::app(PlatformConfig {
        secret: SECRET.to_vec(),
        failure_rate: 0.0,
        tolerance_secs: 300,
    });
    let base = serve(platform).await;
    let queue = test_queue().await;

    // Simulate a crashed worker leaving an expired job in `processing`, and a healthy worker
    // holding a fresh non-expired lease.
    let expired_job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);
    let fresh_job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);
    let now_ms = Utc::now().timestamp_millis();

    queue.push(&expired_job).await.unwrap();
    let _expired = queue.claim(now_ms - 1_000).await.unwrap().unwrap();
    queue.push(&fresh_job).await.unwrap();
    let fresh = queue.claim(now_ms + 60_000).await.unwrap().unwrap();

    assert_eq!(queue.sizes().await.unwrap().pending, 0);
    assert_eq!(queue.processing_len().await.unwrap(), 2);

    let worker = Worker::new(queue.clone(), config(format!("{base}/webhooks/unseen")))
        .with_reap_interval(Duration::from_millis(25));
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let handle = tokio::spawn(async move { worker.run(stop_rx).await });

    let client = reqwest::Client::new();
    let start = Instant::now();
    let list: serde_json::Value = loop {
        let list: serde_json::Value = client
            .get(format!("{base}/blocklist"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if !list.as_array().unwrap().is_empty() {
            break list;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "expired in-flight job was not recovered and delivered"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    };

    // Give the periodic reaper several extra ticks to prove the fresh lease stays untouched.
    tokio::time::sleep(Duration::from_millis(120)).await;
    let _ = stop_tx.send(true);
    handle.await.unwrap();

    let list_after: serde_json::Value = client
        .get(format!("{base}/blocklist"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list_after.as_array().unwrap().len(), 1);
    assert_eq!(
        list_after[0]["case_id"],
        expired_job.payload.case_id.to_string()
    );
    assert_eq!(queue.processing_len().await.unwrap(), 1);
    let stats: serde_json::Value = client
        .get(format!("{base}/stats"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(stats["accepted"], 1);

    // The healthy worker's fresh lease is still owned by it.
    assert!(queue.ack(&fresh).await.unwrap());
    assert_eq!(queue.processing_len().await.unwrap(), 0);
    assert_eq!(queue.sizes().await.unwrap().dead, 0);
    queue.clear().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Redis: docker compose up -d, then cargo test -- --ignored"]
async fn pipeline_periodic_reaper_recovers_job_expiring_after_startup() {
    let platform = mock_platform::app(PlatformConfig {
        secret: SECRET.to_vec(),
        failure_rate: 0.0,
        tolerance_secs: 300,
    });
    let base = serve(platform).await;
    let queue = test_queue().await;

    let job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);
    queue.push(&job).await.unwrap();
    let _claimed = queue
        .claim(Utc::now().timestamp_millis() + 150)
        .await
        .unwrap()
        .unwrap();

    let worker = Worker::new(queue.clone(), config(format!("{base}/webhooks/unseen")))
        .with_reap_interval(Duration::from_millis(25));
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let handle = tokio::spawn(async move { worker.run(stop_rx).await });

    let client = reqwest::Client::new();
    let start = Instant::now();
    let list: serde_json::Value = loop {
        let list: serde_json::Value = client
            .get(format!("{base}/blocklist"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if !list.as_array().unwrap().is_empty() {
            break list;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "job expiring after startup was not recovered by the periodic reaper"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    };

    let _ = stop_tx.send(true);
    handle.await.unwrap();

    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["case_id"], job.payload.case_id.to_string());
    assert_eq!(queue.processing_len().await.unwrap(), 0);
    assert_eq!(queue.sizes().await.unwrap().dead, 0);
    queue.clear().await.unwrap();
}
