//! Phase 4, milestone 1: webhooks go from the case's transaction, through `outbox_events` and
//! Redis, to the platform. Needs Postgres and Redis, like `tests/cases.rs`. Every test makes a
//! database of its own, because the dispatcher takes every case's events.

mod support;

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::ConnectInfo,
    http::{Request, StatusCode},
    routing::post,
};
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{OwnDb, events, outbox, random_hash, redis_url};
use tokio::{net::TcpListener, sync::watch, task::JoinHandle};
use tower::ServiceExt;
use unseen_api::{
    AppState, app,
    audit::Actor,
    cases::{self, CaseStatus},
    expire_cases_before,
    outbox::{dispatch_batch, dispatch_pending, run},
    reviewer, session,
};
use unseen_common::{
    job::{Event, Job, WebhookPayload},
    queue::Queue,
};
use unseen_worker::{Config, Worker};
use uuid::Uuid;

const SECRET: &[u8] = b"shared-test-secret";

/// Send a request from a new address each time, so rate limits stay out of the way.
async fn call(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let mut req = req;
    let ip = Uuid::new_v4().into_bytes();
    let ip = SocketAddr::from(([10, ip[0], ip[1], ip[2]], 5555));
    req.extensions_mut().insert(ConnectInfo(ip));
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn send(method: &str, path: &str, header: (&str, &str), body: Option<Value>) -> Request<Body> {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header(header.0, header.1);
    match body {
        Some(b) => req
            .header("content-type", "application/json")
            .body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap()
}

/// An intake case waiting for review.
struct Case {
    id: Uuid,
    number: String,
    hashes: Vec<String>,
}

async fn pending_case(state: &AppState, router: &Router, hash_count: usize) -> Case {
    let hashes: Vec<String> = (0..hash_count).map(|_| random_hash()).collect();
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
        "hashes": hashes,
    });
    let (status, created) = call(
        router,
        send("POST", "/api/cases", ("x-test", ""), Some(body)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let case = Case {
        id: created["case_id"].as_str().unwrap().parse().unwrap(),
        number: created["case_number"].as_str().unwrap().into(),
        hashes,
    };
    as_victim(state, router, &case, "submit").await;
    case
}

/// `submit` or `withdraw`, through the API.
async fn as_victim(state: &AppState, router: &Router, case: &Case, action: &str) {
    let token = session::issue(&state.auth.case_jwt_key, case.id, 0, Utc::now().timestamp()).token;
    let path = format!("/api/cases/me/{action}");
    let bearer = format!("Bearer {token}");
    let (status, body) = call(
        router,
        send("POST", &path, ("authorization", &bearer), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{action}: {body}");
}

async fn approve(state: &AppState, router: &Router, case: &Case) -> (StatusCode, Value) {
    let token = reviewer_token(state).await;
    let path = format!("/api/review/cases/{}/decision", case.number);
    let bearer = format!("Bearer {token}");
    let body = json!({ "decision": "approve" });
    call(
        router,
        send("POST", &path, ("authorization", &bearer), Some(body)),
    )
    .await
}

async fn reviewer_token(state: &AppState) -> String {
    let id = Uuid::new_v4();
    let username = format!("asha-{}", id.simple());
    sqlx::query(
        r#"
        INSERT INTO reviewers (id, username, display_name, role, password_hash)
        VALUES ($1, $2, 'Asha Test', 'senior_reviewer', 'unused-in-token-test')
        "#,
    )
    .bind(id)
    .bind(&username)
    .execute(&state.pool)
    .await
    .unwrap();
    let key = &state.auth.reviewer_jwt_key;
    reviewer::sign(
        key,
        &reviewer::new_claims(
            id,
            &username,
            reviewer::ReviewerRole::SeniorReviewer,
            1,
            Utc::now().timestamp(),
        ),
    )
}

async fn sandbox_case(router: &Router, hash: &str) -> (Uuid, String) {
    let body = json!({ "hash": hash });
    let (status, body) = call(
        router,
        send("POST", "/api/hashes", ("x-test", ""), Some(body)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (
        body["case_id"].as_str().unwrap().parse().unwrap(),
        body["secret_key"].as_str().unwrap().into(),
    )
}

async fn status_of(pool: &PgPool, id: Uuid) -> String {
    sqlx::query_scalar("SELECT status::text FROM cases WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// How many events there are: (all, not dispatched yet).
async fn counts(pool: &PgPool) -> (i64, i64) {
    sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE dispatched_at IS NULL) FROM outbox_events",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn drain(queue: &Queue) -> Vec<WebhookPayload> {
    let mut jobs = Vec::new();
    while let Some(job) = queue.pop().await.unwrap() {
        jobs.push(job.payload);
    }
    jobs
}

/// Make every commit that changes `table` fail at the last moment, after all its statements
/// have worked.
async fn break_commits(pool: &PgPool, table: &str) {
    sqlx::raw_sql(&format!(
        r#"
        CREATE FUNCTION fail_commit() RETURNS trigger LANGUAGE plpgsql AS
            $$ BEGIN RAISE EXCEPTION 'the commit failed (test)'; END $$;
        CREATE CONSTRAINT TRIGGER fail_commit AFTER UPDATE ON {table}
            DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fail_commit();
        "#
    ))
    .execute(pool)
    .await
    .unwrap();
}

async fn mend_commits(pool: &PgPool, table: &str) {
    sqlx::raw_sql(&format!(
        "DROP TRIGGER fail_commit ON {table}; DROP FUNCTION fail_commit();"
    ))
    .execute(pool)
    .await
    .unwrap();
}

async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

async fn mock_platform(failure_rate: f64) -> String {
    serve(mock_platform::app(mock_platform::Config {
        secret: SECRET.to_vec(),
        failure_rate,
        tolerance_secs: 300,
    }))
    .await
}

fn worker(queue: &Queue, webhook_url: String) -> Worker {
    let config = Config {
        webhook_url,
        secret: SECRET.to_vec(),
        max_attempts: 40,
        base_delay: Duration::from_millis(20),
        max_delay: Duration::from_millis(50),
        request_timeout: Duration::from_secs(5),
        idle_wait: Duration::from_millis(10),
    };
    Worker::new(queue.clone(), config)
}

/// Let the worker do everything there is to do now, retries that are due included.
async fn work(worker: &Worker) {
    while worker.tick().await.unwrap() {}
}

async fn get_json(url: &str) -> Value {
    reqwest::get(url).await.unwrap().json().await.unwrap()
}

/// The hashes the mock platform blocks, sorted.
async fn blocked(base: &str) -> Vec<String> {
    let list = get_json(&format!("{base}/blocklist")).await;
    let mut hashes: Vec<String> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["hash"].as_str().unwrap().into())
        .collect();
    hashes.sort();
    hashes
}

async fn until_blocked(base: &str, mut expected: Vec<String>) {
    expected.sort();
    let start = Instant::now();
    loop {
        let now = blocked(base).await;
        if now == expected {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "the platform blocks {now:?}, not {expected:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Wait for a running dispatcher to save what it has sent. It marks events only after Redis
/// took them, so the platform can already have them while the last batch still counts as
/// waiting.
async fn until_all_marked(pool: &PgPool) {
    let start = Instant::now();
    loop {
        let (total, waiting) = counts(pool).await;
        if waiting == 0 {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "{waiting} of {total} events were never marked as dispatched"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---------- 1. nothing leaves a transaction that isn't committed ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_rolled_back_approval_leaves_no_event_and_no_job() {
    let db = OwnDb::new().await;
    let state = db.state().await;
    let router = app(state.clone());
    let case = pending_case(&state, &router, 2).await;

    // By hand: the events are there inside the transaction, and gone with it.
    let mut tx = state.pool.begin().await.unwrap();
    let to = CaseStatus::Approved;
    cases::transition(&mut tx, case.id, None, to, &Actor::system())
        .await
        .unwrap();
    let inside: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox_events")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(inside, 2);
    let sent = dispatch_pending(&state.pool, &state.queue).await.unwrap();
    assert_eq!(sent, 0, "a dispatcher can't see them yet");
    tx.rollback().await.unwrap();

    // Through the API, with the commit itself failing: the case where the old code had
    // already put the jobs in Redis.
    break_commits(&state.pool, "cases").await;
    let (status, body) = approve(&state, &router, &case).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    mend_commits(&state.pool, "cases").await;

    assert_eq!(status_of(&state.pool, case.id).await, "pending_review");
    assert_eq!(counts(&state.pool).await, (0, 0));
    let sent = dispatch_pending(&state.pool, &state.queue).await.unwrap();
    assert_eq!(sent, 0);
    assert_eq!(drain(&state.queue).await, []);
    assert!(state.queue.delivery_log(case.id).await.unwrap().is_empty());

    // The same approval goes through once commits work.
    let (status, body) = approve(&state, &router, &case).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    dispatch_pending(&state.pool, &state.queue).await.unwrap();
    assert_eq!(drain(&state.queue).await.len(), 2);
    db.drop().await;
}

// ---------- 2. committed changes get all the way ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn approvals_withdrawals_and_expiry_reach_a_flaky_platform() {
    let db = OwnDb::new().await;
    let state = db.state().await;
    let router = app(state.clone());
    let base = mock_platform(0.3).await;
    // The real loops, as in production.
    let dispatcher = tokio::spawn(run(state.pool.clone(), state.queue.clone()));
    let (stop, stopped) = watch::channel(false);
    let worker = worker(&state.queue, format!("{base}/webhooks/unseen"));
    let worker = tokio::spawn(async move { worker.run(stopped).await });

    let case = pending_case(&state, &router, 3).await;
    let (status, body) = approve(&state, &router, &case).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["webhooks_queued"], 3);
    let (kept, dropped, old) = (random_hash(), random_hash(), random_hash());
    sandbox_case(&router, &kept).await;
    let (dropped_id, key) = sandbox_case(&router, &dropped).await;
    let (old_id, _) = sandbox_case(&router, &old).await;
    let all = [&case.hashes[..], &[kept.clone(), dropped, old]].concat();
    until_blocked(&base, all).await;

    as_victim(&state, &router, &case, "withdraw").await;
    let path = format!("/api/hashes/{dropped_id}");
    let (status, _) = call(&router, send("DELETE", &path, ("x-secret-key", &key), None)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    sqlx::query("UPDATE cases SET created_at = '2000-01-01T00:00:00Z' WHERE id = $1")
        .bind(old_id)
        .execute(&state.pool)
        .await
        .unwrap();
    let cutoff = "2001-01-01T00:00:00Z".parse().unwrap();
    assert_eq!(expire_cases_before(&state, cutoff).await.unwrap(), 1);
    until_blocked(&base, vec![kept]).await;

    // Everything was marked, and the website's timeline tells the story in order.
    until_all_marked(&state.pool).await;
    assert_eq!(counts(&state.pool).await, (11, 0));
    let path = format!("/api/hashes/{dropped_id}/deliveries");
    let (_, body) = call(&router, send("GET", &path, ("x-test", ""), None)).await;
    let log = body["deliveries"].as_array().unwrap();
    assert_eq!(
        (&log[0]["event"], &log[0]["stage"]),
        (&json!("hash.added"), &json!("queued"))
    );
    let unknown = format!("/api/hashes/{}/deliveries", Uuid::new_v4());
    let (_, body) = call(&router, send("GET", &unknown, ("x-test", ""), None)).await;
    assert_eq!(body["deliveries"], json!([]));

    dispatcher.abort();
    stop.send(true).unwrap();
    worker.await.unwrap();
    db.drop().await;
}

// ---------- 3. several dispatchers ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn concurrent_dispatchers_send_each_event_once_and_in_order() {
    let db = OwnDb::new().await;
    let state = db.state().await;
    let router = app(state.clone());
    for n in 0..60 {
        let (id, key) = sandbox_case(&router, &random_hash()).await;
        if n % 2 == 0 {
            let path = format!("/api/hashes/{id}");
            call(&router, send("DELETE", &path, ("x-secret-key", &key), None)).await;
        }
    }
    assert_eq!(counts(&state.pool).await, (90, 90));

    // Small batches, so that they really compete.
    let dispatchers: Vec<_> = (0..5)
        .map(|_| {
            let (pool, queue) = (state.pool.clone(), state.queue.clone());
            tokio::spawn(async move {
                let mut sent = 0;
                while counts(&pool).await.1 > 0 {
                    sent += dispatch_batch(&pool, &queue, 4).await.unwrap();
                }
                sent
            })
        })
        .collect();
    let mut sent = Vec::new();
    for d in dispatchers {
        sent.push(d.await.unwrap());
    }
    assert_eq!(sent.iter().sum::<usize>(), 90, "{sent:?}");
    let busy = sent.iter().filter(|n| **n > 0).count();
    assert!(busy > 1, "only one of them did anything: {sent:?}");

    let jobs = drain(&state.queue).await;
    assert_eq!(jobs.len(), 90);
    let ids: HashSet<Uuid> = jobs.iter().map(|j| j.id).collect();
    assert_eq!(ids.len(), 90, "no event was sent twice");
    let mut versions: HashMap<Uuid, i64> = HashMap::new();
    for job in &jobs {
        let before = versions.insert(job.case_id, job.event_version).unwrap_or(0);
        assert_eq!(job.event_version, before + 1, "{job:?} is out of order");
    }
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn an_event_waits_while_another_dispatcher_holds_an_earlier_one() {
    let db = OwnDb::new().await;
    let state = db.state().await;
    let router = app(state.clone());
    let (id, key) = sandbox_case(&router, &random_hash()).await;
    let path = format!("/api/hashes/{id}");
    call(&router, send("DELETE", &path, ("x-secret-key", &key), None)).await;
    let (other, _) = sandbox_case(&router, &random_hash()).await;

    // Another replica has claimed the hash.added and isn't done.
    let mut elsewhere = state.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM outbox_events WHERE case_id = $1 AND event_version = 1 FOR UPDATE")
        .bind(id)
        .execute(&mut *elsewhere)
        .await
        .unwrap();
    dispatch_pending(&state.pool, &state.queue).await.unwrap();
    let sent = drain(&state.queue).await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].case_id, other, "other cases don't wait");

    // It dies: its lock goes, and both events are sent, in order.
    elsewhere.rollback().await.unwrap();
    dispatch_pending(&state.pool, &state.queue).await.unwrap();
    let sent: Vec<Event> = drain(&state.queue).await.iter().map(|j| j.event).collect();
    assert_eq!(sent, [Event::HashAdded, Event::HashRemoved]);
    db.drop().await;
}

// ---------- 4. a stale hash.added never wins ----------

type Received = Arc<Mutex<Vec<(Event, i64)>>>;

/// A platform that notes down what it accepts, and answers 500 while `down`. It applies
/// whatever it is sent, with none of the mock platform's own protection.
async fn naive_platform() -> (String, Received, Arc<Mutex<bool>>) {
    let received = Received::default();
    let down = Arc::new(Mutex::new(true));
    let (r, d) = (received.clone(), down.clone());
    let router = Router::new().route(
        "/hook",
        post(move |body: Bytes| async move {
            if *d.lock().unwrap() {
                return StatusCode::INTERNAL_SERVER_ERROR;
            }
            let p: WebhookPayload = serde_json::from_slice(&body).unwrap();
            r.lock().unwrap().push((p.event, p.event_version));
            StatusCode::OK
        }),
    );
    (format!("{}/hook", serve(router).await), received, down)
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_retried_hash_added_is_dropped_after_the_withdrawal() {
    let db = OwnDb::new().await;
    let state = db.state().await;
    let router = app(state.clone());
    let (url, received, down) = naive_platform().await;
    let worker = worker(&state.queue, url);

    let case = pending_case(&state, &router, 1).await;
    approve(&state, &router, &case).await;
    dispatch_pending(&state.pool, &state.queue).await.unwrap();
    assert!(worker.tick().await.unwrap());
    let retrying = state.queue.sizes().await.unwrap().retry;
    assert_eq!(retrying, 1, "the platform is down: the hash.added waits");

    as_victim(&state, &router, &case, "withdraw").await;
    dispatch_pending(&state.pool, &state.queue).await.unwrap();
    *down.lock().unwrap() = false;
    tokio::time::sleep(Duration::from_millis(100)).await; // now its retry is due
    work(&worker).await;
    assert_eq!(*received.lock().unwrap(), [(Event::HashRemoved, 2)]);

    // A dispatcher that was held up since the approval queues the hash.added once more.
    let added = outbox(&state.pool, case.id).await.remove(0);
    assert_eq!(added.event, Event::HashAdded);
    let late = Job {
        payload: added,
        attempt: 0,
        partner_id: None,
        delivery_id: None,
    };
    state.queue.push_all(&[late]).await.unwrap();
    work(&worker).await;
    assert_eq!(*received.lock().unwrap(), [(Event::HashRemoved, 2)]);
    let sizes = state.queue.sizes().await.unwrap();
    assert_eq!((sizes.pending, sizes.retry, sizes.dead), (0, 0, 0));
    db.drop().await;
}

// ---------- crashes and outages ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_crash_between_redis_and_the_commit_repeats_the_same_event_id() {
    let db = OwnDb::new().await;
    let state = db.state().await;
    let router = app(state.clone());
    let base = mock_platform(0.0).await;
    let case = pending_case(&state, &router, 1).await;
    approve(&state, &router, &case).await;

    // Redis takes the job, but "dispatched" is never saved.
    break_commits(&state.pool, "outbox_events").await;
    dispatch_batch(&state.pool, &state.queue, 10)
        .await
        .unwrap_err();
    mend_commits(&state.pool, "outbox_events").await;
    assert_eq!(state.queue.sizes().await.unwrap().pending, 1);
    assert_eq!(counts(&state.pool).await, (1, 1), "still to do");

    // The next round sends it again. The platform sees the repeat for what it is.
    assert_eq!(
        dispatch_pending(&state.pool, &state.queue).await.unwrap(),
        1
    );
    assert_eq!(counts(&state.pool).await, (1, 0));
    assert_eq!(state.queue.sizes().await.unwrap().pending, 2);
    work(&worker(&state.queue, format!("{base}/webhooks/unseen"))).await;
    let stats = get_json(&format!("{base}/stats")).await;
    assert_eq!(
        (&stats["accepted"], &stats["duplicates"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(blocked(&base).await, case.hashes);
    db.drop().await;
}

/// Forwards connections to the real Redis until it is stopped.
async fn redis_proxy() -> (String, JoinHandle<()>) {
    let url = redis_url();
    let target = url.trim_start_matches("redis://").trim_end_matches('/');
    let target = target.to_string();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        // Dropped with the task, which closes every connection.
        let mut open = tokio::task::JoinSet::new();
        loop {
            let (mut inbound, _) = listener.accept().await.unwrap();
            let target = target.clone();
            open.spawn(async move {
                let mut outbound = tokio::net::TcpStream::connect(target).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
            });
        }
    });
    (format!("redis://{addr}"), task)
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn while_redis_is_down_approvals_are_kept_and_sent_later() {
    let db = OwnDb::new().await;
    let mut state = db.state().await;
    let working = state.queue.clone();
    let (url, proxy) = redis_proxy().await;
    state.queue = Queue::connect(&url, &working.keys().prefix).await.unwrap();
    let router = app(state.clone());
    let case = pending_case(&state, &router, 2).await;
    proxy.abort();
    let _ = proxy.await;

    let started = Instant::now();
    let (status, body) = approve(&state, &router, &case).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let took = started.elapsed();
    assert!(took < Duration::from_secs(1), "waited for Redis: {took:?}");
    assert_eq!(status_of(&state.pool, case.id).await, "approved");

    dispatch_pending(&state.pool, &state.queue)
        .await
        .unwrap_err();
    let rows: Vec<(i32, Option<String>, bool)> =
        sqlx::query_as("SELECT attempts, last_error, dispatched_at IS NULL FROM outbox_events")
            .fetch_all(&state.pool)
            .await
            .unwrap();
    assert_eq!(rows.len(), 2);
    for (attempts, last_error, waiting) in rows {
        assert_eq!((attempts, waiting), (1, true));
        assert!(last_error.is_some_and(|e| !e.is_empty()));
    }

    // Redis is back.
    assert_eq!(dispatch_pending(&state.pool, &working).await.unwrap(), 2);
    assert_eq!(drain(&working).await, outbox(&state.pool, case.id).await);
    let noted: i64 =
        sqlx::query_scalar("SELECT count(*) FROM outbox_events WHERE last_error IS NOT NULL")
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(noted, 0);
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn an_event_that_cannot_be_read_does_not_hold_up_the_others() {
    let db = OwnDb::new().await;
    let state = db.state().await;
    let router = app(state.clone());
    let (broken, _) = sandbox_case(&router, &random_hash()).await;
    let (fine, _) = sandbox_case(&router, &random_hash()).await;
    sqlx::query("UPDATE outbox_events SET payload = '{}' WHERE case_id = $1")
        .bind(broken)
        .execute(&state.pool)
        .await
        .unwrap();
    assert_eq!(
        dispatch_pending(&state.pool, &state.queue).await.unwrap(),
        1
    );
    assert_eq!(drain(&state.queue).await[0].case_id, fine);
    assert_eq!(events(&state.pool, fine).await.len(), 1);
    let error: Option<String> =
        sqlx::query_scalar("SELECT last_error FROM outbox_events WHERE case_id = $1")
            .bind(broken)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert!(error.unwrap().starts_with("unreadable payload"));
    db.drop().await;
}
