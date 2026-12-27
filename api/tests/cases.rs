//! Milestone 1: case lifecycle, sandbox/intake split, attestation and audit log.
//! Milestone 3: case sessions (sign-in, JWT, lockout, PIN rotation, `/api/cases/me`).
//! Milestone 4: encrypted complaints and the filing dossier.
//! Needs Postgres and Redis, like `tests/api.rs`: `docker compose up -d db redis`,
//! then `cargo test -- --include-ignored`.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use unseen_api::{
    AppState, AuthSettings, CaseSettings, DemoLinks, WebSettings, app,
    audit::{self, Actor, ActorType},
    auth::lock_duration,
    cases::{self, CaseStatus},
    crypto::ComplaintKey,
    queue_platform_event,
    session::{self, CaseJwtKey, SCOPE_READ},
};
use unseen_common::{
    job::Event,
    queue::{Queue, QueueSizes},
};
use uuid::Uuid;

const TEST_TOKEN: &str = "test-internal-token";

async fn database_url() -> String {
    dotenvy::dotenv().ok();
    std::env::var("DATABASE_URL").expect("DATABASE_URL (see .env.example)")
}

async fn state_with(cases: CaseSettings, web: WebSettings) -> (AppState, Queue) {
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&database_url().await)
        .await
        .expect("Postgres must be running");
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    let redis = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into());
    let queue = Queue::connect(&redis, &format!("unseen-test-{}", Uuid::new_v4()))
        .await
        .expect("Redis must be running");
    let state = AppState {
        pool,
        queue: queue.clone(),
        demo: DemoLinks {
            internal_token: Some(TEST_TOKEN.into()),
            ..Default::default()
        },
        web,
        cases,
        auth: AuthSettings::random(),
        complaint_key: ComplaintKey::generate(),
    };
    (state, queue)
}

async fn setup() -> (AppState, Router, Queue) {
    let (state, queue) = state_with(CaseSettings::default(), WebSettings::default()).await;
    (state.clone(), app(state), queue)
}

async fn call(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let (status, _, body) = call_from(app, req, [127, 0, 0, 1]).await;
    (status, body)
}

/// Like `call`, from the given IP, also returning the headers.
async fn call_from(
    app: &Router,
    mut req: Request<Body>,
    ip: [u8; 4],
) -> (StatusCode, HeaderMap, Value) {
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((ip, 5555))));
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A different visitor address for every call, so sign-in tests aren't stopped by the
/// per-IP `auth` rate limit (5 a minute) before the per-case lock can be seen.
fn fresh_ip() -> [u8; 4] {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    [10, (n >> 16) as u8, (n >> 8) as u8, n as u8]
}

