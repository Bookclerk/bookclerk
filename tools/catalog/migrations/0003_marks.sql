-- Where each key's word stood when the fold last weighed a subject
-- (docs/adr/global-catalog.md#fingerprint-intake): upheld, when a print it
-- witnessed for the subject vested, or contradicted, when it witnessed
-- only other recordings than the one a larger group of keys vested. A key
-- that is neither has no row. The fold reads a key's counts of each, by
-- edition, to cut the weight of a key that is often contradicted.
CREATE TABLE fingerprint_key_marks (
  subject TEXT NOT NULL,
  key_id TEXT NOT NULL,
  edition TEXT NOT NULL,
  contradicted INTEGER NOT NULL,
  PRIMARY KEY (subject, key_id)
) WITHOUT ROWID;

-- A key's counts are read by key, and from the index alone.
CREATE INDEX fingerprint_key_marks_key ON fingerprint_key_marks (key_id, contradicted, edition);
