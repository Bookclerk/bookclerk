-- Book clubs (docs/adr/discord-bot.md, decision 16): what a server's members
-- nominated for its next read, and what it picked before. Everything about a
-- server goes with its row in `clubs`.

-- A server that uses the club commands.
CREATE TABLE clubs (
  -- Discord server id.
  guild_id TEXT PRIMARY KEY,
  -- 1 while a poll decides, when nothing can be nominated.
  voting INTEGER NOT NULL DEFAULT 0 CHECK (voting IN (0, 1)),
  -- Counts the votes started, so a late note about an older poll is told
  -- from one about the newest.
  vote INTEGER NOT NULL DEFAULT 0,
  -- When the newest vote started, Unix ms.
  voted_at INTEGER NOT NULL DEFAULT 0,
  -- A random name of the newest vote's start, which tells two starts in one
  -- moment apart; null before the first.
  started_by TEXT,
  -- The channel and message of the newest poll; null when unknown.
  poll_channel TEXT,
  poll_message TEXT,
  -- When the bot was last known to be in the server, Unix ms.
  checked_at INTEGER NOT NULL
) STRICT;

CREATE INDEX clubs_checked ON clubs (checked_at);

-- A book on a server's list for the current round.
CREATE TABLE nominations (
  -- Never used again, so an old menu cannot name a newer book.
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  guild_id TEXT NOT NULL REFERENCES clubs (guild_id) ON DELETE CASCADE,
  -- What makes two nominations the same book: the catalog id, or the title
  -- and authors in lower case.
  book_key TEXT NOT NULL,
  -- Its id in the global catalog; null for a book typed by hand.
  work_id TEXT,
  title TEXT NOT NULL,
  -- Names in one line; empty when unknown.
  authors TEXT NOT NULL,
  -- 1 for a book of the running vote. The others wait for the next round.
  in_poll INTEGER NOT NULL DEFAULT 0 CHECK (in_poll IN (0, 1)),
  -- Discord user id of who nominated it. Emptied once it is in a poll.
  user_id TEXT,
  -- When it was nominated, Unix ms.
  nominated_at INTEGER NOT NULL,
  UNIQUE (guild_id, book_key)
) STRICT;

CREATE INDEX nominations_user ON nominations (user_id) WHERE user_id IS NOT NULL;
CREATE INDEX nominations_age ON nominations (nominated_at);

-- A book a server picked. Nothing says who nominated it.
CREATE TABLE picks (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  guild_id TEXT NOT NULL REFERENCES clubs (guild_id) ON DELETE CASCADE,
  -- As in nominations.
  book_key TEXT NOT NULL,
  work_id TEXT,
  title TEXT NOT NULL,
  authors TEXT NOT NULL,
  -- When it was picked, Unix ms.
  picked_at INTEGER NOT NULL
) STRICT;

CREATE INDEX picks_guild ON picks (guild_id, id);

-- Whether the person's taste may help a club choose books, the same for all
-- their links. /taste sets it.
ALTER TABLE links ADD COLUMN taste INTEGER NOT NULL DEFAULT 1 CHECK (taste IN (0, 1));

-- Where people with a linked library use the bot, which is all it can know
-- of who belongs to a club. Nobody whose taste does not count is here.
CREATE TABLE club_members (
  guild_id TEXT NOT NULL REFERENCES clubs (guild_id) ON DELETE CASCADE,
  -- Discord user id.
  user_id TEXT NOT NULL,
  -- When they last used it there, to the day, Unix ms.
  seen_at INTEGER NOT NULL,
  PRIMARY KEY (guild_id, user_id)
) STRICT;

CREATE INDEX club_members_user ON club_members (user_id);
CREATE INDEX club_members_seen ON club_members (seen_at);

-- How often the global catalog was asked, by day, for the daily limit.
CREATE TABLE catalog_calls (
  -- Days since 1970 in UTC.
  day INTEGER PRIMARY KEY,
  calls INTEGER NOT NULL
) STRICT;
