//! API integration tests: the real app against the real Postgres and Redis.
//!
//! Start both first (`docker compose up -d`), then run `cargo test -- --ignored`.
//! Settings come from the `.env` file at the repo root. Each test uses its own
//! Redis key prefix, so it never touches the queue a running worker reads.

use std::net::SocketAddr;

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use unseen_api::{
    AppState, AuthSettings, CaseSettings, DemoLinks, WebSettings, app, crypto::ComplaintKey,
    expire_cases_before,
};
use unseen_common::{
    delivery_log::Stage,
    job::Event,
    queue::{Queue, QueueSizes},
};
use uuid::Uuid;

const TEST_TOKEN: &str = "test-internal-token";

async fn setup() -> (Router, Queue) {
    setup_with(DemoLinks {
        internal_token: Some(TEST_TOKEN.into()),
        ..Default::default()
    })
    .await
}

async fn setup_with(demo: DemoLinks) -> (Router, Queue) {
    let (state, queue) = state_with(demo, WebSettings::default()).await;
    (app(state), queue)
}

async fn state_with(demo: DemoLinks, web: WebSettings) -> (AppState, Queue) {
    dotenvy::dotenv().ok();
    let db = std::env::var("DATABASE_URL").expect("DATABASE_URL (see .env.example)");
    let redis = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into());
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&db)
        .await
        .expect("Postgres must be running");
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    let queue = Queue::connect(&redis, &format!("unseen-test-{}", Uuid::new_v4()))
        .await
        .expect("Redis must be running");
    (
        AppState {
            pool,
            queue: queue.clone(),
            demo,
            web,
            cases: CaseSettings::default(),
            auth: AuthSettings::random(),
            complaint_key: ComplaintKey::generate(),
        },
        queue,
    )
}

