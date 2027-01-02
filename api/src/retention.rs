//! Deleting what is no longer needed: the 30-day retention job, and the person's own
//! "Delete my details now" (`DELETE /api/cases/me/details`).
//!
//! | What | Deleted |
//! |---|---|
//! | Real cases opened but never submitted | the whole case, 30 days after it was opened |
//! | Withdrawn and rejected cases | complaint, takedown tracker and fingerprints, 30 days after the case ended |
//! | Cases waiting for review, and approved ones | nothing |
//! | Audit log | nothing, ever |
//!
//! The webhooks in the outbox hold the fingerprints too, so they go together with them. Only
//! one that Redis hasn't taken yet stays until it has: a `hash.removed` must reach platforms.
//!
//! A tracker saved after its case ended is kept for 30 days from the last save, because a
//! notice still counts after a reviewer rejected the case.
//!
//! The job can't be undone, so it never runs by accident: `unseen-api purge --dry-run` only
//! reports, `unseen-api purge --execute` deletes, and the daily run inside the API is off
//! unless `RETENTION_PURGE_ENABLED=true`. Running it twice is safe: the second run finds
//! nothing, and writes nothing.

use axum::{Json, extract::State};
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::{PgExecutor, PgPool, Postgres, Transaction};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::AppState;
use crate::audit::{self, Actor};
use crate::cases::CaseStatus;
use crate::client_ip::ClientIp;
use crate::error::{ApiError, ErrorBody};
use crate::session::{CaseSession, SCOPE_WRITE};

/// How long data is kept once it is no longer needed.
pub const RETENTION_DAYS: i64 = 30;

/// What `unseen-api` was started to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// No arguments: run the API.
    Serve,
    /// `purge --dry-run`: report what the job would delete.
    DryRun,
    /// `purge --execute`: delete it.
    Purge,
}

impl Command {
    /// Read the command line, without the program's name. Anything unexpected is refused, so
    /// a typo neither deletes anything nor starts a second API.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args[..] {
            [] => Ok(Command::Serve),
            ["purge", "--dry-run"] => Ok(Command::DryRun),
            ["purge", "--execute"] => Ok(Command::Purge),
            _ => Err("usage: unseen-api                    run the API\n       \
                      unseen-api purge --dry-run    show what the 30-day deletion would delete\n       \
                      unseen-api purge --execute    delete it for good"
                .into()),
        }
    }
}

/// Whether the API runs the job by itself once a day. Only `RETENTION_PURGE_ENABLED=true`
/// (or `1`) switches it on.
pub fn automatic(setting: Option<&str>) -> bool {
    matches!(setting.map(str::trim), Some("true" | "1"))
}

/// What one run deleted or, for a dry run, would delete. Counts only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Cases deleted as a whole because they were never submitted.
    pub unsubmitted_cases: u64,
    /// Withdrawn or rejected cases that lost their details and fingerprints.
    pub ended_cases: u64,
    /// Complaints, trackers and fingerprints deleted with either kind.
    pub complaints: u64,
    pub trackers: u64,
    pub fingerprints: u64,
    /// Due, but in use at that moment. The next run takes them.
    pub skipped: u64,
}

impl Report {
    fn add(&mut self, due: &Due) {
        if due.never_submitted() {
            self.unsubmitted_cases += 1;
        } else {
            self.ended_cases += 1;
        }
        self.complaints += u64::from(due.complaint);
        self.trackers += u64::from(due.reports);
        self.fingerprints += due.hashes as u64;
    }
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "never submitted, whole case:  {}",
            self.unsubmitted_cases
        )?;
        writeln!(f, "withdrawn or rejected:        {}", self.ended_cases)?;
        writeln!(f, "together these hold")?;
        writeln!(f, "  incident details:           {}", self.complaints)?;
        writeln!(f, "  takedown trackers:          {}", self.trackers)?;
        writeln!(f, "  fingerprints:               {}", self.fingerprints)?;
        write!(f, "skipped, in use right now:    {}", self.skipped)
    }
}

/// A case with something to delete, and what.
#[derive(Debug, sqlx::FromRow)]
struct Due {
    id: Uuid,
    status: CaseStatus,
    complaint: bool,
    reports: bool,
    hashes: i64,
}

impl Due {
    fn never_submitted(&self) -> bool {
        self.status == CaseStatus::Submitted
    }
}

