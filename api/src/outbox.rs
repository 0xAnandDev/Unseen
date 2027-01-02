//! The transactional outbox: how webhooks get from PostgreSQL to the Redis queue.
//!
//! A change to a case and the webhooks it calls for are committed together ([`record`]), so
//! platforms can never hear of a change that was rolled back, and never miss one that wasn't.
//! No request handler puts jobs in Redis. The dispatcher ([`run`]) does, a moment later.
//!
//! - **Several API replicas** can dispatch at once: `FOR UPDATE SKIP LOCKED` gives each event
//!   to one of them.
//! - **Order:** an event waits until every earlier change to its case has been handed over.
//!   After that, retries can still reorder deliveries, so every webhook carries the case's
//!   `event_version`, and the worker drops a `hash.added` that a newer change has overtaken.
//! - **Crashes:** an event is marked dispatched only after Redis took it. If the process dies
//!   in between, PostgreSQL releases the locks and the event is sent again with the same
//!   `event_id`, the idempotency key by which platforms ignore a repeat.

use std::time::Duration;

use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};
use unseen_common::job::{Event, Job, WebhookPayload};
use unseen_common::queue::{Queue, QueueError};
use uuid::Uuid;

/// Most events moved in one transaction.
pub const BATCH_SIZE: i64 = 100;
/// How often to look for new events, so about the longest wait added to a delivery.
const POLL: Duration = Duration::from_millis(500);
/// How long Redis may take. The events stay locked meanwhile, but nothing else does.
const REDIS_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest rest after failures in a row.
const MAX_BACKOFF: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum DispatchError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("could not hand events to Redis: {0}")]
    Queue(#[from] QueueError),
}

