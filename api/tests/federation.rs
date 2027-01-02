//! Phase 4, milestone 3: multi-partner federation, internal endpoints, callbacks, SSRF,
//! circuit breakers, reviewer partner health, victim status, and retention cleanup.

mod support;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode},
    routing::post,
};
use chrono::{TimeDelta, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::random_hash;
use tokio::net::TcpListener;
use tower::ServiceExt;
use unseen_api::{
    AppState, AuthSettings, CaseSettings, DemoLinks, WebSettings, app,
    crypto::{ComplaintKey, Purpose},
    outbox, retention,
    reviewer::{self, ReviewerRole},
    session,
};
use unseen_common::{
    job::Event,
    queue::Queue,
    signing::{IDEMPOTENCY_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, sign},
    ssrf::SsrfPolicy,
};
use unseen_worker::{FederationConfig, FederationWorker, Outcome, deliver_ssrf_safe};
use uuid::Uuid;

const INTERNAL_TOKEN: &str = "test-internal-federation-token";
const SECRET_A: &str = "partner-a-signing-secret-0123456789";
const SECRET_B: &str = "partner-b-signing-secret-9876543210";

async fn state_with_token(token: Option<&str>) -> (support::OwnDb, AppState, Router) {
    let db = support::OwnDb::new().await;
    let pool = db.pool.clone();
    let queue = Queue::connect(
        &support::redis_url(),
        &format!("unseen-test-{}", Uuid::new_v4()),
    )
    .await
    .expect("Redis must be running");
    let state = AppState {
        pool,
        queue,
        demo: DemoLinks {
            internal_token: token.map(Into::into),
            ..Default::default()
        },
        web: WebSettings::default(),
        cases: CaseSettings::default(),
        auth: AuthSettings::random(),
        complaint_key: ComplaintKey::generate(),
    };
    let router = app(state.clone());
    (db, state, router)
}

async fn call(app: &Router, mut req: Request<Body>) -> (StatusCode, Value) {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let ip = [10, 2, (n >> 8) as u8, n as u8];
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((ip, 5555))));
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

