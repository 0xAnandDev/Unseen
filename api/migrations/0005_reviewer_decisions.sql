-- Phase 2, milestone 5: who decided a case, when, and why.
--
-- An intake case is decided once: pending_review -> approved or rejected, and neither leads
-- back to review. So the decision fits on the case itself. The append-only audit_logs row
-- written in the same transaction is the lasting record; these columns are the readable copy.

ALTER TABLE cases
    ADD COLUMN reviewed_by   TEXT,          -- the reviewer_id given at sign-in
    ADD COLUMN reviewed_at   TIMESTAMPTZ,
    ADD COLUMN review_reason TEXT,          -- required by the API for a rejection, optional for an approval
    ADD CONSTRAINT cases_review_complete CHECK (
        (reviewed_by IS NULL) = (reviewed_at IS NULL)
        AND (review_reason IS NULL OR reviewed_at IS NOT NULL)
    );

-- The review queue: one status, longest waiting first.
CREATE INDEX cases_review_queue_idx ON cases (status, status_changed_at, case_number) WHERE kind = 'intake';
