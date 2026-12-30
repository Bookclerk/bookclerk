# Diagnostics & crash reports

This page explains Bookclerk's opt-in crash and error reports and its
opt-in usage check-ins: how to turn them on, what they contain, and how
logging verbosity works. The second half describes the collector service
that receives them, for the people who run it.

## Share reports

Reporting is off until you turn it on. The first-install setup asks,
after you start a new library or join one as a branch (by invite or by
signing in to the library), and the operator can change it any time under
**Settings → Problem reports** in the web app, or in `config.toml`:

```toml
[diagnostics]
share_reports = true
```

A change from Settings applies without a restart; an edit to
`config.toml` applies on the daemon's next config reload or restart.

A build sends reports to the collector address baked in when it was
built. Release builds in CI pick it up on their own. To build with it
yourself:

```sh
BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL="https://diagnostics.bookclerk.app" cargo build --release -p bookclerk-cli
```

To send reports somewhere else, set `collector_url` in `[diagnostics]`, or
`BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL` at runtime.

> [!NOTE]
> The collector is served on `https://diagnostics.<DOMAIN>` when the
> `DOMAIN` Actions variable is set (`bookclerk.app` upstream). A fork
> without a domain gets its Cloudflare account's workers.dev URL instead.
> The deploy stores that URL in the Actions variable
> `DIAGNOSTICS_COLLECTOR_BASE_URL` (organization first, then repository).

### When a report is sent

With sharing on, a report is sent on a panic, an ERROR burst, a WARN
burst, a burst of slow responses, a daemon or CLI job failure, or a CLI
command failure. These keys tune it:

