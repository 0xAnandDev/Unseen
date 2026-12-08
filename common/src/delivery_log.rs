//! A short per-case history of what happened to its webhooks:
//! "queued", "attempt 1 failed, retrying in 1.1 s", "delivered on attempt 2".
//!
//! The website's demo panel shows it as a timeline. It lives in Redis under
//! `<prefix>:log:<case_id>`, keeps the last 50 entries, and expires after 24 hours.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::job::Event;

/// How long a case's history is kept, in seconds.
pub const LOG_TTL_SECS: i64 = 24 * 60 * 60;
/// How many entries are kept per case.
pub const LOG_MAX_ENTRIES: isize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// The API saved the change and put a job in the queue.
    Queued,
    /// The platform answered 2xx.
    Delivered,
    /// A temporary failure; the job will be tried again.
    Retrying,
    /// Gave up: moved to the dead-letter list.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeliveryLogEntry {
    pub event: Event,
    pub stage: Stage,
    /// Which try this was (0 for `queued`).
    pub attempt: u32,
    /// Why it failed, for `retrying` and `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// For `retrying`: how long until the next try.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_in_ms: Option<u64>,
    pub at: DateTime<Utc>,
}

impl DeliveryLogEntry {
    pub fn new(event: Event, stage: Stage, attempt: u32) -> Self {
        DeliveryLogEntry {
            event,
            stage,
            attempt,
            detail: None,
            retry_in_ms: None,
            at: Utc::now(),
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn retry_in_ms(mut self, ms: u64) -> Self {
        self.retry_in_ms = Some(ms);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_look_like_this_on_the_wire() {
        let e = DeliveryLogEntry::new(Event::HashAdded, Stage::Retrying, 1)
            .detail("platform answered HTTP 500")
            .retry_in_ms(1_100);
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["event"], "hash.added");
        assert_eq!(v["stage"], "retrying");
        assert_eq!(v["attempt"], 1);
        assert_eq!(v["retry_in_ms"], 1_100);

        // Empty optional fields are left out.
        let q = serde_json::to_value(DeliveryLogEntry::new(Event::HashRemoved, Stage::Queued, 0))
            .unwrap();
        assert!(q.get("detail").is_none());
        assert!(q.get("retry_in_ms").is_none());
    }
}
