-- Sealed report lifetimes (docs/adr/sealed-report-lifetimes.md).
--
-- sealed_reports.signatures: JSON array of the fuzz crash signatures a
-- fuzz-triage report holds (from the upload's X-Sealed-Meta header), or NULL
-- for a report that names none.
-- sealed_reports.records: JSON array of {ghsa, state}, the repository
-- advisories those signatures were filed under, as the cron last read them;
-- NULL until it has.
-- sealed_reports.records_checked_at: when the cron last read them (Unix ms),
-- or NULL.
-- sealed_reports.consumed_at: when a later report of the same run took this
-- one over (a fuzz-crashes hand-off once its triage report is in), Unix ms,
-- or NULL. A consumed report leaves the lists but stays readable to its own
-- run until it expires, so a re-run of a failed triage job still works.
ALTER TABLE sealed_reports ADD COLUMN signatures TEXT;
ALTER TABLE sealed_reports ADD COLUMN records TEXT;
ALTER TABLE sealed_reports ADD COLUMN records_checked_at INTEGER;
ALTER TABLE sealed_reports ADD COLUMN consumed_at INTEGER;

-- A latest-only kind retires the earlier reports of its branch.
CREATE INDEX sealed_reports_kind ON sealed_reports (kind, ref);

-- One row per accepted upload, kept or not, for the per-kind daily caps
-- (SealedKind.dailyUploads): an upload whose report is not kept leaves no
-- sealed_reports row to count. The cron sweep deletes rows older than a day.
CREATE TABLE sealed_uploads (
  kind TEXT NOT NULL,
  at INTEGER NOT NULL
);
CREATE INDEX sealed_uploads_kind ON sealed_uploads (kind, at);
