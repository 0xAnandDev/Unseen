//! Phase 3, milestone 6: the 30-day deletion and "Delete my details now".
//! Needs Postgres and Redis, like `tests/cases.rs`. Every test makes a database of its own,
//! because the job looks at all cases, and the other tests' cases must not be touched.

use std::net::SocketAddr;

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode},
};
use chrono::{DateTime, Duration, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use unseen_api::{
    AppState, AuthSettings, CaseSettings, DemoLinks, WebSettings, app, audit,
    crypto::ComplaintKey,
    outbox,
    retention::{Report, dry_run, purge},
    session::{self, SCOPE_READ},
};
use unseen_common::{job::Event, queue::Queue};
use uuid::Uuid;

const COMPLAINT: &str = "/api/cases/me/complaint";
const REPORTS: &str = "/api/cases/me/reports";
const DETAILS: &str = "/api/cases/me/details";

struct TestDb {
    admin: PgPool,
    name: String,
    state: AppState,
    app: Router,
}

impl TestDb {
    async fn new() -> Self {
        dotenvy::dotenv().ok();
        let url = std::env::var("DATABASE_URL").expect("DATABASE_URL (see .env.example)");
        let connect = |url: String| {
            PgPoolOptions::new()
                .max_connections(3)
                .connect_lazy(&url)
                .unwrap()
        };
        let admin = connect(url.clone());
        let name = format!("unseen_ret_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE DATABASE {name}"))
            .execute(&admin)
            .await
            .unwrap();
        let (base, _) = url.rsplit_once('/').unwrap();
        let pool = connect(format!("{base}/{name}"));
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        let redis = std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into());
        let state = AppState {
            pool,
            queue: Queue::connect(&redis, &format!("unseen-test-{}", Uuid::new_v4()))
                .await
                .expect("Redis must be running"),
            demo: DemoLinks::default(),
            web: WebSettings::default(),
            cases: CaseSettings::default(),
            auth: AuthSettings::random(),
            complaint_key: ComplaintKey::generate(),
        };
        TestDb {
            admin,
            name,
            app: app(state.clone()),
            state,
        }
    }

    /// The chain must hold at the end of every test. Then the database goes.
    async fn finish(self) {
        self.assert_chain().await;
        self.state.pool.close().await;
        sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .execute(&self.admin)
            .await
            .unwrap();
    }

    async fn assert_chain(&self) {
        assert_eq!(audit::verify_chain(&self.state.pool).await.unwrap(), None);
    }

    /// An intake case with two fingerprints, a complaint and a tracker.
    async fn case(&self) -> (Uuid, String) {
        let hash = || format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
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
            "hashes": [hash(), hash()],
        });
        let (status, created) = self.call("POST", "/api/cases", "", Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let id: Uuid = created["case_id"].as_str().unwrap().parse().unwrap();
        let token = session::issue(&self.state.auth.case_jwt_key, id, 0, Utc::now().timestamp());
        self.save_details(&token.token).await;
        (id, token.token)
    }

    async fn save_details(&self, token: &str) {
        let complaint = json!({
            "category": "harassment",
            "incident_at": "2026-12-20T00:00:00Z",
            "narrative": "SECRETWORD happened",
            "anonymous": true,
        });
        let (status, body) = self.call("PUT", COMPLAINT, token, Some(complaint)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        self.save_reports(token).await;
    }

    async fn save_reports(&self, token: &str) {
        let reports = json!({ "reports": [{
            "platform": "SECRETWORD", "law": "in", "sent_at": "2026-12-20T00:00:00Z",
            "reference_number": null, "outcome": "waiting", "esafety_notice_at": null,
        }] });
        let (status, body) = self.call("PUT", REPORTS, token, Some(reports)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// Put a case in a status, with every date in it `age` ago.
    async fn age(&self, id: Uuid, status: &str, age: Duration) {
        let at = Utc::now() - age;
        for sql in [
            "UPDATE cases SET status = $3::case_status, created_at = $2, status_changed_at = $2 WHERE id = $1",
            "UPDATE case_complaints SET created_at = $2, updated_at = $2 WHERE case_id = $1 AND $3 <> ''",
            "UPDATE case_reports SET created_at = $2, updated_at = $2 WHERE case_id = $1 AND $3 <> ''",
        ] {
            sqlx::query(sql)
                .bind(id)
                .bind(at)
                .bind(status)
                .execute(&self.state.pool)
                .await
                .unwrap();
        }
    }

    async fn aged_case(&self, status: &str, age: Duration) -> Uuid {
        let (id, _) = self.case().await;
        self.age(id, status, age).await;
        id
    }

    /// How many rows a case has: (case, answers, fingerprints, complaint, tracker).
    async fn rows(&self, id: Uuid) -> (i64, i64, i64, i64, i64) {
        sqlx::query_as(
            r#"SELECT (SELECT count(*) FROM cases WHERE id = $1),
                      (SELECT count(*) FROM case_attestations WHERE case_id = $1),
                      (SELECT count(*) FROM hashes WHERE case_id = $1),
                      (SELECT count(*) FROM case_complaints WHERE case_id = $1),
                      (SELECT count(*) FROM case_reports WHERE case_id = $1)"#,
        )
        .bind(id)
        .fetch_one(&self.state.pool)
        .await
        .unwrap()
    }

    /// Every row of every table, to see that nothing at all changed.
    async fn everything(&self) -> Vec<String> {
        let mut all = Vec::new();
        for table in [
            "cases",
            "case_attestations",
            "hashes",
            "case_complaints",
            "case_reports",
            "outbox_events",
            "audit_logs",
        ] {
            let rows: Vec<String> = sqlx::query_scalar(&format!(
                "SELECT row_to_json(t)::text FROM {table} t ORDER BY 1"
            ))
            .fetch_all(&self.state.pool)
            .await
            .unwrap();
            all.extend(rows);
        }
        all
    }

    async fn audit(&self, id: Uuid) -> Vec<(String, String, Value)> {
        sqlx::query_as(
            "SELECT actor_type, action, details FROM audit_logs WHERE case_id = $1 ORDER BY id",
        )
        .bind(id)
        .fetch_all(&self.state.pool)
        .await
        .unwrap()
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(path);
        if !token.is_empty() {
            req = req.header("authorization", format!("Bearer {token}"));
        }
        let mut req = match body {
            Some(b) => req
                .header("content-type", "application/json")
                .body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        // A new address each time, so rate limits stay out of the way.
        let ip: [u8; 16] = *Uuid::new_v4().as_bytes();
        let ip = [10, ip[0], ip[1], ip[2]];
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((ip, 5555))));
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

const FULL: (i64, i64, i64, i64, i64) = (1, 1, 2, 1, 1);
const EMPTIED: (i64, i64, i64, i64, i64) = (1, 1, 0, 0, 0);
const GONE: (i64, i64, i64, i64, i64) = (0, 0, 0, 0, 0);

fn just_under() -> Duration {
    Duration::days(30) - Duration::minutes(5)
}
fn just_over() -> Duration {
    Duration::days(30) + Duration::minutes(5)
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn each_rule_starts_at_30_days_and_not_before() {
    let db = TestDb::new().await;
    let mut before = Vec::new();
    let mut after = Vec::new();
    for status in ["submitted", "withdrawn", "rejected"] {
        before.push(db.aged_case(status, just_under()).await);
        after.push(db.aged_case(status, just_over()).await);
    }

    let report = purge(&db.state.pool, Utc::now()).await.unwrap();
    assert_eq!(
        report,
        Report {
            unsubmitted_cases: 1,
            ended_cases: 2,
            complaints: 3,
            trackers: 3,
            fingerprints: 6,
            skipped: 0,
        }
    );
    for id in before {
        assert_eq!(db.rows(id).await, FULL, "not 30 days yet");
    }
    assert_eq!(db.rows(after[0]).await, GONE, "never submitted: all of it");
    for id in &after[1..] {
        assert_eq!(db.rows(*id).await, EMPTIED, "the case itself stays");
    }

    // The log outlives the case, and says only which rule it was.
    let last = db.audit(after[0]).await.pop().unwrap();
    assert_eq!(
        last,
        (
            "system".into(),
            "case.purged".into(),
            json!({ "rule": "never_submitted", "after_days": 30 })
        )
    );
    let last = db.audit(after[1]).await.pop().unwrap();
    assert_eq!(
        last,
        (
            "system".into(),
            "case.details_purged".into(),
            json!({ "rule": "ended", "after_days": 30 })
        )
    );
    db.finish().await;
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn approved_and_waiting_cases_are_kept_however_old() {
    let db = TestDb::new().await;
    let approved = db.aged_case("approved", Duration::days(1000)).await;
    let waiting = db.aged_case("pending_review", Duration::days(1000)).await;
    // Opened long ago, but withdrawn or rejected only now: the 30 days start then.
    let ended = db.aged_case("withdrawn", Duration::days(1000)).await;
    sqlx::query("UPDATE cases SET status_changed_at = now() WHERE id = $1")
        .bind(ended)
        .execute(&db.state.pool)
        .await
        .unwrap();

    let report = purge(&db.state.pool, Utc::now()).await.unwrap();
    assert_eq!(report, Report::default());
    for id in [approved, waiting, ended] {
        assert_eq!(db.rows(id).await, FULL);
    }

    // Once the approved case is withdrawn, its 30 days start too.
    let token = session::issue(
        &db.state.auth.case_jwt_key,
        approved,
        0,
        Utc::now().timestamp(),
    );
    let (status, _) = db
        .call("POST", "/api/cases/me/withdraw", &token.token, None)
        .await;
    assert_eq!(status, StatusCode::OK);
    purge(&db.state.pool, Utc::now() + just_under())
        .await
        .unwrap();
    assert_eq!(db.rows(approved).await, FULL);
    purge(&db.state.pool, Utc::now() + just_over())
        .await
        .unwrap();
    assert_eq!(db.rows(approved).await, EMPTIED);
    db.finish().await;
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_dry_run_reports_the_same_and_changes_nothing() {
    let db = TestDb::new().await;
    for status in ["submitted", "withdrawn", "rejected", "approved"] {
        db.aged_case(status, just_over()).await;
    }
    let before = db.everything().await;
    let now = Utc::now();
    let planned = dry_run(&db.state.pool, now).await.unwrap();
    assert_eq!((planned.unsubmitted_cases, planned.ended_cases), (1, 2));
    assert_eq!(db.everything().await, before, "not one row changed");

    assert_eq!(purge(&db.state.pool, now).await.unwrap(), planned);
    assert_ne!(db.everything().await, before);
    assert_eq!(
        dry_run(&db.state.pool, now).await.unwrap(),
        Report::default()
    );
    db.finish().await;
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_second_run_changes_nothing_and_two_at_once_do_the_work_once() {
    let db = TestDb::new().await;
    let mut ids = Vec::new();
    for status in ["submitted", "withdrawn", "rejected"] {
        ids.push(db.aged_case(status, just_over()).await);
    }
    let now = Utc::now();
    let (a, b) = tokio::join!(purge(&db.state.pool, now), purge(&db.state.pool, now));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.unsubmitted_cases + b.unsubmitted_cases, 1);
    assert_eq!(a.ended_cases + b.ended_cases, 2);
    for id in ids {
        let purged = db.audit(id).await;
        let purged = purged.iter().filter(|r| r.1.ends_with("purged")).count();
        assert_eq!(purged, 1, "one audit row, not two");
    }
    db.assert_chain().await;

    let after = db.everything().await;
    assert_eq!(purge(&db.state.pool, now).await.unwrap(), Report::default());
    assert_eq!(db.everything().await, after);
    db.finish().await;
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_case_in_use_is_left_for_the_next_run() {
    let db = TestDb::new().await;
    let id = db.aged_case("submitted", just_over()).await;
    let mut someone = db.state.pool.begin().await.unwrap();
    sqlx::query("UPDATE cases SET status = 'pending_review' WHERE id = $1")
        .bind(id)
        .execute(&mut *someone)
        .await
        .unwrap();
    let report = purge(&db.state.pool, Utc::now()).await.unwrap();
    assert_eq!((report.skipped, report.unsubmitted_cases), (1, 0));
    someone.commit().await.unwrap();
    // Sent for review in the meantime, so it isn't due any more.
    assert_eq!(
        purge(&db.state.pool, Utc::now()).await.unwrap(),
        Report::default()
    );
    assert_eq!(db.rows(id).await, FULL);
    db.finish().await;
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn a_tracker_saved_after_the_case_ended_gets_its_own_30_days() {
    let db = TestDb::new().await;
    let (id, token) = db.case().await;
    db.age(id, "rejected", just_over()).await;
    db.save_reports(&token).await; // a notice still counts after the rejection

    purge(&db.state.pool, Utc::now()).await.unwrap();
    assert_eq!(db.rows(id).await, (1, 1, 0, 0, 1), "only the tracker stays");
    purge(&db.state.pool, Utc::now() + just_over())
        .await
        .unwrap();
    assert_eq!(db.rows(id).await, EMPTIED);
    db.finish().await;
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn demo_cases_lose_only_withdrawn_fingerprints() {
    let db = TestDb::new().await;
    let mut ids = Vec::new();
    for status in ["approved", "expired", "withdrawn"] {
        let hash = "ab".repeat(32);
        let (code, body) = db
            .call("POST", "/api/hashes", "", Some(json!({ "hash": hash })))
            .await;
        assert_eq!(code, StatusCode::CREATED);
        let id: Uuid = body["case_id"].as_str().unwrap().parse().unwrap();
        db.age(id, status, just_over()).await;
        ids.push(id);
    }
    purge(&db.state.pool, Utc::now()).await.unwrap();
    assert_eq!(db.rows(ids[0]).await, (1, 0, 1, 0, 0));
    assert_eq!(db.rows(ids[1]).await, (1, 0, 1, 0, 0));
    assert_eq!(db.rows(ids[2]).await, (1, 0, 0, 0, 0));
    db.finish().await;
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn after_the_deletion_the_person_still_gets_answers() {
    let db = TestDb::new().await;
    let (id, token) = db.case().await;
    let (gone, gone_token) = db.case().await;
    db.age(id, "rejected", just_over()).await;
    db.age(gone, "submitted", just_over()).await;
    purge(&db.state.pool, Utc::now()).await.unwrap();

    let (status, case) = db.call("GET", "/api/cases/me", &token, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (&case["status"], &case["hash_count"]),
        (&json!("rejected"), &json!(0))
    );
    assert!(case["details_deleted_at"].is_string());
    let (status, _) = db.call("GET", COMPLAINT, &token, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A deleted case looks like one that never existed.
    let (status, body) = db.call("GET", "/api/cases/me", &gone_token, None).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::UNAUTHORIZED, &json!("invalid_token"))
    );
    db.finish().await;
}

// ---------- DELETE /api/cases/me/details ----------

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn deleting_my_details_now_works_in_every_status_and_only_for_my_case() {
    let db = TestDb::new().await;
    let (other, _) = db.case().await;
    for case_status in [
        "submitted",
        "pending_review",
        "approved",
        "rejected",
        "withdrawn",
        "expired",
    ] {
        let (id, token) = db.case().await;
        db.age(id, case_status, Duration::zero()).await;
        let (status, body) = db.call("DELETE", DETAILS, &token, None).await;
        assert_eq!(status, StatusCode::OK, "{case_status}: {body}");
        assert_eq!(body["deleted"], true);
        let at: DateTime<Utc> = body["details_deleted_at"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!((Utc::now() - at).num_seconds().abs() < 60);
        assert_eq!(
            db.rows(id).await,
            (1, 1, 2, 0, 0),
            "{case_status}: the case and its fingerprints stay"
        );
        assert_eq!(
            db.audit(id).await.pop().unwrap(),
            ("victim".into(), "case.details_deleted".into(), json!({}))
        );

        let (status, _) = db.call("GET", COMPLAINT, &token, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (_, reports) = db.call("GET", REPORTS, &token, None).await;
        assert_eq!(reports, json!({ "reports": [], "updated_at": null }));
        let (_, case) = db.call("GET", "/api/cases/me", &token, None).await;
        assert_eq!(case["status"], case_status);
        assert_eq!(case["details_deleted_at"], body["details_deleted_at"]);

        // Again: nothing left, no second audit row, the same date.
        let audited = db.audit(id).await.len();
        let (status, again) = db.call("DELETE", DETAILS, &token, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(again["deleted"], false);
        assert_eq!(again["details_deleted_at"], body["details_deleted_at"]);
        assert_eq!(db.audit(id).await.len(), audited);
    }
    assert_eq!(db.rows(other).await, FULL, "nobody else's");
    let logs: Vec<String> = sqlx::query_scalar("SELECT row_to_json(t)::text FROM audit_logs t")
        .fetch_all(&db.state.pool)
        .await
        .unwrap();
    assert!(!logs.join("").contains("SECRETWORD"));
    db.finish().await;
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn an_open_case_can_save_new_details_after_deleting() {
    let db = TestDb::new().await;
    let (id, token) = db.case().await;
    db.call("DELETE", DETAILS, &token, None).await;
    db.save_details(&token).await;
    assert_eq!(db.rows(id).await, FULL);
    let (_, body) = db.call("DELETE", DETAILS, &token, None).await;
    assert_eq!(body["deleted"], true);
    db.finish().await;
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn deleting_my_details_needs_a_session_that_may_write() {
    let db = TestDb::new().await;
    let (id, _) = db.case().await;
    let key = &db.state.auth.case_jwt_key;
    let mut claims = session::issue(key, id, 0, Utc::now().timestamp()).claims;
    claims.scope = vec![SCOPE_READ.into()];
    let read_only = session::sign(key, &claims);
    for (token, expected) in [
        ("", StatusCode::UNAUTHORIZED),
        ("not.a.jwt", StatusCode::UNAUTHORIZED),
        (read_only.as_str(), StatusCode::FORBIDDEN),
    ] {
        let (status, _) = db.call("DELETE", DETAILS, token, None).await;
        assert_eq!(status, expected);
    }
    assert_eq!(db.rows(id).await, FULL);
    db.finish().await;
}

#[tokio::test]
#[ignore = "needs Postgres and Redis"]
async fn fingerprints_in_the_outbox_go_too_but_never_an_unsent_removal() {
    let db = TestDb::new().await;
    let pool = &db.state.pool;
    let (id, _) = db.case().await;
    db.age(id, "approved", Duration::zero()).await;
    let mut tx = pool.begin().await.unwrap();
    for event in [Event::HashAdded, Event::HashRemoved] {
        outbox::record(&mut tx, id, event, &["ab".repeat(32)])
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    let sent = async |event: Event| {
        sqlx::query("UPDATE outbox_events SET dispatched_at = now() WHERE event_type = $1")
            .bind(event.as_str())
            .execute(pool)
            .await
            .unwrap();
    };
    let left = async || -> Vec<String> {
        sqlx::query_scalar("SELECT event_type FROM outbox_events WHERE case_id = $1 ORDER BY id")
            .bind(id)
            .fetch_all(pool)
            .await
            .unwrap()
    };
    sent(Event::HashAdded).await;
    db.age(id, "withdrawn", just_under()).await;
    purge(pool, Utc::now()).await.unwrap();
    assert_eq!(left().await, ["hash.added", "hash.removed"], "not due yet");

    // Due, but Redis has been down since the withdrawal: the platform still has to hear of it.
    db.age(id, "withdrawn", just_over()).await;
    purge(pool, Utc::now()).await.unwrap();
    assert_eq!(db.rows(id).await, EMPTIED);
    assert_eq!(left().await, ["hash.removed"]);
    assert_eq!(
        purge(pool, Utc::now()).await.unwrap(),
        Report::default(),
        "nothing more to do until it is sent"
    );

    // Once it is, the next run takes it.
    sent(Event::HashRemoved).await;
    assert_eq!(purge(pool, Utc::now()).await.unwrap().ended_cases, 1);
    assert!(left().await.is_empty());
    assert_eq!(purge(pool, Utc::now()).await.unwrap(), Report::default());
    db.finish().await;
}