async fn call(app: &Router, mut req: Request<Body>) -> (StatusCode, Value) {
    // The rate limiter needs to know the caller's IP; pretend we're localhost.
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

fn withdraw(case_id: &str, key: &str) -> Request<Body> {
    Request::delete(format!("/api/hashes/{case_id}"))
        .header("x-secret-key", key)
        .body(Body::empty())
        .unwrap()
}

/// A random hash, so tests never collide with each other or old data.
fn random_hash() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn health_checks_database_and_redis() {
    let (app, _) = setup().await;
    let (status, body) = call(&app, Request::get("/health").body(Body::empty()).unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "status": "ok", "database": "ok", "redis": "ok" })
    );
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn submitting_a_hash_queues_a_hash_added_job() {
    let (app, queue) = setup().await;
    let hash = random_hash();

    let (status, body) = call(
        &app,
        post("/api/hashes", json!({ "hash": hash.to_uppercase() })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let job = queue.pop().await.unwrap().expect("a job was queued");
    assert_eq!(job.payload.event, Event::HashAdded);
    assert_eq!(job.payload.case_id.to_string(), body["case_id"]);
    assert_eq!(
        job.payload.hash, hash,
        "the queued hash is the normalised (lowercase) one"
    );
    assert_eq!(job.attempt, 0);
    assert_eq!(queue.pop().await.unwrap(), None, "exactly one job");
    queue.clear().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn withdrawing_queues_a_hash_removed_job() {
    let (app, queue) = setup().await;
    let hash = random_hash();
    let (_, created) = call(&app, post("/api/hashes", json!({ "hash": hash }))).await;
    let case_id = created["case_id"].as_str().unwrap();
    queue.pop().await.unwrap(); // the "added" job

    let (status, _) = call(
        &app,
        withdraw(case_id, created["secret_key"].as_str().unwrap()),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let job = queue.pop().await.unwrap().expect("a job was queued");
    assert_eq!(job.payload.event, Event::HashRemoved);
    assert_eq!(job.payload.case_id.to_string(), case_id);
    assert_eq!(
        job.payload.hash, hash,
        "the platform needs to know which hash to unblock"
    );
    queue.clear().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn failed_requests_queue_nothing() {
    let (app, queue) = setup().await;

    // Invalid hash.
    let (status, _) = call(&app, post("/api/hashes", json!({ "hash": "xyz" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Wrong secret key.
    let (_, created) = call(&app, post("/api/hashes", json!({ "hash": random_hash() }))).await;
    queue.pop().await.unwrap();
    let (status, _) = call(
        &app,
        withdraw(created["case_id"].as_str().unwrap(), "wrong"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Unknown case.
    let (status, _) = call(&app, withdraw(&Uuid::new_v4().to_string(), "x")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    assert_eq!(
        queue.sizes().await.unwrap(),
        QueueSizes {
            pending: 0,
            retry: 0,
            dead: 0
        }
    );
    queue.clear().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn search_still_finds_near_duplicates() {
    let (app, queue) = setup().await;
    let hash = random_hash();
    let (_, created) = call(&app, post("/api/hashes", json!({ "hash": hash }))).await;

    // Flip the lowest bit of the last hex digit: 1 bit away.
    let last = u8::from_str_radix(&hash[63..], 16).unwrap() ^ 1;
    let near = format!("{}{:x}", &hash[..63], last);
    let (status, body) = call(
        &app,
        post(
            "/api/hashes/search",
            json!({ "hash": near, "max_distance": 0 }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["matched"], false,
        "max_distance 0 needs an exact match"
    );

    let (_, body) = call(&app, post("/api/hashes/search", json!({ "hash": near }))).await;
    let hit = body["matches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["case_id"] == created["case_id"]);
    assert_eq!(hit.expect("found")["distance"], 1);
    queue.clear().await.unwrap();
}

fn get(path: &str) -> Request<Body> {
    Request::get(path).body(Body::empty()).unwrap()
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn delivery_history_starts_with_queued() {
    let (app, queue) = setup().await;
    let (_, created) = call(&app, post("/api/hashes", json!({ "hash": random_hash() }))).await;
    let case_id = created["case_id"].as_str().unwrap();

    let (status, body) = call(&app, get(&format!("/api/hashes/{case_id}/deliveries"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["case_id"], case_id);
    let list = body["deliveries"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["event"], "hash.added");
    assert_eq!(
        list[0]["stage"],
        serde_json::to_value(Stage::Queued).unwrap()
    );

    // An unknown case simply has no history.
    let (status, body) = call(
        &app,
        get(&format!("/api/hashes/{}/deliveries", Uuid::new_v4())),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["deliveries"], json!([]));
    queue.clear().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn active_hashes_need_the_internal_token() {
    let (app, queue) = setup().await;
    let hash = random_hash();
    let (_, created) = call(&app, post("/api/hashes", json!({ "hash": hash }))).await;
    let case_id = created["case_id"].as_str().unwrap();

    let with_token = |token: &str| {
        Request::get("/internal/active-hashes")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    };
    let (status, _) = call(&app, get("/internal/active-hashes")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no token");
    let (status, _) = call(&app, with_token("wrong")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "wrong token");

    let (status, body) = call(&app, with_token(TEST_TOKEN)).await;
    assert_eq!(status, StatusCode::OK);
    let mine = body
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["case_id"] == case_id);
    assert_eq!(mine.expect("listed")["hash"], hash);

    // Withdrawn cases are no longer listed.
    call(
        &app,
        withdraw(case_id, created["secret_key"].as_str().unwrap()),
    )
    .await;
    let (_, body) = call(&app, with_token(TEST_TOKEN)).await;
    assert!(
        !body
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["case_id"] == case_id)
    );
    queue.clear().await.unwrap();
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn active_hashes_are_off_without_a_configured_token() {
    let (app, _) = setup_with(DemoLinks::default()).await;
    let req = Request::get("/internal/active-hashes")
        .header("authorization", "Bearer ")
        .body(Body::empty())
        .unwrap();
    let (status, _) = call(&app, req).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn upload_check_is_passed_to_the_platform() {
    // Without a platform configured, the demo endpoint says so.
    let (app, _) = setup().await;
    let (status, body) = call(
        &app,
        post(
            "/api/demo/upload-check",
            json!({ "hashes": [random_hash()] }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(body["error"].as_str().unwrap().contains("PLATFORM_URL"));

    // With a real mock platform running on a free port.
    let platform = mock_platform::app(mock_platform::Config {
        secret: b"unused".to_vec(),
        failure_rate: 0.0,
        tolerance_secs: 300,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, platform).await.unwrap() });

    let (app, _) = setup_with(DemoLinks {
        platform_url: Some(format!("http://{addr}")),
        ..DemoLinks::from_env()
    })
    .await;
    let (status, body) = call(
        &app,
        post(
            "/api/demo/upload-check",
            json!({ "hashes": [random_hash(), random_hash()] }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let results = body["results"].as_array().unwrap();
    assert_eq!(results.len(), 2, "one answer per hash, in order");
    assert!(
        results.iter().all(|r| r["blocked"] == false),
        "nothing is blocked on a fresh platform"
    );

    // Bad input is refused before anything is sent.
    for bad in [
        json!({ "hashes": ["nope"] }),
        json!({ "hashes": [] }),
        json!({ "hashes": vec![random_hash(); 11] }),
    ] {
        let (status, _) = call(&app, post("/api/demo/upload-check", bad)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn cors_only_allows_the_listed_website() {
    let web = WebSettings {
        allowed_origins: vec!["https://unseen.example".parse().unwrap()],
        behind_proxy: false,
    };
    let (state, _) = state_with(DemoLinks::default(), web).await;
    let app = app(state);
    let preflight = |origin: &str| {
        Request::options("/api/hashes")
            .header("origin", origin)
            .header("access-control-request-method", "POST")
            .header("access-control-request-headers", "content-type")
            .body(Body::empty())
            .unwrap()
    };
    let allowed = app
        .clone()
        .oneshot(preflight("https://unseen.example"))
        .await
        .unwrap();
    assert_eq!(
        allowed
            .headers()
            .get("access-control-allow-origin")
            .unwrap(),
        "https://unseen.example"
    );
    let other = app
        .oneshot(preflight("https://evil.example"))
        .await
        .unwrap();
    assert!(other.headers().get("access-control-allow-origin").is_none());
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn behind_a_proxy_each_visitor_gets_their_own_rate_limit() {
    let web = WebSettings {
        allowed_origins: vec![],
        behind_proxy: true,
    };
    let (state, _) = state_with(DemoLinks::default(), web).await;
    let app = app(state);
    let search = |ip: &str| {
        let mut req = post("/api/hashes/search", json!({ "hash": random_hash() }));
        req.headers_mut()
            .insert("x-forwarded-for", ip.parse().unwrap());
        req
    };
    // Visitor A uses up their burst of 10...
    let mut last = StatusCode::OK;
    for _ in 0..12 {
        last = call(&app, search("203.0.113.1")).await.0;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    // ...but visitor B, behind the same proxy, is not affected.
    assert_eq!(call(&app, search("203.0.113.2")).await.0, StatusCode::OK);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn old_cases_expire_and_are_unblocked() {
    let (state, queue) = state_with(DemoLinks::default(), WebSettings::default()).await;
    let pool = state.pool.clone();
    let router = app(state.clone());
    let hash = random_hash();
    let (_, created) = call(&router, post("/api/hashes", json!({ "hash": hash }))).await;
    let case_id: Uuid = created["case_id"].as_str().unwrap().parse().unwrap();
    queue.pop().await.unwrap(); // the "added" job

    // Pretend this case was made in the year 2000, and expire everything before 2001,
    // so the test never touches anyone's real data.
    sqlx::query("UPDATE cases SET created_at = '2000-01-01T00:00:00Z' WHERE id = $1")
        .bind(case_id)
        .execute(&pool)
        .await
        .unwrap();
    let cutoff = "2001-01-01T00:00:00Z".parse().unwrap();
    assert_eq!(expire_cases_before(&state, cutoff).await.unwrap(), 1);

    let job = queue
        .pop()
        .await
        .unwrap()
        .expect("an unblock job was queued");
    assert_eq!(job.payload.event, Event::HashRemoved);
    assert_eq!(job.payload.case_id, case_id);
    assert_eq!(job.payload.hash, hash);
    assert_eq!(
        expire_cases_before(&state, cutoff).await.unwrap(),
        0,
        "already expired"
    );
    let status: String = sqlx::query_scalar("SELECT status::text FROM cases WHERE id = $1")
        .bind(case_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "expired", "the case is kept, marked expired");
    queue.clear().await.unwrap();
}

// ---------- Milestone 2: rate limit headers, body cap, error codes, OpenAPI ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn answers_carry_rate_limit_headers_and_429_says_when_to_retry() {
    let (app, _) = setup().await;
    let search = || {
        let mut req = post("/api/hashes/search", json!({ "hash": random_hash() }));
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([198, 51, 100, 7], 5555))));
        req
    };
    let first = app.clone().oneshot(search()).await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(first.headers()["x-ratelimit-limit"], "10");
    assert_eq!(first.headers()["x-ratelimit-remaining"], "9");
    assert!(first.headers().contains_key("x-ratelimit-reset"));

    let mut last = first;
    for _ in 0..10 {
        last = app.clone().oneshot(search()).await.unwrap();
    }
    assert_eq!(last.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(last.headers()["retry-after"], "1");
    assert_eq!(last.headers()["x-ratelimit-remaining"], "0");
    let body: Value =
        serde_json::from_slice(&last.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["code"], "rate_limited");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn bodies_over_32_kib_are_refused_with_413() {
    let (app, queue) = setup().await;
    // Valid JSON, just too big: a hash plus 40 KiB of padding.
    let big = json!({ "hash": random_hash(), "padding": "x".repeat(40 * 1024) });
    let (status, body) = call(&app, post("/api/hashes", big)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["code"], "payload_too_large");
    assert!(body["error"].as_str().unwrap().contains("32 KiB"));
    assert_eq!(
        queue.sizes().await.unwrap(),
        QueueSizes {
            pending: 0,
            retry: 0,
            dead: 0
        }
    );

    // Just under the cap is still read (and then refused for its content, not its size).
    let fits = json!({ "hash": "nope", "padding": "x".repeat(30 * 1024) });
    let (status, body) = call(&app, post("/api/hashes", fits)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "bad_request");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn every_error_has_a_code_next_to_the_message() {
    let (app, _) = setup().await;
    let raw = |content_type: &str, body: &str| {
        Request::post("/api/hashes")
            .header("content-type", content_type)
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let cases = [
        (raw("application/json", "{not json"), 400, "invalid_json"),
        (
            raw("application/json", r#"{"hsh":"x"}"#),
            422,
            "invalid_body",
        ),
        (
            raw("text/plain", r#"{"hash":"x"}"#),
            415,
            "unsupported_media_type",
        ),
        (
            post("/api/hashes", json!({ "hash": "zz" })),
            400,
            "bad_request",
        ),
        (withdraw("not-a-uuid", "k"), 400, "invalid_path"),
        (withdraw(&Uuid::new_v4().to_string(), "k"), 404, "not_found"),
        (get("/api/no-such-thing"), 404, "not_found"),
    ];
    for (req, status, code) in cases {
        let (got, body) = call(&app, req).await;
        assert_eq!(got.as_u16(), status, "{body}");
        assert_eq!(body["code"], code, "{body}");
        assert!(body["error"].is_string(), "{body}");
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn the_openapi_document_is_served_and_matches_docs() {
    let (app, _) = setup().await;
    let (status, served) = call(&app, get("/api/openapi.json")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(served["openapi"], "3.1.0");
    let generated: Value = serde_json::from_str(&unseen_api::openapi::spec_json()).unwrap();
    assert_eq!(served, generated);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis: docker compose up -d, then cargo test -- --ignored"]
async fn browsers_may_read_the_rate_limit_headers() {
    let web = WebSettings {
        allowed_origins: vec!["https://unseen.example".parse().unwrap()],
        behind_proxy: false,
    };
    let (state, _) = state_with(DemoLinks::default(), web).await;
    let app = app(state);
    let mut req = post("/api/hashes/search", json!({ "hash": random_hash() }));
    req.headers_mut()
        .insert("origin", "https://unseen.example".parse().unwrap());
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5555))));
    let res = app.oneshot(req).await.unwrap();
    let exposed = res.headers()["access-control-expose-headers"]
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    for name in [
        "retry-after",
        "x-ratelimit-limit",
        "x-ratelimit-remaining",
        "x-ratelimit-reset",
    ] {
        assert!(exposed.contains(name), "{name} not in {exposed}");
    }
}
