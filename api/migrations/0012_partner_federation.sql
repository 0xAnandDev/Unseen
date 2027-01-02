-- Phase 4, milestone 3: multi-partner federation registry and per-partner delivery outcomes.
--
-- Partners live in PostgreSQL with signing secrets encrypted using COMPLAINT_ENC_KEY under
-- the domain-separated context "unseen/partner-secret" (never plaintext in DB or Redis).
-- Each outbox event fans out into one partner_deliveries row per eligible enabled partner
-- (sandbox cases -> sandbox partners only; approved intake cases -> non-sandbox partners).
-- Workers fetch delivery config via INTERNAL_TOKEN-protected internal API endpoints and
-- report status/circuit-breaker updates back to PostgreSQL.

CREATE TABLE partners (
    id                         UUID        PRIMARY KEY,
    slug                       TEXT        NOT NULL UNIQUE CHECK (
        slug = lower(slug)
        AND char_length(slug) BETWEEN 1 AND 64
        AND slug ~ '^[a-z0-9-]+$'
    ),
    display_name               TEXT        NOT NULL CHECK (char_length(btrim(display_name)) BETWEEN 1 AND 120),
    webhook_url                TEXT        NOT NULL CHECK (char_length(btrim(webhook_url)) BETWEEN 1 AND 512),
    is_sandbox                 BOOLEAN     NOT NULL DEFAULT FALSE,
    enabled                    BOOLEAN     NOT NULL DEFAULT TRUE,
    supported_algorithms       JSONB       NOT NULL DEFAULT '["pdq-256"]'::jsonb,
    -- AES-256-GCM ciphertext sealed with COMPLAINT_ENC_KEY under context "unseen/partner-secret".
    signing_secret_enc         BYTEA       NOT NULL,
    signing_secret_nonce       BYTEA       NOT NULL,
    signing_secret_key_version SMALLINT    NOT NULL,
    protocol_version           TEXT        NOT NULL DEFAULT '1',
    circuit_state              TEXT        NOT NULL DEFAULT 'closed' CHECK (
        circuit_state IN ('closed', 'open', 'half_open')
    ),
    consecutive_failures       INTEGER     NOT NULL DEFAULT 0 CHECK (consecutive_failures >= 0),
    circuit_opened_at          TIMESTAMPTZ,
    last_success_at            TIMESTAMPTZ,
    last_failure_at            TIMESTAMPTZ,
    last_error                 TEXT,
    created_at                 TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at                 TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE partner_deliveries (
    id              UUID        PRIMARY KEY,
    case_id         UUID        NOT NULL REFERENCES cases (id) ON DELETE CASCADE,
    partner_id      UUID        NOT NULL REFERENCES partners (id) ON DELETE CASCADE,
    event_id        UUID        NOT NULL,
    event_type      TEXT        NOT NULL CHECK (event_type IN ('hash.added', 'hash.removed')),
    event_version   BIGINT      NOT NULL CHECK (event_version > 0),
    state           TEXT        NOT NULL DEFAULT 'pending' CHECK (
        state IN ('pending', 'dispatched', 'acknowledged', 'failed', 'dead_lettered', 'skipped_stale')
    ),
    outcome         TEXT CHECK (
        outcome IS NULL OR outcome IN ('received', 'matched', 'removed', 'no_match')
    ),
    outcome_at      TIMESTAMPTZ,
    attempts        INTEGER     NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    last_error      TEXT,
    acknowledged_at TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (partner_id, event_id)
);

CREATE INDEX partner_deliveries_case_partner_idx
    ON partner_deliveries (case_id, partner_id, event_version);
CREATE INDEX partner_deliveries_partner_state_idx
    ON partner_deliveries (partner_id, state);
CREATE INDEX partner_deliveries_case_idx
    ON partner_deliveries (case_id);
