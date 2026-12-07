-- The MCP server (docs/adr/diagnostics-mcp.md). OAuth grants and tokens live
-- in the OAUTH_KV namespace, hashed and encrypted by the OAuth library; D1
-- keeps only what the dashboard shows and the limits need.
--
-- reports.injection_check: the advisory prompt-injection screen, run the
-- first time an agent reads a report ('suspected' or 'clear'); NULL until
-- then, and while the daily neuron budget is spent.
ALTER TABLE reports ADD COLUMN injection_check TEXT;

-- access_log.client: the MCP client's domain for rows an agent caused
-- ("mcp:*" actions); NULL for dashboard rows.
ALTER TABLE access_log ADD COLUMN client TEXT;

-- One row per member and client they approved, so "Sign out everywhere" can
-- find every grant to revoke and the Connected agents page can show when a
-- client last called. last_used_at is written at most every five minutes.
CREATE TABLE mcp_grants (
  user_id INTEGER NOT NULL,
  client_id TEXT NOT NULL,
  login TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  last_used_at INTEGER,
  PRIMARY KEY (user_id, client_id)
) WITHOUT ROWID;

-- Report and archive reads per member per UTC day, against MCP_DAILY_READS.
-- The cron sweep deletes days older than a week.
CREATE TABLE mcp_reads (
  user_id INTEGER NOT NULL,
  day TEXT NOT NULL,
  reads INTEGER NOT NULL,
  PRIMARY KEY (user_id, day)
) WITHOUT ROWID;
