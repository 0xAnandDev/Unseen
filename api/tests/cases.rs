//! Milestone 1: case lifecycle, sandbox/intake split, attestation and audit log.
//! Needs Postgres and Redis, like `tests/api.rs`: `docker compose up -d db redis`,
//! then `cargo test -- --include-ignored`.

use std::net::SocketAddr;

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use unseen_api::{
    AppState, CaseSettings, DemoLinks, WebSettings, app,
    audit::{self, Actor, ActorType},
    cases::{self, CaseStatus},
    queue_platform_event,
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
    };
    (state, queue)
}

async fn setup() -> (AppState, Router, Queue) {
    let (state, queue) = state_with(CaseSettings::default(), WebSettings::default()).await;
    (state.clone(), app(state), queue)
}

async fn call(app: &Router, mut req: Request<Body>) -> (StatusCode, Value) {
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn post(path: &str, body: Value) -> Request<Body> {
    Request::post(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn with_pin(method: &str, path: &str, pin: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header("x-recovery-pin", pin)
        .body(Body::empty())
        .unwrap()
}

fn random_hash() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn attestation() -> Value {
    json!({
        "version": "2026-12-v1",
        "is_depicted_or_authorized": true,
        "is_over_18_when_taken": true,
        "content_is_intimate": true,
        "shared_without_consent": true,
        "good_faith": true,
    })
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

    call(
        &router,
        with_pin("POST", &format!("/api/cases/{number}/submit"), &pin),
    )
    .await;
    call(
        &router,
        with_pin("POST", &format!("/api/cases/{number}/withdraw"), &pin),
    )
    .await;
    // A refused change leaves no trace.
    call(
        &router,
        with_pin("POST", &format!("/api/cases/{number}/withdraw"), &pin),
    )
    .await;

    let rows = audit_rows(&state.pool, case_id).await;
    let actions: Vec<(&str, Value)> = rows
        .iter()
        .map(|(a, d)| (a.as_str(), d.get("to").cloned().unwrap_or(Value::Null)))
        .collect();
    assert_eq!(
        actions,
        vec![
            ("case.created", Value::Null),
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

    // "Not sure" about age and "threatened, not shared" are both accepted.
    let mut a = attestation();
    a["is_over_18_when_taken"] = Value::Null;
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

    let (status, body) = call(
        &router,
        with_pin("POST", &format!("/api/cases/{number}/submit"), &pin),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "pending_review");

    let (status, _) = call(
        &router,
        with_pin("POST", &format!("/api/cases/{number}/submit"), &pin),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // The PIN works typed in lowercase without dashes, and so does the case number.
    let (status, body) = call(
        &router,
        with_pin(
            "GET",
            &format!("/api/cases/{}/status", number.to_lowercase()),
            &pin.to_lowercase().replace('-', ""),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "pending_review");
    assert_eq!(queue.sizes().await.unwrap(), empty(), "review comes first");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_wrong_pin_looks_like_an_unknown_case() {
    let (_, router, _) = setup().await;
    let (number, _) = number_and_pin(&open_case(&router, &[random_hash()]).await);
    let other_pin = "0000-0000-0000-0000";

    let wrong_pin = call(
        &router,
        with_pin("GET", &format!("/api/cases/{number}/status"), other_pin),
    )
    .await;
    let unknown = call(
        &router,
        with_pin("GET", "/api/cases/UNS-0000-0000-0000/status", other_pin),
    )
    .await;
    let garbage = call(
        &router,
        with_pin("GET", "/api/cases/hello/status", other_pin),
    )
    .await;
    assert_eq!(wrong_pin.0, StatusCode::NOT_FOUND);
    assert_eq!(wrong_pin, unknown);
    assert_eq!(wrong_pin, garbage);

    let (status, _) = call(
        &router,
        Request::get(format!("/api/cases/{number}/status"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "no PIN header at all");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn withdrawing_before_approval_tells_no_platform() {
    let (_, router, queue) = setup().await;
    let (number, pin) = number_and_pin(&open_case(&router, &[random_hash()]).await);
    call(
        &router,
        with_pin("POST", &format!("/api/cases/{number}/submit"), &pin),
    )
    .await;

    let (status, body) = call(
        &router,
        with_pin("POST", &format!("/api/cases/{number}/withdraw"), &pin),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "withdrawn");
    assert_eq!(queue.sizes().await.unwrap(), empty());

    let (status, _) = call(
        &router,
        with_pin("POST", &format!("/api/cases/{number}/withdraw"), &pin),
    )
    .await;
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
    call(
        &router,
        with_pin("POST", &format!("/api/cases/{number}/submit"), &pin),
    )
    .await;

    // No review endpoint until Milestone 5: approve the way it will, through `transition`.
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

    let (status, _) = call(
        &router,
        with_pin("POST", &format!("/api/cases/{number}/withdraw"), &pin),
    )
    .await;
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
    call(
        &router,
        with_pin("POST", &format!("/api/cases/{number}/submit"), &pin),
    )
    .await;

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
