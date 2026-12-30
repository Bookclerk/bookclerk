-- Apple Podcasts numbers (docs/adr/global-catalog.md#apple-numbers): what
-- libraries found on Apple, and the numbers two of them agree on. Days are
-- whole days since the Unix epoch.

-- What one key says the feed of one Apple number is, as feedSpelling
-- (podcast-records.ts) writes an address. A key that says it again replaces
-- its row.
CREATE TABLE apple_claims (
  apple INTEGER NOT NULL,
  key_id TEXT NOT NULL,
  feed TEXT NOT NULL,
  stated_day INTEGER NOT NULL,
  PRIMARY KEY (apple, key_id)
) WITHOUT ROWID;

-- Counts a key's claims against its cap.
CREATE INDEX apple_claims_key ON apple_claims (key_id);

-- Finds the claims nobody has stated again for a long time.
CREATE INDEX apple_claims_day ON apple_claims (stated_day);

-- The numbers that vested. They stay when the claims behind them are gone,
-- and name no key.
CREATE TABLE apple_numbers (
  apple INTEGER PRIMARY KEY,
  feed TEXT NOT NULL
);
