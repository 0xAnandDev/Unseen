//! Milestone 5: reviewer sessions, the review queue, decisions and their webhooks.
//! Needs Postgres and Redis, like `tests/cases.rs`.

mod support;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode, header},
};
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{events, random_hash};
use tokio::net::TcpListener;
use tower::ServiceExt;
use unseen_api::{
    AppState, AuthSettings, CaseSettings, DemoLinks, WebSettings, app, audit,
    crypto::{ComplaintKey, Purpose},
    reviewer::{self, ReviewerJwtKey, ReviewerRole, SCOPE_READ},
    session,
};
use unseen_common::{job::Event, queue::Queue};
use uuid::Uuid;

/// Only for these tests.
const TEST_PASSWORD: &str = "correct-horse-battery-staple";
const QUEUE: &str = "/api/review/cases";
const AUDIT: &str = "/api/review/audit";

async fn state_with(demo: DemoLinks) -> AppState {
    let pool = support::shared_pool(4).await;
    let queue = Queue::connect(
        &support::redis_url(),
        &format!("unseen-test-{}", Uuid::new_v4()),
    )
    .await
    .expect("Redis must be running");
    AppState {
        pool,
        queue,
        demo,
        web: WebSettings::default(),
        cases: CaseSettings {
            audit_ip_key: Some(b"test-audit-key".to_vec()),
            ..Default::default()
        },
        auth: AuthSettings::random(),
        complaint_key: ComplaintKey::generate(),
    }
}

/// Insert a reviewer row (unique username per test unless specified) and return `(id, username)`.
async fn create_reviewer(
    state: &AppState,
    prefix: &str,
    role: ReviewerRole,
    totp_secret: Option<&[u8]>,
) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let username = format!("{prefix}.{}", &id.simple().to_string()[..10]);
    let hash = reviewer::hash_password(TEST_PASSWORD).unwrap();
    let sealed = totp_secret.map(|raw| {
        state
            .complaint_key
            .seal(Purpose::ReviewerTotp, id, raw)
            .unwrap()
    });
    sqlx::query(
        r#"
        INSERT INTO reviewers
            (id, username, display_name, role, password_hash,
             totp_secret_enc, totp_nonce, totp_key_version, totp_enabled)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        "#,
    )
    .bind(id)
    .bind(&username)
    .bind(format!("Reviewer {username}"))
    .bind(role.as_str())
    .bind(hash)
    .bind(sealed.as_ref().map(|s| s.ciphertext.as_slice()))
    .bind(sealed.as_ref().map(|s| s.nonce.as_slice()))
    .bind(sealed.as_ref().map(|s| s.key_version))
    .bind(totp_secret.is_some())
    .execute(&state.pool)
    .await
    .unwrap();
    (id, username)
}

async fn setup() -> (AppState, Router) {
    let state = state_with(DemoLinks::default()).await;
    (state.clone(), app(state))
}

/// Send a request from a new address each time, so rate limits stay out of the way.
async fn call(app: &Router, mut req: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let ip = [10, (n >> 16) as u8, (n >> 8) as u8, n as u8];
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((ip, 5555))));
    let res = app.clone().oneshot(req).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, body)
}

