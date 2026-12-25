//! The audit log: an append-only record of who did what to which case.
//!
//! Rows are chained: each row's `digest` is a SHA-256 over the previous row's digest
//! and this row's own fields. Changing or deleting an old row therefore breaks every
//! digest after it, which [`verify_rows`] detects. The database also refuses
//! `UPDATE`, `DELETE` and `TRUNCATE` on the table (see migration 0002).
//!
//! Visitors' IP addresses are never stored. With `AUDIT_IP_KEY` set, an HMAC of the IP
//! is kept instead: the same visitor gives the same value, so abuse can be spotted,
//! but the IP can't be read back.

use std::net::IpAddr;

use chrono::{DateTime, SecondsFormat, Utc};
use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// Any fixed number: every writer takes this lock, so two writers can't both
/// chain onto the same previous row. Held only until the transaction ends.
const CHAIN_LOCK: i64 = 0x756e_7365_656e_0001;

/// Who did something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorType {
    Victim,
    Reviewer,
    Admin,
    System,
    Partner,
}

impl ActorType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ActorType::Victim => "victim",
            ActorType::Reviewer => "reviewer",
            ActorType::Admin => "admin",
            ActorType::System => "system",
            ActorType::Partner => "partner",
        }
    }
}

/// The actor plus what we know about where the request came from.
#[derive(Debug, Clone)]
pub struct Actor {
    pub kind: ActorType,
    /// Staff user id or partner slug. `None` for victims and the system.
    pub id: Option<String>,
    /// Already an HMAC, never a raw IP. See [`ip_hmac`].
    pub ip_hmac: Option<String>,
}

impl Actor {
    pub fn system() -> Self {
        Actor {
            kind: ActorType::System,
            id: None,
            ip_hmac: None,
        }
    }

    pub fn victim(ip_hmac: Option<String>) -> Self {
        Actor {
            kind: ActorType::Victim,
            id: None,
            ip_hmac,
        }
    }

    pub fn reviewer(reviewer_id: &str, ip_hmac: Option<String>) -> Self {
        Actor {
            kind: ActorType::Reviewer,
            id: Some(reviewer_id.to_string()),
            ip_hmac,
        }
    }
}

/// HMAC-SHA256 of an IP address with the server's `AUDIT_IP_KEY`, as hex.
pub fn ip_hmac(key: &[u8], ip: IpAddr) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(ip.to_string().as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// One audit row, as stored.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct AuditRow {
    pub id: i64,
    pub occurred_at: DateTime<Utc>,
    pub actor_type: String,
    pub actor_id: Option<String>,
    pub action: String,
    pub case_id: Option<Uuid>,
    pub ip_hmac: Option<String>,
    pub details: Value,
    pub prev_digest: Option<String>,
    pub digest: String,
}

