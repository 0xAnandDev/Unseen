//! Shared by the integration tests.
#![allow(dead_code)] // each test file uses only some of it

use sqlx::{PgPool, postgres::PgPoolOptions};
use unseen_api::{
    AppState, AuthSettings, CaseSettings, DemoLinks, WebSettings, crypto::ComplaintKey,
};
use unseen_common::{
    job::{Event, WebhookPayload},
    queue::Queue,
};
use uuid::Uuid;

/// The database `name` on the server `DATABASE_URL` points at.
fn url_of(name: &str) -> String {
    let url = database_url();
    let (base, _) = url.rsplit_once('/').unwrap();
    format!("{base}/{name}")
}

fn database_url() -> String {
    dotenvy::dotenv().ok();
    std::env::var("DATABASE_URL").expect("DATABASE_URL (see .env.example)")
}

pub fn redis_url() -> String {
    dotenvy::dotenv().ok();
    std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into())
}

pub fn random_hash() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// A pool on `unseen_test`, a database next to the one in `DATABASE_URL`, made on first use.
/// Not that one itself: an API running on it would send the tests' webhooks for real.
/// Tests here only look at their own cases, and never run the dispatcher, which takes every
/// case's events. For that, use [`OwnDb`].
pub async fn shared_pool(max_connections: u32) -> PgPool {
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&database_url())
        .await
        .expect("Postgres must be running");
    if let Err(e) = sqlx::query("CREATE DATABASE unseen_test")
        .execute(&admin)
        .await
    {
        // 42P04: it exists. 23505: another test is making it at this very moment.
        let code = e.as_database_error().and_then(|e| e.code());
        assert!(matches!(code.as_deref(), Some("42P04" | "23505")), "{e}");
    }
    admin.close().await;
    let pool = PgPoolOptions::new()
        .max_connections(max_connections)
        .connect(&url_of("unseen_test"))
        .await
        .unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    pool
}

/// A database for one test.
pub struct OwnDb {
    admin: PgPool,
    name: String,
    pub pool: PgPool,
}

impl OwnDb {
    pub async fn new() -> Self {
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy(&database_url())
            .unwrap();
        let name = format!("unseen_own_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE DATABASE {name}"))
            .execute(&admin)
            .await
            .expect("Postgres must be running");
        let pool = PgPoolOptions::new()
            .max_connections(6)
            .connect(&url_of(&name))
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        OwnDb { admin, name, pool }
    }

    /// An app on this database, with a queue of its own.
    pub async fn state(&self) -> AppState {
        AppState {
            pool: self.pool.clone(),
            queue: Queue::connect(&redis_url(), &format!("unseen-test-{}", Uuid::new_v4()))
                .await
                .expect("Redis must be running"),
            demo: DemoLinks::default(),
            web: WebSettings::default(),
            cases: CaseSettings::default(),
            auth: AuthSettings::random(),
            complaint_key: ComplaintKey::generate(),
        }
    }

    pub async fn drop(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

/// A case's webhooks in the outbox, oldest first.
pub async fn outbox(pool: &PgPool, case_id: Uuid) -> Vec<WebhookPayload> {
    let rows: Vec<serde_json::Value> =
        sqlx::query_scalar("SELECT payload FROM outbox_events WHERE case_id = $1 ORDER BY id")
            .bind(case_id)
            .fetch_all(pool)
            .await
            .unwrap();
    rows.into_iter()
        .map(|p| serde_json::from_value(p).unwrap())
        .collect()
}

/// The same, as (event, version, hash).
pub async fn events(pool: &PgPool, case_id: Uuid) -> Vec<(Event, i64, String)> {
    outbox(pool, case_id)
        .await
        .into_iter()
        .map(|p| (p.event, p.event_version, p.hash))
        .collect()
}
