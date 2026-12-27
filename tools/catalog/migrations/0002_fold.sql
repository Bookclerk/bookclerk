-- The fold's bookkeeping (docs/adr/global-catalog.md#fingerprint-files):
-- which vested prints are already in a published layer, and which
-- subjects the fold has yet to look at.

-- A print published for a subject, and the layer that first listed it (a
-- merge may since have replaced that layer with another). The fold
-- writes a row only after the layer is in the manifest, so a pair without
-- a row is published again rather than lost.
CREATE TABLE fingerprint_folded (
  subject TEXT NOT NULL,
  digest TEXT NOT NULL,
  layer TEXT NOT NULL,
  PRIMARY KEY (subject, digest)
) WITHOUT ROWID;

-- Finds whether a print's hashes are already indexed, whatever subject it
-- was first published for.
CREATE INDEX fingerprint_folded_digest ON fingerprint_folded (digest);

-- Subjects the fold should examine. The intake queues a subject with each
-- witness it records and with each verdict on two of the subject's
-- prints, due at once (day 0), so the fold reads what changed
-- and never the whole witness table. The fold takes a subject off once
-- nothing more can vest there, and sets one whose print waits on its
-- keys' weights due the next day. `version` rises each time the subject
-- is queued again: the fold changes a row only at the version it read, so
-- a witness or verdict recorded while it worked is not lost. Days are whole days
-- since the Unix epoch.
CREATE TABLE fold_queue (
  subject TEXT PRIMARY KEY,
  due_day INTEGER NOT NULL,
  queued_day INTEGER NOT NULL,
  version INTEGER NOT NULL
) WITHOUT ROWID;

-- The fold reads the queue in the order subjects fall due.
CREATE INDEX fold_queue_due ON fold_queue (due_day, subject);

-- Witnesses recorded before the queue existed: each of their subjects is
-- due at once, as if queued on the day of its last witness.
INSERT INTO fold_queue (subject, due_day, queued_day, version)
SELECT subject, 0, MAX(witnessed_day), 0 FROM fingerprint_witnesses GROUP BY subject;
