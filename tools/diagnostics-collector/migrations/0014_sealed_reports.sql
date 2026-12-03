-- Sealed CI reports (sealed-reports.ts): private output of scheduled
-- security workflows, encrypted in B2 under sealed/<kind>/<id>.bin. A row
-- is written once per upload and deleted by the cron sweep at expires_at,
-- object first. At most SEALED_DAILY_UPLOADS (50) rows a day, each costing
-- 3 row writes (row and two indexes), so the table stays far inside D1's
-- free limits.
CREATE TABLE sealed_reports (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  workflow TEXT NOT NULL,
  ref TEXT NOT NULL,
  sha TEXT NOT NULL,
  run_id INTEGER NOT NULL,
  run_attempt INTEGER NOT NULL,
  object_key TEXT NOT NULL,
  file_id TEXT NOT NULL,
  size INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX sealed_reports_expires ON sealed_reports (expires_at);
CREATE INDEX sealed_reports_created ON sealed_reports (created_at);
