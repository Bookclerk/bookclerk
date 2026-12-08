# Observability

Bookclerk can send its own logs, traces and metrics to the observability
platform you already use: Grafana Cloud, Datadog, Honeycomb, New Relic, a
self-hosted OpenTelemetry collector and many more. The words follow
Cloudflare Workers Observability: logs and traces are separate signals,
and each goes to the **destinations** you name.

A destination is an instance of a plugin that exports the
`observabilityDestination` entrypoint. The first-party `otlp` plugin
covers every platform that takes OTLP over HTTP, through a preset per
platform or a custom endpoint. Nothing is sent anywhere until you turn
observability on and name a destination.

> [!NOTE]
> Elsewhere in Bookclerk a "destination" is where books are stored. On
> this page it always means an observability destination.

## What is sent

- **Logs**: the host's log lines at the level you choose, plus one
  **invocation log** for each finished unit of work (a web request, a
  job, an event delivery, a scheduled pass or a plugin call) with its
  outcome and duration. A plugin call's outcome is `exception` when the
  plugin answered with an error, `exceededDeadline` when its deadline
  passed and `canceled` when it was called off. An event delivery's
  outcome is `exception` when the handler failed, rejected or
  dead-lettered it, and `canceled` when it was called off or released
  unrun.
- **Traces**: the spans of the host's units of work, with the same trace
  ids that log lines and diagnostics reports carry.
- **Metrics**: built-in metrics, collected every `interval` seconds.

| Metric | Kind | Dimensions |
| --- | --- | --- |
| `bookclerk.invocations` | Counter | `kind`, `outcome`, `bookclerk.plugin`, and `method` for plugin calls |
| `bookclerk.invocation.duration` | Histogram, seconds | Same as `bookclerk.invocations` |
| `http.server.request.duration` | Histogram, seconds | `http.request.method`, `http.route`, `http.response.status_code` |
| `bookclerk.job.duration` | Histogram, seconds | `kind` (the job kind), `outcome` |
| `bookclerk.observability.dropped` | Counter | `destination`, `signal` |

Metric dimensions never carry personal data: no titles, paths, user ids
or account ids.

