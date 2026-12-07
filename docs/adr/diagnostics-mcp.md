# ADR: Agents read diagnostics through a read-only MCP server

- **Status:** Accepted (decided with the maintainer on 2026-12-07)
- **Date:** 2026-12-07
- **Related:** [Sealed CI reports](sealed-ci-reports.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md),
  [Diagnostics](../server/diagnostics.md#mcp-server-for-agents)

## Context

Members triage diagnostics reports on the collector's dashboard, and they
increasingly do it with a coding agent beside them. An agent that is given a
report ID can't read the report: reads need either `REPORT_API_KEY` or a
browser session cookie, and neither may be handed to an agent. Members
copy text out of the dashboard by hand instead, and maintainers do the same
with [sealed CI reports](sealed-ci-reports.md).

The Model Context Protocol (MCP) is how agents reach tools like this. Its
2026-07-28 revision defines OAuth sign-in for remote servers: a protected
resource points at an authorization server, clients identify themselves
with a Client ID Metadata Document (CIMD) instead of registering, and
tokens are bound to the resource.

Report text is written by anyone: `/submit` is open. An agent reading it
may also hold git, `gh` or a shell, so a report can carry instructions aimed
at that agent. No reply format prevents that. Published adaptive-attack
numbers still show some success with every defense in place, so the format
can only make the boundary clear and leave the agent less to act on.

## Decision

1. **Same Worker, new paths.** The collector serves `/mcp`, its OAuth
   metadata (`/.well-known/oauth-protected-resource`,
   `/.well-known/oauth-authorization-server`), `/oauth/authorize`,
   `/oauth/consent`, `/oauth/token` and the **Connected agents** page
   (`/agents`). Every other route is unchanged.
2. **The Worker is its own authorization server.**
   `@cloudflare/workers-oauth-provider` keeps grants and tokens in the
   `OAUTH_KV` namespace (tokens only as hashes, grant data encrypted per
   grant). Clients register only with a CIMD; dynamic client registration
   is off. Any client a member approves may connect; there is no allowlist.
   The metadata fetch goes to public hosts only
   (`global_fetch_strictly_public`).
3. **Sign-in is the dashboard's.** `/oauth/authorize` needs a dashboard
   session; without one it sends the browser through GitHub sign-in and
   back. No GitHub token reaches the agent or is kept. The consent page
   names the client's domain and the host the browser returns to.
4. **Scopes.** `reports:read` for every member. `sealed:read` is offered
   on the consent page only to members with the `admin` or `maintain` role
   on the repository, checked again when the member approves and, uncached,
   on every sealed tool call.
5. **Lifetimes and revocation.** Access tokens last 1 hour and refresh
   tokens 7 days. Organization membership is checked on every call, cached
   for 5 minutes in the isolate; when it lapses, every grant of that member
   is revoked. Connected agents lists each grant with a Revoke button, and
   **Sign out everywhere** revokes every grant too.
6. **Read-only tools.** `list_reports`, `get_report`, `get_report_links`,
   `list_issue_reports`, and for `sealed:read` `list_sealed`,
   `list_sealed_files` and `get_sealed_file`. They show what the dashboard
   shows a member, through its queries. No tool triages, files, closes,
   mutes or deletes anything. Write tools are a later decision with their
   own ADR.
7. **Limits.** 60 calls a minute per member (the `MCP_LIMIT` rate
   limiter, keyed by GitHub user ID, never an address), and a daily budget
   of report-body and archive reads per member (`MCP_DAILY_READS`, 2,000 by
   default). A `get_report` answer is at most 256 KiB; a sealed archive is
   read streaming, at most 1,000 members and 32 MiB unpacked, and a file is
   returned in windows of 256 KiB of text or 64 KiB of base64.
8. **Reply format.** Every tool returns `structuredContent` that matches a
   published `outputSchema`, mirrored as one JSON text block, with two
   parts:
   - `collector`: values the Worker produced or checked against a closed
     format (IDs, times, counts, signatures, issue numbers, states).
   - `submitted`: everything copied from a report, GitHub or a sealed
     archive, with a fixed `provenance` line. Its strings are cleaned:
     NFC; CR to LF; ANSI escapes, control and format characters,
     bidirectional controls, zero-width characters, variation selectors and
     tag characters removed; every link except the project's site and
     repository defanged (`hxxps://`); long strings cut with
     `truncated: true`. Binary sealed files come only as base64.

   Submitted text never appears in `collector`, a tool description or an
   error message, and each content block carries
   `_meta: {"app.bookclerk/trust": "untrusted-submission"}`. Datamarking,
   random delimiters and base64 for all text were not chosen: they break
   stack traces and search, add nothing inside a JSON string, or cost the
   agent readability.
9. **Advisory injection screen.** The first time an agent reads a report,
   a small Workers AI model is asked whether its text addresses an AI
   agent. The verdict (`suspected`, `clear`, or `unchecked` when the
   daily neuron cap is spent or the model fails) is stored on the report and
   shown as `collector.injection_check`. It spends from the triage budget
   and never hides a report.
10. **Audit.** Approvals, revocations, report reads and sealed file reads
    go to `access_log` with the client's domain (`mcp:approve`,
    `mcp:revoke`, `mcp:view-report`, `mcp:open-sealed`). Tokens and grant
    data are never logged.

The MCP transport is implemented in the Worker (`mcp-protocol.ts`) rather
than with an SDK: one JSON-RPC message per POST, no sessions, both the
2026-07-28 revision and the handshake-era ones. Every new parser of
untrusted input is sans-IO and fuzzed against an oracle
([fuzzing](../contributing/fuzzing.md#diagnostics-mcp-server)).

## Consequences

- An agent a member trusts can read reports, links and, for maintainers,
  sealed CI output without anyone sharing a key or a cookie.
- An agent that also holds write tools can still be steered by report
  text. The format, the screen and the read-only surface reduce that; the
  agent's own rules must still treat `submitted` as data, and sealed
  reports are best read in a session without push access.
- Report text and sealed CI output reach the agent's model provider. The
  privacy page says so; reports are redacted at source, and every member
  could already read them.
- A stolen access token reads for at most an hour; a member who leaves
  the organization keeps access for at most 5 minutes.
- The Worker has its first runtime dependency,
  `@cloudflare/workers-oauth-provider`, pinned and covered by the OSV scan.
- The classifier runs at first read instead of at ingest as first
  proposed, so reports no agent reads cost no neurons.
- `get_sealed_file` takes the file's index from `list_sealed_files`, not
  its path, so no path from an archive is parsed back.
