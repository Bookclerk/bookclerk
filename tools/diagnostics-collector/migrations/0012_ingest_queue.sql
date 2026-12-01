-- Acked names remain as receipts so a bucket reconciliation cannot enqueue
-- them twice. The pending index stays proportional to the unprocessed backlog.
CREATE TABLE ingest_queue (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    object_key TEXT NOT NULL UNIQUE,
    file_id TEXT NOT NULL,
    uploaded_at INTEGER NOT NULL,
    content_length INTEGER NOT NULL,
    done INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX ingest_pending ON ingest_queue(sequence) WHERE done = 0;
CREATE INDEX ingest_expiry ON ingest_queue(uploaded_at);
CREATE INDEX ingest_oldest ON ingest_queue(uploaded_at) WHERE done = 0;
