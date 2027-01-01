-- Explicit API clients only. Reading a library never registers its ephemeral key.
-- Expiry uses Unix seconds, as in the signed session. No customer or search data.
CREATE TABLE catalog_capacity (
  key_id TEXT PRIMARY KEY NOT NULL CHECK(length(key_id) = 43),
  tier TEXT NOT NULL CHECK(tier IN ('contributor', 'steward')),
  expires INTEGER NOT NULL CHECK(expires > 0)
) WITHOUT ROWID;
