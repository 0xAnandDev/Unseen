-- Phase 3, milestone 5: the takedown tracker, encrypted.
--
-- Which platforms a person wrote to, under which law, when, with what reference number and
-- outcome, is personal data. The API encrypts a case's whole list (up to 20 reports) as one
-- JSON document with AES-256-GCM (COMPLAINT_ENC_KEY) before it reaches the database, so no
-- column says which platforms are in it, or how many reports there are.
--
-- The case ID, the key version and a context of its own ("unseen/case-reports") are
-- authenticated too: a ciphertext copied from another case, or from case_complaints,
-- doesn't decrypt here.

CREATE TABLE case_reports (
    case_id     UUID        PRIMARY KEY REFERENCES cases (id) ON DELETE CASCADE,   -- one list per case
    ciphertext  BYTEA       NOT NULL CHECK (octet_length(ciphertext) > 16),        -- ends with the 16-byte GCM tag
    nonce       BYTEA       NOT NULL CHECK (octet_length(nonce) = 12),             -- new and random on every save
    key_version SMALLINT    NOT NULL CHECK (key_version > 0),                      -- which key encrypted it
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
