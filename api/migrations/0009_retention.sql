-- Phase 3, milestone 6: automatic deletion, and "Delete my details now".
--
-- The deletion job (api/src/retention.rs) removes data 30 days after it stopped being needed:
--   opened but never submitted   the whole case, 30 days after it was opened
--   withdrawn or rejected        the complaint, the takedown tracker and the fingerprints,
--                                30 days after the case ended; the case row stays
-- Approved and pending_review cases are left alone. audit_logs is never touched: it holds no
-- fingerprints or complaint text, and has no foreign key to cases.
--
-- This migration deletes nothing. The job only runs when it is started by hand or switched on
-- with RETENTION_PURGE_ENABLED.

ALTER TABLE cases
    ADD COLUMN details_deleted_at TIMESTAMPTZ;   -- last time a saved complaint or tracker was deleted, by the person or the job

-- What the job looks for.
CREATE INDEX cases_retention_idx ON cases (status, status_changed_at)
    WHERE status IN ('submitted', 'withdrawn', 'rejected');
