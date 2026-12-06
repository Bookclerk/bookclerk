-- Which session serves each store sign-in page (tools/demo/src/limits.ts).
-- A sign-in page runs in a sandbox with no origin, so the browser's
-- requests from it are cross-site and carry no demo cookie; the Worker
-- routes them by the page's token instead. The first request, a top-level
-- navigation from the visitor's own tab, carries the cookie and records
-- the session here.
CREATE TABLE sign_in_pages (
  -- SHA-256 of the sign-in token bookclerkd put in the path (hex).
  token_hash TEXT PRIMARY KEY,
  -- The session (HMAC of its cookie) that opened the page.
  session_id TEXT NOT NULL,
  -- Unix seconds after which the row no longer routes anything.
  expires_at INTEGER NOT NULL
);
