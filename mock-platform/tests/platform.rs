//! Tests for the mock platform. They run the real app in memory (no network,
//! no Redis), so plain `cargo test` runs them.

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use chrono::Utc;
use http_body_util::BodyExt;
use mock_platform::{Config, app};
use serde_json::{Value, json};
use tower::ServiceExt;
use unseen_common::{
    job::{Event, Job},
    signing::{IDEMPOTENCY_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, sign},
};
use uuid::Uuid;

const SECRET: &[u8] = b"test-secret";

fn platform(failure_rate: f64) -> Router {
    app(Config {
        secret: SECRET.to_vec(),
        failure_rate,
        tolerance_secs: 300,
    })
}

/// Build a webhook request the way the worker does.
fn signed(job: &Job, secret: &[u8], timestamp: i64) -> Request<Body> {
    let body = serde_json::to_vec(&job.payload).unwrap();
    Request::post("/webhooks/unseen")
        .header("content-type", "application/json")
        .header(SIGNATURE_HEADER, sign(secret, timestamp, &body))
        .header(TIMESTAMP_HEADER, timestamp.to_string())
        .header(IDEMPOTENCY_HEADER, job.payload.id.to_string())
        .body(Body::from(body))
        .unwrap()
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn get(app: &Router, path: &str) -> Value {
    send(app, Request::get(path).body(Body::empty()).unwrap())
        .await
        .1
}

async fn check(app: &Router, hash: &str) -> Value {
    let req = Request::post("/uploads/check")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "hash": hash }).to_string()))
        .unwrap();
    send(app, req).await.1
}

fn now() -> i64 {
    Utc::now().timestamp()
}

const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
/// Two hex digits changed (a=1010 -> b=1011 flips 1 bit each): 2 bits away from HASH.
const NEAR: &str = "bbaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
/// Every bit flipped: 256 bits away.
const FAR: &str = "5555555555555555555555555555555555555555555555555555555555555555";

#[tokio::test]
async fn valid_webhook_blocks_the_fingerprint() {
    let app = platform(0.0);
    let job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);

    let (status, body) = send(&app, signed(&job, SECRET, now())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");

    let list = get(&app, "/blocklist").await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["case_id"], job.payload.case_id.to_string());
}

#[tokio::test]
async fn uploads_are_checked_by_hamming_distance() {
    let app = platform(0.0);
    let job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);
    send(&app, signed(&job, SECRET, now())).await;

    let exact = check(&app, HASH).await;
    assert_eq!(exact["blocked"], true);
    assert_eq!(exact["distance"], 0);

    let near = check(&app, NEAR).await;
    assert_eq!(near["blocked"], true);
    assert_eq!(near["distance"], 2);
    assert_eq!(near["case_id"], job.payload.case_id.to_string());

    let far = check(&app, FAR).await;
    assert_eq!(far["blocked"], false);
    assert_eq!(far["case_id"], Value::Null);
}

