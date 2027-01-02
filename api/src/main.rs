//! Starts the Unseen API. The app itself is built in `lib.rs`.

use std::{net::SocketAddr, time::Duration};

use sqlx::postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;
use unseen_api::{
    AppState, AuthSettings, CaseSettings, DemoLinks, WebSettings, app, crypto::ComplaintKey,
    expire_cases_before, outbox, partners, retention, reviewer,
};
use unseen_common::{queue::Queue, ssrf::SsrfPolicy};

enum Cli {
    Serve,
    Purge(retention::Command),
    Reviewer(reviewer::ReviewerCommand),
    Partner(partners::PartnerCommand),
}

fn parse_cli(args: &[String]) -> Result<Cli, String> {
    if args.first().map(String::as_str) == Some("reviewer") {
        let rest: Vec<&str> = args[1..].iter().map(String::as_str).collect();
        return reviewer::ReviewerCommand::parse(&rest).map(Cli::Reviewer);
    }
    if args.first().map(String::as_str) == Some("partner") {
        let rest: Vec<&str> = args[1..].iter().map(String::as_str).collect();
        return partners::PartnerCommand::parse(&rest).map(Cli::Partner);
    }
    match retention::Command::parse(args) {
        Ok(retention::Command::Serve) => Ok(Cli::Serve),
        Ok(cmd) => Ok(Cli::Purge(cmd)),
        Err(usage) => Err(format!(
            "{usage}\n\n{}\n\n{}",
            reviewer::CLI_USAGE,
            partners::CLI_USAGE
        )),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = parse_cli(&args).unwrap_or_else(|usage| {
        eprintln!("{usage}");
        std::process::exit(2);
    });

    // Read settings from a .env file if there is one (handy in development).
    dotenvy::dotenv().ok();

    // Logging. Set RUST_LOG=debug for more detail.
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "unseen_api=info,tower_http=debug".into()),
        )
        .init();

    let database_url =
        std::env::var("DATABASE_URL").expect("DATABASE_URL must be set (see .env.example)");
    match command {
        Cli::Purge(cmd) => return purge(&database_url, cmd).await,
        Cli::Reviewer(cmd) => return manage_reviewer(&database_url, cmd).await,
        Cli::Partner(cmd) => return manage_partner(&database_url, cmd).await,
        Cli::Serve => {}
    }
    let redis_url = std::env::var("REDIS_URL").expect("REDIS_URL must be set (see .env.example)");
    // Checked before connecting to anything, so a missing key fails fast.
    let auth = AuthSettings::from_env()?;
    let complaint_key = ComplaintKey::from_env()?;
    let prefix = std::env::var("QUEUE_PREFIX").unwrap_or_else(|_| "unseen".into());
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);

    // A pool keeps a few database connections open and shares them between requests.
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&database_url)
        .await?;

    // Create or update the tables from the files in ./migrations.
    sqlx::migrate!("./migrations").run(&pool).await?;

    // Zero-break bootstrap for existing single-platform Railway / Compose setups.
    let ssrf_policy = SsrfPolicy::from_env();
    if let Err(e) = partners::bootstrap_default_partner(&pool, &complaint_key, &ssrf_policy).await {
        tracing::warn!(error = %e, "could not bootstrap default mock-platform partner");
    }

    // The Redis job queue the worker reads from.
    let queue = Queue::connect(&redis_url, &prefix).await?;
    queue.ping().await?;

    let state = AppState {
        pool,
        queue,
        demo: DemoLinks::from_env(),
        web: WebSettings::from_env(),
        cases: CaseSettings::from_env(),
        auth,
        complaint_key,
    };
    if state.cases.audit_ip_key.is_none() {
        tracing::warn!("AUDIT_IP_KEY is not set: the audit log records no IP information");
    }
    if state.web.allowed_origins.is_empty() {
        tracing::info!("ALLOWED_ORIGINS is empty: browsers on other sites can't call this API");
    }
    tracing::info!(
        two_person_active_threat = state.cases.two_person_active_threat,
        "review dual-control policy loaded"
    );

    // Moves committed webhooks from the database to Redis, for the worker to deliver.
    tokio::spawn(outbox::run(state.pool.clone(), state.queue.clone()));

    // A public demo expires old sandbox cases (and unblocks them) after CASE_TTL_HOURS.
    if let Some(hours) = state.cases.sandbox_ttl_hours {
        tracing::info!(hours, "cases expire automatically");
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(600)).await;
                let cutoff = chrono::Utc::now() - chrono::Duration::hours(hours);
                match expire_cases_before(&state, cutoff).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(n, "expired old cases"),
                    Err(e) => tracing::warn!(error = %e, "could not expire old cases"),
                }
            }
        });
    }

    // Off unless switched on, because what it deletes can't be brought back.
    if retention::automatic(std::env::var("RETENTION_PURGE_ENABLED").ok().as_deref()) {
        tracing::info!("retention: the 30-day deletion runs once a day");
        retention::spawn_daily(state.pool.clone());
    } else {
        tracing::info!("retention: the 30-day deletion is off (RETENTION_PURGE_ENABLED)");
    }

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!("Unseen API listening on http://localhost:{port}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    // `with_connect_info` gives the rate limiter each caller's IP address.
    axum::serve(
        listener,
        app(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

/// `unseen-api partner ...`: manage federation partners via CLI only.
async fn manage_partner(
    database_url: &str,
    command: partners::PartnerCommand,
) -> Result<(), Box<dyn std::error::Error>> {
    let complaint_key = match &command {
        partners::PartnerCommand::Create { .. } | partners::PartnerCommand::RotateSecret { .. } => {
            Some(ComplaintKey::from_env()?)
        }
        _ => None,
    };
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5))
        .connect(database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    let ssrf_policy = SsrfPolicy::from_env();
    partners::run_cli(&pool, command, complaint_key.as_ref(), &ssrf_policy).await
}

/// `unseen-api purge`: run the 30-day deletion once and say what it did. Needs only the
/// database, whose tables the API must have updated already.
async fn purge(
    database_url: &str,
    command: retention::Command,
) -> Result<(), Box<dyn std::error::Error>> {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5))
        .connect(database_url)
        .await?;
    let now = chrono::Utc::now();
    if command == retention::Command::DryRun {
        let report = retention::dry_run(&pool, now).await?;
        println!("DRY RUN: nothing was deleted. This is what would be:\n{report}");
    } else {
        let report = retention::purge(&pool, now).await?;
        println!("Deleted for good:\n{report}");
    }
    Ok(())
}

/// `unseen-api reviewer ...`: manage individual reviewer accounts via CLI only.
async fn manage_reviewer(
    database_url: &str,
    command: reviewer::ReviewerCommand,
) -> Result<(), Box<dyn std::error::Error>> {
    let complaint_key = match &command {
        reviewer::ReviewerCommand::EnrollTotp { .. } => Some(ComplaintKey::from_env()?),
        _ => None,
    };
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5))
        .connect(database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    reviewer::run_cli(&pool, command, complaint_key.as_ref()).await
}
