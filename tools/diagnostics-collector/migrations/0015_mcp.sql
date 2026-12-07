-- The MCP server (docs/adr/diagnostics-mcp.md). OAuth grants and tokens live
-- in the OAUTH_KV namespace, hashed and encrypted by the OAuth library; D1
-- keeps only what the dashboard shows and the limits need.
--
-- reports.injection_check: the advisory prompt-injection screen, run the
-- first time an agent reads a report ('suspected', or 'not_flagged' when the
-- model found nothing in the part it read); NULL until then, and while the
-- daily neuron budget is spent. injection_screened is how many characters of
-- the report's text the model read, injection_total how many it holds. Only
-- 'suspected' reaches an agent, as a warning with that coverage.
ALTER TABLE reports ADD COLUMN injection_check TEXT;
ALTER TABLE reports ADD COLUMN injection_screened INTEGER;
ALTER TABLE reports ADD COLUMN injection_total INTEGER;

-- access_log.client: the MCP client's domain for rows an agent caused
-- ("mcp:*" actions); NULL for dashboard rows.
ALTER TABLE access_log ADD COLUMN client TEXT;

-- One row per approval, the authority on whether an agent may still call.
-- The OAuth library's grants in KV can take a minute or more to show a
-- revocation everywhere, so every MCP request also checks its approval here:
-- it must be unrevoked, unexpired and from the current epoch. The epoch lives
-- in sync_state under 'mcp_epoch'; "Sign out everywhere" raises it, which ends
-- every earlier approval in one write. approval_id rides in the grant's
-- encrypted props. grant_id is learned from the first token the agent uses,
-- so the cron can revoke the library's grant afterwards (cleaned_at).
-- last_used_at is written at most every five minutes.
CREATE TABLE mcp_approvals (
  approval_id TEXT PRIMARY KEY,
  user_id INTEGER NOT NULL,
  login TEXT NOT NULL,
  client_id TEXT NOT NULL,
  scope TEXT NOT NULL,
  epoch INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  last_used_at INTEGER,
  grant_id TEXT,
  revoked_at INTEGER,
  cleaned_at INTEGER
);
CREATE INDEX mcp_approvals_user ON mcp_approvals (user_id, revoked_at);
CREATE INDEX mcp_approvals_cleanup ON mcp_approvals (cleaned_at, revoked_at);

-- Report and archive reads per member per UTC day, against MCP_DAILY_READS.
-- The cron sweep deletes days older than a week.
CREATE TABLE mcp_reads (
  user_id INTEGER NOT NULL,
  day TEXT NOT NULL,
  reads INTEGER NOT NULL,
  PRIMARY KEY (user_id, day)
) WITHOUT ROWID;

-- The index the MCP tools read sealed archives through (sealed-index.ts),
-- built once at upload: index_state is 'ready' (index_key/index_file_id name
-- the derived B2 object of encrypted chunks with the encrypted member list at
-- index_offset/index_length), or 'unreadable' when the gzip or tar layer was
-- refused (dashboard download only). NULL for reports uploaded before this.
-- unpacked and members describe the tar stream.
ALTER TABLE sealed_reports ADD COLUMN index_state TEXT;
ALTER TABLE sealed_reports ADD COLUMN index_key TEXT;
ALTER TABLE sealed_reports ADD COLUMN index_file_id TEXT;
ALTER TABLE sealed_reports ADD COLUMN index_offset INTEGER;
ALTER TABLE sealed_reports ADD COLUMN index_length INTEGER;
ALTER TABLE sealed_reports ADD COLUMN unpacked INTEGER;
ALTER TABLE sealed_reports ADD COLUMN members INTEGER;