Everything is redacted before it leaves the host, the same way stderr is.
Each destination chooses how much (see [Redaction](#redaction)).

## Set up a destination

1. Install and deploy the `otlp` plugin (see
   [Managing plugins](plugins.md)). Its default instance is the
   destination named `otlp`; create more instances with
   `bookclerk plugins instances create otlp --name <name>` to send to
   several platforms. Give each instance its own name: settings that
   route to a name two instances share are refused, and a node running
   both sends that name nothing.
2. Choose a preset and give it the token from your platform. The token
   is read from stdin, never from the command line:

   ```sh
   bookclerk plugins config set otlp preset grafana-cloud
   bookclerk plugins config set otlp endpoint https://otlp-gateway-prod-eu-west-2.grafana.net/otlp
   bookclerk plugins config set otlp instance_id 123456
   bookclerk plugins config set otlp token --secret
   ```

3. Approve the plugin's network grant (`bookclerk plugins approve otlp`).
   The plugin asks for any public host, because the endpoint is a
   setting; it only ever posts to the URL its settings build.
4. Turn observability on and route signals to the destination:

   ```sh
   bookclerk observability set enabled true
   bookclerk observability set logs.destinations otlp
   bookclerk observability set traces.enabled true
   bookclerk observability set traces.destinations otlp
   bookclerk observability set metrics.destinations otlp
   ```

Each node sends its own signals through the destinations deployed on it,
and picks up a settings change without a restart.

> [!NOTE]
> A receiver on your own network (a collector on `127.0.0.1` or a LAN
> address) is a private address, which plugins are denied by default.
> Add the host and its address range to the plugin's grant in Settings
> (see [What the operator may change](../plugins/capabilities.md#what-the-operator-may-change)).

## The `otlp` plugin

| Setting | Meaning |
| --- | --- |
| `preset` | The platform, or `custom` (the default) |
| `endpoint` | Base URL. Presets with one public host fill it in; others need yours |
| `token` | Secret. Sent the way the preset says |
| `instance_id` | Account or instance id, for presets that sign in with Basic auth (Grafana Cloud) |
| `dataset` | Dataset, for presets that route by a header (Axiom, Honeycomb) |
| `headers` | Secret. Extra headers, one `Name: value` per line |
| `logs_path`, `traces_path`, `metrics_path` | Override the path for one signal |
| `gzip` | Compress each request (default on) |

The host encodes each batch as an OTLP protobuf export request. The
plugin compresses it and makes one `POST`, never following a redirect.
`408`, `429`, `502`, `503`, `504` and network failures are sent again
after `Retry-After` or the host's backoff; a partial success is never
sent again; any other answer fails the batch.

### Presets

| Preset | Platform | Host | Signals | Token header |
| --- | --- | --- | --- | --- |
| `custom` | Any OTLP/HTTP receiver | Yours | All | `Authorization: Bearer`, plus `headers` |
| `axiom` | Axiom | `api.axiom.co` | All | `Authorization: Bearer`; `dataset` in `x-axiom-dataset` |
| `better-stack` | Better Stack | Yours | All | `Authorization: Bearer` |
| `coralogix` | Coralogix | Yours | All | `Authorization: Bearer` |
| `datadog` | Datadog | `otlp.datadoghq.com` (other sites: set `endpoint`) | All | `dd-api-key` |
| `dynatrace` | Dynatrace | Yours | All | `Authorization: Api-Token` |
| `elastic` | Elastic | Yours | All | `Authorization: ApiKey` |
| `grafana-cloud` | Grafana Cloud | Yours | All | Basic, `instance_id` and token |
| `honeycomb` | Honeycomb | `api.honeycomb.io` | All | `x-honeycomb-team`; `dataset` in `x-honeycomb-dataset` |
| `hyperdx` | HyperDX | Yours | All | `Authorization` |
| `loki` | Grafana Loki | Yours | Logs | None |
| `mimir` | Grafana Mimir | Yours | Metrics | None |
| `new-relic` | New Relic | `otlp.nr-data.net` (EU: set `endpoint`) | All | `api-key` |
| `openobserve` | OpenObserve | Yours | All | `Authorization: Basic` |
| `prometheus` | Prometheus | Yours | Metrics | None |
| `sentry` | Sentry | Yours | All | `x-sentry-auth` |
| `signoz` | SigNoz | Yours | All | `signoz-ingestion-key` (optional when self-hosted) |
| `splunk-observability` | Splunk Observability Cloud | Yours | Traces, metrics | `x-sf-token` |
| `sumo-logic` | Sumo Logic | Yours (the source URL) | All | `x-sumo-token` (optional) |
| `uptrace` | Uptrace | Yours | All | `uptrace-dsn` |
| `victoriametrics` | VictoriaMetrics | Yours | Metrics | None |

Each preset's paths and header come from that platform's OTLP/HTTP
ingest documentation. A preset that does not take a signal fails that
signal's batches, so leave the destination out of that signal's list.
For a receiver missing from the table, use `custom`.

## Settings

The settings are one library-wide document, `core.observability`, in the
database, shaped like the `observability` block of a Wrangler file. Every
key has a default, so `{}` is valid: observability off.

```json
{
  "enabled": true,
  "head_sampling_rate": 1.0,
  "logs": {
    "enabled": true,
    "invocation_logs": true,
    "level": "info",
    "targets": ["bookclerk_library::jobs=debug"],
    "destinations": ["otlp"]
  },
  "traces": {
    "enabled": true,
    "head_sampling_rate": 0.1,
    "destinations": ["otlp"]
  },
  "metrics": {
    "enabled": true,
    "interval": 60,
    "built_in": true,
    "destinations": [{ "name": "otlp", "temporality": "delta" }]
  },
  "destinations": {
    "otlp": { "redaction": "secrets", "environment": "home" }
  }
}
```

| Key | Default | Meaning |
| --- | --- | --- |
| `enabled` | `false` | Master switch |
| `head_sampling_rate` | `1.0` | Share of units of work kept, 0.0 to 1.0, unless a signal sets its own |
| `logs.enabled` | `true` | Record logs |
| `logs.head_sampling_rate` | top-level rate | Decided once per unit of work, so a kept one keeps all its logs |
| `logs.invocation_logs` | `true` | One log per finished unit of work |
| `logs.level` | `info` | Least severe level sent: `trace`, `debug`, `info`, `warn`, `error` |
| `logs.targets` | none | `target=level` overrides; the longest matching prefix wins (at most 64) |
| `traces.enabled` | `false` | Record traces |
| `traces.head_sampling_rate` | top-level rate | Decided once per trace, at its root span. A caller's `traceparent` sampled flag is not followed |
| `metrics.enabled` | `true` | Record metrics |
| `metrics.interval` | `60` | Seconds between collections, 10 to 3600 |
| `metrics.built_in` | `true` | Record the built-in metrics |
| `<signal>.destinations` | none | Destination names, at most 16. A metrics entry may be `{ "name", "temporality" }` with `cumulative` (Prometheus, Mimir, Grafana Cloud) or `delta` (Datadog, New Relic); the plugin's declared temporality applies otherwise |
| `<signal>.persist` | `true` | Reserved for the local store |
| `destinations.<name>.redaction` | `secrets` | See [Redaction](#redaction) |
| `destinations.<name>.service_name` | `bookclerkd` | `service.name` sent |
| `destinations.<name>.environment` | none | `deployment.environment.name` sent |
| `destinations.<name>.host_name` | `false` | Send `host.name`, which can name a person's computer |

A destination's name is its instance's name, or the plugin id for an
instance with no name. A document that names a destination no installed
instance answers to, or sends a signal to a plugin that does not carry
it, is refused. The `destinations` table holds at most 64 entries, and a
document that writes a key twice or carries a key this page does not
list is refused too.

### Redaction

- `secrets` (the default) removes registered secrets, secret-looking
  fields and email addresses, and keeps titles and paths, as stderr does.
- `reports` also hides titles, paths and account ids, as
  [diagnostics reports](diagnostics.md) do. Choose it for a platform
  you share with people who should not see what is in the library.

### Changing the settings

On the command line, `get` prints the document or one dotted key, and
`set` changes one key. Lists are comma-separated, an empty value clears
a list or an optional value, and a metrics destination is `name` or
`name:delta`:

```sh
bookclerk observability get
bookclerk observability set traces.head_sampling_rate 0.25
bookclerk observability set destinations.otlp.redaction reports
```

Over HTTP, `GET /api/config/domains/core.observability` returns
`{revision, updated_at, updated_by, settings}` (revision 0 and the
defaults when nothing was saved), and `PUT` takes
`{"expected_revision": n, "settings": {…}}`. A stale revision returns 409
with `current_revision`. Both need the operator (see the
[Web API](api/README.md)).

## Delivery

- Each destination and signal has its own in-memory buffer of 8 MiB; when
  it is full the oldest records are dropped. Nothing is written to disk.
- A metrics collection that is over the plugin's size or count limit is
  split by metric, then by data point, and goes out in several batches.
  A single data point over the plugin's record size limit is dropped, as
  an oversized log record or span is.
- A batch is sent when it reaches the plugin's size or count limit, or
  after its flush interval. A sleeping destination plugin is woken at
  most once a minute for its batches, metrics included.
- A batch is sent at most five times, and not once its records are older
  than 15 minutes.
- Records lost to a full buffer, an oversized record, a failed batch or a
  platform that refused them (a partial success, which is not sent again)
  are counted in `bookclerk.observability.dropped` and reported to the
  plugin on its next batch.
- Sending never feeds itself: what happens while a batch is sent is not
  recorded.

## Writing a destination plugin

See [Observability destinations](../plugins/abi.md#observability-destinations)
for the entrypoint and [`[observability]`](../plugins/manifest.md#observability-observability-destinations)
for the manifest table. Deploying a destination runs its `health`
method, as for other plugins: answer not ok, with a detail naming the
setting to fix, when the settings cannot reach the platform. The `otlp`
plugin checks its settings this way without sending a request.

## Next steps

- [Logging](operations.md#logging): log levels on stderr and the OS
  facility.
- [ADR: Observability destinations](../adr/observability-destinations.md):
  why destinations are plugins.
