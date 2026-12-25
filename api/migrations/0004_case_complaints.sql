-- Phase 2, milestone 4: the person's written complaint, encrypted.
--
-- The complaint (what happened, where, which accounts, who they suspect) is personal data,
-- so no column here holds any of it in readable form. The API encrypts the whole complaint
-- as one JSON document with AES-256-GCM (COMPLAINT_ENC_KEY) before it reaches the database.
-- The case ID and key version are authenticated too, so a ciphertext copied into another
-- case's row doesn't decrypt.

CREATE TABLE case_complaints (
    case_id     UUID        PRIMARY KEY REFERENCES cases (id) ON DELETE CASCADE,   -- at most one per case
    ciphertext  BYTEA       NOT NULL CHECK (octet_length(ciphertext) > 16),        -- ends with the 16-byte GCM tag
    nonce       BYTEA       NOT NULL CHECK (octet_length(nonce) = 12),             -- new and random on every save
    key_version SMALLINT    NOT NULL CHECK (key_version > 0),                      -- which key encrypted it
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
