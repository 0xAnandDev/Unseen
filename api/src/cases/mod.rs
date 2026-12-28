//! Cases and their lifecycle.
//!
//! ```text
//!  intake:   submitted ──▶ pending_review ──▶ approved ──▶ withdrawn
//!               │               │   │             └──────▶ expired
//!               │               │   └──▶ rejected
//!               ├──▶ withdrawn  └──▶ withdrawn
//!               └──▶ expired
//!  sandbox:  approved (at once) ──▶ withdrawn / expired
//! ```
//!
//! Only `approved` cases are ever sent to a platform. `rejected`, `withdrawn` and
//! `expired` are final. Every change goes through [`transition`], which refuses moves
//! the table above doesn't allow, refuses to act if another request changed the case
//! first, and writes an audit row and the platform webhooks (see [`crate::outbox`]) in the
//! same transaction.

pub mod credentials;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Postgres, Transaction};
use unseen_common::job::Event;
use uuid::Uuid;

use crate::audit::{self, Actor};
use crate::error::ApiError;
use crate::outbox;

/// Demo case or real case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "case_kind", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum CaseKind {
    /// The public demo. Approved at once, only for sandbox platforms, deleted after a day.
    Sandbox,
    /// A real report. Waits for a reviewer before any platform hears of it.
    Intake,
}

impl CaseKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            CaseKind::Sandbox => "sandbox",
            CaseKind::Intake => "intake",
        }
    }
}

/// Where a case is in its lifecycle. Only `approved` cases are sent to platforms.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema,
)]
#[sqlx(type_name = "case_status", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum CaseStatus {
    Submitted,
    PendingReview,
    Approved,
    Rejected,
    Withdrawn,
    Expired,
}

impl CaseStatus {
    pub const ALL: [CaseStatus; 6] = [
        CaseStatus::Submitted,
        CaseStatus::PendingReview,
        CaseStatus::Approved,
        CaseStatus::Rejected,
        CaseStatus::Withdrawn,
        CaseStatus::Expired,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            CaseStatus::Submitted => "submitted",
            CaseStatus::PendingReview => "pending_review",
            CaseStatus::Approved => "approved",
            CaseStatus::Rejected => "rejected",
            CaseStatus::Withdrawn => "withdrawn",
            CaseStatus::Expired => "expired",
        }
    }

    /// No way out of these.
    pub fn is_final(&self) -> bool {
        matches!(
            self,
            CaseStatus::Rejected | CaseStatus::Withdrawn | CaseStatus::Expired
        )
    }

    /// The whole state machine. Anything not listed here is refused.
    pub fn can_move_to(&self, to: CaseStatus) -> bool {
        use CaseStatus::*;
        matches!(
            (self, to),
            (Submitted, PendingReview)
                | (Submitted, Withdrawn)
                | (Submitted, Expired)
                | (PendingReview, Approved)
                | (PendingReview, Rejected)
                | (PendingReview, Withdrawn)
                | (Approved, Withdrawn)
                | (Approved, Expired)
        )
    }
}

/// What platforms must be told when a case moves from `from` to `to`, if anything.
/// Becoming approved means "block it"; leaving approved means "unblock it".
pub fn platform_event(from: CaseStatus, to: CaseStatus) -> Option<Event> {
    match (from, to) {
        (f, CaseStatus::Approved) if f != CaseStatus::Approved => Some(Event::HashAdded),
        (CaseStatus::Approved, t) if t != CaseStatus::Approved => Some(Event::HashRemoved),
        _ => None,
    }
}

/// The result of a successful [`transition`].
#[derive(Debug, Clone)]
pub struct Transitioned {
    pub kind: CaseKind,
    pub from: CaseStatus,
    pub to: CaseStatus,
    pub status_changed_at: DateTime<Utc>,
    /// The platform webhook this change calls for, one per hash. Already in the outbox: it is
    /// sent once the caller commits, and never if it doesn't.
    pub event: Option<Event>,
    /// The case's fingerprints, if platforms are told.
    pub hashes: Vec<String>,
}