fn post(path: &str, body: Value) -> Request<Body> {
    Request::post(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn sign_in_request(number: &str, pin: &str) -> Request<Body> {
    post(
        "/api/auth/case-session",
        json!({ "case_number": number, "recovery_pin": pin }),
    )
}

/// POST /api/auth/case-session from a fresh IP: (status, headers, body).
async fn sign_in(app: &Router, number: &str, pin: &str) -> (StatusCode, HeaderMap, Value) {
    call_from(app, sign_in_request(number, pin), fresh_ip()).await
}

/// Sign in and return the access token.
async fn token(app: &Router, number: &str, pin: &str) -> String {
    let (status, _, body) = sign_in(app, number, pin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["access_token"].as_str().unwrap().to_string()
}

fn with_token(method: &str, path: &str, token: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

fn random_hash() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// What /intake sends.
fn attestation() -> Value {
    json!({
        "version": "2027-01-v1",
        "is_depicted_or_authorized": true,
        "is_over_18_when_taken": true,
        "content_is_intimate": true,
        "shared_without_consent": true,
        "active_threat": false,
        "good_faith": true,
    })
}

/// What pages from before 2027-01-v1 sent.
fn old_attestation() -> Value {
    let mut a = attestation();
    a["version"] = json!("2026-12-v1");
    a.as_object_mut().unwrap().remove("active_threat");
    a
}

/// Open an intake case; returns the 201 body.
async fn open_case(app: &Router, hashes: &[String]) -> Value {
    let (status, body) = call(
        app,
        post(
            "/api/cases",
            json!({ "attestation": attestation(), "hashes": hashes }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body
}

fn number_and_pin(created: &Value) -> (String, String) {
    (
        created["case_number"].as_str().unwrap().to_string(),
        created["recovery_pin"].as_str().unwrap().to_string(),
    )
}

fn case_id_of(created: &Value) -> Uuid {
    created["case_id"].as_str().unwrap().parse().unwrap()
}

/// (failed_pin_attempts, seconds until locked_until or None)
async fn lock_state(pool: &PgPool, case_id: Uuid) -> (i32, Option<f64>) {
    sqlx::query_as(
        r#"SELECT failed_pin_attempts,
                  EXTRACT(EPOCH FROM locked_until - now())::float8
           FROM cases WHERE id = $1"#,
    )
    .bind(case_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Pretend the current lock is over, keeping the count of wrong PINs.
async fn end_lock(pool: &PgPool, case_id: Uuid) {
    sqlx::query("UPDATE cases SET locked_until = now() - interval '1 second' WHERE id = $1")
        .bind(case_id)
        .execute(pool)
        .await
        .unwrap();
}

async fn audit_rows(pool: &PgPool, case_id: Uuid) -> Vec<(String, Value)> {
    sqlx::query_as("SELECT action, details FROM audit_logs WHERE case_id = $1 ORDER BY id")
        .bind(case_id)
        .fetch_all(pool)
        .await
        .unwrap()
}

fn empty() -> QueueSizes {
    QueueSizes {
        pending: 0,
        retry: 0,
        dead: 0,
    }
}

// ---------- migration ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn migration_0002_turns_existing_hashes_into_sandbox_cases() {
    // A database of its own, at the Day 2 schema with one old row in it.
    let url = database_url().await;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    let name = format!("unseen_mig_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(&admin)
        .await
        .unwrap();
    let (base, _) = url.rsplit_once('/').unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&format!("{base}/{name}"))
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../migrations/0001_create_hashes.sql"))
        .execute(&pool)
        .await
        .unwrap();
    let old_case = Uuid::new_v4();
    let hash = random_hash();
    sqlx::query(
        r#"INSERT INTO hashes (case_id, hash_hex, hash_bits, secret_hash, created_at)
           VALUES ($1, $2, ('x' || $2)::bit(256), 'abc', '2026-12-10T10:00:00Z')"#,
    )
    .bind(old_case)
    .bind(&hash)
    .execute(&pool)
    .await
    .unwrap();

    // Now every migration, as the API does on start (0001 is idempotent).
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();

    let (kind, status, secret, expires): (String, String, String, String) = sqlx::query_as(
        r#"SELECT kind::text, status::text, secret_hash, to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI')
           FROM cases WHERE id = $1"#,
    )
    .bind(old_case)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (kind.as_str(), status.as_str(), secret.as_str()),
        ("sandbox", "approved", "abc")
    );
    assert_eq!(expires, "2026-12-11 10:00", "24 hours after it was made");

    // A case may now hold a second fingerprint.
    sqlx::query(
        "INSERT INTO hashes (case_id, hash_hex, hash_bits) VALUES ($1, $2, ('x' || $2)::bit(256))",
    )
    .bind(old_case)
    .bind(random_hash())
    .execute(&pool)
    .await
    .unwrap();

    // Migration 0003: old cases start unlocked, with no wrong PINs and no rotation.
    let (failed, locked, rotated): (i32, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT failed_pin_attempts, locked_until::text, pin_rotated_at::text FROM cases WHERE id = $1",
    )
    .bind(old_case)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((failed, locked, rotated), (0, None, None));

    pool.close().await;
    sqlx::query(&format!("DROP DATABASE {name}"))
        .execute(&admin)
        .await
        .unwrap();
}

// ---------- audit log ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_audit_log_refuses_updates_and_deletes() {
    let (state, router, _) = setup().await;
    open_case(&router, &[random_hash()]).await;
    for sql in [
        "UPDATE audit_logs SET action = 'x' WHERE id = (SELECT max(id) FROM audit_logs)",
        "DELETE FROM audit_logs WHERE id = (SELECT max(id) FROM audit_logs)",
        "TRUNCATE audit_logs",
    ] {
        // Inside a transaction that is never committed, so even a broken trigger can't lose data.
        let mut tx = state.pool.begin().await.unwrap();
        let err = sqlx::query(sql).execute(&mut *tx).await.unwrap_err();
        assert!(err.to_string().contains("append-only"), "{sql}: {err}");
        tx.rollback().await.unwrap();
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn every_change_writes_one_audit_row_and_the_chain_holds() {
    let (state, router, _) = setup().await;
    let created = open_case(&router, &[random_hash()]).await;
    let case_id: Uuid = created["case_id"].as_str().unwrap().parse().unwrap();
    let (number, pin) = number_and_pin(&created);
    let tok = token(&router, &number, &pin).await;

    call(&router, with_token("POST", "/api/cases/me/submit", &tok)).await;
    call(&router, with_token("POST", "/api/cases/me/withdraw", &tok)).await;
    // A refused change leaves no trace.
    call(&router, with_token("POST", "/api/cases/me/withdraw", &tok)).await;

    let rows = audit_rows(&state.pool, case_id).await;
    let actions: Vec<(&str, Value)> = rows
        .iter()
        .map(|(a, d)| (a.as_str(), d.get("to").cloned().unwrap_or(Value::Null)))
        .collect();
    assert_eq!(
        actions,
        vec![
            ("case.created", Value::Null),
            ("case.session_started", Value::Null),
            ("case.status_changed", json!("pending_review")),
            ("case.status_changed", json!("withdrawn")),
        ]
    );
    assert_eq!(audit::verify_chain(&state.pool).await.unwrap(), None);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_audit_log_keeps_an_ip_hmac_never_the_ip() {
    let web = WebSettings {
        allowed_origins: vec![],
        behind_proxy: true,
    };
    let cases = CaseSettings {
        audit_ip_key: Some(b"test-audit-key".to_vec()),
        ..Default::default()
    };
    let (state, _) = state_with(cases, web).await;
    let router = app(state.clone());
    let mut req = post(
        "/api/cases",
        json!({ "attestation": attestation(), "hashes": [random_hash()] }),
    );
    req.headers_mut().insert(
        "x-forwarded-for",
        "198.51.100.23, 10.0.0.1".parse().unwrap(),
    );
    let (status, created) = call(&router, req).await;
    assert_eq!(status, StatusCode::CREATED);
    let case_id: Uuid = created["case_id"].as_str().unwrap().parse().unwrap();

    let (actor, ip): (String, Option<String>) =
        sqlx::query_as("SELECT actor_type, ip_hmac FROM audit_logs WHERE case_id = $1")
            .bind(case_id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(actor, "victim");
    assert_eq!(
        ip.as_deref(),
        Some(audit::ip_hmac(b"test-audit-key", "198.51.100.23".parse().unwrap()).as_str()),
        "the visitor's address, not the proxy's"
    );
}

// ---------- intake ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn opening_an_intake_case_queues_nothing() {
    let (state, router, queue) = setup().await;
    let created = open_case(&router, &[random_hash(), random_hash()]).await;

    assert_eq!(created["status"], "submitted");
    let number = created["case_number"].as_str().unwrap();
    assert!(number.starts_with("UNS-") && number.len() == 18, "{number}");
    let pin = created["recovery_pin"].as_str().unwrap();
    assert_eq!(pin.len(), 19, "{pin}");
    assert_eq!(queue.sizes().await.unwrap(), empty(), "no platform is told");

    // Only the Argon2id hash of the PIN is stored.
    let stored: String = sqlx::query_scalar("SELECT pin_hash FROM cases WHERE case_number = $1")
        .bind(number)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert!(stored.starts_with("$argon2id$"));
    assert!(!stored.contains(&pin.replace('-', "")));
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn intake_hashes_are_never_public() {
    let (_, router, queue) = setup().await;
    let hash = random_hash();
    let created = open_case(&router, std::slice::from_ref(&hash)).await;

    let (_, found) = call(
        &router,
        post(
            "/api/hashes/search",
            json!({ "hash": hash, "max_distance": 0 }),
        ),
    )
    .await;
    assert_eq!(found["matched"], false, "search only sees sandbox cases");

    let (_, active) = call(
        &router,
        Request::get("/internal/active-hashes")
            .header("authorization", format!("Bearer {TEST_TOKEN}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(
        !active
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["case_id"] == created["case_id"])
    );
    queue.clear().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_attestation_must_be_confirmed() {
    let (_, router, _) = setup().await;
    for field in [
        "is_depicted_or_authorized",
        "content_is_intimate",
        "good_faith",
    ] {
        let mut a = attestation();
        a[field] = json!(false);
        let (status, body) = call(
            &router,
            post(
                "/api/cases",
                json!({ "attestation": a, "hashes": [random_hash()] }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{field}");
        assert!(body["error"].as_str().unwrap().contains(field));
    }

    let mut a = attestation();
    a["version"] = json!("1999-01-v0");
    let (status, _) = call(
        &router,
        post(
            "/api/cases",
            json!({ "attestation": a, "hashes": [random_hash()] }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "unknown wording");

    // "Not yet shared" is accepted.
    let mut a = attestation();
    a["shared_without_consent"] = json!(false);
    let (status, _) = call(
        &router,
        post(
            "/api/cases",
            json!({ "attestation": a, "hashes": [random_hash()] }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn under_18_or_not_sure_never_becomes_a_case() {
    let (state, router, _) = setup().await;
    let mut unanswered = attestation();
    unanswered
        .as_object_mut()
        .unwrap()
        .remove("is_over_18_when_taken");
    let mut under = attestation();
    under["is_over_18_when_taken"] = json!(false);
    let mut unsure = attestation();
    unsure["is_over_18_when_taken"] = Value::Null;
    for a in [under, unsure, unanswered] {
        let hash = random_hash();
        let (status, body) = call(
            &router,
            post("/api/cases", json!({ "attestation": a, "hashes": [hash] })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{a}");
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .contains("takeitdown.ncmec.org"),
            "{body}"
        );
        let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM hashes WHERE hash_hex = $1")
            .bind(&hash)
            .fetch_one(&state.pool)
            .await
            .unwrap();
        assert_eq!(stored, 0, "the fingerprint isn't kept");
    }

    // The database refuses it too, whatever the code above it does.
    let created = open_case(&router, &[random_hash()]).await;
    for change in ["is_over_18_when_taken = NULL", "active_threat = NULL"] {
        let err = sqlx::query(&format!(
            "UPDATE case_attestations SET {change} WHERE case_id = $1::uuid"
        ))
        .bind(created["case_id"].as_str().unwrap())
        .execute(&state.pool)
        .await
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("case_attestations_2027_01_complete"),
            "{err}"
        );
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_threat_answer_is_required_and_kept() {
    let (state, router, _) = setup().await;
    let mut a = attestation();
    a.as_object_mut().unwrap().remove("active_threat");
    let (status, body) = call(
        &router,
        post(
            "/api/cases",
            json!({ "attestation": a, "hashes": [random_hash()] }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["error"].as_str().unwrap().contains("active_threat"));

    for answer in [true, false] {
        let mut a = attestation();
        a["active_threat"] = json!(answer);
        let (status, created) = call(
            &router,
            post(
                "/api/cases",
                json!({ "attestation": a, "hashes": [random_hash()] }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(
            stored_threat(&state.pool, &created).await,
            Some(answer),
            "active_threat"
        );
    }
}

/// It let "not sure" through, so nothing sent with it is accepted, not even a clear answer.
#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_old_wording_is_refused() {
    let (state, router, _) = setup().await;
    for age in [json!(true), json!(false), Value::Null] {
        let mut a = old_attestation();
        a["is_over_18_when_taken"] = age;
        let hash = random_hash();
        let (status, body) = call(
            &router,
            post("/api/cases", json!({ "attestation": a, "hashes": [hash] })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{a}");
        let error = body["error"].as_str().unwrap();
        assert!(error.contains("2027-01-v1"), "{error}");
        assert!(!error.contains("2026-12-v1"), "{error}");
        let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM hashes WHERE hash_hex = $1")
            .bind(&hash)
            .fetch_one(&state.pool)
            .await
            .unwrap();
        assert_eq!(stored, 0, "the fingerprint isn't kept");
    }
}

/// Cases opened with the old wording stay usable by the people who opened them.
#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_case_opened_with_the_old_wording_still_works() {
    let (state, router, _) = setup().await;
    let created = open_case(&router, &[random_hash()]).await;
    sqlx::query(
        r#"UPDATE case_attestations
           SET attestation_version = '2026-12-v1', is_over_18_when_taken = NULL, active_threat = NULL
           WHERE case_id = $1"#,
    )
    .bind(case_id_of(&created))
    .execute(&state.pool)
    .await
    .unwrap();
    let (number, pin) = number_and_pin(&created);
    let tok = token(&router, &number, &pin).await;
    let (status, body) = call(&router, with_token("GET", "/api/cases/me", &tok)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["attestation_version"], "2026-12-v1");
    let (status, body) = call(&router, with_token("POST", "/api/cases/me/submit", &tok)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn stored_threat(pool: &sqlx::PgPool, created: &Value) -> Option<bool> {
    sqlx::query_scalar("SELECT active_threat FROM case_attestations WHERE case_id = $1::uuid")
        .bind(created["case_id"].as_str().unwrap())
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn hashes_are_checked() {
    let (_, router, _) = setup().await;
    for hashes in [
        json!([]),
        json!(["not-a-hash"]),
        json!(vec![random_hash(); 11]),
    ] {
        let (status, _) = call(
            &router,
            post(
                "/api/cases",
                json!({ "attestation": attestation(), "hashes": hashes }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{hashes}");
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn submit_sends_the_case_for_review_once() {
    let (_, router, queue) = setup().await;
    let (number, pin) = number_and_pin(&open_case(&router, &[random_hash()]).await);
    let tok = token(&router, &number, &pin).await;

    let (status, body) = call(&router, with_token("POST", "/api/cases/me/submit", &tok)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "pending_review");

    let (status, _) = call(&router, with_token("POST", "/api/cases/me/submit", &tok)).await;
    assert_eq!(status, StatusCode::CONFLICT);

    // The PIN works typed in lowercase without dashes, and so does the case number.
    let tok = token(
        &router,
        &number.to_lowercase().replace('-', " "),
        &pin.to_lowercase().replace('-', ""),
    )
    .await;
    let (status, body) = call(&router, with_token("GET", "/api/cases/me/status", &tok)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "pending_review");
    assert_eq!(queue.sizes().await.unwrap(), empty(), "review comes first");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_wrong_pin_looks_like_an_unknown_case() {
    let (_, router, _) = setup().await;
    let (number, pin) = number_and_pin(&open_case(&router, &[random_hash()]).await);
    let other_pin = "0000-0000-0000-0000";

    let without_headers = |(status, _, body): (StatusCode, HeaderMap, Value)| (status, body);
    let wrong_pin = without_headers(sign_in(&router, &number, other_pin).await);
    let unknown = without_headers(sign_in(&router, "UNS-0000-0000-0000", other_pin).await);
    let garbage = without_headers(sign_in(&router, "hello", other_pin).await);
    let bad_pin = without_headers(sign_in(&router, &number, "not a pin").await);
    assert_eq!(wrong_pin.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        wrong_pin.1,
        json!({ "error": "wrong case number or recovery PIN", "code": "unauthorized" })
    );
    assert_eq!(wrong_pin, unknown);
    assert_eq!(wrong_pin, garbage);
    assert_eq!(wrong_pin, bad_pin);

    // The right PIN still works: three wrong ones lock nothing.
    let (status, _, _) = sign_in(&router, &number, &pin).await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, body) = call_from(
        &router,
        post("/api/auth/case-session", json!({ "case_number": number })),
        fresh_ip(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "no PIN at all");
    assert_eq!(body["code"], "invalid_body");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn withdrawing_before_approval_tells_no_platform() {
    let (_, router, queue) = setup().await;
    let (number, pin) = number_and_pin(&open_case(&router, &[random_hash()]).await);
    let tok = token(&router, &number, &pin).await;
    call(&router, with_token("POST", "/api/cases/me/submit", &tok)).await;

    let (status, body) = call(&router, with_token("POST", "/api/cases/me/withdraw", &tok)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "withdrawn");
    assert_eq!(queue.sizes().await.unwrap(), empty());

    let (status, _) = call(&router, with_token("POST", "/api/cases/me/withdraw", &tok)).await;
    assert_eq!(status, StatusCode::CONFLICT, "withdrawn is final");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn withdrawing_an_approved_case_unblocks_every_hash() {
    let (state, router, queue) = setup().await;
    let hashes = [random_hash(), random_hash()];
    let created = open_case(&router, &hashes).await;
    let case_id: Uuid = created["case_id"].as_str().unwrap().parse().unwrap();
    let (number, pin) = number_and_pin(&created);
    let tok = token(&router, &number, &pin).await;
    call(&router, with_token("POST", "/api/cases/me/submit", &tok)).await;

    // Approve through `transition`; the review endpoint is tested in `tests/review.rs`.
    let reviewer = Actor {
        kind: ActorType::Reviewer,
        id: Some("test-reviewer".into()),
        ip_hmac: None,
    };
    let mut tx = state.pool.begin().await.unwrap();
    let moved = cases::transition(
        &mut tx,
        case_id,
        Some(CaseStatus::PendingReview),
        CaseStatus::Approved,
        &reviewer,
    )
    .await
    .unwrap();
    assert_eq!(moved.event, Some(Event::HashAdded));
    assert_eq!(moved.hashes.len(), 2);
    queue_platform_event(&state, case_id, &moved).await.unwrap();
    tx.commit().await.unwrap();
    for _ in 0..2 {
        assert_eq!(
            queue.pop().await.unwrap().unwrap().payload.event,
            Event::HashAdded
        );
    }

    let (status, _) = call(&router, with_token("POST", "/api/cases/me/withdraw", &tok)).await;
    assert_eq!(status, StatusCode::OK);
    let mut removed = Vec::new();
    while let Some(job) = queue.pop().await.unwrap() {
        assert_eq!(job.payload.event, Event::HashRemoved);
        assert_eq!(job.payload.case_id, case_id);
        removed.push(job.payload.hash);
    }
    removed.sort();
    let mut expected = hashes.to_vec();
    expected.sort();
    assert_eq!(removed, expected, "one hash.removed per fingerprint");
    queue.clear().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn two_reviewers_at_once_only_one_wins() {
    let (state, router, _) = setup().await;
    let created = open_case(&router, &[random_hash()]).await;
    let case_id: Uuid = created["case_id"].as_str().unwrap().parse().unwrap();
    let (number, pin) = number_and_pin(&created);
    let tok = token(&router, &number, &pin).await;
    call(&router, with_token("POST", "/api/cases/me/submit", &tok)).await;

    let decide = |to: CaseStatus| {
        let pool = state.pool.clone();
        tokio::spawn(async move {
            let mut tx = pool.begin().await.unwrap();
            let r = cases::transition(
                &mut tx,
                case_id,
                Some(CaseStatus::PendingReview),
                to,
                &Actor::system(),
            )
            .await;
            if r.is_ok() {
                tx.commit().await.unwrap();
            }
            r.is_ok()
        })
    };
    let (a, b) = tokio::join!(decide(CaseStatus::Approved), decide(CaseStatus::Rejected));
    let wins = [a.unwrap(), b.unwrap()].iter().filter(|w| **w).count();
    assert_eq!(wins, 1);
    let changes = audit_rows(&state.pool, case_id)
        .await
        .into_iter()
        .filter(|(action, d)| action == "case.status_changed" && d["from"] == "pending_review")
        .count();
    assert_eq!(changes, 1, "only the winner is in the log");
}

// ---------- sandbox ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn sandbox_cases_expire_on_schedule_and_withdrawal_keeps_the_row() {
    let cases = CaseSettings {
        sandbox_ttl_hours: Some(24),
        ..Default::default()
    };
    let (state, queue) = state_with(cases, WebSettings::default()).await;
    let router = app(state.clone());
    let (_, created) = call(
        &router,
        post("/api/hashes", json!({ "hash": random_hash() })),
    )
    .await;
    let case_id: Uuid = created["case_id"].as_str().unwrap().parse().unwrap();

    let (kind, status, hours): (String, String, f64) = sqlx::query_as(
        r#"SELECT kind::text, status::text, EXTRACT(EPOCH FROM expires_at - created_at)::float8 / 3600
           FROM cases WHERE id = $1"#,
    )
    .bind(case_id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!((kind.as_str(), status.as_str()), ("sandbox", "approved"));
    assert!((hours - 24.0).abs() < 0.01, "{hours}");

    let (status, _) = call(
        &router,
        Request::delete(format!("/api/hashes/{case_id}"))
            .header("x-secret-key", created["secret_key"].as_str().unwrap())
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let status: String = sqlx::query_scalar("SELECT status::text FROM cases WHERE id = $1")
        .bind(case_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(status, "withdrawn");

    // Withdrawing again answers like an unknown case, as before.
    let (status, _) = call(
        &router,
        Request::delete(format!("/api/hashes/{case_id}"))
            .header("x-secret-key", created["secret_key"].as_str().unwrap())
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    queue.clear().await.unwrap();
}

// ---------- case sessions (Milestone 3) ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn signing_in_gives_a_15_minute_case_scoped_jwt() {
    let (state, router, _) = setup().await;
    let created = open_case(&router, &[random_hash()]).await;
    let case_id = case_id_of(&created);
    let (number, pin) = number_and_pin(&created);

    let (status, headers, body) = sign_in(&router, &number, &pin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["expires_in"], 900);
    assert_eq!(body["token_type"], "Bearer");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers["x-ratelimit-limit"], "5", "the auth tier");

    let token = body["access_token"].as_str().unwrap();
    let now = chrono::Utc::now().timestamp();
    let claims = session::verify(&state.auth.case_jwt_key, token, now).unwrap();
    assert_eq!(claims.aud, "unseen-case");
    assert_eq!(claims.sub, case_id);
    assert_eq!(claims.scope, vec!["case:read", "case:write"]);
    assert_eq!(claims.exp - claims.iat, 900);
    assert!((claims.iat - now).abs() <= 5);
    assert_eq!(claims.pv, 0, "PIN never rotated");

    // Signing in is in the audit log, with the token's jti (never the token).
    let rows = audit_rows(&state.pool, case_id).await;
    let (action, details) = rows.last().unwrap();
    assert_eq!(action, "case.session_started");
    assert_eq!(details["jti"], claims.jti.to_string());
    assert!(!details.to_string().contains(token));

    let (status, me) = call(&router, with_token("GET", "/api/cases/me", token)).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!(me["case_id"], case_id.to_string());
    assert_eq!(me["case_number"], number);
    assert_eq!(me["status"], "submitted");
    assert_eq!(me["hash_count"], 1);
    assert_eq!(me["attestation_version"], "2027-01-v1");
    assert!(me["attested_at"].is_string());
    assert!(me["pin_rotated_at"].is_null());
    let ends: chrono::DateTime<chrono::Utc> =
        me["session_expires_at"].as_str().unwrap().parse().unwrap();
    assert_eq!(ends.timestamp(), claims.exp);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn me_routes_need_a_valid_session() {
    let (state, router, _) = setup().await;
    let created = open_case(&router, &[random_hash()]).await;
    let case_id = case_id_of(&created);
    let (number, pin) = number_and_pin(&created);
    let good = token(&router, &number, &pin).await;
    let now = chrono::Utc::now().timestamp();
    let key = &state.auth.case_jwt_key;

    let expired = {
        let mut c = session::issue(key, case_id, 0, now - 1000).claims;
        c.exp = now - 1;
        session::sign(key, &c)
    };
    let other_key = session::issue(&CaseJwtKey::generate(), case_id, 0, now).token;
    let unknown_case = session::issue(key, Uuid::new_v4(), 0, now).token;
    let wrong_pv = session::issue(key, case_id, 12345, now).token;
    let wrong_aud = {
        let mut c = session::issue(key, case_id, 0, now).claims;
        c.aud = "unseen-staff".into();
        session::sign(key, &c)
    };
    let alg_none = {
        let parts: Vec<&str> = good.split('.').collect();
        use base64::Engine;
        let h = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"alg":"none","typ":"JWT"}"#);
        format!("{h}.{}.", parts[1])
    };

    for path in [
        "/api/cases/me",
        "/api/cases/me/status",
        "/api/cases/me/submit",
        "/api/cases/me/withdraw",
        "/api/cases/me/pin",
    ] {
        let method = if path.ends_with("/me") || path.ends_with("/status") {
            "GET"
        } else {
            "POST"
        };
        let no_header = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::empty())
            .unwrap();
        let basic = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Basic {good}"))
            .body(Body::empty())
            .unwrap();
        let pin_header = Request::builder()
            .method(method)
            .uri(path)
            .header("x-recovery-pin", &pin)
            .body(Body::empty())
            .unwrap();
        let mut refused = vec![
            ("no header", no_header),
            ("basic scheme", basic),
            ("old PIN header", pin_header),
        ];
        for (what, t) in [
            ("garbage", "not.a.jwt"),
            ("expired", expired.as_str()),
            ("other key", other_key.as_str()),
            ("unknown case", unknown_case.as_str()),
            ("wrong pin version", wrong_pv.as_str()),
            ("wrong audience", wrong_aud.as_str()),
            ("alg none", alg_none.as_str()),
        ] {
            refused.push((what, with_token(method, path, t)));
        }
        for (what, req) in refused {
            let (status, headers, body) = call_from(&router, req, fresh_ip()).await;
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "{what} {method} {path}: {body}"
            );
            assert_eq!(body["code"], "invalid_token", "{what} {method} {path}");
            assert!(
                headers[header::WWW_AUTHENTICATE]
                    .to_str()
                    .unwrap()
                    .starts_with("Bearer"),
                "{what}"
            );
        }
    }
    let (_, body) = call(&router, with_token("GET", "/api/cases/me", &expired)).await;
    assert!(
        body["error"].as_str().unwrap().contains("expired"),
        "{body}"
    );

    // Nothing was changed by any of that.
    let (status, body) = call(&router, with_token("GET", "/api/cases/me/status", &good)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "submitted");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_read_only_session_cannot_change_the_case() {
    let (state, router, _) = setup().await;
    let created = open_case(&router, &[random_hash()]).await;
    let case_id = case_id_of(&created);
    let key = &state.auth.case_jwt_key;
    let mut claims = session::issue(key, case_id, 0, chrono::Utc::now().timestamp()).claims;
    claims.scope = vec![SCOPE_READ.into()];
    let read_only = session::sign(key, &claims);

    for path in ["/api/cases/me", "/api/cases/me/status"] {
        let (status, _) = call(&router, with_token("GET", path, &read_only)).await;
        assert_eq!(status, StatusCode::OK, "{path}");
    }
    for path in [
        "/api/cases/me/submit",
        "/api/cases/me/withdraw",
        "/api/cases/me/pin",
    ] {
        let (status, headers, body) = call_from(
            &router,
            with_token("POST", path, &read_only),
            [127, 0, 0, 1],
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(body["code"], "insufficient_scope");
        assert!(
            headers[header::WWW_AUTHENTICATE]
                .to_str()
                .unwrap()
                .contains("insufficient_scope")
        );
    }
    let (_, body) = call(
        &router,
        with_token("GET", "/api/cases/me/status", &read_only),
    )
    .await;
    assert_eq!(body["status"], "submitted", "nothing changed");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_old_pin_header_routes_are_gone() {
    let (_, router, _) = setup().await;
    let (number, pin) = number_and_pin(&open_case(&router, &[random_hash()]).await);
    for (method, action) in [("GET", "status"), ("POST", "submit"), ("POST", "withdraw")] {
        let req = Request::builder()
            .method(method)
            .uri(format!("/api/cases/{number}/{action}"))
            .header("x-recovery-pin", &pin)
            .body(Body::empty())
            .unwrap();
        let (status, body) = call(&router, req).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {action}: {body}");
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn five_wrong_pins_lock_the_case_for_15_minutes() {
    let (state, router, _) = setup().await;
    let created = open_case(&router, &[random_hash()]).await;
    let case_id = case_id_of(&created);
    let (number, pin) = number_and_pin(&created);
    let wrong = "0000-0000-0000-0000";

    for i in 1..=4 {
        let (status, _, body) = sign_in(&router, &number, wrong).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "attempt {i}: {body}");
        assert_eq!(lock_state(&state.pool, case_id).await, (i, None));
    }
    // The 5th wrong PIN locks the case, and says so.
    let (status, headers, body) = sign_in(&router, &number, wrong).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["code"], "case_locked");
    assert!(
        body["error"].as_str().unwrap().contains("15 minutes"),
        "{body}"
    );
    let retry: u64 = headers[header::RETRY_AFTER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((880..=900).contains(&retry), "Retry-After {retry}");
    let (failed, left) = lock_state(&state.pool, case_id).await;
    assert_eq!(failed, 5);
    assert!((880.0..=900.5).contains(&left.unwrap()), "{left:?}");

    // While locked, even the right PIN is not checked.
    let (status, headers, body) = sign_in(&router, &number, &pin).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["code"], "case_locked");
    assert!(headers.contains_key(header::RETRY_AFTER));
    assert_eq!(lock_state(&state.pool, case_id).await.0, 5, "not counted");

    let rows = audit_rows(&state.pool, case_id).await;
    let locked: Vec<_> = rows.iter().filter(|(a, _)| a == "case.locked").collect();
    assert_eq!(locked.len(), 1);
    assert_eq!(locked[0].1["failed_pin_attempts"], 5);
    assert_eq!(audit::verify_chain(&state.pool).await.unwrap(), None);

    // Once the lock is over, the right PIN works and clears the count.
    end_lock(&state.pool, case_id).await;
    let (status, _, _) = sign_in(&router, &number, &pin).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(lock_state(&state.pool, case_id).await, (0, None));

    // So four more wrong PINs and a right one lock nothing.
    for _ in 0..4 {
        sign_in(&router, &number, wrong).await;
    }
    let (status, _, _) = sign_in(&router, &number, &pin).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(lock_state(&state.pool, case_id).await, (0, None));
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn each_further_lock_doubles_up_to_24_hours() {
    let (state, router, _) = setup().await;
    let created = open_case(&router, &[random_hash()]).await;
    let case_id = case_id_of(&created);
    let (number, _) = number_and_pin(&created);
    let wrong = "0000-0000-0000-0000";

    // Through the API: lock 1 (15 min), then 5 more wrong PINs after it ends: lock 2 (30 min).
    for _ in 0..5 {
        sign_in(&router, &number, wrong).await;
    }
    end_lock(&state.pool, case_id).await;
    for i in 6..=9 {
        let (status, _, _) = sign_in(&router, &number, wrong).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "attempt {i}");
    }
    let (status, headers, body) = sign_in(&router, &number, wrong).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(
        body["error"].as_str().unwrap().contains("30 minutes"),
        "{body}"
    );
    let retry: u64 = headers[header::RETRY_AFTER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1780..=1800).contains(&retry), "Retry-After {retry}");

    // The SQL agrees with `lock_duration` all the way to the 24-hour cap.
    for failures in [15, 20, 25, 30, 35, 40, 45, 100] {
        sqlx::query("UPDATE cases SET failed_pin_attempts = $2, locked_until = NULL WHERE id = $1")
            .bind(case_id)
            .bind(failures - 1)
            .execute(&state.pool)
            .await
            .unwrap();
        let (status, headers, _) = sign_in(&router, &number, wrong).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{failures}");
        let expected = lock_duration(failures).unwrap().as_secs();
        let retry: u64 = headers[header::RETRY_AFTER]
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!(
            (expected - 20..=expected).contains(&retry),
            "{failures} failures: Retry-After {retry}, expected {expected}"
        );
        assert!(expected <= 24 * 3600);
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn parallel_guesses_cannot_get_past_the_lock() {
    let (state, router, _) = setup().await;
    let created = open_case(&router, &[random_hash()]).await;
    let case_id = case_id_of(&created);
    let (number, _) = number_and_pin(&created);

    let tries: Vec<_> = (0..20)
        .map(|_| {
            let router = router.clone();
            let number = number.clone();
            tokio::spawn(async move { sign_in(&router, &number, "0000-0000-0000-0000").await.0 })
        })
        .collect();
    let mut checked = 0;
    for t in tries {
        if t.await.unwrap() == StatusCode::UNAUTHORIZED {
            checked += 1;
        }
    }
    // Exactly 5 PINs were checked: 4 answered 401 and the 5th locked the case.
    assert_eq!(checked, 4);
    let (failed, left) = lock_state(&state.pool, case_id).await;
    assert_eq!(failed, 5);
    assert!(left.unwrap() > 870.0);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn unknown_case_numbers_never_lock() {
    let (_, router, _) = setup().await;
    for i in 0..7 {
        let (status, _, body) = sign_in(&router, "UNS-ZZZZ-ZZZZ-ZZZZ", "0000-0000-0000-0000").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "attempt {i}");
        assert_eq!(body["code"], "unauthorized");
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn sign_in_is_rate_limited_per_address() {
    let (_, router, _) = setup().await;
    let ip = fresh_ip();
    // Bodies refused at once (no Argon2 work), so the 12 s refill can't sneak in a
    // token on a slow debug build: the limiter runs before the handler either way.
    let quick = || post("/api/auth/case-session", json!({}));
    for i in 0..5 {
        let (status, _, _) = call_from(&router, quick(), ip).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "attempt {i}");
    }
    let (status, headers, body) = call_from(
        &router,
        sign_in_request("UNS-ZZZZ-ZZZZ-ZZZZ", "0000-0000-0000-0000"),
        ip,
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        body["code"], "rate_limited",
        "the per-IP tier, not a case lock"
    );
    assert!(headers.contains_key(header::RETRY_AFTER));
    // Another address is not affected.
    let (status, _, _) = call_from(&router, quick(), fresh_ip()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn rotating_the_pin_shows_it_once_and_ends_older_sessions() {
    let (state, router, _) = setup().await;
    let created = open_case(&router, &[random_hash()]).await;
    let case_id = case_id_of(&created);
    let (number, old_pin) = number_and_pin(&created);
    let old_session = token(&router, &number, &old_pin).await;
    let other_old_session = token(&router, &number, &old_pin).await;

    // A few wrong PINs first: rotating clears them.
    for _ in 0..3 {
        sign_in(&router, &number, "0000-0000-0000-0000").await;
    }
    let old_hash: String = sqlx::query_scalar("SELECT pin_hash FROM cases WHERE id = $1")
        .bind(case_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();

    let (status, headers, rotated) = call_from(
        &router,
        with_token("POST", "/api/cases/me/pin", &old_session),
        [127, 0, 0, 1],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    let new_pin = rotated["recovery_pin"].as_str().unwrap().to_string();
    assert_eq!(new_pin.len(), 19);
    assert_ne!(new_pin, old_pin);
    assert_eq!(rotated["expires_in"], 900);
    assert_eq!(rotated["token_type"], "Bearer");
    let new_session = rotated["access_token"].as_str().unwrap().to_string();
    assert_eq!(lock_state(&state.pool, case_id).await, (0, None));

    // Only a new Argon2id hash is stored.
    let new_hash: String = sqlx::query_scalar("SELECT pin_hash FROM cases WHERE id = $1")
        .bind(case_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert!(new_hash.starts_with("$argon2id$") && new_hash != old_hash);
    assert!(!new_hash.contains(&new_pin.replace('-', "")));

    // Every session from before the change is over, including ones not used to rotate.
    for old in [&old_session, &other_old_session] {
        let (status, body) = call(&router, with_token("GET", "/api/cases/me", old)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["code"], "invalid_token");
        assert!(
            body["error"].as_str().unwrap().contains("PIN changed"),
            "{body}"
        );
    }
    let (status, _) = call(
        &router,
        with_token("POST", "/api/cases/me/pin", &old_session),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "can't rotate twice with an ended session"
    );

    // The new session works and shows the rotation.
    let (status, me) = call(&router, with_token("GET", "/api/cases/me", &new_session)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["pin_rotated_at"], rotated["pin_rotated_at"]);

    // The old PIN is refused, the new one signs in, and its token carries the new version.
    let (status, _, _) = sign_in(&router, &number, &old_pin).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let fresh = token(&router, &number, &new_pin).await;
    let claims = session::verify(
        &state.auth.case_jwt_key,
        &fresh,
        chrono::Utc::now().timestamp(),
    )
    .unwrap();
    assert_ne!(claims.pv, 0);
    let (status, _) = call(&router, with_token("GET", "/api/cases/me/status", &fresh)).await;
    assert_eq!(status, StatusCode::OK);

    let rows = audit_rows(&state.pool, case_id).await;
    let rotations: Vec<_> = rows
        .iter()
        .filter(|(a, _)| a == "case.pin_rotated")
        .collect();
    assert_eq!(rotations.len(), 1);
    assert!(!rotations[0].1.to_string().contains(&new_pin));
    assert_eq!(audit::verify_chain(&state.pool).await.unwrap(), None);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_withdrawn_case_can_still_sign_in_and_read_its_status() {
    let (_, router, _) = setup().await;
    let (number, pin) = number_and_pin(&open_case(&router, &[random_hash()]).await);
    let tok = token(&router, &number, &pin).await;
    let (status, _) = call(&router, with_token("POST", "/api/cases/me/withdraw", &tok)).await;
    assert_eq!(status, StatusCode::OK);

    let tok = token(&router, &number, &pin).await;
    let (status, body) = call(&router, with_token("GET", "/api/cases/me/status", &tok)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "withdrawn");
    let (status, _) = call(&router, with_token("POST", "/api/cases/me/submit", &tok)).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn browsers_may_send_the_authorization_header() {
    let web = WebSettings {
        allowed_origins: vec!["https://unseen.example".parse().unwrap()],
        behind_proxy: false,
    };
    let (state, _) = state_with(CaseSettings::default(), web).await;
    let router = app(state);
    let req = Request::builder()
        .method("OPTIONS")
        .uri("/api/cases/me")
        .header("origin", "https://unseen.example")
        .header("access-control-request-method", "GET")
        .header("access-control-request-headers", "authorization")
        .body(Body::empty())
        .unwrap();
    let (_, headers, _) = call_from(&router, req, [127, 0, 0, 1]).await;
    let allowed = headers["access-control-allow-headers"]
        .to_str()
        .unwrap()
        .to_lowercase();
    assert!(allowed.contains("authorization"), "{allowed}");
    assert!(!allowed.contains("x-recovery-pin"), "{allowed}");
}

// ---------- complaints and the dossier (Milestone 4) ----------

/// Words that appear in `complaint()` and must never be readable in the database.
const PRIVATE_WORDS: [&str; 11] = [
    "sextortion",
    "gift cards",
    "Karnataka",
    "Mysuru",
    "Instagram",
    "instagram.com",
    "धमकी",
    "ashamed",
    "bad_actor_77",
    "+91 98765 43210",
    "narrative",
];

fn complaint() -> Value {
    json!({
        "category": "sextortion",
        "sub_category": "demanded gift cards",
        "incident_at": "2026-12-20T21:30:00+05:30",
        "delay_reason": "I was ashamed",
        "location": { "state": "Karnataka", "district": "Mysuru", "police_station": null },
        "platforms": [{
            "platform_name": "Instagram",
            "profile_or_post_urls": ["https://www.instagram.com/bad_actor_77/?hl=en"],
        }],
        "narrative": "He sent a धमकी & said: \"pay ₹5000 or else!\" 😟\nI didn't pay.",
        "suspect": {
            "name": null,
            "handles": ["@bad_actor_77"],
            "phone": "+91 98765 43210",
            "email": null,
            "notes": null,
        },
        "anonymous": false,
    })
}

const COMPLAINT: &str = "/api/cases/me/complaint";
const DOSSIER: &str = "/api/cases/me/dossier";

async fn put_complaint(app: &Router, token: &str, body: &Value) -> (StatusCode, Value) {
    let mut req = with_token("PUT", COMPLAINT, token);
    req.headers_mut()
        .insert("content-type", "application/json".parse().unwrap());
    *req.body_mut() = Body::from(body.to_string());
    let (status, _, body) = call_from(app, req, fresh_ip()).await;
    (status, body)
}

async fn get(app: &Router, token: &str, path: &str) -> (StatusCode, HeaderMap, Value) {
    call_from(app, with_token("GET", path, token), fresh_ip()).await
}

/// A new intake case, signed in: (case ID, case number, token).
async fn signed_in_case(app: &Router, hashes: &[String]) -> (Uuid, String, String) {
    let created = open_case(app, hashes).await;
    let (number, pin) = number_and_pin(&created);
    let tok = token(app, &number, &pin).await;
    (case_id_of(&created), number, tok)
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_complaint_round_trips_and_can_be_replaced() {
    let (state, router, _) = setup().await;
    let (case_id, _, tok) = signed_in_case(&router, &[random_hash()]).await;

    let (status, _, body) = get(&router, &tok, COMPLAINT).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, receipt) = put_complaint(&router, &tok, &complaint()).await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
    assert_eq!(receipt["case_id"], case_id.to_string());
    assert_eq!(receipt["created_at"], receipt["updated_at"]);

    let (status, headers, saved) = get(&router, &tok, COMPLAINT).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    let mut expected = complaint();
    expected["incident_at"] = json!("2026-12-20T16:00:00Z"); // the same moment, in UTC
    assert_eq!(saved["complaint"], expected, "text exactly as written");

    let nonce = || async {
        sqlx::query_scalar::<_, Vec<u8>>("SELECT nonce FROM case_complaints WHERE case_id = $1")
            .bind(case_id)
            .fetch_all(&state.pool)
            .await
            .unwrap()
    };
    let first = nonce().await;
    let mut changed = complaint();
    changed["narrative"] = json!("Something else");
    let (status, second_receipt) = put_complaint(&router, &tok, &changed).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second_receipt["created_at"], receipt["created_at"]);
    assert_ne!(second_receipt["updated_at"], receipt["updated_at"]);
    let second = nonce().await;
    assert_eq!((first.len(), second.len()), (1, 1), "still one row");
    assert_ne!(first, second, "a new nonce for every save");
    let (_, _, saved) = get(&router, &tok, COMPLAINT).await;
    assert_eq!(saved["complaint"]["narrative"], "Something else");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_database_never_holds_readable_complaint_text() {
    let (state, router, _) = setup().await;
    let (case_id, _, tok) = signed_in_case(&router, &[random_hash()]).await;
    let (status, _) = put_complaint(&router, &tok, &complaint()).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = put_complaint(&router, &tok, &complaint()).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = get(&router, &tok, "/api/cases/me/dossier?format=ncrp-in").await;
    assert_eq!(status, StatusCode::OK);

    let (ciphertext, nonce, version): (Vec<u8>, Vec<u8>, i16) = sqlx::query_as(
        "SELECT ciphertext, nonce, key_version FROM case_complaints WHERE case_id = $1",
    )
    .bind(case_id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!((nonce.len(), version), (12, 1));
    for word in PRIVATE_WORDS {
        assert!(
            !ciphertext
                .windows(word.len())
                .any(|w| w.eq_ignore_ascii_case(word.as_bytes())),
            "{word} is readable in the ciphertext"
        );
    }

    // Every row about this case, in every table, as text.
    let mut everything = String::new();
    for (table, key) in [
        ("cases", "id"),
        ("case_attestations", "case_id"),
        ("case_complaints", "case_id"),
        ("hashes", "case_id"),
        ("audit_logs", "case_id"),
    ] {
        let rows: Vec<String> = sqlx::query_scalar(&format!(
            "SELECT row_to_json(t)::text FROM {table} t WHERE {key} = $1"
        ))
        .bind(case_id)
        .fetch_all(&state.pool)
        .await
        .unwrap();
        assert!(!rows.is_empty(), "{table}");
        everything += &rows.join("\n").to_lowercase();
    }
    for word in PRIVATE_WORDS {
        assert!(!everything.contains(&word.to_lowercase()), "{word}");
    }

    // The audit log says that it happened, and nothing else.
    let rows = audit_rows(&state.pool, case_id).await;
    assert_eq!(
        rows[2..],
        [
            (
                "case.complaint_saved".to_string(),
                json!({ "replaced": false, "key_version": 1 })
            ),
            (
                "case.complaint_saved".to_string(),
                json!({ "replaced": true, "key_version": 1 })
            ),
            (
                "case.dossier_exported".to_string(),
                json!({ "format": "ncrp-in" })
            ),
        ]
    );
    assert_eq!(audit::verify_chain(&state.pool).await.unwrap(), None);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn one_case_never_sees_anothers_complaint() {
    let (state, router, _) = setup().await;
    let (hash_a, hash_b) = (random_hash(), random_hash());
    let (case_a, number_a, tok_a) = signed_in_case(&router, std::slice::from_ref(&hash_a)).await;
    let (case_b, number_b, tok_b) = signed_in_case(&router, std::slice::from_ref(&hash_b)).await;
    put_complaint(&router, &tok_a, &complaint()).await;

    for path in [COMPLAINT, DOSSIER] {
        let (status, _, body) = get(&router, &tok_b, path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
    }
    let mut other = complaint();
    other["narrative"] = json!("B's own story");
    put_complaint(&router, &tok_b, &other).await;

    let (_, _, a) = get(&router, &tok_a, DOSSIER).await;
    let (_, _, b) = get(&router, &tok_b, DOSSIER).await;
    assert_eq!(a["case"]["case_number"], number_a);
    assert_eq!(b["case"]["case_number"], number_b);
    assert_eq!(a["evidence_hashes"][0]["pdq"], hash_a);
    assert_eq!(b["evidence_hashes"][0]["pdq"], hash_b);
    assert_eq!(a["complaint"]["narrative"], complaint()["narrative"]);
    assert_eq!(b["complaint"]["narrative"], "B's own story");

    // Even someone who can write to the database can't show A's complaint to B.
    sqlx::query(
        r#"UPDATE case_complaints b SET ciphertext = a.ciphertext, nonce = a.nonce
           FROM case_complaints a WHERE a.case_id = $1 AND b.case_id = $2"#,
    )
    .bind(case_a)
    .bind(case_b)
    .execute(&state.pool)
    .await
    .unwrap();
    for path in [COMPLAINT, DOSSIER] {
        let (status, _, body) = get(&router, &tok_b, path).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{path}");
        assert_eq!(
            body,
            json!({ "error": "internal error", "code": "internal" })
        );
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn complaint_routes_need_a_session_with_the_right_scope() {
    let (state, router, _) = setup().await;
    let (case_id, _, tok) = signed_in_case(&router, &[random_hash()]).await;
    put_complaint(&router, &tok, &complaint()).await;

    for (method, path) in [("PUT", COMPLAINT), ("GET", COMPLAINT), ("GET", DOSSIER)] {
        let mut req = with_token(method, path, "not.a.jwt");
        req.headers_mut()
            .insert("content-type", "application/json".parse().unwrap());
        *req.body_mut() = Body::from(complaint().to_string());
        let (status, _, body) = call_from(&router, req, fresh_ip()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        assert_eq!(body["code"], "invalid_token");
    }

    let key = &state.auth.case_jwt_key;
    let mut claims = session::issue(key, case_id, 0, chrono::Utc::now().timestamp()).claims;
    claims.scope = vec![SCOPE_READ.into()];
    let read_only = session::sign(key, &claims);
    let (status, body) = put_complaint(&router, &read_only, &complaint()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "insufficient_scope");
    for path in [COMPLAINT, DOSSIER] {
        assert_eq!(get(&router, &read_only, path).await.0, StatusCode::OK);
    }
    claims.scope = vec!["case:write".into()];
    let write_only = session::sign(key, &claims);
    for path in [COMPLAINT, DOSSIER] {
        let (status, _, _) = get(&router, &write_only, path).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_refused_complaint_saves_nothing() {
    let (state, router, _) = setup().await;
    let (case_id, _, tok) = signed_in_case(&router, &[random_hash()]).await;
    for (path, value) in [
        ("/narrative", json!("x".repeat(1501))),
        ("/narrative", json!("")),
        ("/category", json!("something")),
        ("/location", Value::Null),
        ("/incident_at", json!("last week")),
        (
            "/platforms/0/profile_or_post_urls/0",
            json!("javascript:alert(1)"),
        ),
    ] {
        let mut body = complaint();
        *body.pointer_mut(path).unwrap() = value;
        let (status, body) = put_complaint(&router, &tok, &body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{path}: {body}");
    }
    let saved: i64 = sqlx::query_scalar("SELECT count(*) FROM case_complaints WHERE case_id = $1")
        .bind(case_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(saved, 0);
    assert_eq!(audit_rows(&state.pool, case_id).await.len(), 2);

    // Without a location it is fine when anonymous.
    let mut body = complaint();
    body["location"] = Value::Null;
    body["anonymous"] = json!(true);
    let (status, body) = put_complaint(&router, &tok, &body).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_final_case_keeps_its_complaint_but_takes_no_changes() {
    let (_, router, _) = setup().await;
    let (_, _, tok) = signed_in_case(&router, &[random_hash()]).await;
    put_complaint(&router, &tok, &complaint()).await;
    call(&router, with_token("POST", "/api/cases/me/submit", &tok)).await;
    let (status, _) = put_complaint(&router, &tok, &complaint()).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "still open while waiting for review"
    );

    call(&router, with_token("POST", "/api/cases/me/withdraw", &tok)).await;
    let (status, body) = put_complaint(&router, &tok, &complaint()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, _, dossier) = get(&router, &tok, DOSSIER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(dossier["case"]["status"], "withdrawn");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_ncrp_dossier_has_everything_for_filing() {
    let (_, router, _) = setup().await;
    let hashes = [random_hash(), random_hash()];
    let (case_id, number, tok) = signed_in_case(&router, &hashes).await;
    put_complaint(&router, &tok, &complaint()).await;

    let (status, headers, d) = get(&router, &tok, "/api/cases/me/dossier?format=ncrp-in").await;
    assert_eq!(status, StatusCode::OK, "{d}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(d["schema"], "unseen.dossier/v1");
    assert_eq!(d["format"], "ncrp-in");
    assert!(d["generated_at"].is_string());
    assert_eq!(d["case"]["case_id"], case_id.to_string());
    assert_eq!(d["case"]["case_number"], number);
    assert!(d["case"]["created_at"].is_string());
    let listed = d["evidence_hashes"].as_array().unwrap();
    assert_eq!(listed.len(), 2);
    for (entry, hash) in listed.iter().zip(&hashes) {
        assert_eq!(entry["algorithm"], "PDQ");
        assert_eq!(&entry["pdq"], hash);
        assert!(entry["file_sha256"].is_null() && entry["recorded_at"].is_string());
    }
    for (field, value) in attestation().as_object().unwrap() {
        assert_eq!(&d["attestation"][field], value, "{field}");
    }
    assert!(d["attestation"]["attested_at"].is_string());
    assert_eq!(d["complaint"]["narrative"], complaint()["narrative"]);
    assert_eq!(d["ncrp"]["incident_date"], "20/12/2026");
    assert_eq!(d["ncrp"]["incident_time"], "21:30");

    // Too short for the portal: cleaned, then filled up with facts from the case.
    let text = d["ncrp_safe_narrative"].as_str().unwrap();
    let own = "He sent a धमकी and said pay Rs 5000 or else. I didnt pay.";
    assert!(text.starts_with(own), "{text}");
    assert!(text.contains("20 December 2026 at 21.30 Indian time"));
    let length = text.chars().count();
    assert!((200..=1500).contains(&length), "{length}");
    assert!(!text.contains(|c: char| c.is_ascii_punctuation() && c != '.' && c != ','));
    assert!(!text.contains(['\n', '😟', '₹']));
    assert_eq!(
        d["ncrp"]["narrative_check"],
        json!({
            "characters": length,
            "min_characters": 200,
            "max_characters": 1500,
            "meets_minimum": true,
            "own_characters": own.chars().count(),
            "case_facts_added": true,
            "shortened": false,
        })
    );

    // A full-length narrative stays the person's own words, within the maximum.
    let mut long = complaint();
    long["narrative"] = json!("Me & him. ".repeat(150));
    put_complaint(&router, &tok, &long).await;
    let (_, _, d) = get(&router, &tok, "/api/cases/me/dossier?format=ncrp-in").await;
    let text = d["ncrp_safe_narrative"].as_str().unwrap();
    assert!(text.chars().count() <= 1500 && text.ends_with("Me and him."));
    assert_eq!(d["ncrp"]["narrative_check"]["case_facts_added"], false);
    assert_eq!(d["ncrp"]["narrative_check"]["shortened"], true);

    // Without a format: the same document without the portal's fields.
    let (status, _, plain) = get(&router, &tok, DOSSIER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(plain["format"], "unseen.dossier/v1");
    assert!(plain.get("ncrp").is_none() && plain.get("ncrp_safe_narrative").is_none());
    for bad in ["?format=pdf", "?format=", "?format=ncrp-in&format=ncrp-in"] {
        let (status, _, body) = get(&router, &tok, &format!("{DOSSIER}{bad}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(body["code"], "bad_request", "{bad}");
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn browsers_may_put_a_complaint() {
    let web = WebSettings {
        allowed_origins: vec!["https://unseen.example".parse().unwrap()],
        behind_proxy: false,
    };
    let (state, _) = state_with(CaseSettings::default(), web).await;
    let req = Request::builder()
        .method("OPTIONS")
        .uri(COMPLAINT)
        .header("origin", "https://unseen.example")
        .header("access-control-request-method", "PUT")
        .body(Body::empty())
        .unwrap();
    let (_, headers, _) = call_from(&app(state), req, [127, 0, 0, 1]).await;
    let allowed = headers["access-control-allow-methods"].to_str().unwrap();
    assert!(allowed.contains("PUT"), "{allowed}");
}

// ---------- the takedown tracker (Phase 3, milestone 5) ----------

const REPORTS: &str = "/api/cases/me/reports";

/// Words that appear in `reports()` and must never be readable in the database.
const REPORT_WORDS: [&str; 6] = [
    "Instagram",
    "पोस्ट",
    "REF-20261226-77",
    "no_reply",
    "esafety",
    "sent_at",
];

fn reports() -> Value {
    json!({ "reports": [
        {
            "platform": "Instagram",
            "law": "in",
            "sent_at": "2026-12-26T09:30:00Z",
            "reference_number": "REF-20261226-77",
            "outcome": "no_reply",
            "esafety_notice_at": null,
        },
        {
            "platform": "पोस्ट Forum",
            "law": "au",
            "sent_at": "2026-12-25T00:00:00Z",
            "reference_number": null,
            "outcome": "waiting",
            "esafety_notice_at": "2026-12-26T01:00:00Z",
        },
    ] })
}

async fn put_reports(app: &Router, token: &str, body: &Value) -> (StatusCode, Value) {
    let mut req = with_token("PUT", REPORTS, token);
    req.headers_mut()
        .insert("content-type", "application/json".parse().unwrap());
    *req.body_mut() = Body::from(body.to_string());
    let (status, _, body) = call_from(app, req, fresh_ip()).await;
    (status, body)
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn takedown_reports_round_trip_and_are_replaced_as_a_whole() {
    let (state, router, _) = setup().await;
    let (case_id, _, tok) = signed_in_case(&router, &[random_hash()]).await;

    let (status, headers, empty) = get(&router, &tok, REPORTS).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(empty, json!({ "reports": [], "updated_at": null }));

    let (status, saved) = put_reports(&router, &tok, &reports()).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["reports"], reports()["reports"]);
    let (_, _, read) = get(&router, &tok, REPORTS).await;
    assert_eq!(read, saved, "the same answer from both");

    let one = json!({ "reports": [reports()["reports"][1]] });
    let (_, second) = put_reports(&router, &tok, &one).await;
    assert_eq!(second["reports"], one["reports"]);
    assert_ne!(second["updated_at"], saved["updated_at"]);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM case_reports WHERE case_id = $1")
        .bind(case_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);

    // Refused as a whole: 21 reports, or one bad field.
    let row = reports()["reports"][0].clone();
    let many = |n| json!({ "reports": vec![row.clone(); n] });
    let mut bad = reports();
    bad["reports"][0]["esafety_notice_at"] = json!("2026-12-26T10:00:00Z");
    for body in [many(21), bad] {
        let (status, body) = put_reports(&router, &tok, &body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
    let (_, _, read) = get(&router, &tok, REPORTS).await;
    assert_eq!(read, second, "a refused list changes nothing");
    assert_eq!(
        put_reports(&router, &tok, &many(20)).await.0,
        StatusCode::OK
    );
    let (status, cleared) = put_reports(&router, &tok, &json!({ "reports": [] })).await;
    assert_eq!((status, &cleared["reports"]), (StatusCode::OK, &json!([])));
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_database_never_holds_readable_reports() {
    let (state, router, _) = setup().await;
    let (case_id, _, tok) = signed_in_case(&router, &[random_hash()]).await;
    put_reports(&router, &tok, &reports()).await;

    let (ciphertext, nonce): (Vec<u8>, Vec<u8>) =
        sqlx::query_as("SELECT ciphertext, nonce FROM case_reports WHERE case_id = $1")
            .bind(case_id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    let mut everything = String::new();
    for (table, key) in [
        ("cases", "id"),
        ("case_reports", "case_id"),
        ("audit_logs", "case_id"),
    ] {
        let rows: Vec<String> = sqlx::query_scalar(&format!(
            "SELECT row_to_json(t)::text FROM {table} t WHERE {key} = $1"
        ))
        .bind(case_id)
        .fetch_all(&state.pool)
        .await
        .unwrap();
        assert!(!rows.is_empty(), "{table}");
        everything += &rows.join("\n").to_lowercase();
    }
    for word in REPORT_WORDS {
        assert!(
            !ciphertext
                .windows(word.len())
                .any(|w| w.eq_ignore_ascii_case(word.as_bytes())),
            "{word} is readable in the ciphertext"
        );
        assert!(!everything.contains(&word.to_lowercase()), "{word}");
    }
    assert_eq!(
        audit_rows(&state.pool, case_id).await.last().unwrap(),
        &(
            "case.reports_saved".to_string(),
            json!({ "key_version": 1 })
        )
    );

    put_reports(&router, &tok, &reports()).await;
    let again: Vec<u8> = sqlx::query_scalar("SELECT nonce FROM case_reports WHERE case_id = $1")
        .bind(case_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
    assert_ne!(nonce, again, "a new nonce for every save");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn reports_open_only_for_their_own_case_and_table() {
    let (state, router, _) = setup().await;
    let (case_a, _, tok_a) = signed_in_case(&router, &[random_hash()]).await;
    let (case_b, _, tok_b) = signed_in_case(&router, &[random_hash()]).await;
    put_reports(&router, &tok_a, &reports()).await;

    let (_, _, b) = get(&router, &tok_b, REPORTS).await;
    assert_eq!(b["reports"], json!([]), "B never sees A's reports");
    let own = json!({ "reports": [reports()["reports"][1]] });
    put_reports(&router, &tok_b, &own).await;
    let (_, _, a) = get(&router, &tok_a, REPORTS).await;
    assert_eq!(
        a["reports"],
        reports()["reports"],
        "B's save left A's alone"
    );

    // Even someone who can write to the database can't show A's reports to B,
    let refused = json!({ "error": "internal error", "code": "internal" });
    sqlx::query(
        r#"UPDATE case_reports b SET ciphertext = a.ciphertext, nonce = a.nonce
           FROM case_reports a WHERE a.case_id = $1 AND b.case_id = $2"#,
    )
    .bind(case_a)
    .bind(case_b)
    .execute(&state.pool)
    .await
    .unwrap();
    let (status, _, body) = get(&router, &tok_b, REPORTS).await;
    assert_eq!(
        (status, body),
        (StatusCode::INTERNAL_SERVER_ERROR, refused.clone())
    );

    // or swap a case's own complaint and reports.
    put_complaint(&router, &tok_a, &complaint()).await;
    sqlx::query(
        r#"WITH r AS (SELECT * FROM case_reports WHERE case_id = $1),
                c AS (UPDATE case_reports t SET ciphertext = x.ciphertext, nonce = x.nonce
                      FROM case_complaints x WHERE x.case_id = $1 AND t.case_id = $1)
           UPDATE case_complaints t SET ciphertext = r.ciphertext, nonce = r.nonce
           FROM r WHERE t.case_id = $1"#,
    )
    .bind(case_a)
    .execute(&state.pool)
    .await
    .unwrap();
    for path in [REPORTS, COMPLAINT] {
        let (status, _, body) = get(&router, &tok_a, path).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{path}");
        assert_eq!(body, refused, "{path}");
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn reports_can_still_change_after_the_case_is_final() {
    let (state, router, _) = setup().await;
    for status in ["rejected", "withdrawn", "expired"] {
        let (case_id, _, tok) = signed_in_case(&router, &[random_hash()]).await;
        put_reports(&router, &tok, &reports()).await;
        sqlx::query("UPDATE cases SET status = $2::case_status WHERE id = $1")
            .bind(case_id)
            .bind(status)
            .execute(&state.pool)
            .await
            .unwrap();
        let mut changed = reports();
        changed["reports"][0]["outcome"] = json!("removed");
        let (code, body) = put_reports(&router, &tok, &changed).await;
        assert_eq!(code, StatusCode::OK, "{status}: {body}");
        let (_, _, read) = get(&router, &tok, REPORTS).await;
        assert_eq!(read["reports"], changed["reports"], "{status}");
        let (code, _) = put_complaint(&router, &tok, &complaint()).await;
        assert_eq!(code, StatusCode::CONFLICT, "the complaint stays closed");
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn report_routes_need_a_session_with_the_right_scope() {
    let (state, router, _) = setup().await;
    let (case_id, _, tok) = signed_in_case(&router, &[random_hash()]).await;
    let (status, body) = put_reports(&router, "not.a.jwt", &reports()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "invalid_token");
    let (status, _, _) = get(&router, "not.a.jwt", REPORTS).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    put_reports(&router, &tok, &reports()).await;
    let key = &state.auth.case_jwt_key;
    let mut claims = session::issue(key, case_id, 0, chrono::Utc::now().timestamp()).claims;
    claims.scope = vec![SCOPE_READ.into()];
    let read_only = session::sign(key, &claims);
    let (status, body) = put_reports(&router, &read_only, &reports()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "insufficient_scope");
    assert_eq!(get(&router, &read_only, REPORTS).await.0, StatusCode::OK);
    claims.scope = vec!["case:write".into()];
    let write_only = session::sign(key, &claims);
    assert_eq!(
        get(&router, &write_only, REPORTS).await.0,
        StatusCode::FORBIDDEN
    );
}
