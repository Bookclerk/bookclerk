-- Content vectors (docs/adr/global-catalog.md#content-vectors): what
-- libraries' speech models heard in a recording, as one vector a book, and
-- what the catalog publishes of it. A copy is named by the SHA-256 of its
-- files' digests in playing order, cut to 32 hex digits. Days are whole
-- days since the Unix epoch, so a row does not say when in a day a library
-- was awake.

-- The files of each copy a vector was sent for, so copies of one recording
-- can be found by any of their files.
CREATE TABLE content_files (
  copy TEXT NOT NULL,
  part INTEGER NOT NULL,
  parts INTEGER NOT NULL,
  digest TEXT NOT NULL,
  PRIMARY KEY (copy, part)
) WITHOUT ROWID;

-- Finds the copies that have a file at a place.
CREATE INDEX content_files_digest ON content_files (digest, part, parts);

-- One key's vector of one copy in one vector space. `space` names the
-- model and format (content-vector.ts); `vector` is one signed byte a
-- dimension. `parts` counts the files the key had the catalog keep.
CREATE TABLE content_vectors (
  copy TEXT NOT NULL,
  key_id TEXT NOT NULL,
  space TEXT NOT NULL,
  vector BLOB NOT NULL,
  sampled INTEGER NOT NULL,
  covered_ms INTEGER NOT NULL,
  parts INTEGER NOT NULL,
  stated_day INTEGER NOT NULL,
  PRIMARY KEY (copy, key_id, space)
) WITHOUT ROWID;

-- Counts what is kept of a key.
CREATE INDEX content_vectors_key ON content_vectors (key_id, parts);

-- Finds the vectors nobody has stated again for a long time.
CREATE INDEX content_vectors_day ON content_vectors (stated_day);

-- Copies whose vectors the fold should weigh. It works as claim_queue does
-- (0004_claims.sql).
CREATE TABLE content_queue (
  copy TEXT PRIMARY KEY,
  due_day INTEGER NOT NULL,
  queued_day INTEGER NOT NULL,
  version INTEGER NOT NULL
) WITHOUT ROWID;

-- The fold reads the queue in the order copies fall due.
CREATE INDEX content_queue_due ON content_queue (due_day, copy);

-- The published vectors, each under one copy of its recording. They stay
-- when the vectors behind them are gone. `shard` is the first byte of the
-- copy's name.
CREATE TABLE content_published (
  space TEXT NOT NULL,
  shard INTEGER NOT NULL,
  copy TEXT NOT NULL,
  vector BLOB NOT NULL,
  sampled INTEGER NOT NULL,
  PRIMARY KEY (space, shard, copy)
) WITHOUT ROWID;

-- Finds whether a copy has a published vector.
CREATE INDEX content_published_copy ON content_published (copy);

-- Which files are a published copy's recording: `file` is the first half
-- of a file's digest as 32 hex digits, and `shard` its first byte.
CREATE TABLE content_rows (
  shard INTEGER NOT NULL,
  file TEXT NOT NULL,
  part INTEGER NOT NULL,
  parts INTEGER NOT NULL,
  copy TEXT NOT NULL,
  PRIMARY KEY (shard, file, part, copy)
) WITHOUT ROWID;

-- Finds the rows a copy had before.
CREATE INDEX content_rows_copy ON content_rows (copy);

-- Which published files are behind their rows, as claim_shards says it.
-- `part` is `files` or a vector space.
CREATE TABLE content_shards (
  part TEXT NOT NULL,
  shard INTEGER NOT NULL,
  version INTEGER NOT NULL,
  written INTEGER NOT NULL,
  behind_at INTEGER NOT NULL,
  PRIMARY KEY (part, shard)
) WITHOUT ROWID;