/// The retention schedule. The dry run and the real one both go by this query.
/// `only`: look at this case alone.
async fn due(
    db: impl PgExecutor<'_>,
    cutoff: DateTime<Utc>,
    only: Option<Uuid>,
) -> Result<Vec<Due>, sqlx::Error> {
    sqlx::query_as(
        r#"
        SELECT id, status, complaint, reports, hashes FROM (
            SELECT c.id, c.status, c.created_at,
                   EXISTS (SELECT 1 FROM case_complaints x WHERE x.case_id = c.id) AS complaint,
                   EXISTS (SELECT 1 FROM case_reports r WHERE r.case_id = c.id
                           AND (c.status = 'submitted' OR r.updated_at < $1)) AS reports,
                   (SELECT count(*) FROM hashes h WHERE h.case_id = c.id) AS hashes,
                   EXISTS (SELECT 1 FROM outbox_events o WHERE o.case_id = c.id
                           AND o.dispatched_at IS NOT NULL)
                   OR EXISTS (SELECT 1 FROM partner_deliveries d WHERE d.case_id = c.id
                              AND NOT EXISTS (
                                  SELECT 1 FROM outbox_events o2
                                  WHERE o2.event_id = d.event_id AND o2.dispatched_at IS NULL
                              )) AS webhooks
            FROM cases c
            WHERE ($2::uuid IS NULL OR c.id = $2)
              AND ((c.status = 'submitted' AND c.kind = 'intake' AND c.created_at < $1)
                   OR (c.status IN ('withdrawn', 'rejected') AND c.status_changed_at < $1))
        ) q
        WHERE status = 'submitted' OR complaint OR reports OR hashes > 0 OR webhooks
        ORDER BY created_at, id
        "#,
    )
    .bind(cutoff)
    .bind(only)
    .fetch_all(db)
    .await
}

/// What [`purge`] would delete at `now`. The transaction is read-only, so PostgreSQL itself
/// refuses any change.
pub async fn dry_run(pool: &PgPool, now: DateTime<Utc>) -> Result<Report, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION READ ONLY")
        .execute(&mut *tx)
        .await?;
    let mut report = Report::default();
    for case in due(&mut *tx, now - Duration::days(RETENTION_DAYS), None).await? {
        report.add(&case);
    }
    tx.rollback().await?;
    Ok(report)
}

/// Delete everything whose time is up at `now`. Each case is its own transaction, with its
/// audit row in it, so a run that is cut off loses nothing and the next one goes on from there.
pub async fn purge(pool: &PgPool, now: DateTime<Utc>) -> Result<Report, sqlx::Error> {
    let cutoff = now - Duration::days(RETENTION_DAYS);
    let mut report = Report::default();
    for Due { id, .. } in due(pool, cutoff, None).await? {
        let mut tx = pool.begin().await?;
        let locked: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM cases WHERE id = $1 FOR UPDATE SKIP LOCKED")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        if locked.is_none() {
            report.skipped += 1;
            continue;
        }
        // Looked at again now that nobody else can change it: it may just have been submitted,
        // or another run got here first.
        let Some(case) = due(&mut *tx, cutoff, Some(id)).await?.pop() else {
            continue;
        };
        if case.never_submitted() {
            // Its fingerprints, answers, complaint and tracker go with it (ON DELETE CASCADE).
            sqlx::query("DELETE FROM cases WHERE id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        } else {
            for sql in [
                "DELETE FROM hashes WHERE case_id = $1",
                "DELETE FROM partner_deliveries d WHERE d.case_id = $1 AND NOT EXISTS (SELECT 1 FROM outbox_events o WHERE o.event_id = d.event_id AND o.dispatched_at IS NULL)",
                "DELETE FROM outbox_events WHERE case_id = $1 AND dispatched_at IS NOT NULL",
            ] {
                sqlx::query(sql).bind(id).execute(&mut *tx).await?;
            }
            // Saving a tracker doesn't lock the case, so its age is checked once more here.
            delete_details(&mut tx, id, Some(cutoff)).await?;
        }
        let (action, rule) = if case.never_submitted() {
            ("case.purged", "never_submitted")
        } else {
            ("case.details_purged", "ended")
        };
        audit::append(
            &mut tx,
            &Actor::system(),
            action,
            Some(id),
            json!({ "rule": rule, "after_days": RETENTION_DAYS }),
        )
        .await?;
        tx.commit().await?;
        report.add(&case);
    }
    Ok(report)
}

