# ADR: Agents read diagnostics through a read-only MCP server

- **Status:** Accepted (decided with the maintainer on 2026-12-07);
  on 2026-12-14 refresh tokens moved from a fixed 7 days to 90 days that a
  refresh renews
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
   on every sealed tool call. Its checkbox is never ticked in advance, even
   when the client asks for it, and the page says that the agent and its
   model provider will receive fuzz crashes, triage output and unpublished
   OSV findings. Approving with the box unticked grants `reports:read` only.
5. **Lifetimes and revocation.** Access tokens last 1 hour. Each refresh
   token expires 90 days after it is issued, and a refresh issues a new
   one and moves the connection's end, both the grant in KV and the
   approval row in D1, to 90 days later. A connection lasts while its
   agent keeps refreshing and ends after 90 days unused. A refresh checks
   the approval row first, so a revoked or ended connection cannot be
   renewed. (Until 2026-12-14 a connection ended 7 days after approval
   however often it refreshed, which made members sign in again every
   week.) Each approval is a row in D1 (`mcp_approvals`) whose ID
   rides in the grant's encrypted props, and every MCP request checks that
   row: unrevoked, unexpired, the same grant, and the current epoch. D1
   answers at once, while the library's KV records can take a minute or
   more to show a revocation everywhere, so a revoked token is refused on
   its next request. **Sign out everywhere** raises the epoch, marks every
   approval revoked and deletes every dashboard session in one D1 batch.
   A consent writes its approval only while the session that sent it is
   still live, before the library issues anything, and hands the code to
   the client only if that approval is still live afterwards, so a consent
   in flight during a sign-out yields no grant. Removing the library's
   grants from KV is cleanup that the cron retries, following every page
   of a member's grants, until each is removed or confirmed gone.
   Organization membership is checked on every call,
   cached for 5 minutes in the isolate; when it lapses, every approval of
   that member is revoked the same way. Connected agents lists each approval
   with a Revoke button.
6. **Read-only tools.** `list_reports`, `get_report`, `get_report_links`,
   `list_issue_reports`, and for `sealed:read` `list_sealed`,
   `list_sealed_files` and `get_sealed_file`. They show what the dashboard
   shows a member, through its queries. No tool triages, files, closes,
   mutes or deletes anything. Write tools are a later decision with their
   own ADR.
7. **Limits.** 60 calls a minute per member (the `MCP_LIMIT` rate
   limiter, keyed by GitHub user ID, never an address), and a daily budget
   of report-body and archive reads per member (`MCP_DAILY_READS`, 2,000 by
   default). Request bodies are read as a stream and refused past 64 KiB.
   A reply is at most 256 KiB, counted as the UTF-8 bytes of the whole
   JSON-RPC response as sent (request ID and `_meta` included), both
   copies of the result included: tools halve their
   pages to fit, and an event too large on its own is left out with
   `collector.oversized_event` rather than cut silently.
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
   a small Workers AI model is asked whether the first 6,000 characters of
   its text address an AI agent. The answer is stored on the report with
   how much text it covered. Only a positive answer reaches the agent, as
   `collector.injection_warning` with the characters screened and the
   characters the report holds; there is no "clear" verdict, because a
   partial screen that found nothing proves nothing. It spends from the
   triage budget and never hides a report.
10. **Sealed archives are indexed once, at upload.** The collector unpacks
    each sealed `.tar.gz` as it arrives and stores, beside the encrypted
    archive, a derived object: the tar stream re-encrypted in 64 KiB
    AES-GCM chunks that decrypt on their own (report ID and chunk number as
    additional data), then the encrypted member list (path, type, size,
    data offset, SHA-256). `list_sealed_files` reads the member list and
    `get_sealed_file` the one or two chunks a window needs, with ranged
    downloads, so no call fetches or rescans the whole archive. A download
    must answer 206 with no more than the range; anything else is refused
    with its body cancelled unread. Archives
    that unpack past 32 MiB or list more than 1,000 members are refused at
    upload, and the uploader (`scripts/sealed_report.py`) checks the same
    limits first, so every accepted report can be read through the tools.
    One the reader refuses (not gzip, or a tar it won't parse) is kept for
    download from the dashboard only.
11. **Exact bytes on request.** `get_sealed_file` reads 32 KiB of the
    original file per call. Its default `preview` mode returns sanitized
    text, which is not the file's bytes; `exact` returns the original bytes
    as base64. Both count `offset` and `next_offset` in original bytes and
    give the file's size and SHA-256 on every page, so exact pages can be
    joined and checked.
12. **Audit.** Approvals, revocations, report reads and sealed file reads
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
- A stolen access token reads for at most an hour, and not past its
  revocation; a member who leaves the organization keeps access for at
  most 5 minutes.
- Each sealed upload is stored twice (the archive for download, the
  chunked copy for agents), and indexing spends CPU once at upload instead
  of on every read.
- An agent can't open a file it can't page through: archives past the
  index limits are refused at upload, not stored for the dashboard only.
- The Worker has its first runtime dependency,
  `@cloudflare/workers-oauth-provider`, pinned and covered by the OSV scan.
- The classifier runs at first read instead of at ingest as first
  proposed, so reports no agent reads cost no neurons.
- `get_sealed_file` takes the file's index from `list_sealed_files`, not
  its path, so no path from an archive is parsed back.
