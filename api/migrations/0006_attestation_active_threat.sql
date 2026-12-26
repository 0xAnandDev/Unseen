-- Phase 3, milestone 1: the 2027-01-v1 attestation.
--
-- The new wording asks two things before any image is picked: was anyone shown under 18
-- (a "yes" or "not sure" never becomes a case), and is someone making threats right now.
-- active_threat is a plain yes/no outside the encrypted complaint on purpose, so that the
-- review queue can put urgent cases first without decrypting anything. /privacy says so.

ALTER TABLE case_attestations
    ADD COLUMN active_threat BOOLEAN,   -- NULL = not asked (cases opened with 2026-12-v1)
    ADD CONSTRAINT case_attestations_2027_01_complete CHECK (
        attestation_version <> '2027-01-v1'
        OR (is_over_18_when_taken IS TRUE AND active_threat IS NOT NULL)
    );