/// Delete a case's complaint and tracker (only one last saved before `reports_before`, if
/// given) and note when. The caller holds the case's lock. Returns the time if there was
/// anything to delete.
async fn delete_details(
    tx: &mut Transaction<'_, Postgres>,
    case_id: Uuid,
    reports_before: Option<DateTime<Utc>>,
) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    let complaint = sqlx::query("DELETE FROM case_complaints WHERE case_id = $1")
        .bind(case_id)
        .execute(&mut **tx)
        .await?;
    let reports = sqlx::query(
        "DELETE FROM case_reports WHERE case_id = $1 AND ($2::timestamptz IS NULL OR updated_at < $2)",
    )
    .bind(case_id)
    .bind(reports_before)
    .execute(&mut **tx)
    .await?;
    if complaint.rows_affected() + reports.rows_affected() == 0 {
        return Ok(None);
    }
    sqlx::query_scalar(
        "UPDATE cases SET details_deleted_at = now() WHERE id = $1 RETURNING details_deleted_at",
    )
    .bind(case_id)
    .fetch_one(&mut **tx)
    .await
}

// ---------- DELETE /api/cases/me/details ----------

/// What became of the saved details.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeletedDetails {
    /// `false` if there was nothing saved to delete.
    pub deleted: bool,
    /// When saved details were last deleted, now or earlier; `null` if never.
    pub details_deleted_at: Option<DateTime<Utc>>,
}

/// Delete the signed-in case's complaint and takedown tracker at once and for good. Possible
/// whatever the case's status is, and safe to repeat. The case, its status and its
/// fingerprints stay: withdraw the case to stop platforms from blocking the images.
#[utoipa::path(
    delete,
    path = "/api/cases/me/details",
    tag = "cases",
    security(("case_session" = ["case:write"])),
    responses(
        (status = 200, description = "Nothing is saved any more", body = DeletedDetails),
        (status = 401, description = "No valid case session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `case:write` (`insufficient_scope`)", body = ErrorBody),
    )
)]
pub async fn delete_my_details(
    State(state): State<AppState>,
    session: CaseSession,
    ip: ClientIp,
) -> Result<Json<DeletedDetails>, ApiError> {
    session.require(SCOPE_WRITE)?;
    let case_id = session.case_id;
    let mut tx = state.pool.begin().await?;
    let earlier: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT details_deleted_at FROM cases WHERE id = $1 FOR UPDATE")
            .bind(case_id)
            .fetch_one(&mut *tx)
            .await?;
    let now = delete_details(&mut tx, case_id, None).await?;
    if now.is_some() {
        // That it happened, and nothing about what there was.
        audit::append(
            &mut tx,
            &ip.victim(&state),
            "case.details_deleted",
            Some(case_id),
            json!({}),
        )
        .await?;
        tx.commit().await?;
        tracing::info!(%case_id, "saved details deleted by the person");
    }
    Ok(Json(DeletedDetails {
        deleted: now.is_some(),
        details_deleted_at: now.or(earlier),
    }))
}

/// Run the job by itself: 10 minutes after the API starts, then once a day.
pub fn spawn_daily(pool: PgPool) {
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(600)).await;
        loop {
            match purge(&pool, Utc::now()).await {
                Ok(report) => tracing::info!(?report, "retention: deleted what was due"),
                Err(e) => {
                    tracing::warn!(error = %e, "retention: run failed, trying again tomorrow")
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(24 * 3600)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, String> {
        Command::parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn only_the_exact_commands_are_accepted() {
        assert_eq!(parse(&[]), Ok(Command::Serve));
        assert_eq!(parse(&["purge", "--dry-run"]), Ok(Command::DryRun));
        assert_eq!(parse(&["purge", "--execute"]), Ok(Command::Purge));
        for wrong in [
            &["purge"][..],
            &["purge", "--dryrun"],
            &["purge", "--execute", "--dry-run"],
            &["--dry-run"],
            &["prune"],
        ] {
            assert!(parse(wrong).unwrap_err().contains("--dry-run"), "{wrong:?}");
        }
    }

    #[test]
    fn the_daily_run_is_off_unless_switched_on() {
        for off in [
            None,
            Some(""),
            Some("false"),
            Some("0"),
            Some("yes"),
            Some("dry-run"),
        ] {
            assert!(!automatic(off), "{off:?}");
        }
        assert!(automatic(Some("true")) && automatic(Some(" 1 ")));
    }
}
