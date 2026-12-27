# ADR: Observability destinations

- **Status:** Accepted (decisions made with the maintainer on 2026-12-08);
  implemented, with store downloads as built-in metrics instead of a
  first-party `downloads` dataset (decided 2026-12-22; see
  [Status of the work](#status-of-the-work))
- **Date:** 2026-12-08
- **Related:** [Logging and tracing](observability.md),
  [Observability](../server/observability.md),
  [Diagnostics](../server/diagnostics.md),
  [Plugin capabilities v3](plugin-capabilities-v3.md),
  [Event delivery model](event-delivery-model.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

The [logging and tracing ADR](observability.md) made the host trace
everything and show each output (stderr, the OS facility, the diagnostics
ring) its own level. Operators also want those logs, traces and metrics
in the observability platform they already use: Grafana, Datadog,
Honeycomb, New Relic, a self-hosted collector, and many more.

Most platforms take OpenTelemetry's OTLP over HTTP, but each has its own
host, paths, auth header and limits, and a few (CloudWatch, Google Cloud,
Azure Monitor, syslog, GELF) speak something else. Code per platform in
the host would grow without end and ship credentials handling for
services most installs never use. Bookclerk's model for reaching the
outside world is a jailed plugin with declared grants, in the manner of
Cloudflare Workers, so this follows the shape of Workers Observability:
logs and traces are separate signals, an `observability` block in the
Wrangler file says what is recorded, and named destinations receive it.

## Decision

1. **Three signals, one settings document.** The library has one
   `core.observability` document in the database, shaped like the
   `observability` block of a Wrangler file: `enabled`,
   `head_sampling_rate`, then `logs`, `traces` and `metrics`, each with
   its own switch, rate (logs and traces only) and list of destinations.
   Logs keep Cloudflare's `invocation_logs`: each finished unit of work (a
   web request, a job, an event delivery, a scheduled pass, a plugin call)
   writes one log with its outcome and duration. Metrics have an
   `interval` and the `built_in` switch. There is no TOML table and no
   environment variable for it.
2. **Destinations are plugins.** A destination is a named instance of a
   plugin that exports the `observabilityDestination` entrypoint and
   declares an `[observability]` table: the signals it carries, the
   encoding it wants (`otlp-json` or `otlp-protobuf`, or `records` for
   a logs-only platform that does not speak OTLP), its metrics
   temporality, its kind of histogram and its batch limits. The entrypoint has one handler per
   signal, `logs(batch)`, `traces(batch)` and `metrics(batch)`, and each
   answers `ok`, `partial` (some records refused, never retried), `retry`
   (with an optional wait) or `failed`. The word "exporter" is not used:
   a destination is the plugin, the platform is where it sends.
3. **The host taps, redacts, samples, batches and encodes; the plugin
   only sends.** The tap sits after redaction, beside stderr and the
   diagnostics ring. Head sampling is decided once per trace at its root,
   so a kept unit of work keeps all its logs. Each destination and signal
   has its own lane with an 8 MiB in-memory buffer that drops its oldest
   records when full; nothing is written to the database and there is no
   backlog. The host owns retries (at most five sends, records at most 15
   minutes old) and holds batches for a sleeping plugin up to 60 seconds,
   so a destination sleeps like every other idle plugin.
4. **Redaction per destination.** `secrets` (the default) removes
   registered secrets, secret-looking fields and email addresses and keeps
   titles and paths, as stderr does. `reports` also hides titles, paths and
   account ids, as diagnostics reports do. `host.name` is off unless asked
   for.
5. **Grants.** Each carried signal is a grant (`observability:logs`,
   `observability:traces`, `observability:metrics`) shown in the consent
   summary. A destination does only this one job: no events, queues, jobs,
   crons, webhooks, sockets, notifications or model calls, and a database
   binding only with no network grant, so what it keeps cannot leave the
   machine through it.
6. **One OTLP plugin with presets, plus a custom option.** The
   first-party `otlp` plugin knows the OTLP/HTTP platforms as data
   (paths, auth header, public host) and takes a **custom** endpoint, a
   path per signal and extra headers for any receiver not in the list.
   Platforms that are not OTLP get their own plugins: `cloudwatch`,
   `google-cloud`, `azure-monitor`, `loki` (native push), `splunk-hec`,
   `syslog` and `gelf`. No gRPC: workerd's `fetch` has no trailers.
7. **Built-in metrics** use OpenTelemetry semantic-convention names and
   carry no personal data in their dimensions: `bookclerk.invocations`,
   `bookclerk.invocation.duration`, `http.server.request.duration`,
   `bookclerk.job.duration` and `bookclerk.observability.dropped`.
   Cloudflare has no metrics export, so this signal is an adaptation:
   Workers "Metrics and analytics" for the built-in set, and the Workers
   Analytics Engine call shape, under the Bookclerk name
   `[[metrics.datasets]]` (grant `metrics:<BINDING>`, settings key
   `datasets`), for plugins' custom metrics.
8. **A local store.** A first-party native `store` plugin keeps a hot
   window in memory and pages Parquet files to a configured storage
   destination through an R2-shaped `[[buckets]]` binding, with hourly
   manifests in its plugin database, retention of 7 days for logs and
   traces and 3 months for metrics, and a query engine (DataFusion) behind
   an Observability page and `bookclerk observability query`. A query also
   asks each live store replica's hot window and answers partly when one
   misses the deadline. A local ClickHouse was rejected for its 2 to 4 GB
   memory floor, plain tables in the plugin database for their size.
9. **Tail consumers** (`tail(events)`, Cloudflare's `TailItem` shape)
   come last, in this plan.
10. **Naming.** Inside the observability settings and docs the word is
    "destination"; elsewhere it is "observability destination", so it is
    never confused with a storage destination.

## Consequences

- A new platform is a plugin, or a preset in the `otlp` plugin, never host
  code. A receiver nobody has listed works through the custom preset.
- The host carries the OTLP encoders and the batching rules once; plugins
  stay small and the same SDK helpers (`otlpOutcome` and friends in the
  Rust, TypeScript and Python SDKs) turn an HTTP answer into an outcome.
- Destination replies are untrusted input: the host decodes them through
  one sans-IO function with its own fuzz target (`observability_reply`).
- A plugin's batches are encoded in the one encoding its manifest
  declares. The `otlp` plugin declares protobuf, so the per-destination
  JSON or protobuf choice in the design waits for a per-instance encoding
  setting.
- Losing records is accepted: a full buffer, a refused batch or a crash
  loses what was in memory, and `bookclerk.observability.dropped` counts
  it. Durable history is the local store's job.

## Status of the work

The plan lands in six pull requests:

1. Settings, the three signals, invocation logs, built-in metrics, the
   entrypoint and `[observability]` table in the ABI and all three SDKs,
   the reply fuzz target, and the `otlp` plugin with presets and custom.
   **Done.**
2. The local store and the Settings and Observability pages (the
   `records` encoding, planned here, landed with step 5). The bucket binding and the
   single-node store, with its query routes and CLI, are **done**. The
   store keeps no manifest table: each file's key carries its table, hour
   and time range, so a query lists only the days it reads. Asking other
   nodes' hot windows (their rows over the node links when they fit
   the asker's share for each replica, 256 KiB split between them with
   the keys they list counted in, else they page out and the asker reads
   the files, or names the node partial when they are too much for the
   query; a failed page-out answers `unavailable` and the node is
   named partial),
   metric rollups, merged files, size caps and a local file cache are
   **done**: a merged or rolled-up file names its level in its key and
   replaces its writer's older files of the hour, so there is still no
   manifest table. The Settings and Observability pages are **done**.
3. Custom metrics (`[[metrics.datasets]]`). The binding in the ABI and
   all three SDKs, its consent grant, host sampling per index, and the
   aggregation into OTLP metrics with a cap on attribute sets are
   **done**. Raw points in the local store are **done**: they travel as
   a fourth signal, `data_points` (OTLP log records named
   `bookclerk.data_point`, sent only to stores), and the store keeps them
   in one `data_points` table that a query can also read per dataset by
   the dataset's name, as Analytics Engine does. A `downloads` dataset
   from the first-party storefronts was replaced: most storefronts hand
   the transfer to the host, so they never see a download finish. The
   host records it instead, for every storefront, as the built-in
   metrics `bookclerk.download.duration` and `bookclerk.download.size`
   by plugin and format. **Done.** The plugin ABI is unchanged.
4. Cloud plugins: `cloudwatch`, `google_cloud`, `azure_monitor`.
   **Done.** Access tokens stay in the isolate's memory only.
5. Other plugins: `loki`, `splunk_hec`, `syslog`, `gelf`. **Done.** They
   take the `records` encoding: one JSON document of the batch's log
   records (resource, then each record's times, severity, body,
   attributes, trace and span IDs and scope), sized as OTLP JSON, which
   the SDKs' record helpers turn into Loki pushes, HEC events, RFC 5424
   messages and GELF messages alike in all three languages. `records`
   carries logs only; spans and metrics stay OTLP-only. `syslog` and
   `gelf` over TCP use the SDK's `connect()`, and every server comes
   from a network setting the operator approves rather than a wide
   grant.
6. Tail consumers. **Done.** A tail consumer is an observability
   destination that carries a fifth signal, `tail`, through a `tail`
   handler on the same entrypoint, rather than a `tail(events)` handler
   on the default export: it gets the destinations' consent
   (`observability:tail`), isolation, sleeping, batching and retries
   without a second delivery path. The settings name consumers as
   Wrangler does (`tail_consumers = [{ service }]`). Each item is one
   finished unit of work in Cloudflare's `TailItem` shape (`scriptName`,
   `event`, `eventTimestamp`, `outcome`, `logs`, `exceptions`), and a
   batch is a JSON array of them. The host groups tapped lines by span:
   a unit of work takes its own span's lines and those of the spans that
   ended inside it, unless a nested unit of work took them, holding at
   most 8 MiB for 15 minutes. Tail sees every unit of work, so head
   sampling does not apply.

Not in the first step: gauges, plugin CPU and memory metrics, and
database client durations.
