-- Contribution intake (docs/adr/global-catalog.md#fingerprint-intake):
-- what the catalog holds about contributed fingerprints before they are
-- folded into the bucket. Times are whole days since the Unix epoch, so a
-- row does not say when in a day a library was awake. The one exception is
-- an ask's expiry, kept in seconds because it bounds an hour: it says when
-- a key last offered that print. The upload removes the ask; otherwise it
-- stays, lapsed, until the key next offers anything, and for good if the
-- key never does (sweeping those is the fold job's, which is not built).

-- Keys registered to contribute. The id is the SHA-256 of the public key.
CREATE TABLE contributor_keys (
  key_id TEXT PRIMARY KEY,
  public_key TEXT NOT NULL,
  registered_day INTEGER NOT NULL
) WITHOUT ROWID;

-- Prints the catalog asked a key to send. An upload is accepted only
-- against its ask, which names what the print is a print of.
CREATE TABLE fingerprint_asks (
  key_id TEXT NOT NULL,
  digest TEXT NOT NULL,
  hashes INTEGER NOT NULL,
  duration_ms INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  PRIMARY KEY (key_id, digest)
) WITHOUT ROWID;

-- What an asked-for print was offered as a print of. Rows, not a list on
-- the ask, so offers that overlap each add theirs and an upload removes
-- only the ones it answered for.
CREATE TABLE fingerprint_ask_subjects (
  key_id TEXT NOT NULL,
  digest TEXT NOT NULL,
  subject TEXT NOT NULL,
  PRIMARY KEY (key_id, digest, subject)
) WITHOUT ROWID;

-- Prints held in the bucket's inbox, by digest.
CREATE TABLE fingerprint_prints (
  digest TEXT PRIMARY KEY,
  hashes INTEGER NOT NULL,
  received_day INTEGER NOT NULL
) WITHOUT ROWID;

-- Which key said which print is which part of which edition.
CREATE TABLE fingerprint_witnesses (
  subject TEXT NOT NULL,
  digest TEXT NOT NULL,
  key_id TEXT NOT NULL,
  duration_ms INTEGER NOT NULL,
  witnessed_day INTEGER NOT NULL,
  PRIMARY KEY (subject, digest, key_id)
) WITHOUT ROWID;

-- Whether two prints are the same recording; low sorts before high.
CREATE TABLE fingerprint_comparisons (
  low TEXT NOT NULL,
  high TEXT NOT NULL,
  same INTEGER NOT NULL,
  PRIMARY KEY (low, high)
) WITHOUT ROWID;

-- A print's verdicts are read from either side of the pair; without this
-- the side that sorts higher would scan every verdict the catalog holds.
CREATE INDEX fingerprint_comparisons_high ON fingerprint_comparisons (high);
