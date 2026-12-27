-- Phase 3, milestone 3: why a case was rejected, in a form the person can be shown.
--
-- review_reason is a reviewer's own note and stays internal. rejection_code is one of a
-- fixed list, and /case shows its wording to the person. possible_minor also shows them
-- the services for images of someone under 18.
--
-- The queue's priority bands are worked out when it is read and are not stored.

CREATE TYPE rejection_code AS ENUM (
    'possible_minor',   -- someone shown was, or may have been, under 18
    'not_authorized',   -- the person isn't the one shown, or authorised to act for them
    'not_intimate',     -- what is described isn't an intimate image
    'unclear',          -- the answers and details are too few or contradict each other
    'misuse',           -- not a good-faith report
    'other'
);

ALTER TABLE cases
    ADD COLUMN rejection_code rejection_code,   -- NULL = not rejected, or rejected before 0007
    ADD CONSTRAINT cases_rejection_code_only_when_rejected CHECK (
        rejection_code IS NULL OR (status = 'rejected' AND reviewed_at IS NOT NULL)
    );