fn req(method: &str, path: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    match body {
        Some(bytes) => b
            .header("content-type", "application/json")
            .body(Body::from(bytes.to_vec()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    }
}

async fn insert_partner(
    state: &AppState,
    slug: &str,
    display_name: &str,
    url: &str,
    is_sandbox: bool,
    secret: &str,
) -> Uuid {
    let id = Uuid::new_v4();
    let sealed = state
        .complaint_key
        .seal(Purpose::PartnerSecret, id, secret.as_bytes())
        .unwrap();
    sqlx::query(
        r#"
        INSERT INTO partners
            (id, slug, display_name, webhook_url, is_sandbox, enabled,
             signing_secret_enc, signing_secret_nonce, signing_secret_key_version)
        VALUES ($1, $2, $3, $4, $5, TRUE, $6, $7, $8)
        "#,
    )
    .bind(id)
    .bind(slug)
    .bind(display_name)
    .bind(url)
    .bind(is_sandbox)
    .bind(&sealed.ciphertext)
    .bind(&sealed.nonce)
    .bind(sealed.key_version)
    .execute(&state.pool)
    .await
    .unwrap();
    id
}

async fn insert_reviewer(state: &AppState, role: ReviewerRole) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let username = format!("{}.{}", role.as_str(), &id.simple().to_string()[..8]);
    sqlx::query(
        r#"
        INSERT INTO reviewers (id, username, display_name, role, password_hash)
        VALUES ($1, $2, 'Test Reviewer', $3, 'unused')
        "#,
    )
    .bind(id)
    .bind(&username)
    .bind(role.as_str())
    .execute(&state.pool)
    .await
    .unwrap();
    let token = reviewer::sign(
        &state.auth.reviewer_jwt_key,
        &reviewer::new_claims(id, &username, role, 1, Utc::now().timestamp()),
    );
    (id, token)
}

async fn serve_router(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

async fn create_approved_intake(state: &AppState, router: &Router) -> (Uuid, String, String) {
    let hash = random_hash();
    let body = json!({
        "attestation": {
            "version": "2027-01-v1",
            "is_depicted_or_authorized": true,
            "is_over_18_when_taken": true,
            "content_is_intimate": true,
            "shared_without_consent": true,
            "active_threat": false,
            "good_faith": true,
        },
        "hashes": [hash],
    });
    let (status, created) = call(
        router,
        req("POST", "/api/cases", &[], Some(body.to_string().as_bytes())),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let case_id: Uuid = created["case_id"].as_str().unwrap().parse().unwrap();
    let case_number = created["case_number"].as_str().unwrap().to_string();
    let victim_token =
        session::issue(&state.auth.case_jwt_key, case_id, 0, Utc::now().timestamp()).token;
    let bearer = format!("Bearer {victim_token}");
    let (status, _) = call(
        router,
        req(
            "POST",
            "/api/cases/me/submit",
            &[("authorization", &bearer)],
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, rev_token) = insert_reviewer(state, ReviewerRole::Reviewer).await;
    let rev_bearer = format!("Bearer {rev_token}");
    let (status, _) = call(
        router,
        req(
            "POST",
            &format!("/api/review/cases/{case_number}/decision"),
            &[("authorization", &rev_bearer)],
            Some(json!({ "decision": "approve" }).to_string().as_bytes()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    (case_id, case_number, victim_token)
}

async fn count_deliveries(pool: &PgPool, partner_id: Uuid, case_id: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM partner_deliveries WHERE partner_id = $1 AND case_id = $2",
    )
    .bind(partner_id)
    .bind(case_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

// ---------- tests ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn internal_endpoints_stay_disabled_without_internal_token() {
    let (_db, state, router) = state_with_token(None).await;
    let partner_id = insert_partner(
        &state,
        "alpha",
        "Alpha",
        "https://example.com/hook",
        false,
        SECRET_A,
    )
    .await;
    for (method, path, body) in [
        ("GET", "/internal/partners".to_string(), None),
        (
            "GET",
            format!("/internal/partners/{partner_id}/delivery-config"),
            None,
        ),
        (
            "POST",
            format!("/internal/deliveries/{}/status", Uuid::new_v4()),
            Some(json!({ "state": "dispatched", "attempt": 1 }).to_string()),
        ),
    ] {
        let (status, _) = call(
            &router,
            req(
                method,
                &path,
                &[("authorization", "Bearer anything")],
                body.as_deref().map(str::as_bytes),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn fanout_routes_sandbox_vs_prod_and_isolates_failing_partner() {
    let (_db, state, router) = state_with_token(Some(INTERNAL_TOKEN)).await;
    let api_base = serve_router(router.clone()).await;

    let fail_platform = Router::new().route(
        "/hook",
        post(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
    );
    let fail_url = format!("{}/hook", serve_router(fail_platform).await);

    let ok_platform = mock_platform::app(mock_platform::Config {
        secret: SECRET_B.as_bytes().to_vec(),
        failure_rate: 0.0,
        tolerance_secs: 300,
    });
    let ok_base = serve_router(ok_platform).await;
    let ok_url = format!("{ok_base}/webhooks/unseen");

    let sandbox_p = insert_partner(&state, "sandbox-p", "Sandbox P", &ok_url, true, SECRET_B).await;
    let failing_p =
        insert_partner(&state, "failing-p", "Failing P", &fail_url, false, SECRET_A).await;
    let healthy_p =
        insert_partner(&state, "healthy-p", "Healthy P", &ok_url, false, SECRET_B).await;

    // 1. Sandbox case routes only to sandbox partner.
    let (status, sb) = call(
        &router,
        req(
            "POST",
            "/api/hashes",
            &[],
            Some(json!({ "hash": random_hash() }).to_string().as_bytes()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let sb_id: Uuid = sb["case_id"].as_str().unwrap().parse().unwrap();

    // 2. Approved real case routes only to non-sandbox partners.
    let (real_id, _, victim_token) = create_approved_intake(&state, &router).await;
    outbox::dispatch_pending(&state.pool, &state.queue)
        .await
        .unwrap();

    assert_eq!(count_deliveries(&state.pool, sandbox_p, sb_id).await, 1);
    assert_eq!(count_deliveries(&state.pool, failing_p, sb_id).await, 0);
    assert_eq!(count_deliveries(&state.pool, healthy_p, sb_id).await, 0);

    assert_eq!(count_deliveries(&state.pool, sandbox_p, real_id).await, 0);
    assert_eq!(count_deliveries(&state.pool, failing_p, real_id).await, 1);
    assert_eq!(count_deliveries(&state.pool, healthy_p, real_id).await, 1);

    // Run federation worker: failing partner trips circuit breaker (threshold=1), healthy succeeds.
    let mut worker = FederationWorker::new(
        state.queue.clone(),
        FederationConfig {
            api_internal_url: api_base,
            internal_token: INTERNAL_TOKEN.into(),
            max_attempts: 3,
            base_delay: Duration::from_millis(10),
            max_delay: Duration::from_millis(50),
            request_timeout: Duration::from_secs(5),
            idle_wait: Duration::from_millis(10),
            lease_duration: Duration::from_secs(10),
            reap_interval: Duration::from_secs(5),
            circuit_threshold: 1,
            circuit_cooldown: Duration::from_secs(60),
            config_ttl: Duration::from_secs(60),
            partner_poll_interval: Duration::from_secs(60),
            ssrf_policy: SsrfPolicy {
                allow_internal_hosts: vec!["127.0.0.1".into()],
                allow_insecure_urls: false,
            },
        },
    );
    worker.refresh_partners().await.unwrap();
    assert!(worker.tick_partner(failing_p).await.unwrap());
    assert!(worker.tick_partner(healthy_p).await.unwrap());

    assert_eq!(
        worker.breaker_state(failing_p),
        Some(unseen_worker::CircuitState::Open)
    );
    assert_eq!(
        worker.breaker_state(healthy_p),
        Some(unseen_worker::CircuitState::Closed)
    );

    // Victim /api/cases/me/status reports truthful per-partner states without URLs.
    let (status, st) = call(
        &router,
        req(
            "GET",
            "/api/cases/me/status",
            &[("authorization", &format!("Bearer {victim_token}"))],
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{st}");
    let text = st.to_string();
    assert!(!text.contains("127.0.0.1"), "internal URL must never leak");
    assert!(!text.contains(SECRET_A) && !text.contains(SECRET_B));
    let partners = st["partners"].as_array().unwrap();
    assert_eq!(partners.len(), 2);
    let state_of = |name: &str| {
        partners.iter().find(|p| p["partner_name"] == name).unwrap()["state"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(state_of("Failing P"), "failed");
    assert_eq!(state_of("Healthy P"), "sent");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn partner_callback_verifies_hmac_replay_idempotency_and_monotonic_order() {
    let (_db, state, router) = state_with_token(Some(INTERNAL_TOKEN)).await;
    let p_id = insert_partner(
        &state,
        "alpha",
        "Alpha Net",
        "https://example.com/hook",
        false,
        SECRET_A,
    )
    .await;
    let (case_id, _, victim_token) = create_approved_intake(&state, &router).await;
    outbox::dispatch_pending(&state.pool, &state.queue)
        .await
        .unwrap();
    let event_id: Uuid = sqlx::query_scalar(
        "SELECT event_id FROM partner_deliveries WHERE partner_id = $1 AND case_id = $2",
    )
    .bind(p_id)
    .bind(case_id)
    .fetch_one(&state.pool)
    .await
    .unwrap();

    let send_cb = |secret: &str, ts: i64, status_name: &str| {
        let body = json!({
            "event_id": event_id,
            "status": status_name,
            "occurred_at": Utc::now(),
        })
        .to_string();
        let sig = sign(secret.as_bytes(), ts, body.as_bytes());
        let ts_s = ts.to_string();
        let idem = Uuid::new_v4().to_string();
        let r = router.clone();
        async move {
            call(
                &r,
                req(
                    "POST",
                    "/api/partners/alpha/callbacks",
                    &[
                        (SIGNATURE_HEADER, &sig),
                        (TIMESTAMP_HEADER, &ts_s),
                        (IDEMPOTENCY_HEADER, &idem),
                    ],
                    Some(body.as_bytes()),
                ),
            )
            .await
        }
    };

    let now = Utc::now().timestamp();
    // Bad secret -> 401.
    let (s, _) = send_cb("wrong-secret-0000", now, "acknowledged").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // Expired timestamp -> 401.
    let (s, _) = send_cb(SECRET_A, now - 600, "acknowledged").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // Valid monotonic progression: acknowledged -> matched -> removed.
    let (s, b) = send_cb(SECRET_A, now, "acknowledged").await;
    assert_eq!((s, b["status"].as_str()), (StatusCode::OK, Some("ok")));
    assert_eq!(b["outcome"], "received");

    let (s, b) = send_cb(SECRET_A, now, "matched").await;
    assert_eq!((s, b["status"].as_str()), (StatusCode::OK, Some("ok")));
    assert_eq!(b["outcome"], "matched");

    let (s, b) = send_cb(SECRET_A, now, "removed").await;
    assert_eq!((s, b["status"].as_str()), (StatusCode::OK, Some("ok")));
    assert_eq!(b["outcome"], "removed");

    // Late lower-rank callbacks cannot downgrade `removed`.
    for stale in ["acknowledged", "matched", "no_match", "removed"] {
        let (s, b) = send_cb(SECRET_A, now, stale).await;
        assert_eq!(
            (s, b["status"].as_str(), b["outcome"].as_str()),
            (StatusCode::OK, Some("duplicate"), Some("removed"))
        );
    }

    // Victim status shows `removed`.
    let (_, st) = call(
        &router,
        req(
            "GET",
            "/api/cases/me/status",
            &[("authorization", &format!("Bearer {victim_token}"))],
            None,
        ),
    )
    .await;
    assert_eq!(st["partners"][0]["state"], "removed");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn reviewer_partners_endpoint_enforces_rbac_and_hides_secrets() {
    let (_db, state, router) = state_with_token(Some(INTERNAL_TOKEN)).await;
    insert_partner(
        &state,
        "beta",
        "Beta Net",
        "https://partner.example.org/secret-path",
        false,
        SECRET_A,
    )
    .await;

    let (_, rev_tok) = insert_reviewer(&state, ReviewerRole::Reviewer).await;
    let (_, aud_tok) = insert_reviewer(&state, ReviewerRole::Auditor).await;
    let (_, sen_tok) = insert_reviewer(&state, ReviewerRole::SeniorReviewer).await;

    let (s, _) = call(
        &router,
        req(
            "GET",
            "/api/review/partners",
            &[("authorization", &format!("Bearer {rev_tok}"))],
            None,
        ),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    for tok in [aud_tok, sen_tok] {
        let (s, body) = call(
            &router,
            req(
                "GET",
                "/api/review/partners",
                &[("authorization", &format!("Bearer {tok}"))],
                None,
            ),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let raw = body.to_string();
        assert!(raw.contains("beta"));
        assert!(!raw.contains(SECRET_A));
        assert!(!raw.contains("secret-path"));
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn retention_purge_cleans_partner_deliveries_safely() {
    let (_db, state, router) = state_with_token(Some(INTERNAL_TOKEN)).await;
    let p_id = insert_partner(
        &state,
        "alpha",
        "Alpha Net",
        "https://example.com/hook",
        false,
        SECRET_A,
    )
    .await;
    let (case_id, _, victim_token) = create_approved_intake(&state, &router).await;
    outbox::dispatch_pending(&state.pool, &state.queue)
        .await
        .unwrap();

    // Withdraw the approved case (creates an unsent hash.removed outbox event).
    let (status, _) = call(
        &router,
        req(
            "POST",
            "/api/cases/me/withdraw",
            &[("authorization", &format!("Bearer {victim_token}"))],
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Insert a matching partner_deliveries row for the unsent hash.removed event to verify it's kept.
    let unsent_event_id: Uuid = sqlx::query_scalar(
        "SELECT event_id FROM outbox_events WHERE case_id = $1 AND dispatched_at IS NULL",
    )
    .bind(case_id)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    sqlx::query(
        r#"
        INSERT INTO partner_deliveries (id, case_id, partner_id, event_id, event_type, event_version, state)
        VALUES ($1, $2, $3, $4, 'hash.removed', 2, 'pending')
        "#,
    )
    .bind(Uuid::new_v4())
    .bind(case_id)
    .bind(p_id)
    .bind(unsent_event_id)
    .execute(&state.pool)
    .await
    .unwrap();

    // Age case past 30 days and purge.
    sqlx::query("UPDATE cases SET status_changed_at = $2 WHERE id = $1")
        .bind(case_id)
        .bind(Utc::now() - TimeDelta::days(31))
        .execute(&state.pool)
        .await
        .unwrap();
    retention::purge(&state.pool, Utc::now()).await.unwrap();

    // Dispatched hash.added delivery was deleted; unsent hash.removed delivery was preserved!
    let remaining: Vec<String> = sqlx::query_scalar(
        "SELECT event_type FROM partner_deliveries WHERE case_id = $1 ORDER BY event_version",
    )
    .bind(case_id)
    .fetch_all(&state.pool)
    .await
    .unwrap();
    assert_eq!(remaining, vec!["hash.removed"]);
}

#[tokio::test]
async fn worker_ssrf_blocks_metadata_loopback_and_redirects() {
    let payload =
        unseen_common::job::Job::new(Event::HashAdded, Uuid::new_v4(), random_hash()).payload;
    let strict = SsrfPolicy::default();

    for url in [
        "https://169.254.169.254/latest/meta-data",
        "https://127.0.0.1:9000/hook",
        "http://example.com/hook",
        "https://[fc00::1]/hook",
    ] {
        let (outcome, _) =
            deliver_ssrf_safe(url, b"secret", Duration::from_secs(2), &strict, &payload).await;
        assert!(matches!(outcome, Outcome::Fail(_)), "{url}: {outcome:?}");
    }

    // Redirect responses must be refused instead of followed.
    let redir = Router::new().route(
        "/r",
        post(|| async {
            (
                StatusCode::FOUND,
                [("location", "http://169.254.169.254/latest/meta-data")],
            )
        }),
    );
    let url = format!("{}/r", serve_router(redir).await);
    let allow_local = SsrfPolicy {
        allow_internal_hosts: vec!["127.0.0.1".into()],
        allow_insecure_urls: false,
    };
    let (outcome, _) = deliver_ssrf_safe(
        &url,
        b"secret",
        Duration::from_secs(2),
        &allow_local,
        &payload,
    )
    .await;
    assert!(
        matches!(outcome, Outcome::Fail(ref msg) if msg.contains("redirect")),
        "{outcome:?}"
    );
}