/// Write down one webhook per fingerprint, in the transaction that changes the case. The
/// caller holds the case's lock (or has just inserted it), so versions follow commit order.
pub async fn record(
    tx: &mut Transaction<'_, Postgres>,
    case_id: Uuid,
    event: Event,
    hashes: &[String],
) -> Result<(), sqlx::Error> {
    if hashes.is_empty() {
        return Ok(());
    }
    let version: i64 = sqlx::query_scalar(
        "UPDATE cases SET event_version = event_version + 1 WHERE id = $1 RETURNING event_version",
    )
    .bind(case_id)
    .fetch_one(&mut **tx)
    .await?;
    for hash in hashes {
        let payload = Job::new(event, case_id, hash).with_version(version).payload;
        sqlx::query(
            r#"
            INSERT INTO outbox_events (event_id, case_id, event_type, event_version, payload)
            VALUES ($1, $2, $3, $4, $5)
            "#,
        )
        .bind(payload.id)
        .bind(case_id)
        .bind(event.as_str())
        .bind(version)
        .bind(serde_json::to_value(&payload).expect("a payload always turns into JSON"))
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Move up to `limit` events to Redis. Returns how many went.
///
/// When partners exist in `partners`, each event fans out into one `partner_deliveries` row
/// per eligible enabled partner (sandbox cases -> sandbox partners; approved intake cases ->
/// non-sandbox partners) and pushes a job referencing `(partner_id, delivery_id)` into that
/// partner's isolated Redis queue (`<prefix>:partner:<partner_id>:jobs`).
///
/// When `partners` is completely empty (legacy single-platform mode / existing outbox tests),
/// jobs go onto the root queue unchanged.
///
/// If Redis doesn't take them, they stay for the next try, with the error noted on them.
pub async fn dispatch_batch(
    pool: &PgPool,
    queue: &Queue,
    limit: i64,
) -> Result<usize, DispatchError> {
    let mut tx = pool.begin().await?;
    // An event another replica is sending right now is locked, but still counts as an earlier
    // one, so a removal can't overtake the addition it undoes.
    let claimed: Vec<(i64, Uuid, String, Value)> = sqlx::query_as(
        r#"
        SELECT o.id, o.case_id, c.kind::text, o.payload
        FROM outbox_events o
        JOIN cases c ON c.id = o.case_id
        WHERE o.dispatched_at IS NULL
          AND NOT EXISTS (
              SELECT 1 FROM outbox_events earlier
              WHERE earlier.case_id = o.case_id
                AND earlier.event_version < o.event_version
                AND earlier.dispatched_at IS NULL)
        ORDER BY o.id
        LIMIT $1
        FOR UPDATE OF o SKIP LOCKED
        "#,
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;
    if claimed.is_empty() {
        return Ok(0);
    }

    let partner_rows: Vec<(Uuid, bool, bool)> =
        sqlx::query_as("SELECT id, is_sandbox, enabled FROM partners ORDER BY created_at, id")
            .fetch_all(&mut *tx)
            .await?;
    let use_federation = !partner_rows.is_empty();

    let mut ids = Vec::with_capacity(claimed.len());
    let mut legacy_jobs = Vec::new();
    let mut per_partner: std::collections::BTreeMap<Uuid, Vec<Job>> =
        std::collections::BTreeMap::new();

    for (id, case_id, kind, payload) in claimed {
        match serde_json::from_value::<WebhookPayload>(payload) {
            Ok(payload) => {
                ids.push(id);
                if use_federation {
                    let want_sandbox = kind == "sandbox";
                    for (partner_id, is_sandbox, enabled) in &partner_rows {
                        if !*enabled || *is_sandbox != want_sandbox {
                            continue;
                        }
                        let delivery_id: Uuid = sqlx::query_scalar(
                            r#"
                            INSERT INTO partner_deliveries
                                (id, case_id, partner_id, event_id, event_type, event_version, state)
                            VALUES ($1, $2, $3, $4, $5, $6, 'pending')
                            ON CONFLICT (partner_id, event_id)
                            DO UPDATE SET updated_at = partner_deliveries.updated_at
                            RETURNING id
                            "#,
                        )
                        .bind(Uuid::new_v4())
                        .bind(case_id)
                        .bind(*partner_id)
                        .bind(payload.id)
                        .bind(payload.event.as_str())
                        .bind(payload.event_version)
                        .fetch_one(&mut *tx)
                        .await?;
                        per_partner.entry(*partner_id).or_default().push(Job {
                            payload: payload.clone(),
                            attempt: 0,
                            partner_id: Some(*partner_id),
                            delivery_id: Some(delivery_id),
                        });
                    }
                } else {
                    legacy_jobs.push(Job {
                        payload,
                        attempt: 0,
                        partner_id: None,
                        delivery_id: None,
                    });
                }
            }
            // Only possible if someone edited the row. It mustn't hold up the other cases.
            Err(e) => {
                tracing::error!(id, error = %e, "outbox event can't be read, not sent");
                note_failure(&mut tx, &[id], &format!("unreadable payload: {e}")).await?;
            }
        }
    }

    if use_federation {
        for (partner_id, jobs) in per_partner {
            let target = queue.for_partner(partner_id);
            let pushed = tokio::time::timeout(REDIS_TIMEOUT, target.push_all(&jobs))
                .await
                .unwrap_or(Err(QueueError::TimedOut(REDIS_TIMEOUT)));
            if let Err(e) = pushed {
                note_failure(&mut tx, &ids, &e.to_string()).await?;
                tx.commit().await?;
                return Err(e.into());
            }
        }
    } else if !legacy_jobs.is_empty() {
        let pushed = tokio::time::timeout(REDIS_TIMEOUT, queue.push_all(&legacy_jobs))
            .await
            .unwrap_or(Err(QueueError::TimedOut(REDIS_TIMEOUT)));
        if let Err(e) = pushed {
            note_failure(&mut tx, &ids, &e.to_string()).await?;
            tx.commit().await?;
            return Err(e.into());
        }
    }

    if !ids.is_empty() {
        sqlx::query(
            r#"
            UPDATE outbox_events
            SET dispatched_at = now(), attempts = attempts + 1, last_error = NULL
            WHERE id = ANY($1)
            "#,
        )
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(ids.len())
}

async fn note_failure(
    tx: &mut Transaction<'_, Postgres>,
    ids: &[i64],
    error: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE outbox_events SET attempts = attempts + 1, last_error = $2 WHERE id = ANY($1)",
    )
    .bind(ids)
    .bind(error)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Move everything that is waiting. Returns how many events went.
pub async fn dispatch_pending(pool: &PgPool, queue: &Queue) -> Result<usize, DispatchError> {
    let mut total = 0;
    loop {
        match dispatch_batch(pool, queue, BATCH_SIZE).await? {
            0 => return Ok(total),
            n => total += n,
        }
    }
}

/// Dispatch for as long as the API runs. Stopping it at any moment is safe.
pub async fn run(pool: PgPool, queue: Queue) {
    let mut failures = 0;
    loop {
        let rest = match dispatch_pending(&pool, &queue).await {
            Ok(_) => {
                failures = 0;
                POLL
            }
            Err(e) => {
                let rest = backoff(failures);
                failures += 1;
                tracing::warn!(error = %e, ?rest, "webhooks are waiting in the outbox");
                rest
            }
        };
        tokio::time::sleep(rest).await;
    }
}

/// 1s, 2s, 4s, ... after 0, 1, 2, ... earlier failures in a row.
fn backoff(failures: u32) -> Duration {
    Duration::from_secs(1 << failures.min(5)).min(MAX_BACKOFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rest_after_failures_grows_to_a_cap() {
        let secs: Vec<u64> = (0..7).map(|n| backoff(n).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 30, 30]);
        assert_eq!(backoff(u32::MAX), MAX_BACKOFF);
    }
}
