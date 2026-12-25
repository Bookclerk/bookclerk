-- Reports named by what tripped them (dashboard/signature.ts).
--
-- reports.title: what tripped the report's trigger and what most of that
-- was, or '' for a report without errors and warnings; NULL until the report
-- is summarized by these rules.
-- reports.tripped: the same as JSON (TriggerSummary): the tripping events'
-- groups with counts, and the other errors and warnings.
-- reports.summary_version: the version of the rules that wrote the summary
-- (SUMMARY_VERSION). Rows from before are 1, signed by their first error or
-- warning whatever tripped them; the cron reads those from storage again, a
-- slice per run.
ALTER TABLE reports ADD COLUMN title TEXT;
ALTER TABLE reports ADD COLUMN tripped TEXT;
ALTER TABLE reports ADD COLUMN summary_version INTEGER NOT NULL DEFAULT 1;

-- The rows still to summarize again. New reports are never in it, so
-- indexing one writes no extra row.
CREATE INDEX reports_resummarize ON reports (received_at) WHERE summary_version = 1;

-- report_issue.signature: the signature the report had when it was linked,
-- kept when the report is summarized again under other rules, so the issue
-- goes on tracking the failure it was filed for and not whatever the report
-- is called now. NULL for the report's current signature; '' for a report
-- that had none.
ALTER TABLE report_issue ADD COLUMN signature TEXT;
CREATE INDEX report_issue_signature ON report_issue (signature) WHERE signature IS NOT NULL;