#[tokio::test]
async fn bad_upload_hash_is_a_400() {
    let app = platform(0.0);
    let req = Request::post("/uploads/check")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"hash":"nope"}"#))
        .unwrap();
    assert_eq!(send(&app, req).await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn wrong_secret_is_rejected() {
    let app = platform(0.0);
    let job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);
    let (status, _) = send(&app, signed(&job, b"not-the-secret", now())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(get(&app, "/blocklist").await, json!([]));
    assert_eq!(get(&app, "/stats").await["rejected_signature"], 1);
}

#[tokio::test]
async fn tampered_body_is_rejected() {
    let app = platform(0.0);
    let job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);
    let ts = now();
    let real = serde_json::to_vec(&job.payload).unwrap();
    let mut evil = job.payload.clone();
    evil.hash = FAR.into();
    let req = Request::post("/webhooks/unseen")
        .header("content-type", "application/json")
        .header(SIGNATURE_HEADER, sign(SECRET, ts, &real))
        .header(TIMESTAMP_HEADER, ts.to_string())
        .header(IDEMPOTENCY_HEADER, job.payload.id.to_string())
        .body(Body::from(serde_json::to_vec(&evil).unwrap()))
        .unwrap();
    assert_eq!(send(&app, req).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn old_webhook_is_rejected() {
    let app = platform(0.0);
    let job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);
    let (status, body) = send(&app, signed(&job, SECRET, now() - 3_600)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body["error"].as_str().unwrap().contains("too old"));
}

#[tokio::test]
async fn missing_signature_is_rejected() {
    let app = platform(0.0);
    let req = Request::post("/webhooks/unseen")
        .header("content-type", "application/json")
        .body(Body::from("{}"))
        .unwrap();
    assert_eq!(send(&app, req).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn same_idempotency_key_is_only_applied_once() {
    let app = platform(0.0);
    let job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);

    assert_eq!(
        send(&app, signed(&job, SECRET, now())).await.1["status"],
        "ok"
    );
    let (status, body) = send(&app, signed(&job, SECRET, now())).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a duplicate still gets 200 so the worker stops retrying"
    );
    assert_eq!(body["status"], "duplicate");

    let stats = get(&app, "/stats").await;
    assert_eq!(stats["accepted"], 1);
    assert_eq!(stats["duplicates"], 1);
}

#[tokio::test]
async fn removed_webhook_unblocks() {
    let app = platform(0.0);
    let case_id = Uuid::new_v4();
    send(
        &app,
        signed(&Job::new(Event::HashAdded, case_id, HASH), SECRET, now()),
    )
    .await;
    assert_eq!(check(&app, HASH).await["blocked"], true);

    send(
        &app,
        signed(&Job::new(Event::HashRemoved, case_id, HASH), SECRET, now()),
    )
    .await;
    assert_eq!(check(&app, HASH).await["blocked"], false);
    assert_eq!(get(&app, "/blocklist").await, json!([]));
}

#[tokio::test]
async fn every_fingerprint_of_a_case_is_blocked_and_all_are_unblocked_together() {
    let app = platform(0.0);
    let case_id = Uuid::new_v4();
    for hash in [HASH, FAR] {
        send(
            &app,
            signed(&Job::new(Event::HashAdded, case_id, hash), SECRET, now()),
        )
        .await;
    }
    assert_eq!(check(&app, HASH).await["blocked"], true);
    assert_eq!(check(&app, FAR).await["blocked"], true);
    assert_eq!(
        get(&app, "/blocklist").await.as_array().unwrap().len(),
        2,
        "the second one doesn't replace the first"
    );

    for hash in [HASH, FAR] {
        send(
            &app,
            signed(&Job::new(Event::HashRemoved, case_id, hash), SECRET, now()),
        )
        .await;
    }
    assert_eq!(get(&app, "/blocklist").await, json!([]));
}

#[tokio::test]
async fn late_added_after_removed_is_ignored() {
    // Retries can deliver events out of order. A withdrawn case must stay unblocked.
    let app = platform(0.0);
    let case_id = Uuid::new_v4();
    send(
        &app,
        signed(&Job::new(Event::HashRemoved, case_id, HASH), SECRET, now()),
    )
    .await;
    send(
        &app,
        signed(&Job::new(Event::HashAdded, case_id, HASH), SECRET, now()),
    )
    .await;
    assert_eq!(check(&app, HASH).await["blocked"], false);
}

#[tokio::test]
async fn simulated_outage_returns_500_and_changes_nothing() {
    let app = platform(1.0); // always fail
    let job = Job::new(Event::HashAdded, Uuid::new_v4(), HASH);
    let (status, _) = send(&app, signed(&job, SECRET, now())).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(get(&app, "/blocklist").await, json!([]));
    assert_eq!(get(&app, "/stats").await["simulated_failures"], 1);
}

#[tokio::test]
async fn health_answers() {
    assert_eq!(get(&platform(0.0), "/health").await["status"], "ok");
}

#[tokio::test]
async fn restored_cases_are_blocked_but_withdrawn_ones_stay_unblocked() {
    let (app, handle) = mock_platform::app_with_handle(Config {
        secret: SECRET.to_vec(),
        failure_rate: 0.0,
        tolerance_secs: 300,
    });
    let entry = |case_id, hash: &str| mock_platform::BlockedEntry {
        case_id,
        hash: hash.to_string(),
        added_at: Utc::now(),
    };

    // A case withdrawn while the platform was starting up.
    let withdrawn = Job::new(Event::HashRemoved, Uuid::new_v4(), "cd".repeat(32));
    let res = app
        .clone()
        .oneshot(signed(&withdrawn, SECRET, Utc::now().timestamp()))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let kept = Uuid::new_v4();
    let added = handle.restore([
        entry(kept, &"ab".repeat(32)),
        entry(withdrawn.payload.case_id, &"cd".repeat(32)),
    ]);
    assert_eq!(added, 1, "the withdrawn case is skipped");
    assert_eq!(
        handle.restore([entry(kept, &"ab".repeat(32))]),
        0,
        "already blocked"
    );

    let check = |hash: String| {
        Request::post("/uploads/check")
            .header("content-type", "application/json")
            .body(Body::from(json!({ "hash": hash }).to_string()))
            .unwrap()
    };
    let res = app.clone().oneshot(check("ab".repeat(32))).await.unwrap();
    let body: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["blocked"], true);
    assert_eq!(body["case_id"], kept.to_string());

    let res = app.oneshot(check("cd".repeat(32))).await.unwrap();
    let body: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["blocked"], false);
}
