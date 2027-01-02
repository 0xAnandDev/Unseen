//! The "job" the API's outbox dispatcher puts in Redis, and the webhook body the worker sends.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// What happened to a case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// A new fingerprint was registered: the platform should block it.
    #[serde(rename = "hash.added")]
    HashAdded,
    /// The person withdrew their case: the platform should stop blocking it.
    #[serde(rename = "hash.removed")]
    HashRemoved,
}

impl Event {
    pub fn as_str(&self) -> &'static str {
        match self {
            Event::HashAdded => "hash.added",
            Event::HashRemoved => "hash.removed",
        }
    }
}

/// Exactly what the platform receives as the webhook body.
/// It is the same on every retry, so the signature and the idempotency key stay valid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WebhookPayload {
    /// Unique per event. Also sent as the `idempotency-key` header, so the platform
    /// can ignore a webhook it has already processed (retries can cause duplicates).
    pub id: Uuid,
    pub event: Event,
    /// Goes up with every change to the case that platforms are told about; the webhooks of
    /// one change share it. One that is lower than a version already seen for the case is out
    /// of date. 0 in jobs queued before versions existed.
    #[serde(default)]
    pub event_version: i64,
    pub case_id: Uuid,
    /// The 64-character hex fingerprint. Never the image.
    pub hash: String,
    pub occurred_at: DateTime<Utc>,
}

/// A queued unit of work: the payload plus how many delivery attempts have been made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    #[serde(flatten)]
    pub payload: WebhookPayload,
    #[serde(default)]
    pub attempt: u32,
    /// Target partner for federated per-partner queues (`None` in legacy single-partner mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partner_id: Option<Uuid>,
    /// Row in `partner_deliveries` for status reporting (`None` in legacy single-partner mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<Uuid>,
}

impl Job {
    pub fn new(event: Event, case_id: Uuid, hash: impl Into<String>) -> Self {
        Job {
            payload: WebhookPayload {
                id: Uuid::new_v4(),
                event,
                event_version: 0,
                case_id,
                hash: hash.into(),
                occurred_at: Utc::now(),
            },
            attempt: 0,
            partner_id: None,
            delivery_id: None,
        }
    }

    pub fn with_version(mut self, event_version: i64) -> Self {
        self.payload.event_version = event_version;
        self
    }

    pub fn for_delivery(mut self, partner_id: Uuid, delivery_id: Uuid) -> Self {
        self.partner_id = Some(partner_id);
        self.delivery_id = Some(delivery_id);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_names_on_the_wire() {
        assert_eq!(
            serde_json::to_string(&Event::HashAdded).unwrap(),
            "\"hash.added\""
        );
        assert_eq!(
            serde_json::to_string(&Event::HashRemoved).unwrap(),
            "\"hash.removed\""
        );
        assert_eq!(Event::HashRemoved.as_str(), "hash.removed");
    }

    #[test]
    fn job_survives_a_round_trip_through_json() {
        let mut job = Job::new(Event::HashAdded, Uuid::new_v4(), "ab".repeat(32));
        job.attempt = 3;
        let text = serde_json::to_string(&job).unwrap();
        let back: Job = serde_json::from_str(&text).unwrap();
        assert_eq!(back, job);
    }

    #[test]
    fn job_json_is_flat_and_missing_numbers_default_to_zero() {
        let job = Job::new(Event::HashRemoved, Uuid::new_v4(), "00".repeat(32));
        let mut value = serde_json::to_value(&job).unwrap();
        assert_eq!(value["event"], "hash.removed");
        value.as_object_mut().unwrap().remove("attempt");
        value.as_object_mut().unwrap().remove("event_version");
        let back: Job = serde_json::from_value(value).unwrap();
        assert_eq!((back.attempt, back.payload.event_version), (0, 0));
    }

    #[test]
    fn each_job_gets_its_own_idempotency_key() {
        let a = Job::new(Event::HashAdded, Uuid::nil(), "x");
        let b = Job::new(Event::HashAdded, Uuid::nil(), "x");
        assert_ne!(a.payload.id, b.payload.id);
    }
}