/// Add a row to the audit log inside the caller's transaction, so the record and the
/// change it describes are saved (or dropped) together.
pub async fn append(
    tx: &mut Transaction<'_, Postgres>,
    actor: &Actor,
    action: &str,
    case_id: Option<Uuid>,
    details: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(CHAIN_LOCK)
        .execute(&mut **tx)
        .await?;
    let prev_digest: Option<String> =
        sqlx::query_scalar("SELECT digest FROM audit_logs ORDER BY id DESC LIMIT 1")
            .fetch_optional(&mut **tx)
            .await?;

    // Postgres keeps microseconds; cut to that so the digest can be recomputed from the stored row.
    let occurred_at = truncate_to_micros(Utc::now());
    let digest = row_digest(
        prev_digest.as_deref(),
        occurred_at,
        actor.kind.as_str(),
        actor.id.as_deref(),
        action,
        case_id,
        actor.ip_hmac.as_deref(),
        &details,
    );
    sqlx::query(
        r#"
        INSERT INTO audit_logs
            (occurred_at, actor_type, actor_id, action, case_id, ip_hmac, details, prev_digest, digest)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        "#,
    )
    .bind(occurred_at)
    .bind(actor.kind.as_str())
    .bind(&actor.id)
    .bind(action)
    .bind(case_id)
    .bind(&actor.ip_hmac)
    .bind(&details)
    .bind(&prev_digest)
    .bind(&digest)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Read the whole log and check every link of the chain.
/// Returns the id of the first row that doesn't match, or `None` if all is intact.
pub async fn verify_chain(pool: &sqlx::PgPool) -> Result<Option<i64>, sqlx::Error> {
    let rows: Vec<AuditRow> = sqlx::query_as("SELECT * FROM audit_logs ORDER BY id")
        .fetch_all(pool)
        .await?;
    Ok(verify_rows(&rows).err())
}

/// Check rows given in id order. `Err(id)` names the first row that was changed,
/// removed from before it, or points at the wrong previous row.
pub fn verify_rows(rows: &[AuditRow]) -> Result<(), i64> {
    let mut prev: Option<&str> = None;
    for row in rows {
        let expected = row_digest(
            prev,
            row.occurred_at,
            &row.actor_type,
            row.actor_id.as_deref(),
            &row.action,
            row.case_id,
            row.ip_hmac.as_deref(),
            &row.details,
        );
        if row.prev_digest.as_deref() != prev || row.digest != expected {
            return Err(row.id);
        }
        prev = Some(&row.digest);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn row_digest(
    prev_digest: Option<&str>,
    occurred_at: DateTime<Utc>,
    actor_type: &str,
    actor_id: Option<&str>,
    action: &str,
    case_id: Option<Uuid>,
    ip_hmac: Option<&str>,
    details: &Value,
) -> String {
    // A JSON array keeps the fields apart without any escaping rules of our own.
    let fields = json!([
        prev_digest,
        occurred_at.to_rfc3339_opts(SecondsFormat::Micros, true),
        actor_type,
        actor_id,
        action,
        case_id,
        ip_hmac,
        canonical(details),
    ]);
    hex::encode(Sha256::digest(fields.to_string().as_bytes()))
}

/// The same JSON value always gives the same text: object keys sorted, at every depth.
/// (Postgres `jsonb` doesn't keep key order, so the stored copy may come back reordered.)
pub fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = Map::new();
            for k in keys {
                sorted.insert(k.clone(), canonical(&map[k]));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        other => other.clone(),
    }
}

fn truncate_to_micros(t: DateTime<Utc>) -> DateTime<Utc> {
    DateTime::from_timestamp_micros(t.timestamp_micros()).expect("a current time is in range")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(n: usize) -> Vec<AuditRow> {
        let mut rows = Vec::new();
        let mut prev: Option<String> = None;
        for i in 0..n {
            let occurred_at = truncate_to_micros(Utc::now());
            let details = json!({ "to": "approved", "from": "pending_review", "n": i });
            let digest = row_digest(
                prev.as_deref(),
                occurred_at,
                "reviewer",
                Some("u1"),
                "case.status_changed",
                Some(Uuid::nil()),
                None,
                &details,
            );
            rows.push(AuditRow {
                id: i as i64 + 1,
                occurred_at,
                actor_type: "reviewer".into(),
                actor_id: Some("u1".into()),
                action: "case.status_changed".into(),
                case_id: Some(Uuid::nil()),
                ip_hmac: None,
                details,
                prev_digest: prev.clone(),
                digest: digest.clone(),
            });
            prev = Some(digest);
        }
        rows
    }

    #[test]
    fn an_intact_chain_verifies() {
        assert_eq!(verify_rows(&chain(5)), Ok(()));
        assert_eq!(verify_rows(&[]), Ok(()));
    }

    #[test]
    fn editing_a_row_is_detected() {
        let mut rows = chain(5);
        rows[2].details = json!({ "to": "rejected" });
        assert_eq!(verify_rows(&rows), Err(3));

        let mut rows = chain(5);
        rows[1].actor_id = Some("someone-else".into());
        assert_eq!(verify_rows(&rows), Err(2));
    }

    #[test]
    fn removing_a_row_is_detected() {
        let mut rows = chain(5);
        rows.remove(2);
        assert_eq!(
            verify_rows(&rows),
            Err(4),
            "row 4 now points at a missing row"
        );
    }

    #[test]
    fn key_order_does_not_change_the_digest() {
        let a: Value = serde_json::from_str(r#"{"b":1,"a":{"y":2,"x":[{"q":1,"p":2}]}}"#).unwrap();
        let b: Value = serde_json::from_str(r#"{"a":{"x":[{"p":2,"q":1}],"y":2},"b":1}"#).unwrap();
        assert_eq!(canonical(&a).to_string(), canonical(&b).to_string());
    }

    #[test]
    fn ip_hmac_hides_the_ip_but_is_stable() {
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        let a = ip_hmac(b"key-one", ip);
        assert_eq!(a, ip_hmac(b"key-one", ip));
        assert_ne!(a, ip_hmac(b"key-two", ip));
        assert_eq!(a.len(), 64);
    }
}
