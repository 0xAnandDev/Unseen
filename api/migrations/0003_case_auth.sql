-- Phase 2, milestone 3: victim sessions.
--
-- A person signs in with their case number and recovery PIN and gets a short-lived,
-- case-scoped token (POST /api/auth/case-session). Wrong PINs are counted per case:
-- every 5th failure locks the case for 15 minutes, doubling with each further lock,
-- up to 24 hours. A correct PIN resets the count.

ALTER TABLE cases
    ADD COLUMN failed_pin_attempts INT         NOT NULL DEFAULT 0,   -- wrong PINs since the last correct one
    ADD COLUMN locked_until        TIMESTAMPTZ,                      -- no sign-in is checked before this time
    ADD COLUMN pin_rotated_at      TIMESTAMPTZ;                      -- last PIN change; older sessions stop working