fn request(method: &str, path: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    match body {
        Some(b) => req
            .header("content-type", "application/json")
            .body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap()
}

async fn sign_in(
    app: &Router,
    username: &str,
    password: &str,
    totp_code: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    let body = json!({
        "username": username,
        "password": password,
        "totp_code": totp_code,
    });
    call(
        app,
        request("POST", "/api/auth/reviewer-session", None, Some(body)),
    )
    .await
}

async fn reviewer_as(
    state: &AppState,
    app: &Router,
    prefix: &str,
    role: ReviewerRole,
) -> (Uuid, String, String) {
    let (id, username) = create_reviewer(state, prefix, role, None).await;
    let (status, _, body) = sign_in(app, &username, TEST_PASSWORD, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let token = body["access_token"].as_str().unwrap().to_string();
    (id, username, token)
}

async fn reviewer(state: &AppState, app: &Router, prefix: &str) -> (Uuid, String, String) {
    reviewer_as(state, app, prefix, ReviewerRole::Reviewer).await
}

async fn get(app: &Router, token: &str, path: &str) -> (StatusCode, HeaderMap, Value) {
    call(app, request("GET", path, Some(token), None)).await
}

async fn decide(app: &Router, token: &str, number: &str, body: Value) -> (StatusCode, Value) {
    let path = format!("{QUEUE}/{number}/decision");
    let (status, _, body) = call(app, request("POST", &path, Some(token), Some(body))).await;
    (status, body)
}

fn approve() -> Value {
    json!({ "decision": "approve" })
}

fn reject() -> Value {
    json!({ "decision": "reject", "reason": "the fingerprints are of a public logo" })
}

struct Case {
    id: Uuid,
    number: String,
    pin: String,
    /// The victim's session token.
    token: String,
    hashes: Vec<String>,
}

/// An intake case that is still `submitted` (`active_threat: false` unless set otherwise).
async fn open_case_with_threat(app: &Router, hash_count: usize, active_threat: bool) -> Case {
    let hashes: Vec<String> = (0..hash_count).map(|_| random_hash()).collect();
    let body = json!({
        "attestation": {
            "version": "2027-01-v1",
            "is_depicted_or_authorized": true,
            "is_over_18_when_taken": true,
            "content_is_intimate": true,
            "shared_without_consent": true,
            "active_threat": active_threat,
            "good_faith": true,
        },
        "hashes": hashes,
    });
    let (status, _, c) = call(app, request("POST", "/api/cases", None, Some(body))).await;
    assert_eq!(status, StatusCode::CREATED, "{c}");
    let text = |k: &str| c[k].as_str().unwrap().to_string();
    let (number, pin) = (text("case_number"), text("recovery_pin"));
    let body = json!({ "case_number": number, "recovery_pin": pin });
    let (_, _, s) = call(
        app,
        request("POST", "/api/auth/case-session", None, Some(body)),
    )
    .await;
    Case {
        id: text("case_id").parse().unwrap(),
        number,
        pin,
        token: s["access_token"].as_str().unwrap().to_string(),
        hashes,
    }
}

async fn open_case(app: &Router, hash_count: usize) -> Case {
    open_case_with_threat(app, hash_count, false).await
}

async fn pending_case_with_threat(app: &Router, hash_count: usize, active_threat: bool) -> Case {
    let case = open_case_with_threat(app, hash_count, active_threat).await;
    as_victim(app, &case, "POST", "/api/cases/me/submit", None).await;
    case
}

async fn as_victim(app: &Router, case: &Case, method: &str, path: &str, body: Option<Value>) {
    let (status, _, answer) = call(app, request(method, path, Some(&case.token), body)).await;
    assert_eq!(status, StatusCode::OK, "{path}: {answer}");
}

/// An intake case waiting for review.
async fn pending_case(app: &Router, hash_count: usize) -> Case {
    let case = open_case(app, hash_count).await;
    as_victim(app, &case, "POST", "/api/cases/me/submit", None).await;
    case
}

fn complaint() -> Value {
    json!({
        "category": "sextortion",
        "sub_category": "demanded gift cards",
        "incident_at": "2026-12-20T16:00:00Z",
        "delay_reason": "DELAYWORDS",
        "location": { "state": "STATEWORDS", "district": "Mysuru", "police_station": null },
        "platforms": [{ "platform_name": "Instagram", "profile_or_post_urls": ["https://example.com/p/1"] }],
        "narrative": "He sent a धमकी 😟",
        "suspect": { "name": null, "handles": ["@SUSPECTWORDS"], "phone": null, "email": null, "notes": null },
        "anonymous": false,
    })
}

async fn status_of(pool: &PgPool, id: Uuid) -> String {
    sqlx::query_scalar("SELECT status::text FROM cases WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// (actor_type, actor_id, action, details) of a case, oldest first.
async fn audit_rows(pool: &PgPool, id: Uuid) -> Vec<(String, Option<String>, String, Value)> {
    sqlx::query_as(
        "SELECT actor_type, actor_id, action, details FROM audit_logs WHERE case_id = $1 ORDER BY id",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .unwrap()
}

fn webhooks_for(event: Event, version: i64, case: &Case) -> Vec<(Event, i64, String)> {
    let hashes = case.hashes.iter().cloned();
    hashes.map(|h| (event, version, h)).collect()
}

// ---------- sign-in ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn individual_credentials_give_a_15_minute_session() {
    let (state, router) = setup().await;
    let (id, username) = create_reviewer(&state, "asha", ReviewerRole::SeniorReviewer, None).await;
    let (status, headers, body) =
        sign_in(&router, &username.to_uppercase(), TEST_PASSWORD, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(body["token_type"], "Bearer");
    assert_eq!(body["expires_in"], 900);
    assert_eq!(body["reviewer_id"], id.to_string());
    assert_eq!(body["username"], username);
    assert_eq!(body["role"], "senior_reviewer");

    let token = body["access_token"].as_str().unwrap();
    let now = Utc::now().timestamp();
    let claims = reviewer::verify(&state.auth.reviewer_jwt_key, token, now).unwrap();
    assert_eq!(claims.aud, "unseen-reviewer");
    assert_eq!(claims.sub, id.to_string());
    assert_eq!(claims.username, username);
    assert_eq!(claims.role, ReviewerRole::SeniorReviewer);
    assert_eq!(claims.ver, 1);
    assert_eq!(
        claims.scope,
        [
            "review:read",
            "review:write",
            "review:approve_second",
            "review:audit"
        ]
    );
    assert_eq!(claims.exp - claims.iat, 900);

    let (action, details): (String, Value) =
        sqlx::query_as("SELECT action, details FROM audit_logs WHERE actor_id = $1")
            .bind(&username)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(action, "reviewer.session_started");
    assert_eq!(details["jti"], claims.jti.to_string());
    assert!(!details.to_string().contains(TEST_PASSWORD));
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn unknown_user_wrong_password_and_suspended_share_401_and_lockout_doubles() {
    let (state, router) = setup().await;
    let (id, username) = create_reviewer(&state, "lock", ReviewerRole::Reviewer, None).await;
    let (_, suspended) = create_reviewer(&state, "susp", ReviewerRole::Reviewer, None).await;
    sqlx::query(
        "UPDATE reviewers SET status = 'suspended', disabled_at = now() WHERE username = $1",
    )
    .bind(&suspended)
    .execute(&state.pool)
    .await
    .unwrap();

    for (u, p) in [
        ("nobody.exists", TEST_PASSWORD),
        (username.as_str(), "wrong-password-123"),
        (suspended.as_str(), TEST_PASSWORD),
        ("bad name!", TEST_PASSWORD),
    ] {
        let (status, _, body) = sign_in(&router, u, p, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{u}: {body}");
        assert_eq!(body["code"], "unauthorized");
        assert_eq!(body["error"], "wrong username or password");
    }

    // `username` already has 1 failure above; 4 more trigger the 15-minute lock.
    for _ in 0..3 {
        let (status, _, _) = sign_in(&router, &username, "wrong-password-123", None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, headers, body) = sign_in(&router, &username, "wrong-password-123", None).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["code"], "account_locked");
    assert!(headers.contains_key(header::RETRY_AFTER));

    // Even the right password is refused while locked.
    let (status, _, body) = sign_in(&router, &username, TEST_PASSWORD, None).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["code"], "account_locked");

    let locked_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'reviewer.locked' AND details->>'reviewer_id' = $1",
    )
    .bind(id.to_string())
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(locked_rows, 1);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn totp_mfa_requires_code_and_rejects_replay() {
    let (state, router) = setup().await;
    let (raw, _, _) = reviewer::generate_totp("mfa-user").unwrap();
    let (_, username) = create_reviewer(&state, "mfa", ReviewerRole::Reviewer, Some(&raw)).await;
    let totp = reviewer::build_totp(&raw, &username).unwrap();

    // Missing code returns mfa_required and does not burn a lockout attempt.
    for _ in 0..6 {
        let (status, _, body) = sign_in(&router, &username, TEST_PASSWORD, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert_eq!(body["code"], "mfa_required");
    }

    // Valid code succeeds.
    let code = totp.generate_current().to_string();
    let (status, _, body) = sign_in(&router, &username, TEST_PASSWORD, Some(&code)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Replaying the same code in the same time step is rejected.
    let (status, _, body) = sign_in(&router, &username, TEST_PASSWORD, Some(&code)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["code"], "unauthorized");

    // Wrong code is rejected as well.
    let (status, _, body) = sign_in(&router, &username, TEST_PASSWORD, Some("000000")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["code"], "unauthorized");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn reviewer_sign_in_is_limited_to_5_a_minute_per_address() {
    let (_, router) = setup().await;
    let body = json!({ "username": "asha", "password": "wrong-password-123" });
    let mut statuses = Vec::new();
    for _ in 0..6 {
        let mut req = request(
            "POST",
            "/api/auth/reviewer-session",
            None,
            Some(body.clone()),
        );
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 77], 5555))));
        statuses.push(router.clone().oneshot(req).await.unwrap().status());
    }
    assert_eq!(statuses[..5], [StatusCode::UNAUTHORIZED; 5]);
    assert_eq!(statuses[5], StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn live_sessions_are_revoked_immediately_on_suspend_reset_or_role_change() {
    let (state, router) = setup().await;
    for change in [
        "UPDATE reviewers SET status = 'suspended', disabled_at = now(), token_version = token_version + 1 WHERE id = $1",
        "UPDATE reviewers SET token_version = token_version + 1 WHERE id = $1",
        "UPDATE reviewers SET role = 'auditor', token_version = token_version + 1 WHERE id = $1",
    ] {
        let (id, _, token) = reviewer(&state, &router, "rev").await;
        let (status, _, _) = get(&router, &token, QUEUE).await;
        assert_eq!(status, StatusCode::OK);
        sqlx::query(change)
            .bind(id)
            .execute(&state.pool)
            .await
            .unwrap();
        let (status, _, body) = get(&router, &token, QUEUE).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert_eq!(body["code"], "invalid_token");
    }
}

// ---------- isolation ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn review_routes_refuse_everything_but_a_reviewer_session() {
    let (state, router) = setup().await;
    let case = pending_case(&router, 1).await;
    let (rev_id, rev_name) = create_reviewer(&state, "asha", ReviewerRole::Reviewer, None).await;
    let key = &state.auth.reviewer_jwt_key;
    let now = Utc::now().timestamp();
    let claims = reviewer::new_claims(rev_id, &rev_name, ReviewerRole::Reviewer, 1, now);
    let mut wrong_audience = claims.clone();
    wrong_audience.aud = session::AUDIENCE.into();
    let tokens = [
        None,
        Some(case.token.clone()), // a real victim session
        Some("junk".into()),
        Some(reviewer::sign(&ReviewerJwtKey::generate(), &claims)),
        Some(reviewer::sign(key, &wrong_audience)),
        Some(reviewer::sign(
            key,
            &reviewer::new_claims(rev_id, &rev_name, ReviewerRole::Reviewer, 1, now - 900),
        )),
    ];
    let one = format!("{QUEUE}/{}", case.number);
    let decision = format!("{one}/decision");
    for token in &tokens {
        for (method, path, body) in [
            ("GET", QUEUE, None),
            ("GET", one.as_str(), None),
            ("POST", decision.as_str(), Some(approve())),
            ("GET", AUDIT, None),
        ] {
            let (status, headers, body) =
                call(&router, request(method, path, token.as_deref(), body)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}: {body}");
            assert_eq!(body["code"], "invalid_token");
            assert!(headers.contains_key(header::WWW_AUTHENTICATE));
        }
    }
    assert_eq!(status_of(&state.pool, case.id).await, "pending_review");
    assert_eq!(state.queue.sizes().await.unwrap().pending, 0);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn case_routes_refuse_a_reviewer_session() {
    let (state, router) = setup().await;
    let (_, _, token) = reviewer(&state, &router, "asha").await;
    for (method, path) in [
        ("GET", "/api/cases/me"),
        ("GET", "/api/cases/me/status"),
        ("GET", "/api/cases/me/complaint"),
        ("GET", "/api/cases/me/dossier"),
        ("POST", "/api/cases/me/submit"),
        ("POST", "/api/cases/me/withdraw"),
        ("POST", "/api/cases/me/pin"),
    ] {
        let (status, _, body) = call(&router, request(method, path, Some(&token), None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        assert_eq!(body["code"], "invalid_token");
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn rbac_enforces_reviewer_senior_reviewer_and_auditor_boundaries() {
    let (state, router) = setup().await;
    let case = pending_case(&router, 1).await;
    as_victim(
        &router,
        &case,
        "PUT",
        "/api/cases/me/complaint",
        Some(complaint()),
    )
    .await;

    let (_, _, rev_token) = reviewer_as(&state, &router, "rev", ReviewerRole::Reviewer).await;
    let (_, _, aud_token) = reviewer_as(&state, &router, "aud", ReviewerRole::Auditor).await;
    let (_, _, sen_token) = reviewer_as(&state, &router, "sen", ReviewerRole::SeniorReviewer).await;

    // Auditor: queue metadata + audit OK, complaint decryption + decisions forbidden.
    let (status, _, _) = get(&router, &aud_token, QUEUE).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, body) = get(&router, &aud_token, &format!("{QUEUE}/{}", case.number)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "insufficient_scope");
    let (status, body) = decide(&router, &aud_token, &case.number, approve()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "insufficient_scope");

    // Plain reviewer cannot read the audit log.
    let (status, _, body) = get(&router, &rev_token, AUDIT).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "insufficient_scope");

    // Auditor and senior reviewer can read sanitized audit metadata (no complaint text or hashes).
    for tok in [&aud_token, &sen_token] {
        let (status, _, page) = get(&router, tok, &format!("{AUDIT}?limit=20")).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let raw = page.to_string();
        assert!(!raw.contains("धमकी"));
        assert!(!raw.contains("STATEWORDS"));
        assert!(!raw.contains(&case.hashes[0]));
        assert!(!raw.contains("ip_hmac"));
    }

    // Legacy read-only scope check still denies decisions.
    let (id, username) = create_reviewer(&state, "ro", ReviewerRole::Reviewer, None).await;
    let mut claims = reviewer::new_claims(
        id,
        &username,
        ReviewerRole::Reviewer,
        1,
        Utc::now().timestamp(),
    );
    claims.scope = vec![SCOPE_READ.into()];
    let ro_token = reviewer::sign(&state.auth.reviewer_jwt_key, &claims);
    let (status, body) = decide(&router, &ro_token, &case.number, approve()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn two_person_approval_writes_outbox_only_on_second_distinct_senior_approval() {
    let (state, router) = setup().await;
    let (rev_id, rev_name, rev_token) =
        reviewer_as(&state, &router, "first", ReviewerRole::Reviewer).await;
    let (_, _, other_rev_token) =
        reviewer_as(&state, &router, "other", ReviewerRole::Reviewer).await;
    let (sen1_id, sen1_name, sen1_token) =
        reviewer_as(&state, &router, "sen1", ReviewerRole::SeniorReviewer).await;
    let (sen2_id, sen2_name, sen2_token) =
        reviewer_as(&state, &router, "sen2", ReviewerRole::SeniorReviewer).await;

    // active_threat = true requires two-person approval by default.
    let case = pending_case_with_threat(&router, 2, true).await;

    // First approval by a regular reviewer leaves the case pending_review and writes zero outbox events.
    let (status, body) = decide(&router, &rev_token, &case.number, approve()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "pending_review");
    assert_eq!(body["awaiting_second_approval"], true);
    assert_eq!(body["first_approved_by"], rev_name);
    assert_eq!(body["webhooks_queued"], 0);
    assert_eq!(status_of(&state.pool, case.id).await, "pending_review");
    assert!(events(&state.pool, case.id).await.is_empty());

    // Same reviewer and another regular reviewer cannot finalize.
    for tok in [&rev_token, &other_rev_token] {
        let (status, body) = decide(&router, tok, &case.number, approve()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["code"], "insufficient_scope");
    }
    assert!(events(&state.pool, case.id).await.is_empty());

    // A distinct senior reviewer finalizes approval and atomically writes outbox events.
    let (status, body) = decide(&router, &sen2_token, &case.number, approve()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "approved");
    assert_eq!(body["awaiting_second_approval"], false);
    assert_eq!(body["reviewed_by"], sen2_name);
    assert_eq!(body["first_approved_by"], rev_name);
    assert_eq!(body["webhooks_queued"], 2);
    assert_eq!(
        events(&state.pool, case.id).await,
        webhooks_for(Event::HashAdded, 1, &case)
    );
    let (first_id, final_id): (Option<Uuid>, Option<Uuid>) =
        sqlx::query_as("SELECT first_approved_by_id, reviewed_by_id FROM cases WHERE id = $1")
            .bind(case.id)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!((first_id, final_id), (Some(rev_id), Some(sen2_id)));

    // A senior reviewer who gives the first approval cannot finalize their own case.
    let self_case = pending_case_with_threat(&router, 1, true).await;
    let (status, body) = decide(&router, &sen1_token, &self_case.number, approve()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["awaiting_second_approval"], true);
    assert_eq!(body["first_approved_by"], sen1_name);
    let (status, body) = decide(&router, &sen1_token, &self_case.number, approve()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "insufficient_scope");
    assert!(events(&state.pool, self_case.id).await.is_empty());

    // Database check constraint also prevents self-finalization.
    let err = sqlx::query(
        "UPDATE cases SET status = 'approved', reviewed_by = $2, reviewed_by_id = $3, reviewed_at = now() WHERE id = $1",
    )
    .bind(self_case.id)
    .bind(&sen1_name)
    .bind(sen1_id)
    .execute(&state.pool)
    .await
    .unwrap_err();
    assert!(
        err.to_string().contains("cases_two_person_distinct"),
        "{err}"
    );

    // Voluntary second review on a standard case works too.
    let std_case = pending_case(&router, 1).await;
    let (status, body) = decide(
        &router,
        &rev_token,
        &std_case.number,
        json!({ "decision": "approve", "request_second_review": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "pending_review");
    assert_eq!(body["awaiting_second_approval"], true);
    assert!(events(&state.pool, std_case.id).await.is_empty());
}

// ---------- the queue ----------

/// Every case with this status, page by page.
async fn walk(app: &Router, token: &str, status: &str, limit: usize) -> Vec<Value> {
    let mut all = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut path = format!("{QUEUE}?status={status}&limit={limit}");
        if let Some(c) = &cursor {
            path += &format!("&cursor={c}");
        }
        let (code, headers, page) = get(app, token, &path).await;
        assert_eq!(code, StatusCode::OK, "{page}");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        let cases = page["cases"].as_array().unwrap();
        assert!(cases.len() <= limit);
        all.extend(cases.iter().cloned());
        cursor = page["next_cursor"].as_str().map(String::from);
        if cursor.is_none() {
            return all;
        }
        assert_eq!(cases.len(), limit, "only the last page may be short");
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_queue_lists_waiting_cases_oldest_first_without_secrets() {
    let (state, router) = setup().await;
    let (_, _, token) = reviewer(&state, &router, "asha").await;
    let first = pending_case_with_threat(&router, 3, true).await;
    as_victim(
        &router,
        &first,
        "PUT",
        "/api/cases/me/complaint",
        Some(complaint()),
    )
    .await;
    let second = pending_case_with_threat(&router, 1, true).await;
    let third = pending_case_with_threat(&router, 1, true).await;
    // Same moment for two of them: the cursor must neither skip nor repeat one.
    sqlx::query(
        "UPDATE cases SET status_changed_at = (SELECT status_changed_at FROM cases WHERE id = $1) WHERE id = $2",
    )
    .bind(second.id)
    .bind(third.id)
    .execute(&state.pool)
    .await
    .unwrap();
    let not_sent = open_case(&router, 1).await;

    // Other tests share the database, so only look at our own cases.
    let all = walk(&router, &token, "pending_review", 2).await;
    let at = |number: &str| -> Vec<usize> {
        (0..all.len())
            .filter(|i| all[*i]["case_number"] == number)
            .collect()
    };
    let (a, b, c) = (at(&first.number), at(&second.number), at(&third.number));
    assert_eq!((a.len(), b.len(), c.len()), (1, 1, 1), "each exactly once");
    assert!(a[0] < b[0] && a[0] < c[0], "longest waiting first");
    assert!(at(&not_sent.number).is_empty(), "not sent for review yet");

    let item = &all[a[0]];
    assert_eq!(item["status"], "pending_review");
    assert_eq!(item["hash_count"], 3);
    assert_eq!(item["has_complaint"], true);
    assert_eq!(all[b[0]]["has_complaint"], false);
    assert_eq!(item["attestation"]["version"], "2027-01-v1");
    assert_eq!(item["attestation"]["is_over_18_when_taken"], true);
    assert_eq!(item["attestation"]["active_threat"], true);
    assert_eq!(item["attestation"]["good_faith"], true);
    assert!(item["created_at"].is_string() && item["status_changed_at"].is_string());
    let text = item.to_string();
    for secret in [&first.hashes[0], &first.pin, "pin", "धमकी"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn bad_queue_queries_are_refused() {
    let (state, router) = setup().await;
    let (_, _, token) = reviewer(&state, &router, "asha").await;
    for query in [
        "status=submitted",
        "status=withdrawn",
        "status=nope",
        "limit=0",
        "limit=101",
        "limit=x",
        "cursor=nope",
        "sort=nope",
        "status=rejected&sort=triage",
        // A cursor of the other sort.
        "sort=triage&cursor=1766170000123456.UNS-7K4Q-9M2X-ZP3D",
        "sort=oldest&cursor=1766170000123456.1.1766170000123456.UNS-7K4Q-9M2X-ZP3D",
    ] {
        let (status, _, body) = get(&router, &token, &format!("{QUEUE}?{query}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(body["code"], "bad_request");
    }
    let (status, _, body) = get(&router, &token, QUEUE).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["cases"].as_array().unwrap().len() <= 25);
}

/// Change a waiting case's answers and waiting time. An age other than "yes" is only
/// possible with the old wording.
async fn set_case(
    pool: &PgPool,
    case: &Case,
    (over_18, threat, shared): (Option<bool>, bool, bool),
    hours: f64,
) {
    let old = over_18 != Some(true);
    sqlx::query(
        r#"UPDATE case_attestations
           SET attestation_version = $2, is_over_18_when_taken = $3, active_threat = $4,
               shared_without_consent = $5
           WHERE case_id = $1"#,
    )
    .bind(case.id)
    .bind(if old { "2026-12-v1" } else { "2027-01-v1" })
    .bind(over_18)
    .bind((!old).then_some(threat))
    .bind(shared)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE cases SET status_changed_at = now() - make_interval(secs => $2 * 3600) WHERE id = $1")
        .bind(case.id)
        .bind(hours)
        .execute(pool)
        .await
        .unwrap();
}

/// Only these cases, in the order the queue has them, each exactly once.
fn order_of(all: &[Value], cases: &[&Case]) -> Vec<usize> {
    let order: Vec<usize> = all
        .iter()
        .filter_map(|c| cases.iter().position(|x| c["case_number"] == x.number))
        .collect();
    assert_eq!(order.len(), cases.len(), "each exactly once: {order:?}");
    order
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_queue_puts_urgent_cases_first_and_says_why() {
    let (state, router) = setup().await;
    let (_, _, token) = reviewer(&state, &router, "asha").await;
    let yes = Some(true);
    // In the order expected back: (answers, hours waited, band, reasons).
    let expected = [
        (
            (Some(false), false, true),
            5.0,
            "possible_minor",
            json!(["under_18"]),
        ),
        (
            (None, false, false),
            1.0,
            "possible_minor",
            json!(["age_not_sure"]),
        ),
        (
            (yes, true, true),
            50.0,
            "active_threat",
            json!(["active_threat", "waiting_over_48_hours"]),
        ),
        (
            (yes, false, false),
            48.1,
            "active_threat",
            json!(["waiting_over_48_hours"]),
        ),
        (
            (yes, true, false),
            2.0,
            "active_threat",
            json!(["active_threat"]),
        ),
        (
            (yes, false, true),
            47.9,
            "already_shared",
            json!(["already_shared"]),
        ),
        (
            (yes, false, true),
            3.0,
            "already_shared",
            json!(["already_shared"]),
        ),
        ((yes, false, false), 47.0, "other", json!([])),
        ((yes, false, false), 0.5, "other", json!([])),
    ];
    let mut cases = Vec::new();
    for (answers, hours, _, _) in &expected {
        let case = pending_case(&router, 1).await;
        set_case(&state.pool, &case, *answers, *hours).await;
        cases.push(case);
    }
    let cases: Vec<&Case> = cases.iter().collect();

    for query in ["pending_review", "pending_review&sort=triage"] {
        let all = walk(&router, &token, query, 2).await;
        assert_eq!(order_of(&all, &cases), (0..9).collect::<Vec<_>>());
        for (case, (_, _, band, reasons)) in cases.iter().zip(&expected) {
            let row = all
                .iter()
                .find(|c| c["case_number"] == case.number)
                .unwrap();
            assert_eq!(row["triage"], json!({ "band": band, "reasons": reasons }));
        }
    }

    // Longest waiting first, whatever the band. The band is still shown.
    let all = walk(&router, &token, "pending_review&sort=oldest", 2).await;
    assert_eq!(order_of(&all, &cases), [2, 3, 5, 7, 0, 6, 4, 1, 8]);
    assert!(all.iter().all(|c| c["triage"]["band"].is_string()));

    // Decided cases have no band.
    decide(&router, &token, &cases[8].number, reject()).await;
    let all = walk(&router, &token, "rejected", 100).await;
    let row = all.iter().find(|c| c["case_number"] == cases[8].number);
    assert_eq!(row.unwrap()["triage"], Value::Null);
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn paging_by_band_holds_still_while_cases_arrive_age_and_leave() {
    let (state, router) = setup().await;
    let (_, _, token) = reviewer(&state, &router, "asha").await;
    let answers = |threat, shared| (Some(true), threat, shared);
    let mut mine = Vec::new();
    for (a, hours) in [
        (answers(true, true), 3.0),
        (answers(false, true), 2.0),
        // Becomes a 48-hour case between two pages.
        (answers(false, true), 47.0),
        (answers(false, false), 1.0),
        (answers(false, false), 0.5),
    ] {
        let case = pending_case(&router, 1).await;
        set_case(&state.pool, &case, a, hours).await;
        mine.push(case);
    }

    let page = |cursor: Option<String>| {
        let mut path = format!("{QUEUE}?limit=1");
        if let Some(c) = cursor {
            path += &format!("&cursor={c}");
        }
        let (router, token) = (&router, &token);
        async move {
            let (status, _, body) = get(router, token, &path).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body
        }
    };
    set_case(
        &state.pool,
        &mine[2],
        answers(false, true),
        48.0 - 3.0 / 3600.0,
    )
    .await;
    let mut body = page(None).await;
    // Sent for review after the first page: one for every band.
    let mut late = Vec::new();
    for a in [
        answers(true, true),
        answers(false, true),
        answers(false, false),
    ] {
        let case = pending_case(&router, 1).await;
        set_case(&state.pool, &case, a, 0.0).await;
        late.push(case);
    }
    tokio::time::sleep(Duration::from_millis(3100)).await;
    // Decided after the first page: it leaves, and nothing else moves.
    let gone = &mine[4];
    decide(&router, &token, &gone.number, reject()).await;

    let mut seen = Vec::new();
    loop {
        seen.extend(body["cases"].as_array().unwrap().iter().cloned());
        let Some(cursor) = body["next_cursor"].as_str().map(String::from) else {
            break;
        };
        body = page(Some(cursor)).await;
    }
    assert_eq!(
        order_of(&seen, &[&mine[0], &mine[2], &mine[1], &mine[3]]),
        [0, 1, 2, 3]
    );
    let has = |all: &[Value], c: &Case| all.iter().any(|x| x["case_number"] == c.number);
    assert!(late.iter().all(|c| !has(&seen, c)), "not in this walk");
    assert!(!has(&seen, gone));

    // A fresh load has the new ones, and the one that has now waited 48 hours moved up.
    let all = walk(&router, &token, "pending_review", 100).await;
    assert!(late.iter().all(|c| has(&all, c)));
    assert_eq!(
        order_of(&all, &[&mine[2], &mine[0], &late[0], &mine[1]]),
        [0, 1, 2, 3]
    );
}

// ---------- one case ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_case_shows_its_hashes_and_the_complaint_summary_and_the_look_is_logged() {
    let (state, router) = setup().await;
    let (_, username, token) = reviewer(&state, &router, "asha").await;
    let case = pending_case(&router, 2).await;
    let path = format!("{QUEUE}/{}", case.number.to_lowercase().replace('-', ""));

    let (status, headers, body) = get(&router, &token, &path).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(body["case_number"], case.number);
    assert_eq!(body["hashes"], json!(case.hashes));
    assert_eq!(body["complaint"], Value::Null);
    assert_eq!(body["review"], Value::Null);

    as_victim(
        &router,
        &case,
        "PUT",
        "/api/cases/me/complaint",
        Some(complaint()),
    )
    .await;
    let (_, _, body) = get(&router, &token, &path).await;
    let c = &body["complaint"];
    assert_eq!(c["category"], "sextortion");
    assert_eq!(c["narrative"], "He sent a धमकी 😟");
    assert_eq!(c["platforms"][0]["platform_name"], "Instagram");
    assert_eq!(c["has_suspect_details"], true);
    let text = body.to_string();
    for left_out in ["SUSPECTWORDS", "STATEWORDS", "DELAYWORDS", "pin", &case.pin] {
        assert!(!text.contains(left_out), "{left_out} in {text}");
    }

    let looks: Vec<_> = audit_rows(&state.pool, case.id)
        .await
        .into_iter()
        .filter(|r| r.2 == "case.review_opened")
        .collect();
    assert_eq!(looks.len(), 2);
    assert_eq!(looks[0].0, "reviewer");
    assert_eq!(looks[0].1.as_deref(), Some(username.as_str()));
    assert_eq!(looks[0].3["complaint_shown"], false);
    assert_eq!(looks[1].3["complaint_shown"], true);
    assert!(!looks[1].3.to_string().contains("धमकी"));
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn cases_not_sent_or_taken_back_are_closed_to_reviewers() {
    let (state, router) = setup().await;
    let (_, _, token) = reviewer(&state, &router, "asha").await;
    let not_sent = open_case(&router, 1).await;
    let withdrawn = pending_case(&router, 1).await;
    as_victim(&router, &withdrawn, "POST", "/api/cases/me/withdraw", None).await;
    for case in [&not_sent, &withdrawn] {
        let (status, _, body) = get(&router, &token, &format!("{QUEUE}/{}", case.number)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(body["hashes"].is_null());
        for body in [approve(), reject()] {
            let (status, body) = decide(&router, &token, &case.number, body).await;
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
        }
    }
    for number in ["UNS-0000-0000-0000", "nonsense"] {
        let (status, _, _) = get(&router, &token, &format!("{QUEUE}/{number}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = decide(&router, &token, number, approve()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    assert_eq!(state.queue.sizes().await.unwrap().pending, 0);
}

// ---------- decisions ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn approving_saves_a_hash_added_for_every_hash() {
    let (state, router) = setup().await;
    let (rev_id, username, token) = reviewer(&state, &router, "asha").await;
    let case = pending_case(&router, 3).await;
    assert!(events(&state.pool, case.id).await.is_empty());

    let (status, body) = decide(&router, &token, &case.number, approve()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "approved");
    assert_eq!(body["reviewed_by"], username);
    assert_eq!(body["webhooks_queued"], 3);
    let added = webhooks_for(Event::HashAdded, 1, &case);
    assert_eq!(events(&state.pool, case.id).await, added);

    let decisions: Vec<_> = audit_rows(&state.pool, case.id)
        .await
        .into_iter()
        .filter(|r| r.0 == "reviewer")
        .collect();
    assert_eq!(
        decisions,
        [(
            "reviewer".to_string(),
            Some(username.clone()),
            "case.status_changed".to_string(),
            json!({ "kind": "intake", "from": "pending_review", "to": "approved" }),
        )]
    );
    assert_eq!(audit::verify_chain(&state.pool).await.unwrap(), None);

    let (_, _, shown) = get(&router, &token, &format!("{QUEUE}/{}", case.number)).await;
    assert_eq!(shown["review"]["reviewed_by"], username);
    assert_eq!(shown["review"]["reviewed_by_id"], rev_id.to_string());
    assert_eq!(shown["review"]["reviewed_at"], body["reviewed_at"]);
    assert_eq!(shown["review"]["reason"], Value::Null);
    let approved = walk(&router, &token, "approved", 100).await;
    assert!(approved.iter().any(|c| c["case_number"] == case.number));

    // The person sees it, and withdrawing now unblocks every hash.
    let (_, _, mine) = get(&router, &case.token, "/api/cases/me/status").await;
    assert_eq!(mine["status"], "approved");
    as_victim(&router, &case, "POST", "/api/cases/me/withdraw", None).await;
    let removed = webhooks_for(Event::HashRemoved, 2, &case);
    assert_eq!(
        events(&state.pool, case.id).await,
        [added, removed].concat()
    );
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn rejecting_needs_a_reason_and_tells_no_platform() {
    let (state, router) = setup().await;
    let (_, username, token) = reviewer(&state, &router, "asha").await;
    let case = pending_case(&router, 2).await;

    for body in [
        json!({ "decision": "reject" }),
        json!({ "decision": "reject", "reason": "   " }),
        json!({ "decision": "maybe", "reason": "x" }),
    ] {
        let (status, body) = decide(&router, &token, &case.number, body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
    assert_eq!(status_of(&state.pool, case.id).await, "pending_review");

    let (status, body) = decide(&router, &token, &case.number, reject()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "rejected");
    assert_eq!(body["webhooks_queued"], 0);
    assert!(events(&state.pool, case.id).await.is_empty());

    let (_, _, shown) = get(&router, &token, &format!("{QUEUE}/{}", case.number)).await;
    assert_eq!(shown["review"]["reason"], reject()["reason"]);
    assert_eq!(
        shown["review"]["rejection_code"], "other",
        "no code was sent"
    );
    let rows = audit_rows(&state.pool, case.id).await;
    let last = rows.iter().rfind(|r| r.2 == "case.status_changed").unwrap();
    assert_eq!(last.1.as_deref(), Some(username.as_str()));
    assert_eq!(last.3["to"], "rejected");

    // Final: no second thoughts.
    let (status, _) = decide(&router, &token, &case.number, approve()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(events(&state.pool, case.id).await.is_empty());
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_possible_minor_can_only_be_rejected() {
    let (state, router) = setup().await;
    let (_, _, token) = reviewer(&state, &router, "asha").await;
    for age in [Some(false), None] {
        let case = pending_case(&router, 2).await;
        set_case(&state.pool, &case, (age, false, true), 1.0).await;
        let (status, body) = decide(&router, &token, &case.number, approve()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(body["error"].as_str().unwrap().contains("possible_minor"));
        assert_eq!(status_of(&state.pool, case.id).await, "pending_review");
        assert!(events(&state.pool, case.id).await.is_empty());
        let logged = audit_rows(&state.pool, case.id).await;
        assert!(logged.iter().all(|r| r.0 != "reviewer"), "{logged:?}");

        let body = json!({ "decision": "reject", "rejection_code": "possible_minor" });
        let (status, body) = decide(&router, &token, &case.number, body).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["webhooks_queued"], 0);
        assert!(events(&state.pool, case.id).await.is_empty());
        // Decided: the usual 409, not the refusal above.
        let (status, _) = decide(&router, &token, &case.number, approve()).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_person_sees_the_rejection_code_and_never_the_note() {
    let (state, router) = setup().await;
    let (_, username, token) = reviewer(&state, &router, "asha").await;
    // A reviewer may find it in the written account, whatever the age answer was.
    for code in [
        "possible_minor",
        "not_authorized",
        "not_intimate",
        "unclear",
        "misuse",
        "other",
    ] {
        let case = pending_case(&router, 1).await;
        as_victim(
            &router,
            &case,
            "PUT",
            "/api/cases/me/complaint",
            Some(complaint()),
        )
        .await;
        let (_, _, me) = get(&router, &case.token, "/api/cases/me").await;
        assert_eq!(me["rejection_code"], Value::Null);
        let body = json!({ "decision": "reject", "rejection_code": code, "reason": "NOTEWORDS" });
        let (status, body) = decide(&router, &token, &case.number, body).await;
        assert_eq!(status, StatusCode::OK, "{body}");

        for path in [
            "/api/cases/me",
            "/api/cases/me/status",
            "/api/cases/me/dossier",
            "/api/cases/me/dossier?format=ncrp-in",
        ] {
            let (status, _, mine) = get(&router, &case.token, path).await;
            assert_eq!(status, StatusCode::OK, "{path}: {mine}");
            let text = mine.to_string();
            assert!(
                !text.contains("NOTEWORDS") && !text.contains(&username),
                "{path}: {text}"
            );
        }
        let (_, _, me) = get(&router, &case.token, "/api/cases/me").await;
        assert_eq!(me["status"], "rejected");
        assert_eq!(me["rejection_code"], code);
        let (_, _, shown) = get(&router, &token, &format!("{QUEUE}/{}", case.number)).await;
        assert_eq!(shown["review"]["rejection_code"], code);
        assert_eq!(shown["review"]["reason"], "NOTEWORDS");
    }

    // An approval has none, in the API and in the database.
    let case = pending_case(&router, 1).await;
    let body = json!({ "decision": "approve", "rejection_code": "misuse" });
    let (status, _) = decide(&router, &token, &case.number, body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let err = sqlx::query("UPDATE cases SET rejection_code = 'misuse' WHERE id = $1")
        .bind(case.id)
        .execute(&state.pool)
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("cases_rejection_code_only_when_rejected"),
        "{err}"
    );
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn of_two_reviewers_at_once_the_second_gets_409() {
    let (state, router) = setup().await;
    let (_, asha_name, asha) = reviewer(&state, &router, "asha").await;
    let (_, ben_name, ben) = reviewer(&state, &router, "ben").await;
    for round in 0..8 {
        let case = pending_case(&router, 2).await;
        let ((a, a_body), (b, b_body)) = tokio::join!(
            decide(&router, &asha, &case.number, approve()),
            decide(&router, &ben, &case.number, reject()),
        );
        let mut statuses = [a.as_u16(), b.as_u16()];
        statuses.sort();
        assert_eq!(statuses, [200, 409], "round {round}: {a_body} {b_body}");
        let (winner, status, loser) = if a == StatusCode::OK {
            (asha_name.as_str(), "approved", b_body)
        } else {
            (ben_name.as_str(), "rejected", a_body)
        };
        assert_eq!(loser["code"], "conflict");

        // Only the winner's decision is stored, logged and sent.
        let (stored, by): (String, String) =
            sqlx::query_as("SELECT status::text, reviewed_by FROM cases WHERE id = $1")
                .bind(case.id)
                .fetch_one(&state.pool)
                .await
                .unwrap();
        assert_eq!((stored.as_str(), by.as_str()), (status, winner));
        let logged = audit_rows(&state.pool, case.id).await;
        assert_eq!(logged.iter().filter(|r| r.0 == "reviewer").count(), 1);
        let expected = if status == "approved" {
            webhooks_for(Event::HashAdded, 1, &case)
        } else {
            vec![]
        };
        assert_eq!(
            events(&state.pool, case.id).await,
            expected,
            "round {round}"
        );
    }
}

// ---------- all the way to the platform ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn the_public_upload_check_never_reveals_an_approved_case() {
    // A platform that blocks whatever case it is told to.
    let platform = mock_platform::app_with_handle(mock_platform::Config {
        secret: b"unused".to_vec(),
        failure_rate: 0.0,
        tolerance_secs: 300,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (router, handle) = platform;
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let demo = DemoLinks {
        platform_url: Some(base.clone()),
        ..Default::default()
    };
    let state = state_with(demo).await;
    let router = app(state.clone());
    let (_, _, token) = reviewer(&state, &router, "asha").await;

    let case = pending_case(&router, 1).await;
    decide(&router, &token, &case.number, approve()).await;
    let demo_hash = random_hash();
    let (_, _, sandbox) = call(
        &router,
        request(
            "POST",
            "/api/hashes",
            None,
            Some(json!({ "hash": demo_hash })),
        ),
    )
    .await;
    let sandbox_id: Uuid = sandbox["case_id"].as_str().unwrap().parse().unwrap();
    let entry = |case_id, hash: &str| mock_platform::BlockedEntry {
        case_id,
        hash: hash.into(),
        added_at: Utc::now(),
    };
    assert_eq!(
        handle.restore([
            entry(case.id, &case.hashes[0]),
            entry(sandbox_id, &demo_hash)
        ]),
        2
    );

    let body = json!({ "hashes": [case.hashes[0], demo_hash] });
    let (status, _, body) = call(
        &router,
        request("POST", "/api/demo/upload-check", None, Some(body)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let real = &body["results"][0];
    assert_eq!(real["blocked"], false);
    assert_eq!(
        (&real["case_id"], &real["distance"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(body["results"][1]["blocked"], true, "the demo still works");
}