| Key | Default | Meaning |
| --- | --- | --- |
| `upload_on_crash` | `true` | Send the ring buffer from the panic hook |
| `upload_on_error_burst` | `true` | Send when ERROR events cross `error_burst_threshold` |
| `error_burst_threshold` | `10` | ERROR events inside the window that trigger a report |
| `error_burst_window_secs` | `60` | Sliding window for the error burst, in seconds |
| `upload_on_warn_burst` | `true` | Send when WARN events cross `warn_burst_threshold`, and when slow responses do (`slow_burst`) |
| `warn_burst_threshold` | `20` | WARN events (or slow responses) inside the window that trigger a report |
| `warn_burst_window_secs` | `60` | Sliding window for the warn burst, in seconds |
| `ring_buffer_capacity` | `1000` | Most recent redacted events kept for a report (a report carries at most 1000 events and about 900 KiB of them, dropping the oldest events below WARN first) (see [the ring buffer](#local-verbosity-vs-ring-buffer)) |

Slow responses are kept apart from faults. The daemon logs a request that
takes longer than a second (three seconds for static files and unmatched
paths) as a WARN on the target `bookclerk::slow`, with its method, route
template, status and `latency_ms`. Those warnings count toward their own
`slow_burst` trigger, not `warn_burst`, so a starved machine and a real
fault arrive as different kinds of report. A server error (5xx) is a WARN
named "server error response" with the same fields, and counts toward
`warn_burst`.

### Your report history

Each report the collector accepts gets a report ID (see
[Report IDs](#report-ids)) and an access code. The install keeps the last
200 reports it sent, with when and why each was sent and its code, in
`$BOOKCLERK_FILES_DIR/diagnostics/reports.json`. The file is readable by
its owner only, and the codes are registered with log redaction, so they
never show in logs or in a later report.

To follow up on a report, search the project's GitHub issues for its ID:
the issue the dashboard files for it, and its summary comment, name the
IDs it tracks. Or give the ID to a maintainer, who can open the report
itself.

The operator sees the history under
**Settings → Problem reports**, where each ID has a copy button and a link that searches
the issues for it. From the command line:

```sh
bookclerk diagnostics reports
```

The API is `GET /api/diagnostics/reports` (operator only), newest first.

To send a report by hand, with the recent log lines of that command:

```sh
bookclerk diagnostics upload
```

It prints the report's ID once the collector accepted it. When the
collector refused the report (its daily quota is used up, for example) or
could not be reached, the command says why and exits with an error.

### Reading a report back

The access code is the credential for one report. The ID alone opens
nothing, so anyone who reads a GitHub issue can see the IDs it tracks but
not pull the reports.

- **View** in the history (or `bookclerk diagnostics view <report-id>`)
  reads the report back from the collector: the redacted log lines as they
  were sent, the GitHub issues tracking it, whether each is open, and the
  fix with the first release that has it, once one is recorded.
- Besides the log, a report carries the install's version and platform,
  the commit it was built from (when the build knew it, from
  `BOOKCLERK_BUILD_COMMIT` or the checkout's `git rev-parse HEAD`), and on
  Linux the CPU and memory limits of its cgroup next to the machine's CPU
  count. The member dashboard shows both on the report page.
- **Delete** (or `bookclerk diagnostics delete <report-id>`) removes the
  collector's stored copy. Its one-line summary (version, system and type
  of error, no log) and its issue links stay, so the report still counts
  toward the issue it joined. The history marks it deleted.
- If neither the web app nor the CLI can start, open
  `https://diagnostics.bookclerk.app/lookup` (your collector's `/lookup`)
  and paste the ID and code from `diagnostics/reports.json`. The page shows
  the same report and has the same delete button.

The daemon makes these calls on the operator's behalf with
`GET /api/diagnostics/reports/{id}` and
`DELETE /api/diagnostics/reports/{id}` (operator only), so the web app's
CSP and the collector's closed CORS stay as they are. The hosted demo
lets a visitor view the reports their copy sent, but not delete them,
because other people may be working on the demo's bug.

Reports sent before the collector issued codes, or past its daily index
cap, have none: their rows show the ID only. A collector without the
dashboard database issues no codes and answers lookups with `503`.

## Local verbosity vs ring buffer

What you see in the logs and what goes into a report are set separately.
The design behind this split is in
[ADR: Logging and tracing](../adr/observability.md).

- **stderr and the OS facility** (journald, macOS `os_log` under the
  subsystem `app.bookclerk`, Windows Event Log) honor `BOOKCLERK_LOG`,
  then `RUST_LOG`, then the daemon default `bookclerk=info,warn`. The
  daemon also always logs the
  [database statement trace](#database-statement-trace), whichever filter
  is set. The CLI is quiet by default (`off`). Use `-v`, `-vv` or `-vvv`,
  or `BOOKCLERK_LOG`.
- The **diagnostics ring buffer keeps Bookclerk's own events at TRACE and
  above, the database statement trace at DEBUG, and every dependency's
  at INFO and above**, so crash and burst
  reports include deep context even when the console is quiet, without a
  library's protocol frames (HTTP/2, TLS) pushing it all out.
- **Warnings and errors outlive the ring.** The last 64 of them are kept
  beside it, so a report still carries the warnings that triggered it after
  newer events have filled the ring.
- **Events carry their span's fields.** An event inside a request span
  carries that span's fields as `span.field` (for example
  `http.request.method` and `http.request.route`), except the concrete
  request path, which stays local.
- **Events don't repeat their span's fields.** An event field with the
  same name and value as one of its span's fields is dropped from the
  report, so `http.request.method` appears once per line.
- Records from the `log` crate arrive under their own target and module,
  not as `log`.
- **The WebSocket library's own log records reach neither.** It traces
  every frame's payload in hex and the request head of each handshake,
  and a frame or a header can carry a bearer token in a form the
  redaction would not recognize. Bookclerk's own events about its sockets
  are logged as usual.

> [!TIP]
> To investigate locally, set `BOOKCLERK_LOG=bookclerk=debug`, or pass
> `-v` or `-vv` to the CLI.

A filter can also name one part of the daemon by its log target, which is
the crate and module the event comes from. The daemon's code is split
across several crates, so the target starts with the crate that holds the
module:

| Target prefix | Holds |
| --- | --- |
| `bookclerkd` | The router, the job dispatcher, the workers and schedulers, configuration and observability |
| `bookclerkd_core` | Shared daemon state, jobs, covers, the node session table and other code the feature crates share |
| `bookclerkd_auth` | Sign-in, sessions, OIDC, passkeys, TOTP, recovery, account mail and notification sends |
| `bookclerkd_works` | Works, the library pages, search, collections and Discover |
| `bookclerkd_media` | Playback, the player, samples, uploads, intake and chapters |
| `bookclerkd_node` | The node API and the relay ingress |
| `bookclerkd_link` | Library links, clerk links and branch and download requests |

For example,
`BOOKCLERK_LOG=bookclerk=info,warn,bookclerkd_link::library_link=debug`
shows the library link's debug events and keeps warnings from every other
target. A prefix matches every target that starts with it, so
`bookclerk=debug` still covers all of them.

> [!NOTE]
> These targets changed when the daemon was split into crates. A filter
> written for an older version names the module under `bookclerkd::`; put
> the crate from the table in its place. For example,
> `bookclerkd::library_link=debug` becomes
> `bookclerkd_link::library_link=debug`, and `bookclerkd::node_api=debug`
> becomes `bookclerkd_node::node_api=debug`.

### Trace ids

Every line written inside a unit of work carries the W3C trace id and
span id of that work, so you can pull one request's lines out of a busy
log. The ids follow OpenTelemetry's trace context, so a log tool that
understands it can group the lines without extra setup.

- **Where they appear.** JSON lines start with `"trace_id"` and
  `"span_id"`; text lines end with `trace_id=… span_id=…`; journald gets
  `F_trace_id` and `F_span_id`; report events carry `trace_id` and
  `span_id` fields.
- **Where a trace starts.** Each web request and each CLI command starts
  one. A CLI command's calls to the daemon send its trace along, so a
  command and the daemon work it caused share one trace id. In the
  daemon, each job run (`job`, with `job_id` and `job_kind`), each event
  delivery (`event.deliver`, with `delivery_id` and `event_id`), each pass
  of a background service such as the scheduler or the heartbeat
  (`service.pass`, with `service`) and process start-up
  (`process.start`, with `daemon.start` under it) start one too.
- **Work keeps the trace that queued it.** A job keeps the trace of the
  code that queued it, and an event keeps the trace of the code that
  published it; each delivery of the event takes the event's trace. So a
  job a request queued, and the jobs and deliveries that job causes in
  turn, share the request's trace id, and so do jobs a scheduler pass
  queued. A job queued outside any trace starts a fresh one when it runs.
  A job a branch runs for its library continues the library's trace for
  it on the branch. The library and search indexes handle deliveries in
  batches under the first delivery's trace; each other delivery in the
  batch writes its own lines (claimed, refused, failed, acknowledged) in
  its own trace, with the batch's trace id in `batch_trace_id`.
- **Webhooks.** A webhook request starts a fresh trace, and the stored
  request keeps it. When the plugin pulls the request, the host logs
  `handing a stored webhook request to its plugin` under the pull's
  trace, with the request's trace id in `linked_trace_id`.
- **Background services.** Each background service also has a
  `service` span over its whole life, so a line it writes between passes
  still has ids. The host's link to each running plugin (`plugin.vat`)
  and its socket broker (`plugin.sockets`) have a trace of their own, so
  a plugin ending or failing is still traced.
- **Plugin calls and their output.** Each call the host makes on a
  plugin runs in a `plugin.call` span (with `method`) under the caller's
  span, so it shares the caller's trace. The host work the plugin asks
  for during the call (a database statement, a fetch, an event it
  publishes) is in that span too. A plugin's stderr carries no request
  id, so the host files each line by timing: a line read while one call
  is in flight, or within 250 ms after the last call ended, goes under
  that call. A line read while several calls overlap (a database plugin
  answering statements side by side) stays in the process's own
  `plugin.output` trace (with `plugin` and `stream`) inside a
  `plugin.output.ambiguous` span whose `in_flight_trace_ids` lists the
  candidates; a line with no call nearby stays in `plugin.output`.
- **Database batches and media jobs.** Each batch the host sends to a
  database plugin runs in a `db.batch` span (with `binding`, `mode`,
  `statements` and `in_transaction`, never the SQL or a value), so its
  `sql_trace` event and the plugin call that runs it sit together. The
  span uses the `sql_trace` target, so it appears wherever that trace
  does and `sql_trace=off` drops both. A
  named library operation (a sign-in claim, an event dispatch) runs in a
  `db.operation` span named by its `op`. Each media job (packaging a
  book, a cover, a tag read, a player stream, a sample) runs in a
  `media.job` span (with `job`, and `bytes` where the input size is
  known), and the media worker's stderr lines for a packaging job or a
  player stream are filed under it. The long-lived cover and tag
  workers serve many jobs, so their stderr goes to a service trace of its
  own (`media.cover_worker.stderr`, `media.tag_worker.stderr`). Paths are left out, since they can name a book.
- **Store downloads.** Each book a store's plugin fetches runs in a
  `store.download` span (with `plugin` and `outcome`, and `bytes` and
  `format` once it finished) inside the plugin call. It ends with the
  last byte, before an archive is unpacked, and feeds the
  [download metrics](observability.md#store-downloads).
- **Following a request.** Every response from the daemon names its
  trace in a `traceparent` header (for example
  `00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01`; the second
  field is the trace id). Search the log for that id.
- **Continuing a caller's trace.** A request to a signed-in route that
  carries credentials (a bearer token, a clerk's key or a session cookie)
  and a valid `traceparent` continues the caller's trace; if the
  credentials turn out to be wrong, the request is refused. Any other
  request starts a fresh one, including every request to a public route
  such as a webhook or sign-in, whatever headers it sends. So an
  anonymous caller can't file requests under someone else's trace.
- **Routes that check their own credentials.** A branch's uploads, copy
  downloads and artifact fetches, and the Accounts pages, are public to
  the sign-in layers because their handlers check the caller themselves
  (an upload or copy grant, a signed artifact request, a patron's portal
  session). Their request starts a fresh trace; once the handler has
  admitted the caller, the rest of the request runs in an
  `http.authenticated` span that continues the caller's `traceparent`,
  records the request's own trace as `request_trace_id`, and the request
  logs the trace it hands over as `linked_trace_id`. A branch sends the
  `traceparent` of the job it is working on with each of these requests,
  so its upload of a book shows under the job on both installs.
- **No exporter.** Nothing is sent anywhere: the ids exist only to
  correlate lines. Each span costs about 2 µs in a release build.

### Database statement trace

The daemon logs every request a host or a plugin sends to the database
plugin, so the logs show what a slow page or job asked of the database.
It is on by default and stays on when you set `BOOKCLERK_LOG` or
`RUST_LOG`, unless that filter names the trace's target itself:

```sh
# Turn the trace off
BOOKCLERK_LOG=bookclerk=info,warn,sql_trace=off bookclerkd
```

The CLI logs it only with `-vv` or `-vvv`, or when `BOOKCLERK_LOG` asks
for `sql_trace=debug`.

Each request logs one `database request` event at DEBUG when it ends,
on the target `sql_trace`. In JSON logs the event carries the fields of
the span it ran in, such as the web request's route. It has:

| Field | Meaning |
| --- | --- |
| `statements`, `parameters` | How many statements and bound values the request carried |
| `rows`, `rows_affected`, `bytes` | How many rows came back or were written, and the size of the values returned |
| `elapsed_us` | Microseconds from sending the request to its reply, or to the moment the caller stopped waiting |
| `in_transaction` | Whether the request ran inside an open transaction |
| `outcome` | `ok` when a reply came back, `failed` when the request failed, `abandoned` when the caller stopped waiting first (a deadline, a cancelled job) |
| `sql` | The shapes of the request's statements, up to 400 characters |
| `error` | A failed request's error message, up to 400 characters; empty otherwise |

The trace is built to stay on:

- **It runs no statement.** It only observes a request that was being
  sent anyway, so it adds no reads and no writes.
- **It logs no bound value.** Bound values and returned cells are
  counted, never written. In a statement's shape every string, number,
  quoted or bracketed name and placeholder is replaced by `?` (a list of
  them by `?*3`) and comments are dropped, so only unquoted table names,
  column names and keywords remain. The request's operation id is left
  out, since its words are free text.
- **Errors are kept.** A failed request's message is logged in `error`.
  It is redacted whole before it is cut to 400 characters, and again,
  like every event, by [redaction](#redaction--privacy), so a registered
  secret never appears, not even in part; the message can still quote a
  value the statement was about, which is what makes it useful.
- **It is cheap.** Building and writing one event takes about 4 µs in a
  release build, against a database round trip that usually takes
  hundreds of microseconds.
- **Reports carry it.** The diagnostics ring buffer keeps `sql_trace`
  at DEBUG beside Bookclerk's own events, so a report shows the database
  requests that led up to it. A report is sent only when you turn
  sharing on, and uploads add their own redaction (emails masked, home
  paths removed). The triage model skips requests that succeeded and
  keeps failed and abandoned ones, so routine queries don't crowd out
  the events that matter.

Spawn stages and forwarded guest stderr are `bookclerk::spawn` tracing
events, so they follow that filter and stay inside the JSON daemon sink.

- A guest's or helper's stderr line is relayed at the level it names:
  a line whose first word (or second, after a timestamp) is `TRACE`,
  `DEBUG` or `INFO` keeps that level, with the prefix removed, and `WARN`
  or `ERROR` is relayed as WARN, so a guest can't raise an ERROR burst on
  the host. A line with no level word is relayed whole at INFO. Each line
  names its guest in `guest_ref`.
- Raw `bookclerk-spawn:` lines are written only when
  `BOOKCLERK_SPAWN_DIAG` is `1`, `true` or `stderr` (gateway CI sets
  this).
- Each spawn step is logged as its own text (`spawn begin plugin=…`).
  The process-wide stage ring numbers every step of every spawn, and
  only the raw `bookclerk-spawn: stage N:` lines carry that number.
- The process-wide stage ring and the per-session stderr tail are
  byte-capped. Plugin stderr isn't kept in the stage ring after the
  session exits.

### Units of work

Besides the ring, a report carries a `telemetry` section: totals of the
units of work the process finished in the 15 minutes before the report.
A unit of work is a web request, a job, an event delivery, a scheduled
pass or a plugin call, the same units the
[built-in metrics](observability.md#what-is-sent) count. The ring may
cover only seconds of a busy minute; this section covers the whole
window, so a slow report says which route, plugin method or job was slow
and since when.

- **Per minute**, one row per series: the kind of unit, how it ended
  (`ok`, `exception`, `canceled` or `exceededDeadline`), the plugin key,
  what ran and the HTTP status. What ran is `METHOD /route/{template}` for
  a web request, the method for a plugin call, the job kind for a job and
  the service for a scheduled pass. Each row has the number of units,
  their total and longest duration, and the median and 95th percentile,
  as the upper bound of the duration bucket they fall in (5 ms to
  5 min). A minute keeps at most 96 series; units past that are counted
  as `overflow`.
- **Failed units**: the last 30 that did not end `ok`, kept with the
  minute they ended in.
- **Slowest units**: the 20 slowest in the window.

Each failed or slow unit carries its trace id and span id, so the ring's
lines from the same trace can be found.

The section never holds a concrete path, a title, a user or an account,
only the dimensions listed above. A plugin installed from a local folder
is named by the folder's last part, not its path, and one from a local
registry index by its package name. Its strings are
redacted again when the report is built.

The section is at most 64 KiB; past that the oldest minutes are left out
first, then the oldest failed and the least slow units, and `trimmed`
says failed or slowest units were dropped. It is left out when no unit finished in the window.

It is recorded only while report sharing is on, whether or not
[observability](observability.md) is, at the cost of one short lock per
finished unit of work. Turning sharing off empties it, and units handed
over while it was off are never added. A report still being built when
sharing is turned off is not sent. A clock that steps back leaves
out units dated past it.

The collector keeps a report whose section is malformed, out of order,
has minutes closer than its interval, names a series twice in one minute,
has durations that contradict each other (a 95th percentile past the
longest unit), lists an `ok` unit as failed or is over 128 Ki
characters, without the section.

The dashboard shows the section on the report page. Triage and the MCP
server's `get_report` read a summary: the ten busiest series and the
newest failed and slowest units. The MCP server's injection screen reads
its kinds, outcomes, plugin and operation names before the events.

## Redaction & privacy

Reports are redacted before they leave the machine:

- Secrets are redacted by exact value, and an upload is aborted if a
  registered secret remains. The Worker applies its own heuristics too.
  Bookclerk knows the secrets in its configuration and environment, each
  sealed secret it stores or opens, codes, links and tokens it hands out
  (for a week, and a token for a week after each use) and what people type
  to sign in (while the attempt runs, and a minute after).
- A secret is also found percent-encoded, escaped as in JSON, in
  hexadecimal and in base64 (alone or inside a longer value), and a PEM key
  also line by line. Secrets shorter than 6 characters are not
  looked for: they would match ordinary words. For the same reason a
  database password that is such a word, or the same as the URL's user or
  database name, is redacted only inside a URL.
- `Authorization: Basic` values, and a user name and password in any URL,
  are redacted by shape, whether or not Bookclerk knows them. The exception
  is a web address like `https://name:1234/rest@host`, where `1234` is
  taken for a port and `/rest` for a path; such a password should be
  percent-encoded.
- Titles, paths, account ids and secrets are fully redacted. A field whose
  name looks like a secret's (`password`, `*_token`, `*_key` and similar)
  is redacted by name, except `plugin_key`, which is a public plugin
  identity.
- Emails are **partially** masked, not fully `[REDACTED]`:
  `address@sub.domain.tld` becomes `a*****s@***.d****n.tld`. The local
  part and the registrable domain label keep their first and last
  characters, middle subdomain labels become `***`, and the TLD is
  unchanged.

A report includes `os`, `arch`, the Linux or macOS distribution string,
and the rustc channel and release.

The collector keeps no client IP address, and no hash of one. To stop
floods, `/submit` and `/checkin` count requests per network with
Cloudflare's rate limiting, which counts by the minute (see
[Sender limits](#sender-limits)); the address never reaches storage, a
report or the logs. Each report
stores the uploader's `User-Agent` (at most 200 characters). Cloudflare
Workers Logs keep only the Worker's own log lines, such as status codes
and retry counts. Invocation logs and traces, which record each request's
URL and headers, are off in `wrangler.toml`.

> [!NOTE]
> The hosted demo's copies send reports with sharing on, so the project
> hears about the demo's bugs. They carry the same redaction, and every
> demo copy shares one node id (see
> [`tools/demo/README.md`](../../tools/demo/README.md)).

Reports are kept for 180 days (the website's privacy page says 6 months).
See [Retention](#retention) for how that is enforced.

## Share usage

Separately from reports, an install can tell the project that it exists,
so the project has a rough idea of how widely Bookclerk is used. This is
its own switch, apart from `share_reports`, and it is off until you turn
it on:

```toml
[diagnostics]
share_usage = true
```

Or from the command line:

```sh
bookclerk config set diagnostics.share_usage true
```

The first-install setup asks about it too, next to report sharing, and
the operator can change it under
**Settings → Problem reports**. A change from Settings applies without a restart: within
a minute of the switch turning on, the daemon loads (or makes) the
install ID and sends a check-in if one is due. A report sent before then
loads the ID itself. A report goes without one when the ID cannot be
loaded or made: the ID file cannot be read or written, or the report is
sent before the process knows its files directory (the CLI's earliest
start-up, for example).

With it on, the daemon and the desktop app send one check-in a week to
the collector's `/checkin` route. A check-in holds only:

- a random install ID, made the first time and kept in
  `$BOOKCLERK_FILES_DIR/install-id`;
- the Bookclerk version;
- the operating system and CPU architecture;
- whether it is the daemon or the desktop app.

The collector never stores the install ID. It keeps
`SHA-256(salt ‖ install ID)`, the **install key**, where the salt is 32
random bytes made for the current UTC month and deleted when the month
ends. So the project can count installs per week and per month, but cannot
follow one install from one month to the next. Check-in rows are deleted
after 35 days. Like reports, check-ins keep no IP address.

When usage sharing is on, reports carry the install ID too (from the
daemon, the desktop app and the `bookclerk` CLI alike), and the
collector swaps it for the same install key before the report is stored.
That lets the dashboard say how many installs a failure came from. With
usage sharing off, reports carry no install identity at all.

To start over with a new install ID:

```sh
bookclerk diagnostics reset-id
```

> [!NOTE]
> The hosted demo never checks in: its copies set `demo = true` in
> `[diagnostics]`, which turns check-ins off and marks their reports as
> demo reports, so the dashboard keeps them out of its install figures.

## Running the collector

The rest of this page is for the maintainers who run the collector
service.

```mermaid
flowchart TB
  Hosts["bookclerk / bookclerkd"] -- "POST /submit" --> Worker["Collector Worker<br/>(assigns report_id UUID)"]
  Hosts -- "POST /checkin (weekly, opt-in)" --> Worker
  Worker --> B2[("B2: diagnostics/&lt;version&gt;/&lt;report_id&gt;.json")]
  B2 --> Ingest["GitHub ingest"]
  Ingest -- "POST /triage" --> AI["Workers AI (no tools)"]
  AI --> Plan["validated plan"]
  Plan --> Issues["GitHub Issues"]
  Members["Organization members"] -- "GitHub sign-in" --> Dash["Member dashboard"]
  Dash --> Index[("D1 index of the B2 reports, issues and pull requests,<br/>synced from GitHub every 30 minutes")]
```

### GitHub Actions

| Workflow | Purpose |
| --- | --- |
| `diagnostics-collector-deploy` | Deploy the Worker on `diagnostics.<DOMAIN>`, or on workers.dev when `DOMAIN` is unset (and store that URL in `DIAGNOSTICS_COLLECTOR_BASE_URL`). Apply the dashboard D1 migrations, create `SEALED_REPORTS_KEY` when it is missing, upload the dashboard's App secrets when set, then check `/health` |
| `cflite-batch`, `osv-advisories` | Send their private output to `/ci/sealed/<kind>` as [sealed CI reports](#sealed-ci-reports), with `id-token: write` |
| `diagnostics-ingest` | Daily `/report` pull, `/triage` on Workers AI, issues from the validated plan, regression issues, and one summary comment per issue kept in place |
| `ci` | Release builds with `BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL` set to the collector URL |

Permissions are least privilege. The keys follow GitHub's parameterized
names (hyphenated in workflow YAML); see
[repository permissions](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens#repository-permissions).

| Workflow | Permissions |
| --- | --- |
| Deploy | `contents: read`. In workers.dev mode a second job stores the URL with an automation App token ("Variables: write") |
| Ingest | `contents: read`, `issues: write` |

The secrets are `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID`,
`DIAGNOSTICS_REPORT_API_KEY` and `DIAGNOSTICS_B2_*`. The member dashboard
also needs `DASHBOARD_APP_CLIENT_ID`, `DASHBOARD_APP_CLIENT_SECRET` and
`DASHBOARD_APP_PRIVATE_KEY` (GitHub's PKCS#1 key file as downloaded), from a
[GitHub App of its own](../../tools/diagnostics-collector/README.md#member-dashboard-setup).
The Worker answers the internet, so it never gets the automation App's key,
which can write to the repository.

> [!IMPORTANT]
> `REPORT_API_KEY` exists only as a Worker secret and the
> `DIAGNOSTICS_REPORT_API_KEY` Actions secret. Bookclerk builds carry only
> the collector URL, so a release can submit reports but never read or
> triage them.

### Retention

B2 enforces the 180-day retention with a lifecycle rule on the bucket. An
operator sets it once, because the Worker's B2 key can't change bucket
settings:

| Field | Value |
| --- | --- |
| File name prefix | `diagnostics/` |
| Days from uploading to hiding | `180` |
| Days from hiding to deleting | `1` |

To set it in the Backblaze web console:

1. Open **Buckets**, then the bucket.
2. Open **Lifecycle Settings** and choose **Use custom lifecycle rules**.
3. Add the rule above and save.

Or with the B2 command-line tool:

```sh
b2 bucket update --lifecycle-rule \
  '{"fileNamePrefix": "diagnostics/", "daysFromUploadingToHiding": 180, "daysFromHidingToDeleting": 1}' \
  <bucket-name>
```

[Sealed CI reports](#sealed-ci-reports) live under `sealed/`, which this
rule doesn't match. The collector's cron deletes them itself when their
time runs out.

"Days from hiding to deleting" also removes a replaced older version of a
file one day later, as the "Keep only the last version" preset does. To
keep that preset for the rest of the bucket, add a second rule with an
empty prefix, no hide days and `1` day from hiding to deleting.

B2 allows overlapping prefixes and applies, for each setting, the smallest
value any matching rule sets. So `diagnostics/` files still hide at 180
days (see Backblaze's
[lifecycle rules](https://www.backblaze.com/docs/cloud-storage-lifecycle-rules)).

> [!WARNING]
> Leave the catch-all rule's hide days empty. A number there would expire
> reports sooner too.

The dashboard's index row for a report stays after the report is deleted,
so counts and issue links keep working. It holds the version, platform,
trigger, level counts and [what tripped it](#what-tripped-a-report):
messages only with their numbers, IDs, paths, URLs and quoted text
replaced. When the sender deletes the report, the row keeps its title and
signature and drops the rest of that summary. Opening a deleted report
shows that it couldn't be loaded.

## Report IDs

Each `/submit` gets a UUID `report_id`. The B2 object is named
`diagnostics/<version>/<report_id>.json`.

### Access codes

When the dashboard database is configured, `/submit` also answers with an
`access_code`: 16 characters of Crockford's base32 alphabet (80 random
bits), shown in groups of four (`K7QM-3XRD-PW9T-H2CF`). Typed codes ignore
case, hyphens and spaces, and read `O` as `0` and `I` or `L` as `1`.

- The collector keeps only a SHA-256 hash of `<report_id>:<code>` in the
  `report_access` table, never the code, and never in the B2 object, so
  the ingest Action, triage and GitHub never see it. Hashes are compared
  in constant time.
- Codes have their own daily count in `index_days`, capped at
  `DASHBOARD_INDEX_DAILY_ROWS` like the index rows. A slot is reserved
  before the row is written, so overlapping uploads cannot pass the cap.
  Past it the report is stored without a code. The cron deletes rows
  older than 181 days, once a day.
- `POST /lookup` takes `{"report_id", "access_code"}` as JSON (what
  Bookclerk sends) or as a form (the page) in the body, never the URL. A
  wrong code and an unknown ID both get the same `404`.
- `POST /lookup/delete` deletes every B2 version of the object, then marks
  the report deleted in `report_access` and in the dashboard's index row.
  The index row, the issue links and the ledger stay. A form must tick the
  confirmation (`confirm=yes`).
- Attempts are limited to 10 a minute per report ID with the
  `LOOKUP_LIMIT` rate-limiting binding, so no IP address is involved.
- `GET /lookup` is the public form, with no script and the dashboard's
  security headers. The dashboard's sign-in page links to it, under the
  sign-in card, for a sender who lands there by mistake.

For deletion the Worker's B2 key needs `deleteFiles`, besides the
`listFiles` that `/report` already uses. Without it a delete answers `502`
and marks nothing, so the sender can try again.

Every diagnostics issue ends with the IDs it was filed with, in an HTML
comment GitHub doesn't render:

```text
<!-- bookclerk-diagnostics: report ids
<report_id>
-->
```

- The dashboard reads that block to link the reports to the issue.
- Operators can still copy an ID from the raw body to pull the full
  object from B2.
- People read the issue's summary comment instead (see
  [Summary comment](#summary-comment)). It shows what the issue tracks
  now, with dashboard links (for organization members only, by design).
  The filed list stays as it was filed, even after a member detaches or
  moves a report.

Issues filed before the block existed list their IDs under a visible
`### Report IDs` heading (`` - `<id>` · [dashboard](<url>) ``). The
dashboard reads that list only when a body has no block.

## Triage

`diagnostics-ingest` sends the sanitized batch to the collector's
`POST /triage` (with the same key as `/report`). The Worker asks a small
Workers AI model for an issue plan as JSON. The model is `TRIAGE_MODEL`,
by default `@cf/ibm-granite/granite-4.0-h-micro`, with a 131k-token
context.

Each report in the batch holds:

- its facts;
- [what tripped it](#what-tripped-a-report), as `tripped_by`: a sentence,
  the counted groups of events, and the report's other errors and warnings
  as context. The model is told to judge a report by what tripped it, never
  by an unrelated warning that is also in the log;
- up to 40 events: three examples of each group that tripped it (marked
  `tripped`), then three of each other group of errors and warnings, then
  the latest of the rest;
- a cut-down [units of work](#units-of-work) section: the ten series with
  the most summed time, the ten newest failed units and the five slowest.

The collector builds this entry. `GET /report` returns it with each report
as `triage_item`, and **Triage now** on a report page sends the same one.

The model has no tools, so a crafted report can at most shape that plan.
The workflow then validates the plan before anything is filed:

- at most five issues;
- fixed labels;
- only report IDs from the batch;
- bounded sizes;
- links removed, and mentions and issue references defanged.

An empty plan means the model decided nothing needs an issue, and files
nothing.

### The holding issue

Some reports go to one open **holding issue**,
`[diagnostics] untriaged reports`, instead:

- reports that don't fit in the batch's 120,000-byte limit;
- reports a non-empty plan leaves out of every issue;
- every report of a run whose reply held no valid plan, or that the
  budget or an outage kept from the model.

The run appends their IDs to the holding issue's report block
(`scripts/holding_issue.py` edits only that list), and comments once with
the reason. When the holding issue holds 500 IDs, or was filed with the
visible `### Report IDs` list instead, a new one is opened. So every
pulled report is tracked, and nothing is buried in a new issue per run.
Its summary comment, kept like every other issue's, is the list people
read.

### Attaching to open issues

When the dashboard database is bound, the collector puts the newest open
triaged issues (at most forty, number and title) in front of the batch.
The model may then answer with an `attach` list, instead of a new issue,
for a report that is the same failure as one of them.

The workflow validates that too:

- only issue numbers the collector offered (its answer's `open_issues`);
- only report UUIDs from the batch;
- each report under one issue;
- at most twenty issues;
- a report the model both attaches and files stays attached.

Nothing is written to the issue. The workflow sends the validated
attachments to the collector's `POST /issues/attach`. Its ledger records
each report under its issue as `triage` (an existing link, or a member's
exclusion for that pair, stands), and the next summary pass counts them on
the issue's comment.

Reports whose issue was closed or unknown by then, and every attached
report when the collector can't record them, go to the holding issue.
Without the dashboard, the model sees no open issues and plans new issues
only.

### Known failures skip the model

Ingest asks `/report` with `unfiled=1`. When the dashboard database is
bound, the collector checks each report against its
[report ledger](#report-ledger):

- **Already tracked.** It passes over reports some issue already tracks,
  and moves the cursor past them, so a re-pull from the start can't file
  them again.
- **Same failure as an open issue.** A report whose [signature](#what-tripped-a-report) an
  open, triaged issue already tracks, on the same `major.minor` version
  line, is linked to that issue (`source = signature`) and not returned.
  So a known failure grows its issue instead of reaching the model.
- **Same failure as a closed issue.** The report is compared with that
  issue's [fixed-in version](#fixed-in-version-and-regressions):
  - one that runs an older version on the same `major.minor` line is
    linked to the closed issue the same way, and not returned;
  - one that runs the fixed-in version or later is returned marked
    `regression_of`, with the closed issue, its fixed-in version, fix pull
    request and title (when several closed issues qualify, the one with
    the newest fix);
  - a closed issue on the same line with no fix recorded (closed as not a
    bug or won't fix, or an earlier regression issue a member closed)
    takes the report quietly instead, so a closed judgment isn't reopened
    by a new issue each time.
- **Same failure as an issue closed as a duplicate.** The issue it
  duplicates stands in for it in both rules above, and that one's own
  duplicate in turn. So the report joins the open issue where the work
  goes on. When the other issue lacks the `diagnostics` label or is the
  holding issue, the closed one keeps the report. See
  [Issue sync](#issue-sync) for how the collector learns
  which issue that is.

A `force_full` run turns the linking off and re-triages everything. The
pull log prints every count (`linked`, `regressions`).

### Regression issues

Ingest files the regressions without the model
(`scripts/regression_issue.py`):

- One `[diagnostics] Regression of #<n> in <major.minor>` issue per closed
  issue and version line, at most ten per run. The reports of further
  groups go to the holding issue.
- It is labeled `diagnostics,bug,regression`. Its body names the closed
  issue, the fix pull request and the fixed-in version as plain
  references, and lists the report IDs.
- Its first line is a marker naming the closed issue, which the dashboard
  reads so the issue shows as a regression of it.

The closed issue isn't reopened. While a regression issue is open, further
reports on its line join it through the signature link above. A report
from the same line that arrives before the issue exists is excluded from
the model's batch and from the holding issue.

### Summary comment

After the pull, every run (whether or not it pulled anything) keeps **one
comment per issue**, edited in place. Editing a comment notifies nobody.

1. The run asks `GET /issues/summaries` for the issues whose figures
   changed since their summary was last written (at most twenty issues
   per run).
2. It writes each comment (`scripts/update-summaries.sh` and the sans-IO
   renderer `scripts/summary_comment.py`), marked
   `<!-- bookclerk-diagnostics: summary -->` on its first line.
3. It echoes the summary's fingerprint to `POST /issues/summary` once the
   comment is written. The issue isn't handed out again until its figures
   change.

The comment shows:

- how many reports the issue tracks, and from how many installs. Only
  installs that [share usage](#share-usage) carry an install key, so when
  some of the reports carry none the count reads "at least N installs",
  and it is left out when none do. Install keys change every month, so an
  install that reported in two months counts twice;
- how they were linked: listed in the issue, matched by signature, added
  by triage, or attached by members;
- the first and last receipt;
- the versions and platforms seen (the top eight, the rest as "others");
- the newest ten reports, with dashboard links.

The figures come from the collector's ledger, with each report counted
under the issue that tracks it. So a member's attach or detach on the
dashboard reaches GitHub on the next run.

- The comment edited is the first one the workflow's own account wrote
  with the marker. A marker someone else posts is ignored.
- The report block in a triage or regression issue's body is never
  rewritten. Only the ingest run appends to the holding issue's block.
- Versions and platforms are untrusted report fields, and are validated or
  rewritten before they reach the comment. Report IDs link only to their
  own dashboard page.

### Triage budget

Spend is capped per UTC day by `TRIAGE_DAILY_NEURONS`. The default is
2,000, a fifth of the account's 10,000 free Workers AI neurons a day.
Values above 9,000 are clamped, so a typo can't reach paid usage. A call
costs at most a few hundred neurons.

1. Each call reserves its worst case (input bytes plus the 2,048-token
   output cap) in the `TRIAGE_BUDGET` KV namespace (one key per UTC day,
   expiring after eight days) before the model runs.
2. After the call it settles to the reported usage.
3. A call that would exceed the cap gets `429`, and ingest files one issue
   listing the report IDs instead.

The overview's **Triage budget** panel shows today's spend against the
cap and the total for the last 7 days. Triage runs once a day from the
ingest workflow and today's figure starts again at midnight UTC, so the
weekly total is what shows that it ran.

KV has no atomic increment, and its reads can be up to a minute stale. So
two calls close together (concurrent, or back-to-back runs such as a
scheduled run followed by a manual one) can each read an old total and
undercount. Each such lost update is one call's cost, far inside the gap
between the cap and the free allocation.

> [!NOTE]
> Wrangler creates the namespace on the first deploy (the binding has no
> id), so that deploy's Cloudflare API token needs Workers KV Storage
> edit. See
> [Cloudflare Worker deploys](../contributing/automation.md#cloudflare-worker-deploys).

## Member dashboard

With the automation GitHub App's credentials set, the collector serves a
dashboard for members of the repository owner's organization. `/` signs
in with GitHub, and these pages are member-only:

| Page | Shows |
| --- | --- |
| `/dash` | The overview: reports per day, the [triage queue](#triage-queue-and-mutes), active installs from [usage check-ins](#share-usage), top signatures, platforms and versions (with errors and warnings per report) |
| `/reports` | A filterable list of reports (version, platform, trigger, filed, triage state), with the slowest request in each and checkboxes to mark a page of them at once |
| `/reports/<report_id>` | One report, titled by [what tripped it](#what-tripped-a-report): its facts (route and slowest request when it has them, build commit, CPU and memory limits), triage state and mute, its [units of work](#units-of-work) and its event log |
| `/issues` | Diagnostics issues, their pull requests, the version each fix shipped in, and reports that keep arriving from that version on |
| `/issues/<number>` | One issue's reports, with the [corrections](#corrections) below, a **Copy branch command** button, and for owners the [close buttons](#closing-issues) |
| `/demo` | The [hosted demo's runs](#hosted-demo-runs): runs open now, and runs, hours of use, run length and startup time per day over 30, 90 or 365 days |
| `/visits` | [Visits by country and language](#visits-by-country-and-language) to the public sites, per day and in total, over 30, 90 or 365 days |
| `/sealed` | [Sealed CI reports](#sealed-ci-reports), for repository maintainers only: private output of the fuzzing and OSV advisory workflows by kind, each with its run, its deletion date and a download link |

The overview and the reports list show every report by default. A
**Source** switch narrows them to real installs or to the hosted demo, and
the choice is remembered between the two pages (in a `__Host-bc_source`
cookie holding only `all`, `installs` or `demo`). Demo reports carry a
**Demo** chip wherever they are listed.

A report page shows the app's version, build commit and Rust toolchain.
The index keeps the commit and toolchain, so they still show after the
sender deletes the stored copy.

The event log on a report page is built for reading a flood:

- level toggles, and crate toggles (the part of the target before `::`);
- runs of five or more debug and trace lines in a row from one crate fold
  into a line that names the crate and the count, and open on a click;
- a pause of more than 50 ms between two events is marked;
- **Jump to the first warning or error** links to it;
- **Copy shown** copies the lines on screen and **Copy all** every line,
  as plain text under a line naming the report; **Copy for issue** copies
  the report's facts and the shown lines as Markdown for a GitHub issue.

Links that leave the dashboard, such as issues and pull requests on
GitHub, open in a new tab without an opener or a referrer.

Without the credentials the routes stay off, and `/` answers like
`/health`.

> [!IMPORTANT]
> The deploy only uploads the credentials. Removing the Actions secrets
> later leaves the Worker's copies in place. To turn the dashboard off,
> delete the Worker secrets `GITHUB_APP_CLIENT_ID`,
> `GITHUB_APP_CLIENT_SECRET` and `GITHUB_APP_PRIVATE_KEY` (in the
> Cloudflare dashboard or with `wrangler secret delete`).

### Sign-in

1. The Worker sends the member to GitHub with a random state and a PKCE
   challenge, kept in a 10-minute `__Host-bc_oauth` cookie.
2. It trades the returned code for a user token, reads `GET /user`, and
   revokes that token at once.
3. It checks `GET /orgs/<owner>/memberships/<login>` with its own
   installation token. Only `state: active` passes, and organization
   owners get the owner tools.

When the repository belongs to a user instead of an organization, only
that user can sign in.

The page the member opened rides along as a `next` path in the same
cookie, so sign-in returns to it. That covers dashboard pages only:
`/dash`, `/reports`, `/issues` and `/reports/<id>`, with a filter query,
and `/sealed` and `/sealed/<id>`.

Coming back to a sign-in later doesn't strand the member:

- A callback that returns to a browser already signed in (the Back button,
  a restored tab, a reload) opens the dashboard, because its code is spent.
- A callback whose 10-minute cookie has gone says the link was used or
  took too long, with a **Sign in with GitHub again** button.
- A code exchange GitHub turns away for load (HTTP 429 or 503) is tried
  again up to four times within about 6 seconds. A `Retry-After` of up to
  4 seconds is waited out, and with none the waits are 1, 2, then 3
  seconds. A 429 with a longer `Retry-After` is retried after 0.3, 0.6,
  0.9 and 1.2 seconds instead, because GitHub blocks some requests from
  Cloudflare's shared addresses that way while others from the same Worker
  go through. A 503 with a longer `Retry-After` stops at once. A throttled
  request does not spend the code.
- If GitHub is still busy, the page says **GitHub is busy** and answers
  503. It keeps the sign-in cookie and, through a `Refresh` header, opens
  the same callback again after 15, 30, 45, 60 and 60 seconds (a
  `retry=<n>` query parameter counts these), with a **Try again now**
  button. After the fifth, it clears the cookie and offers **Sign in with
  GitHub again** instead. Any other refusal names the step and GitHub's
  OAuth error code or HTTP status.
- An open dashboard page that finds its session ended, when its live
  socket closes or a refresh is sent to sign-in, moves to the sign-in
  page with itself as `next`. A page that was hidden for more than 15
  minutes refreshes when it is shown again.

### Links from other sites

The session cookie is SameSite=Strict, so a browser leaves it off a
navigation that starts on another site, such as a report link in a GitHub
issue, chat or email.

A dashboard page opened that way by a click, without a session cookie,
answers with a tiny page that reloads the same address. A click is
`Sec-Fetch-Site: cross-site`, `Sec-Fetch-Mode: navigate`,
`Sec-Fetch-Dest: document` and `Sec-Fetch-User: ?1`. That reload is
same-site, so it carries the cookie when there is one, and otherwise lands
on the sign-in page with the address kept as `next`.

- The reload isn't user-activated, so it can never repeat.
- Only clicked top-level GET page loads get this. Another site's scripts
  and frames still get the sign-in page.
- Owner actions stay POSTs with a same-origin `Origin` check, and `/live`
  is never reloaded this way.

### What the Worker holds

The App can write to the repository, so every installation token the
Worker mints is narrowed in the request to `read` on `metadata`, `issues`,
`pull_requests`, `members` and `contents` (for the release list and
compare reads below), on this one repository. The App's installation must
grant each of them, or the token can't be minted and sign-in fails.

The writes the Worker can ask GitHub for are an issue's summary comment,
from the owner's **Update GitHub now** button, closing an issue, from the
owner's [close buttons](#closing-issues), and filing a new issue a member
confirms after [**Triage now**](#triage-now):

- For each such call it mints a separate token narrowed to `issues: write`
  and nothing else, and keeps no copy.
- It still can't write pull requests, code or workflows.
- If the installation doesn't grant Issues: write, the button says so. A
  summary comment is then left to the scheduled run.

The client secret and private key are Worker secrets only. Neither, nor
any user token, is logged, stored or sent to a browser.
`scripts/tests/test_ci_contract.py` keeps them out of Bookclerk builds and
other workflows.

The App needs, in its settings:

- the organization permission **Members: read**, accepted on its
  installation;
- the repository permission **Issues: write**, for the **Update GitHub
  now**, close and **Open issue** buttons. The App's token is separate from
  the ingest Action's `GITHUB_TOKEN`, so the Action's permission doesn't
  cover it;
- the callback URL `https://diagnostics.<DOMAIN>/auth/callback`, or the
  workers.dev URL.

### Sessions

A random 32-byte `__Host-bc_session` cookie (HttpOnly, Secure,
SameSite=Strict) names a row in D1. The row keeps the cookie only as its
SHA-256, with the member, their role and the session's times.

- Sessions end 8 hours after sign-in, so a member removed from the
  organization loses access within 8 hours.
- Sign-out deletes the row, and owners can sign everyone out, which also
  revokes every [connected agent](#mcp-server-for-agents).
- State-changing requests are POSTs that also need a same-origin `Origin`
  header. The dashboard sends `Referrer-Policy: no-referrer`, under which
  browsers send `Origin: null` on its own forms (such as **Sign out**), so
  `null` is accepted only with `Sec-Fetch-Site: same-origin`, which pages
  cannot set.
- Pages carry a strict Content-Security-Policy (only this origin's
  styles, script, fonts and images; no inline script or style),
  `no-store`, and `frame-ancestors 'none'`.
- Every answer from the collector, dashboard or not, is closed to other
  origins: `Cross-Origin-Resource-Policy: same-origin`,
  `Cross-Origin-Opener-Policy: same-origin`,
  `Cross-Origin-Embedder-Policy: require-corp` and `X-Frame-Options: DENY`,
  and never an `Access-Control-Allow-Origin`. No browser needs it: the
  daemon posts reports from its own process, and the Actions call the
  key-protected routes directly.
- Report and issue text is escaped everywhere.

### Data

`DASHBOARD_DB` is a D1 database, created on the first deploy, with its
schema in `tools/diagnostics-collector/migrations/`. It holds one index
row per report, written by `/submit` after the B2 upload: version,
platform, trigger, level counts, [what tripped it](#what-tripped-a-report)
with its signature, the route and slowest request when the report has
them, whether the hosted demo sent it, its install key when it has one,
and its triage state. Raw messages stay in B2. The report page downloads
that one object with the Worker's B2 credentials, never `REPORT_API_KEY`.

### What tripped a report

A report is named by the events its trigger counted, not by the first
problem in its log:

| Trigger | Named by |
| --- | --- |
| `slow_burst` | Its slow responses |
| `error_burst` | Its errors |
| `warn_burst` | Its warnings, without the slow responses |
| `crash` | The panic |
| `job_failed`, `cli_error` | The last error |
| Anything else, or a report without an event of that kind | The first error, or the first warning when there is none |

1. For a burst, only the events within 60 seconds of the last one of that
   kind count, since the log also holds older ones.
2. They are grouped by target, message (with numbers, IDs, paths, URLs and
   quoted text replaced) and HTTP route, when they name one (a `route`
   field, or the request span's `http.request.route`). A failed job's
   error and the source file of a panic count too, since their messages are
   the same for unrelated failures.
3. The most frequent group names the report. Among equally frequent ones,
   the one with the most summed latency does.

The hash of that group is the report's **signature**, so slow responses on
different routes group apart. The title says how much of the report it is,
for example "20 slow responses, mostly `/api/covers/{token}/{size}` (14, up
to 4.1 s)". The report page's **What tripped it** panel lists the five
largest groups (**First problem logged** when nothing tripped the report,
such as one sent by hand), and the largest groups of other errors and
warnings as **Also logged**. Lists, the triage queue, triage and the
[connected agents](#mcp-server-for-agents)' tools use the same summary.

Reports indexed under older rules (by their first error or warning) are
summarized again from their stored copies, five per scheduled run
(skipped when the issue sync had much to do), newest first. A report whose copy is gone keeps its old name. A link made before
that keeps tracking the signature the report had then, so an issue goes on
matching the failure it was filed for, and not whatever its reports are
called now, and its regression counts stay. A link a member makes by hand tracks the report's current
signature. A mute stays on the signature it was set for, so a report that
gets a new one is back in the queue unless it is marked or filed.

The collector budgets public submissions and queue maintenance against D1's
100,000 free row writes per UTC day. The default limits reserve capacity for
old reports even on a day the public endpoint fills its quota.

| Operation | Default maximum per UTC day | Maximum budgeted D1 row writes |
| --- | ---: | ---: |
| New uploads admitted to the queue (`INGEST_SUBMIT_DAILY_ROWS`) | 2,000 | 14,000 |
| Existing B2 objects admitted by reconciliation (`INGEST_REPAIR_DAILY_ROWS`) | 500 | 3,500 |
| Acknowledged queue entries | 2,500 | 10,000 |
| Expired queue receipts removed | 2,500 | 10,000 |
| Dashboard entries and sender access codes (`DASHBOARD_INDEX_DAILY_ROWS`) | 2,000 each | 16,002 |
| Usage check-ins (`CHECKIN_DAILY_ROWS`) | 5,000 | 20,000 |
| Visits (`VISIT_DAILY_LIMITS` in `visits.ts`) | 3,250 | 6,500 |

A queue admission budgets seven writes: the row, the unique object key,
three further indexes, SQLite's sequence and the quota ledger. Acknowledging
or removing an entry budgets four writes: the row, two indexes and the ledger.
Each of these two daily limits equals the sum of the upload and repair caps.
The dashboard budgets six writes per indexed report and two per access code,
plus the two daily counter indexes on first use. Each check-in budgets four, and each visit two.
These defaults total 80,002 writes. Raising either queue cap also raises the
acknowledgement and expiry limits. Recalculate the table when changing them.

The remainder covers the sweep's bucket-name checkpoint (at most 48 scheduled
updates a day), monthly install salts, sender deletions, expired check-ins and
access codes, and other dashboard activity including sign-ins, access logs,
mutes, triage and sync, and connected agents (an approval row, its last use at most every 5 minutes, a daily read counter per member, and each report's injection screen answer once). A catch-up after a missed maintenance run and manual
administrative activity can use more of that headroom. Check-ins live for 35
days; the cron also drops prior months' salts.

`/submit` checks the admission quota before it uploads the validated report
to B2. Once the quota is used up it returns 429 and stores nothing, so a
flood cannot fill the bucket. When the quota cannot be read it returns 503
and stores nothing either. Uploads that were under way together when the
last place was taken also return 429, without an access code or dashboard
index row, but their B2 objects stay available to the scheduled sweep. Failed queue writes return 503
and leave the same recovery path. Setting either queue cap to zero disables
that admission lane. With no D1 binding the collector keeps its B2-only
behavior. `/checkin` also returns 429 after its cap.

The hosted demo's runs take one row each (see
[Hosted demo runs](#hosted-demo-runs)), kept 400 days.

An owner's **Index older reports** button (also used once after the first
deploy) adds stored reports the index is missing, up to 40 per press.

The cron sync and the reindex stay within Workers Free's 50 D1 queries and
50 subrequests per invocation. Each issue page, pull request batch or
listing page is written in one or two batches that also save the cursor,
and work left over continues in the next run or press.

### Sender limits

The daily quotas are shared by every sender, so each network may only make
so many requests a minute; past that the answer is 429 and nothing is
stored:

| Route | Binding | Requests a minute per network |
| --- | --- | ---: |
| `/submit`, at most | `SUBMIT_LIMIT` | 5 |
| `/submit`, all day | `SUBMIT_STEADY_LIMIT` | 1 |
| `/checkin` | `CHECKIN_LIMIT` | 3 |

- A network is an IPv4 address or an IPv6 /48 (`client-network.ts`).
  Cloudflare's rate-limiting binding holds the count, by the minute; the
  collector never stores or logs the address.
- Reports come in short runs: a burst, then the job that failed. So a
  network may send up to five a minute until a quarter of the day's report
  quota is used, by anyone. After that each network gets one a minute.
- That leaves one network short of the whole quota: at most 500 + 1,440 of
  2,000 reports, and 4,320 of 5,000 check-ins. A test keeps it that way;
  lower the limits when lowering a quota. Many networks together still can
  use it up.
- Only a report that passes validation counts, so a refused body does not
  use up the sender's turn. An automatic report turned away is not queued:
  the next failure sends one again.
- Cloudflare counts per location and approximately, so a few more may pass.
- Without the bindings, or when one fails, only the daily quotas hold.

### Hosted demo runs

The [hosted demo](../../tools/demo/README.md) reports each visitor run to
the collector as it happens, over a service binding: a private
Worker-to-Worker link to the collector's `DemoRuns` entrypoint, which has
no public route.

1. When a run starts, the demo sends its start and hard stop.
2. When the visitor's copy first answers, it sends how long startup took.
3. When the run stops, it sends when and why (the visitor left, it sat
   idle, it reached its time limit, it failed, its machine stopped, the
   demo's sweep ended it, or the visitor started a new run in its place).

Each event names the run by a random run ID the demo makes for it,
separate from the visitor's session, and repeats the run's start and hard
stop, so any one event can create the row. No address, cookie or session
reaches the collector. A run whose stop never arrives is closed as
**missed** 15 minutes after its hard stop; it counts as a run but not
toward use or run length. A stop that arrives later replaces that. Runs
still open are the live use the `/demo` page shows, and an open `/demo`
page updates as each event arrives. The cron deletes runs
after 400 days.

Reporting never holds the demo up: without the binding nothing is sent,
and a refused event, a failure or an answer slower than two seconds is
logged and dropped. Events are parsed strictly
(`parseDemoRunEvent` in `demo-runs.ts`, fuzzed in `demo-runs.fuzz.test.ts`).

### Visits by country and language

To show which languages to translate first, the collector keeps daily
totals of visits to the public sites, by country and, separately, by
browser language (`visits.ts`, the `visits` table).

| Site | What counts as a visit |
| --- | --- |
| `website` | A browser arriving at `bookclerk.app` or its docs from outside the site |
| `demo` | A demo started |
| `sign-in` | The [sign-in relay](../adr/sign-in-relay.md)'s confirm screen opened |
| `reports` | The report lookup page (`/lookup`) opened from outside the collector |

- **Arrivals, not people.** Following a link within a site isn't another
  visit, but coming back later is. The Workers tell the two apart by the
  browser's own `Sec-Fetch-Site` header (`arrivals.ts`), so counting needs
  no cookie or identifier. Prefetches, crawlers that name themselves and
  clients that send no such headers aren't counted.
- **Totals only.** A visit adds one to that UTC day's row for its site and
  country, and one to the row for its site and language. No row pairs the
  two or holds a page, address, browser or time of day.
- **Language** is the first one in `Accept-Language`, reduced to the
  translation its reader would use: `de-AT` counts as `de`, Chinese as
  `zh-Hans` or `zh-Hant`, and Portuguese as `pt-BR` or `pt-PT`. A missing or
  unknown language counts as `und`, so no text a visitor chose is stored.
- **Country** is Cloudflare's `cf.country`: `XX` for unknown, `T1` for Tor.

The other Workers send each visit over a service binding to the `visit`
method of the collector's `DemoRuns` entrypoint, after the page has been
answered; it has no public route. A failure is logged without the visit and
dropped. Each site has a daily limit (2,000 for the website, 500 for the
demo, 500 for sign-ins and 250 for report lookups). Visits past it aren't
counted, and the `/visits` page says on how many days that happened. The
cron deletes totals after 400 days.

A new site or Worker that counts visits adds its name and limit to
`VISIT_DAILY_LIMITS`, a line to the budget table above and to the privacy
page ([HTML](../../tools/site/src/privacy.html) and
[Markdown](../../tools/site/src/privacy.md)).

### Report ledger

`report_issue` records which issue each report is linked to, and how
(`source`):

| `source` | Meaning |
| --- | --- |
| `filed` | Listed in the issue body. The sync replaces these rows from GitHub |
| `signature` | Linked at ingest (see [Known failures skip the model](#known-failures-skip-the-model)) |
| `triage` | The model attached it to an open issue (see [Attaching to open issues](#attaching-to-open-issues)) |
| `manual` | A member attached it on the dashboard |
| `excluded` | A member detached it from that issue. The sync, signature matching and triage leave the pair alone from then on |

Every count on the pages reads this ledger, and a report counts once,
under the issue that tracks it. A report two issues list is a conflict:
the older issue keeps it, the report page says so, and the list shows
"+1" after the issue chip.

### Corrections

Members fix the ledger from the dashboard. The pages are plain forms that
post to `/issues/link` from the same origin. Every change is written to
the access log under the member's login, and open pages refresh.

The issue page lists:

- the reports the issue body filed;
- the ones linked later (by signature, triage or a member, each saying how
  and by whom);
- the ones detached from it;
- suggestions: indexed reports that share a signature with the issue's
  reports and are linked to no issue.

The actions are:

- **Detach** writes `excluded` for the pair. A filed report stays detached
  when the sync next reads the body.
- **Attach** writes `manual`, replacing an earlier exclusion since the
  member now asks for it. It also excludes the report from every other
  issue linking it, so the member's choice wins over the oldest-issue
  rule above. The other issues' bodies still list the report, but their
  summary comments stop counting it, and **Attach again** there reverses
  it.
- **Move** is an attach to the other issue, which takes the report from
  every issue the same way, plus a detach from this one, in one batch.
- **Merge into** attaches every report linked to the issue to the chosen
  open issue, takes them all from every other issue, and detaches them all
  from the first. The member closes the emptied issue on GitHub as a
  duplicate; the Worker doesn't.
- **Dismiss** on a suggestion writes the exclusion, so ingest doesn't link
  it by signature later.

The report page offers **Detach** under each issue that lists it (how a
conflict is resolved), and an **Attach to issue** picker when none does.
The picker is an issue-number field with suggestions, empty until the
member picks: issues that track the report's signature come first.

### Triage queue and mutes

A report **needs triage** while no issue lists it, no member has marked
it, and its signature isn't muted. The overview counts these and lists
the newest; `/reports?triage=needs` is the whole queue.

- **Mark seen** and **Mark noise** take a report out of the queue (on its
  page, or for the checked reports of a list page). **Back to the queue**
  clears the mark. Marks post to `/reports/triage`.
- **Mute** on a report page mutes its signature, with a reason and an end:
  a number of days, or a version. A version mute ends when a report with
  that signature arrives from that version or a later one, since the
  failure is then back where it was meant to be fixed. Mutes post to
  `/signatures/mute`.
- A muted signature's reports leave the queue, and `GET /report?unfiled=1`
  passes over them as it does filed reports, so ingest files no issue for
  them.

Each mark and mute is written to the access log under the member's login,
and open pages refresh.

### Triage now

A report no issue lists yet has a **Triage now** button on its page, so a
member need not wait for the daily ingest run:

1. The button posts to `/reports/ai-triage`. The Worker reads the stored
   report and asks the triage model about it alone, on Workers AI and
   under the same daily budget as the ingest run, with the open issues it
   may join.
2. The page shows what the model proposes: a new issue with its title,
   labels and body, or the open issue the report belongs to. When the model
   judges the report noise, the page says so and nothing is proposed.
3. A member presses **Open issue** or **Attach to #N** (posting to
   `/reports/ai-triage/file`). The Worker files the issue with the App's
   Issues: write token and lists it under **Tracked by** at once, or
   attaches the report to the offered issue, as the ingest run would.

The model's reply is read as the ingest run's plan validator reads it,
since the issue is public: only this report, a prefixed one-line title,
a bounded body with no links, mentions, cross-references or raw HTML, and
the report block written by the Worker. Attachments go only to the issues
the model was offered.

- A proposal lasts an hour; after that, press **Triage now** again. Nothing
  is filed until a member confirms it.
- A report waits 10 minutes between presses, and the dashboard runs
  triage at most 20 times a day. Each press, filing and attachment is
  written to the access log.
- A report whose stored copy was deleted has no button, since triage has
  nothing to read.
- When the budget is spent, triage is not configured, or the model's answer
  can't be used, the page says so and the daily run still triages the
  report. Without Issues: write on the App's installation, **Open issue**
  says so and the proposal stays. See
  [What the Worker holds](#what-the-worker-holds).

### Closing issues

Owners get two buttons on an open issue's page, posting to
`/admin/close-issue`:

- **Close as not planned** closes the issue on GitHub with that reason.
- **Close as fixed in** takes a version, removes any other `fixed-in:`
  label (a reopened issue can carry an earlier one), adds the
  `fixed-in:<version>` label (which the sync reads as the issue's
  [fixed-in version](#fixed-in-version-and-regressions)), then closes the
  issue as completed.

The index marks the issue closed at once, and the next sync reads it back
from GitHub.

### Sending corrections to GitHub

None of this reaches GitHub directly. The issue page counts the ledger
rows written since the ingest Action last recorded the issue's summary
comment (`issues.summary_sent_at`), and the next run renders them into
that comment.

Owners get **Update GitHub now** next to that count, which writes that
comment at once:

1. The Worker renders the issue's summary with the same renderer as the
   run. `dashboard/summary.ts` is a port of `scripts/summary_comment.py`
   that the collector's tests hold to identical output.
2. It edits the bot comment carrying the summary marker in place, or posts
   it.
3. It records the fingerprint written, so the run doesn't write it again.

A refusal is shown on the page. A locked or deleted issue is recorded as
the run would record it; anything else is left for the scheduled run.

The two writers take turns per issue. A summary handed to the run isn't
written by the button until the run acknowledges it (or ten minutes
pass), and an issue a press holds is left out of the run's next hand-out.
So neither writes over the other's comment and then records the other's
figures.

### Issue sync

Every 30 minutes a cron syncs the issues:

1. It lists issues labeled `diagnostics` changed since the last run.
2. It reads the report IDs from each issue's hidden report block (or, for
   an issue filed before it, the `### Report IDs` list).
3. It asks GraphQL for the pull requests that close or reference each
   issue (the newest 50 cross-references).
4. In the same call it reads which issue one closed as a duplicate
   duplicates. That is GitHub's own duplicate link when there is one.
   Otherwise it is the issue named by "duplicate of #n" in the newest such
   comment by whoever closed it (among the last 20 comments; a comment
   that says it of two issues counts for neither).

A run covers up to 100 issues: changed issues first, then the rest in
turn, least recently checked first, so every issue is rechecked. An issue
that lost the `diagnostics` label is dropped, and a failed GraphQL call
keeps the links already stored.

Two other things run the same sync:

- an owner's **Sync issues from GitHub now** button, at once;
- the ingest Action, which calls `POST /issues/notify` with
  `REPORT_API_KEY` and `{"issue": <number>}` after filing each issue. The
  Worker re-reads that issue from GitHub and links it immediately,
  reading again for a few seconds if GitHub doesn't have the new issue
  yet. Only the number is taken from the caller, and a transferred issue
  isn't followed.

Each sign-in and report view is written to an access log, kept 90 days
and shown to owners. The overview also shows today's triage spend from
`TRIAGE_BUDGET`.

### Fixed-in version and regressions

For each closed issue with a merged pull request, the same sync records
the version the fix shipped in (`issue_fix`, one row per change; the
newest wins).

1. It reads the repository's whole release list, prereleases included,
   at most five pages of a hundred. A longer list is left to `fixed-in`
   labels, because releases are listed by creation time and one published
   late could hide past any shorter read.
2. It asks GitHub's compare API whether the oldest release published
   after the merge contains the pull request's merge commit, then the
   next two.
3. The first that does is the fixed-in version, with a leading `v`
   dropped. A prerelease counts.

Until one does, the fix is `unreleased`, and the next sync continues with
the releases after the last one compared. So a fix that only a later
release carries is found over a few runs, and a new release is checked as
soon as it exists.

- At most five issues are resolved per sync, so a backlog clears over a
  few runs. A GitHub failure leaves the rows as they were.
- A `fixed-in:<version>` label on the issue (such as `fixed-in:v0.4.2`:
  `MAJOR.MINOR.PATCH`, with an optional prerelease and build) sets the
  version by hand and stops the automatic lookup for that issue. The
  label's value wins over an earlier automatic row.
- A release row is final. A later pull request that references the issue
  doesn't move it.

A report is a **regression** when it shares a signature with an issue's
tracked reports and runs the fixed-in version or a later one. Versions
compare in semver order. A build suffix or distribution repack of the
fixed version counts as it, and a version that doesn't parse never does.

- The issues list counts regressions per issue, and the overview counts
  issues with any.
- The report page marks such a report "Regression" and names the fixed-in
  version.
- While a fix is unreleased, the count is instead the reports that arrived
  after the merge.
- Reports from versions older than the fix are expected, and not flagged.

Nothing reopens an issue automatically. A regression that reaches ingest
gets a new issue instead (see [Regression issues](#regression-issues)),
and the issues list marks that issue "regression of #n" with a link to the
closed one.

The installation token the Worker mints for these reads carries
`contents: read` in addition to the issue, pull request, member and
metadata reads. It still can't write.

### Sealed CI reports

The scheduled fuzzing and OSV advisory workflows produce output that must
stay private until a fix ships: crash inputs, stacks and reproducers, and
the advisory verdicts. Instead of public artifacts, the jobs send it to
the collector, and repository maintainers download it here
([ADR](../adr/sealed-ci-reports.md)).

| Kind | Sent by | Kept |
| --- | --- | --- |
| `fuzz-crashes` | `cflite-batch.yml` (batch job, and the triage job for its unfiled output) | Listed until the triage report of the same run is stored, deleted after 7 days |
| `fuzz-triage` | `cflite-batch.yml` (file job) | While a draft advisory it backs is open, then 14 days, 90 days at most |
| `osv-advisories-report` | `osv-advisories.yml` | The newest actionable report of a branch, 30 days at most |

Only reports a maintainer has to act on are kept
([ADR](../adr/sealed-report-lifetimes.md)). The job says whether its
report is one in an `X-Sealed-Meta` header; a report that isn't is
answered `200 {"kept": false}` and not stored.

1. A job runs `scripts/sealed_report.py upload`, which packs a folder into
   a gzip tar and posts it to `POST /ci/sealed/<kind>` with the job's
   GitHub Actions identity token (audience: the collector's origin).
2. The Worker checks the token's signature against GitHub's published keys
   and its claims: this repository, a workflow file at a `refs/heads/`
   branch, and the one workflow the kind allows. Anything else gets 401 or
   403.
3. It encrypts the report with AES-256-GCM under `SEALED_REPORTS_KEY`, the
   report ID bound in, stores it in B2 under `sealed/<kind>/<id>.bin` and
   adds a `sealed_reports` row in D1. It answers with the ID and the
   report's page, `/sealed/<id>`. A new OSV report then retires the
   branch's earlier ones: their expiry moves to now, and the next sweep
   deletes them. A triage report takes the crashes report of its run off
   the lists (unless its reproduce step failed or left crashes untried);
   that one stays readable
   to its run, for a re-run, until its own 7 days are up.
4. A later job of the same run can read it back with
   `GET /ci/sealed/<id>`; no other run or workflow can.

On the dashboard, `/sealed` lists the unexpired reports by kind, each with
its deletion date and, for fuzz triage, the advisories it backs; and
`/sealed/<id>` downloads one, decrypted. Both need a session, and on every request the
Worker asks GitHub for the member's role on the repository
(`GET /repos/<owner>/<repo>/collaborators/<login>/permission`). Only the
`admin` and `maintain` roles pass, so a maintainer who steps down loses
access at once. Every download is written to the access log, which links
it on the overview.

- **The key.** The deploy creates `SEALED_REPORTS_KEY`
  (`openssl rand -base64 32`, passed on stdin) the first time and never
  replaces it. It isn't kept anywhere else. Deleting it makes stored
  reports unreadable until they expire; the next deploy creates a new one.
- **Advisories.** Every 6 hours at most, the cron lists the repository's
  advisories with a token narrowed to `repository_advisories: read`, and
  matches their crash signature markers to each triage report. Once all
  of a report's advisories are closed or published, it is deleted 14 days
  after the last one; an advisory reopened before then gives it back its
  90 days.
- **Limits.** 32 MiB per report, and per kind a day: 30 crash reports,
  30 triage reports and 100 OSV reports, kept or not. A
  report must also unpack to at most 32 MiB and hold at most 1,000 files,
  so agents can read it ([MCP server for agents](#mcp-server-for-agents));
  `scripts/sealed_report.py` checks before it uploads.
- **Off.** Without `SEALED_REPORTS_KEY` or `DASHBOARD_DB` the CI routes
  answer 503, and the workflow step that sends a report fails.

### MCP server for agents

Members can connect a coding agent to the collector, so it reads reports
and their issue links itself, and maintainers can let it read sealed CI
reports too ([ADR](../adr/diagnostics-mcp.md)). The server is read only.

To connect an agent:

1. Add `https://diagnostics.<DOMAIN>/mcp` to the agent as a remote MCP
   server (HTTP transport). The agent must support OAuth sign-in with a
   Client ID Metadata Document; the collector offers no other
   registration.
2. The agent opens the browser at the collector. Sign in with GitHub if
   you aren't already.
3. The consent page names the agent's domain and the host the browser
   returns to. Maintainers also see a box for sealed CI reports, never
   ticked in advance; tick it only to share them, because the agent and
   its model provider receive what it reads. Press **Allow**.

Access tokens last an hour and the agent refreshes them. Each refresh
keeps the connection for another 90 days, so it ends after 90 days
without use, when you revoke it on **Connected agents** (`/agents`),
when an owner signs everyone out, or within 5 minutes of leaving the
organization. A revoke or a sign-out stops the agent on its next request,
even with a token that hasn't expired. A connection still being approved
when an owner signs everyone out is refused rather than completed.

| Tool | Scope | Reads |
| --- | --- | --- |
| `list_reports` | `reports:read` | Reports newest first, each with its title, with the Reports page's filters |
| `get_report` | `reports:read` | One report's index facts, issue links, [what tripped it](#what-tripped-a-report), a summary of its [units of work](#units-of-work) (the same one triage reads) and a page of its events |
| `get_report_links` | `reports:read` | A report's issues and pull requests, and reports with the same signature |
| `list_issue_reports` | `reports:read` | The reports an issue tracks |
| `list_sealed` | `sealed:read` | Unexpired sealed CI reports |
| `list_sealed_files` | `sealed:read` | The files in one sealed archive, each with an index, size and SHA-256 |
| `get_sealed_file` | `sealed:read` | 32 KiB of one file per call: sanitized text (`preview`, the default) or the original bytes as base64 (`exact`) |

Every answer has two parts. `collector` holds what the Worker produced
itself. `submitted` holds text copied from reports, GitHub or CI output,
with a `provenance` line saying so; control and invisible characters are
removed from it and links outside this site and the repository are
defanged (`hxxps://`).

The first time an agent reads a report, a small Workers AI model screens
the first 6,000 characters of its text for instructions aimed at an AI
agent. When it finds some, the report carries
`collector.injection_warning`, with the characters screened and the
characters the report holds. A report without the warning was not shown
to be safe, and the screen never hides one.

To copy a file out of a sealed report exactly, ask `get_sealed_file` for
`mode: "exact"` and follow `next_offset` from 0: the pages joined are the
file, and their SHA-256 matches `collector.sha256`. Preview text is
cleaned for reading (CR becomes LF, Unicode is normalized), so it is not
the file's bytes; its offsets still count the original bytes.

> [!WARNING]
> Report text is written by anyone who can reach `/submit`. Connect only
> agents you trust to treat it as data, and read sealed reports in a
> session that can't push. Whatever the agent reads goes to its model
> provider.

- **Limits.** 60 calls a minute per member (`MCP_LIMIT`) and
  `MCP_DAILY_READS` report and archive reads a day (2,000 by default).
  Requests are at most 64 KiB, and replies at most 256 KiB, counted on
  the bytes sent: `get_report` returns fewer events to fit, and leaves out
  an event too large on its own (`collector.oversized_event`).
- **Sealed archives.** The collector indexes each sealed upload once, into
  encrypted chunks it reads a window at a time with ranged downloads; a
  storage answer that ignores the range is refused unread. It refuses
  archives that
  unpack past 32 MiB or hold more than 1,000 files, and the upload script
  checks the same limits first. An archive it can't parse is kept for
  download from the dashboard only.
- **Audit.** Approvals, revocations, report reads and sealed file reads
  are written to the access log with the agent's domain.
- **Storage.** Grants and hashed tokens live in the `OAUTH_KV` namespace,
  which the deploy creates; the cron purges expired ones. Approvals are
  rows in `DASHBOARD_DB`, which every request checks; the cron also
  removes revoked grants from KV, retrying until each is removed or
  confirmed gone. The
  `global_fetch_strictly_public` compatibility flag keeps client metadata
  fetches to public hosts.
- **Off.** Without `OAUTH_KV`, the dashboard's GitHub App secrets or
  `DASHBOARD_DB`, the MCP paths answer 404.

### Live updates

Open pages update on their own, without polling.

1. Each page opens a WebSocket to `/live` (same origin, and a live session
   required). It is held by one SQLite-backed Durable Object, `LiveHub`
   (binding `LIVE`, created by the deploy's `[[migrations]]` entry),
   through the hibernation API, so idle pages cost nothing.
2. When `/submit` indexes a report, `/issues/notify` links an issue, or a
   sync or reindex stores something, the demo reports a run event, or the
   cron closes a missed run, the Worker tells the hub. Syncs push only when
   the stored issues, links or pull requests actually changed.
3. The hub sends each page the bare text `changed`. The push carries no
   data, and the hub never reads what pages send.
4. The page fetches its own URL once with its session cookie, and swaps in
   the elements marked `data-live`. It fetches at most once every 3
   seconds, and not while the tab is hidden.

A page that connects within 15 seconds of a change refreshes once,
covering a change made between its own reads and its connect.

- A live refresh of a report page skips the stored report. It skips the
  access-log entry only when that member's view of the report is already
  logged in the last 8 hours.
- Sockets close at the first push after the session they were opened
  under expires, and at once when an owner signs everyone out. A page
  whose refresh is sent to sign-in closes its own. The hub keeps at most
  200.
- Without the `LIVE` binding, pages simply stay as loaded.

A Durable Object request is counted for each change. That stays well
inside Workers Free's daily allowance, because indexing is capped (above).

## Ingest cursor

With D1 bound, the collector records each accepted submission's B2 file ID
and object name in its ingest queue before returning 201. The daily run pulls
up to ten batches of 25, downloading by file ID. Each batch is acknowledged
only after filing succeeds. A retry picks up unacknowledged admissions in
insertion order, including reports recovered with older upload timestamps.
The run logs rows examined, reports delivered and oldest pending age.

The half-hourly cron reconciles one page of 100 bucket names. If only part of
a page fits today's repair quota, it keeps the current cursor and skips
already recorded objects on the next attempt. It checkpoints the next bucket
name once every eligible object on the page is accounted for. This recovers
pre-upgrade reports beyond the legacy cursor and uploads interrupted before queue admission. Receipts prevent
repeat admissions and expire with the 180-day report retention after
acknowledgement. A pull shrinks to the number of entries the day can still
acknowledge. If pending work remains with no allowance, the pull returns 429
before downloading B2 files. When overlapping drains consume that allowance,
an acknowledgement returns 429 and leaves the whole batch pending. Sender
deletion removes a queued report from pending work.

Manual pulls with `since`/`after` or `cursor=stored` retain timestamp
pagination. A `force_full` run uses that path from epoch. Apply the D1
migrations and deploy the collector before running the updated ingest workflow.

## Version filter on ingest

`GET /report` resolves the latest **stable** GitHub release
(`releases/latest`) and downloads only matching objects:

| Match | Example (baseline `1.2.3`) |
| --- | --- |
| Equal | `1.2.3` |
| Newer | `1.2.4`, `2.0.0-rc.1` |
| Packaging derivative | `1.2.3+nix`, `1.2.3-1ubuntu2` |

- With **no GitHub releases** yet, every version is eligible. That is the
  current state of this repository.
- Same-version prereleases such as `1.2.3-rc.1` are excluded once `1.2.3`
  is stable.

The daily ingest workflow resolves that release itself with its job token,
and passes it as `?baseline_version=` (empty when there is no release). So
the Worker doesn't call GitHub on that path.

> [!NOTE]
> Unauthenticated GitHub API calls from Cloudflare's shared egress
> addresses are rate-limited and fail with `403`.

When a call to B2 or GitHub fails, the Worker answers `502` with
`{"error": "upstream failed"}` and logs the failing stage.

- Callers that send the report key (ingest) also get a `detail` naming the
  stage, the HTTP status and B2's short error code, for example
  `b2 list failed: HTTP 401: unauthorized`. It never includes credentials
  or response bodies.
- `/submit` callers get no detail.

## Next steps

- [ADR: Logging and tracing](../adr/observability.md): why logs and
  reports are set separately.
- [Security checklist](security.md): redaction and the other defaults.
- [Running Bookclerk](operations.md#logging): where the daemon's logs go.
