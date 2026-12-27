-- Edition claims (docs/adr/global-catalog.md#edition-claims): what
-- libraries' stores say about editions, and what the catalog publishes of
-- it. Days are whole days since the Unix epoch, so a row does not say when
-- in a day a library was awake.

-- What one key says one store says about one edition. A key that states an
-- edition again replaces its row. `statement` is the claim's JSON
-- (edition-claim.ts statementJson).
CREATE TABLE edition_claims (
  subject TEXT NOT NULL,
  key_id TEXT NOT NULL,
  source TEXT NOT NULL,
  statement TEXT NOT NULL,
  stated_day INTEGER NOT NULL,
  PRIMARY KEY (subject, key_id, source)
) WITHOUT ROWID;

-- Counts a key's claims against its cap.
CREATE INDEX edition_claims_key ON edition_claims (key_id);

-- Finds the claims nobody has stated again for a long time.
CREATE INDEX edition_claims_day ON edition_claims (stated_day);

-- Subjects whose claims the fold should weigh. It works as fold_queue
-- does (0002_fold.sql): due at once when a claim is new or changed, due
-- the next day while a fact waits on its keys' weights, and changed by the
-- fold only at the version it read.
CREATE TABLE claim_queue (
  subject TEXT PRIMARY KEY,
  due_day INTEGER NOT NULL,
  queued_day INTEGER NOT NULL,
  version INTEGER NOT NULL
) WITHOUT ROWID;

-- The fold reads the queue in the order subjects fall due.
CREATE INDEX claim_queue_due ON claim_queue (due_day, subject);

-- Editions published from claims: the edition's catalog id as 32 hex
-- digits, which never changes, and the facts published (claim-files.ts
-- ContributedData). They stay when the claims behind them are gone.
CREATE TABLE claimed_editions (
  subject TEXT PRIMARY KEY,
  cid TEXT NOT NULL,
  data TEXT NOT NULL
) WITHOUT ROWID;

-- The rows of the published files, by the file they are in: `part` is `r`
-- for record entries and `i` for identifier index rows, `shard` the first
-- byte of the row's key. A shard's file is written whole from its rows.
CREATE TABLE claim_rows (
  part TEXT NOT NULL,
  shard INTEGER NOT NULL,
  key TEXT NOT NULL,
  kind INTEGER NOT NULL,
  cid TEXT NOT NULL,
  subject TEXT NOT NULL,
  name TEXT NOT NULL,
  PRIMARY KEY (part, shard, key, kind, cid, subject)
) WITHOUT ROWID;

-- Finds the rows an edition had before its facts changed.
CREATE INDEX claim_rows_subject ON claim_rows (subject);

-- Which files are behind their rows: `version` rises with every change to
-- a shard's rows, and `written` is the version its file was written from.
CREATE TABLE claim_shards (
  part TEXT NOT NULL,
  shard INTEGER NOT NULL,
  version INTEGER NOT NULL,
  written INTEGER NOT NULL,
  PRIMARY KEY (part, shard)
) WITHOUT ROWID;
