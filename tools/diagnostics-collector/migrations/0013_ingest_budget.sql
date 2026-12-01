-- Fixed ledger rows need no daily inserts, indexes or expiry. A charge runs
-- in the same D1 batch as its queue mutation and counts only changed rows.
CREATE TABLE ingest_daily (
    lane TEXT PRIMARY KEY,
    day INTEGER NOT NULL,
    used INTEGER NOT NULL
) WITHOUT ROWID;
INSERT INTO ingest_daily VALUES
    ('submit', -1, 0), ('repair', -1, 0), ('ack', -1, 0), ('prune', -1, 0);

-- SQLite creates the ingest_queue AUTOINCREMENT counter even for the first
-- empty INSERT. Initialize it during migration so a refused admission has
-- zero rows_written, including the first request after an upgrade.
INSERT INTO ingest_queue(object_key,file_id,uploaded_at,content_length)
SELECT '', '', 0, 0 WHERE 0;
