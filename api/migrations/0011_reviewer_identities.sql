-- Phase 4, milestone 2: individual reviewer identities, RBAC, optional TOTP MFA,
-- and two-person approval for high-risk cases.
--
-- The shared REVIEWER_API_KEY sign-in is retired. Reviewers sign in with a personal
-- username, Argon2id password, and optional RFC 6238 TOTP code. Sessions carry the
-- immutable reviewers.id UUID and token_version, checked on every /api/review/* request
-- so suspension, role change, password reset, or TOTP change revokes live tokens at once.
--
-- Existing rows in cases keep their historical reviewed_by text untouched; new decisions
-- also record reviewed_by_id. Dual-control cases stay in pending_review after the first
-- approval (recording first_approved_by_id/first_approved_at) until a distinct senior
-- reviewer finalizes approval.

CREATE TABLE reviewers (
    id               UUID        PRIMARY KEY,
    username         TEXT        NOT NULL UNIQUE CHECK (
        username = lower(username)
        AND char_length(username) BETWEEN 1 AND 64
        AND username ~ '^[a-z0-9._@-]+$'
    ),
    display_name     TEXT        NOT NULL CHECK (char_length(btrim(display_name)) BETWEEN 1 AND 120),
    role             TEXT        NOT NULL CHECK (role IN ('reviewer', 'senior_reviewer', 'auditor')),
    password_hash    TEXT        NOT NULL,
    -- AES-256-GCM ciphertext sealed with COMPLAINT_ENC_KEY under context "unseen/reviewer-totp".
    totp_secret_enc  BYTEA,
    totp_nonce       BYTEA,
    totp_key_version SMALLINT,
    totp_enabled     BOOLEAN     NOT NULL DEFAULT FALSE,
    -- Highest RFC 6238 time step already accepted, for single-use replay protection.
    totp_last_step   BIGINT,
    token_version    INTEGER     NOT NULL DEFAULT 1 CHECK (token_version >= 1),
    status           TEXT        NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'suspended')),
    failed_attempts  INTEGER     NOT NULL DEFAULT 0 CHECK (failed_attempts >= 0),
    locked_until     TIMESTAMPTZ,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    disabled_at      TIMESTAMPTZ,
    CONSTRAINT reviewers_totp_fields_complete CHECK (
        (totp_secret_enc IS NULL) = (totp_nonce IS NULL)
        AND (totp_secret_enc IS NULL) = (totp_key_version IS NULL)
    ),
    CONSTRAINT reviewers_totp_enabled_has_secret CHECK (
        NOT totp_enabled OR totp_secret_enc IS NOT NULL
    ),
    CONSTRAINT reviewers_disabled_matches_status CHECK (
        (status = 'suspended') = (disabled_at IS NOT NULL)
    )
);

ALTER TABLE cases
    ADD COLUMN reviewed_by_id           UUID        REFERENCES reviewers (id),
    ADD COLUMN first_approved_by_id     UUID        REFERENCES reviewers (id),
    ADD COLUMN first_approved_by        TEXT,
    ADD COLUMN first_approved_at        TIMESTAMPTZ,
    ADD COLUMN requires_second_approval BOOLEAN     NOT NULL DEFAULT FALSE,
    ADD CONSTRAINT cases_first_approval_complete CHECK (
        (first_approved_by_id IS NULL) = (first_approved_at IS NULL)
        AND (first_approved_by_id IS NULL) = (first_approved_by IS NULL)
    ),
    ADD CONSTRAINT cases_reviewed_by_id_has_time CHECK (
        reviewed_by_id IS NULL OR reviewed_at IS NOT NULL
    ),
    ADD CONSTRAINT cases_two_person_distinct CHECK (
        NOT (
            status = 'approved'
            AND first_approved_by_id IS NOT NULL
            AND reviewed_by_id = first_approved_by_id
        )
    );