/// Move a case to `to`. The case is locked for the rest of the transaction.
///
/// - `expected`: the state the caller saw. `Some` makes the change conditional on it
///   (two reviewers clicking at once: one wins, the other gets 409). `None` takes
///   whatever the state is now, still checked against the state machine.
pub async fn transition(
    tx: &mut Transaction<'_, Postgres>,
    case_id: Uuid,
    expected: Option<CaseStatus>,
    to: CaseStatus,
    actor: &Actor,
) -> Result<Transitioned, ApiError> {
    let current: Option<(CaseKind, CaseStatus)> =
        sqlx::query_as("SELECT kind, status FROM cases WHERE id = $1 FOR UPDATE")
            .bind(case_id)
            .fetch_optional(&mut **tx)
            .await?;
    let Some((kind, from)) = current else {
        return Err(ApiError::NotFound("case not found".into()));
    };
    if let Some(expected) = expected
        && expected != from
    {
        return Err(ApiError::Conflict(format!(
            "the case is {}, not {}",
            from.as_str(),
            expected.as_str()
        )));
    }
    if !from.can_move_to(to) {
        return Err(ApiError::Conflict(format!(
            "a case that is {} can't become {}",
            from.as_str(),
            to.as_str()
        )));
    }

    // Guarded by the old status too, so the row can only move once even without the lock.
    let changed_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        r#"
        UPDATE cases SET status = $3, status_changed_at = now()
        WHERE id = $1 AND status = $2
        RETURNING status_changed_at
        "#,
    )
    .bind(case_id)
    .bind(from)
    .bind(to)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(status_changed_at) = changed_at else {
        return Err(ApiError::Conflict(
            "the case changed at the same time, please reload".into(),
        ));
    };

    audit::append(
        tx,
        actor,
        "case.status_changed",
        Some(case_id),
        json!({ "kind": kind.as_str(), "from": from.as_str(), "to": to.as_str() }),
    )
    .await?;

    let event = platform_event(from, to);
    let mut hashes = Vec::new();
    if let Some(event) = event {
        hashes = sqlx::query_scalar("SELECT hash_hex FROM hashes WHERE case_id = $1 ORDER BY id")
            .bind(case_id)
            .fetch_all(&mut **tx)
            .await?;
        outbox::record(tx, case_id, event, &hashes).await?;
    }

    Ok(Transitioned {
        kind,
        from,
        to,
        status_changed_at,
        event,
        hashes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use CaseStatus::*;

    #[test]
    fn the_allowed_moves() {
        let allowed = [
            (Submitted, PendingReview),
            (Submitted, Withdrawn),
            (Submitted, Expired),
            (PendingReview, Approved),
            (PendingReview, Rejected),
            (PendingReview, Withdrawn),
            (Approved, Withdrawn),
            (Approved, Expired),
        ];
        for (from, to) in allowed {
            assert!(from.can_move_to(to), "{from:?} -> {to:?}");
        }
    }

    #[test]
    fn every_other_move_is_refused() {
        let allowed = [
            (Submitted, PendingReview),
            (Submitted, Withdrawn),
            (Submitted, Expired),
            (PendingReview, Approved),
            (PendingReview, Rejected),
            (PendingReview, Withdrawn),
            (Approved, Withdrawn),
            (Approved, Expired),
        ];
        let mut refused = 0;
        for from in CaseStatus::ALL {
            for to in CaseStatus::ALL {
                if !allowed.contains(&(from, to)) {
                    assert!(!from.can_move_to(to), "{from:?} -> {to:?} must be refused");
                    refused += 1;
                }
            }
        }
        assert_eq!(refused, 36 - 8);
    }

    #[test]
    fn final_states_have_no_way_out() {
        for from in CaseStatus::ALL.into_iter().filter(CaseStatus::is_final) {
            for to in CaseStatus::ALL {
                assert!(!from.can_move_to(to), "{from:?} -> {to:?}");
            }
        }
        // Nothing skips review: only pending_review leads to approved.
        for from in CaseStatus::ALL {
            assert_eq!(
                from.can_move_to(Approved),
                from == PendingReview,
                "{from:?}"
            );
        }
    }

    #[test]
    fn platforms_hear_only_about_approval_and_its_end() {
        assert_eq!(
            platform_event(PendingReview, Approved),
            Some(Event::HashAdded)
        );
        assert_eq!(
            platform_event(Approved, Withdrawn),
            Some(Event::HashRemoved)
        );
        assert_eq!(platform_event(Approved, Expired), Some(Event::HashRemoved));
        for (from, to) in [
            (Submitted, PendingReview),
            (Submitted, Withdrawn),
            (PendingReview, Rejected),
            (PendingReview, Withdrawn),
            (Submitted, Expired),
        ] {
            assert_eq!(platform_event(from, to), None, "{from:?} -> {to:?}");
        }
    }

    #[test]
    fn names_match_the_database_and_json() {
        for s in CaseStatus::ALL {
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert_eq!(serde_json::to_value(CaseKind::Intake).unwrap(), "intake");
    }
}
