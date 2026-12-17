-- Phase 2, milestone 1: cases with a lifecycle, a good-faith attestation, and an append-only audit log.
--
-- Until now every fingerprint went straight to the platform. From here on a fingerprint
-- belongs to a case, and only cases in the right state are sent anywhere:
--   sandbox  the public demo: approved at once, only for the demo platform, deleted after a day
--   intake   the real flow: submitted -> pending_review -> approved (by a reviewer) -> withdrawn / expired
--            or rejected. Nothing reaches a platform before a person approves it.

CREATE TYPE case_kind   AS ENUM ('sandbox', 'intake');
CREATE TYPE case_status AS ENUM ('submitted', 'pending_review', 'approved', 'rejected', 'withdrawn', 'expired');

CREATE TABLE cases (
    id                UUID        PRIMARY KEY,
    kind              case_kind   NOT NULL,
    status            case_status NOT NULL,
    case_number       TEXT        UNIQUE,              -- intake only, e.g. UNS-7K4Q-9M2X-ZP3D
    pin_hash          TEXT,                            -- intake: Argon2id PHC string of the recovery PIN
    secret_hash       TEXT,                            -- sandbox: SHA-256 of the secret key (the Day 1 scheme)
    status_changed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at        TIMESTAMPTZ,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (kind = 'sandbox' OR (case_number IS NOT NULL AND pin_hash IS NOT NULL)),
    CHECK (kind = 'intake'  OR secret_hash IS NOT NULL)
);
CREATE INDEX cases_status_idx  ON cases (kind, status, created_at);
CREATE INDEX cases_expires_idx ON cases (expires_at) WHERE expires_at IS NOT NULL;

-- Every existing row is a demo case.
INSERT INTO cases (id, kind, status, secret_hash, status_changed_at, created_at, expires_at)
SELECT case_id, 'sandbox', 'approved', secret_hash, created_at, created_at, created_at + interval '24 hours'
FROM hashes;

-- A case may now hold several fingerprints.
ALTER TABLE hashes DROP CONSTRAINT hashes_case_id_key;
ALTER TABLE hashes ADD CONSTRAINT hashes_case_fk
    FOREIGN KEY (case_id) REFERENCES cases (id) ON DELETE CASCADE;
ALTER TABLE hashes ALTER COLUMN secret_hash DROP NOT NULL;   -- moved to cases; the column is dropped in a later milestone
CREATE INDEX hashes_case_idx ON hashes (case_id);

-- What the person confirmed when they opened an intake case.
CREATE TABLE case_attestations (
    case_id                   UUID        PRIMARY KEY REFERENCES cases (id) ON DELETE CASCADE,
    attestation_version       TEXT        NOT NULL,     -- the wording they saw, e.g. '2026-12-v1'
    is_depicted_or_authorized BOOLEAN     NOT NULL,     -- I am the person shown, or acting for them
    is_over_18_when_taken     BOOLEAN,                  -- NULL = not sure
    content_is_intimate       BOOLEAN     NOT NULL,
    shared_without_consent    BOOLEAN     NOT NULL,     -- false = threatened, not yet shared
    good_faith                BOOLEAN     NOT NULL,
    attested_at               TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (is_depicted_or_authorized AND content_is_intimate AND good_faith)
);

-- Who did what, when. Rows are only ever added.
CREATE TABLE audit_logs (
    id          BIGSERIAL   PRIMARY KEY,
    occurred_at TIMESTAMPTZ NOT NULL,
    actor_type  TEXT        NOT NULL CHECK (actor_type IN ('victim', 'reviewer', 'admin', 'system', 'partner')),
    actor_id    TEXT,                     -- staff user id or partner slug; NULL for victims and the system
    action      TEXT        NOT NULL,     -- 'case.created', 'case.status_changed', ...
    case_id     UUID,                     -- no foreign key on purpose: the log outlives purged cases
    ip_hmac     TEXT,                     -- HMAC-SHA256(AUDIT_IP_KEY, ip), never the IP itself
    details     JSONB       NOT NULL DEFAULT '{}',
    prev_digest TEXT,                     -- digest of the row before, NULL for the first row
    digest      TEXT        NOT NULL      -- SHA-256 over prev_digest and this row: editing any row breaks the chain
);
CREATE INDEX audit_logs_case_idx ON audit_logs (case_id, id);

CREATE FUNCTION audit_logs_append_only() RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'audit_logs is append-only';
END
$$ LANGUAGE plpgsql;

CREATE TRIGGER audit_logs_no_change
    BEFORE UPDATE OR DELETE ON audit_logs
    FOR EACH ROW EXECUTE FUNCTION audit_logs_append_only();

-- TRUNCATE skips row triggers, so it gets its own.
CREATE TRIGGER audit_logs_no_truncate
    BEFORE TRUNCATE ON audit_logs
    FOR EACH STATEMENT EXECUTE FUNCTION audit_logs_append_only();
