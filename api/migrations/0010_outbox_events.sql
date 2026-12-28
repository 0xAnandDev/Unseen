-- Phase 4, milestone 1: a transactional outbox for platform webhooks.
--
-- Until now a request pushed its webhook jobs to Redis just before committing. If the commit
-- then failed, a platform could hear of a case nobody had approved. From here on a request
-- writes its webhooks to outbox_events in the same transaction as the change to the case, and
-- a dispatcher in the API (api/src/outbox.rs) moves committed rows to Redis afterwards.

-- Counts the changes to a case that platforms are told about. Kept on the case, not worked out
-- from outbox_events, so that it never starts again when old events are deleted.
ALTER TABLE cases
    ADD COLUMN event_version BIGINT NOT NULL DEFAULT 0;

-- One row per webhook, so one per fingerprint.
CREATE TABLE outbox_events (
    id            BIGSERIAL   PRIMARY KEY,
    event_id      UUID        NOT NULL UNIQUE,     -- the webhook's idempotency key, the same on every retry
    case_id       UUID        NOT NULL REFERENCES cases (id) ON DELETE CASCADE,
    event_type    TEXT        NOT NULL CHECK (event_type IN ('hash.added', 'hash.removed')),
    event_version BIGINT      NOT NULL CHECK (event_version > 0),  -- shared by all webhooks of one change to the case
    payload       JSONB       NOT NULL,            -- the webhook body; holds the fingerprint, so the 30-day deletion covers it
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    dispatched_at TIMESTAMPTZ,                     -- when Redis took it; NULL = still to do
    attempts      INTEGER     NOT NULL DEFAULT 0,  -- tries to hand it to Redis, not deliveries to the platform
    last_error    TEXT                             -- why the last try failed
);

-- What the dispatcher polls. Stays small however many events there have been.
CREATE INDEX outbox_events_undispatched_idx ON outbox_events (id) WHERE dispatched_at IS NULL;
-- "Is there an earlier event for this case?", and the 30-day deletion.
CREATE INDEX outbox_events_case_idx ON outbox_events (case_id, event_version);
