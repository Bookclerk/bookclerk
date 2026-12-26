-- Routing for the Discord bot (docs/adr/discord-bot.md): which library a
-- person or a server belongs to. No message, search or book is stored.

-- A registered library.
CREATE TABLE libraries (
  -- Random id, 16 bytes as base64url.
  id TEXT PRIMARY KEY,
  -- SHA-256 of the library's own secret, base64url.
  secret_hash TEXT NOT NULL,
  -- The name people see.
  name TEXT NOT NULL,
  -- When it registered, Unix ms.
  created_at INTEGER NOT NULL,
  -- When it last connected, Unix ms; null if it never did.
  seen_at INTEGER
) STRICT;

CREATE INDEX libraries_seen ON libraries (seen_at, created_at);

-- A person's link to a library. The library's own list is the authority;
-- this row only says where to send their commands.
CREATE TABLE links (
  -- Discord user id.
  user_id TEXT NOT NULL,
  library_id TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
  -- When it was linked, Unix ms.
  linked_at INTEGER NOT NULL,
  -- When it was last made the default, Unix ms; 0 if never. The default is
  -- the latest of these, then the oldest link.
  chosen_at INTEGER NOT NULL DEFAULT 0,
  -- Until when the link waits for the library to agree, Unix ms; 0 once it
  -- did. A waiting link holds a place, so the limit counts it and /forget
  -- deletes it, but nothing is sent to the library because of it.
  waits_until INTEGER NOT NULL DEFAULT 0,
  -- Random id of the request it waits for, which tells the library's answer
  -- to it from the answer to one before; null until the library is asked.
  request_id TEXT,
  -- When the library last agreed, Unix ms; 0 until it did. An answer to a
  -- question asked before says nothing about this link.
  agreed_at INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (user_id, library_id)
) STRICT;

CREATE INDEX links_library ON links (library_id);

-- A server's pairing with a library, and the channel posts go to.
CREATE TABLE pairings (
  -- Discord server id.
  guild_id TEXT PRIMARY KEY,
  library_id TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
  -- Discord channel id.
  channel_id TEXT NOT NULL,
  -- Until when nothing is posted, because Discord said the bot may not,
  -- Unix ms.
  blocked_until INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE INDEX pairings_library ON pairings (library_id);

-- A server's pairing that waits for the library to agree. /unpair deletes
-- it, so the library's answer cannot pair the server afterwards.
CREATE TABLE pair_requests (
  -- Discord server id. A newer request replaces the one before.
  guild_id TEXT PRIMARY KEY,
  library_id TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
  -- Random id, which tells the answer to this request from the answer to one
  -- before.
  id TEXT NOT NULL,
  -- Discord channel id posts will go to.
  channel_id TEXT NOT NULL,
  -- When it is given up, Unix ms.
  waits_until INTEGER NOT NULL
) STRICT;

CREATE INDEX pair_requests_library ON pair_requests (library_id);
CREATE INDEX pair_requests_expiry ON pair_requests (waits_until);

-- A linking code waiting to be typed in Discord.
CREATE TABLE codes (
  -- SHA-256 of the code, base64url.
  hash TEXT PRIMARY KEY,
  library_id TEXT NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
  -- Whom it is for: 'patron' or 'server'.
  kind TEXT NOT NULL CHECK (kind IN ('patron', 'server')),
  -- When it stops working, Unix ms.
  expires_at INTEGER NOT NULL
) STRICT;

CREATE INDEX codes_library ON codes (library_id);
CREATE INDEX codes_expiry ON codes (expires_at);
