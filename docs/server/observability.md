# Observability

Bookclerk can send its own logs, traces and metrics to the observability
platform you already use: Grafana Cloud, Datadog, Honeycomb, New Relic, a
self-hosted OpenTelemetry collector and many more. The words follow
Cloudflare Workers Observability: logs and traces are separate signals,
and each goes to the **destinations** you name.

A destination is an instance of a plugin that exports the
`observabilityDestination` entrypoint. The first-party `otlp` plugin
covers every platform that takes OTLP over HTTP with a token, through a
preset per platform or a custom endpoint. Three more first-party plugins
cover the cloud platforms that sign in their own way:
[`cloudwatch`](#amazon-cloudwatch), [`google_cloud`](#google-cloud) and
[`azure_monitor`](#azure-monitor). Four more send logs to platforms that
don't take OTLP: [`loki`](#grafana-loki), [`splunk_hec`](#splunk),
[`syslog`](#syslog) and [`gelf`](#gelf-and-graylog). Nothing is sent
anywhere until you turn observability on and name a destination.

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
  unrun. A scheduled pass's outcome is `exception` when it could not
  read what it checks or the job queue refused or failed to take the
  work it admits; a pass that found nothing to do ended `ok`.
- **Traces**: the spans of the host's units of work, with the same trace
  ids that log lines and diagnostics reports carry.
- **Metrics**: built-in metrics, collected every `interval` seconds,
  and the [custom metrics](#custom-metrics) plugins write.
- **Tail**: every finished unit of work, with the log lines and errors
  recorded while it ran, for [tail consumers](#tail-consumers).

| Metric | Kind | Dimensions |
| --- | --- | --- |
| `bookclerk.invocations` | Counter | `kind`, `outcome`, `bookclerk.plugin`, and `method` for plugin calls |
| `bookclerk.invocation.duration` | Histogram, seconds | Same as `bookclerk.invocations` |
| `http.server.request.duration` | Histogram, seconds | `http.request.method`, `http.route`, `http.response.status_code` |
| `bookclerk.job.duration` | Histogram, seconds | `kind` (the job kind), `outcome` |
| `bookclerk.download.duration` | Histogram, seconds | `bookclerk.plugin` (the store's plugin), `format` |
| `bookclerk.download.size` | Histogram, bytes | `bookclerk.plugin` (the store's plugin), `format` |
| `bookclerk.observability.dropped` | Counter | `destination`, `signal` |

Built-in metric dimensions never carry personal data: no titles, paths,
user ids or account ids.

### Store downloads

The two download metrics get one value for every finished store download,
whichever plugin the store comes from. Downloads that fail or are
cancelled are not counted.

- **Duration** runs from asking the store's plugin for the book to the
  last byte of its last file. Waiting for the plugin to be free,
  unpacking an archive and packaging the book are not included.
- **Size** is what arrived: the audio plus any cover and store records.
  When a download resumes after an interruption, both metrics cover the
  attempt that finished, not the bytes and time of earlier ones.
- **Format** is the audio's file type as the plugin delivered it, such as
  `mp3` or `m4b`. It is `archive` for an archive, `mixed` when a book's
  files differ and `unknown` when Bookclerk doesn't recognise the type.

> [!NOTE]
> Audible's plugin downloads and decrypts a book itself, then hands the
> finished file to Bookclerk. Its duration therefore includes decrypting,
> and its size and format are those of the decrypted file. Libro.fm, Chirp
> and GraphicAudio files arrive as the store sends them, so compare their
> speeds with Audible's with care.

### Custom metrics

Plugins can add metrics of their own through
[metrics datasets](../plugins/abi.md#metrics-datasets), once you approve
their `metrics:<BINDING>` grant. A plugin writes data points, Workers
Analytics Engine style, and the host turns each dataset into metrics
named `<dataset>.<value name>` (for example `downloads.bytes`), plus
`<dataset>.data_points`, an estimate of the points written. Each series
carries `bookclerk.plugin` and the attributes the plugin declared; the
consent form lists them. They go to the same destinations, at the same
interval, as the built-in metrics. A [local store](#the-local-store)
also keeps each point as the plugin wrote it, so you can query a dataset
by its name (see [Datasets](#datasets)).

The host keeps custom metrics in bounds:

- **Sampling.** A plugin session keeps 1,000 points a minute in full.
  Past that it keeps a fair sample per sampling key, and each kept point
  counts for the points it stands for, so totals stay estimates of the
  whole. At four times that rate the rest of the minute is dropped.
- **Cardinality.** A dataset keeps at most 1,000 attribute sets, and the
  host at most 16,000 in all. Points past that are counted in one series
  per dataset marked `otel.metric.overflow=true`, and the daemon logs a
  warning once.
- **Redaction.** Attribute values pass the same redaction as log fields,
  and a destination with `reports` redaction also hides paths, titles and
  ids in them (see [Redaction](#redaction)).

Turn custom metrics off for the whole library with `metrics.datasets =
false`; the built-in metrics carry on. With `metrics.built_in = false`
and `metrics.datasets = true`, destinations receive only the plugins'
metrics.

Diagnostics reports carry their own 15-minute summary of the same units
of work, whether or not observability is on (see
[Units of work](diagnostics.md#units-of-work)).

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

## Cloud platforms

Amazon CloudWatch, Google Cloud and Azure Monitor take OTLP too, but
sign requests with the cloud's own credentials rather than a fixed
token. Each has its own plugin. Set one up as in
[Set up a destination](#set-up-a-destination), using its id in place of
`otlp`. All three send every signal as gzipped OTLP protobuf in one
`POST` per batch, and answer as the `otlp` plugin does: `408`, `429`,
`502`, `503`, `504` and network failures are retried, anything else
fails the batch.

An access token a plugin gets from the cloud is kept in the plugin's
memory only, never in the database, and is replaced shortly before it
expires. A batch refused with `401` drops the token. If that token
came from memory, the batch is sent again with a new one; if it was
fetched for that batch, the batch fails, since a new token would be
refused too.

### Amazon CloudWatch

The `cloudwatch` plugin sends logs to CloudWatch Logs, spans to X-Ray
and metrics to CloudWatch, through each service's OTLP endpoint in
`region`.

| Setting | Meaning |
| --- | --- |
| `region` | Required. The AWS region, such as `us-east-1` |
| `log_group`, `log_stream` | Where logs go; needed for logs. Create both first. The stream defaults to `bookclerk` |
| `traces_log_group`, `traces_log_stream` | A log group of your own for spans. Empty uses X-Ray's default, `aws/spans` |
| `access_key_id`, `secret_access_key`, `session_token` | Secrets. An IAM access key to sign with |
| `logs_api_key`, `traces_api_key`, `metrics_api_key` | Secrets. A CloudWatch API key (bearer token) for one signal, sent instead of signing |

Without `log_group`, leave the destination out of `logs.destinations`:
its log batches fail.

Without an access key or an API key, the plugin signs with the AWS
credentials the host shares, found the way the `s3` plugin finds them:
`BOOKCLERK_PLUGIN_CLOUDWATCH__AWS_*` variables, the `~/.aws/credentials`
and `~/.aws/config` files, then the ECS or EC2 role. The host hands
these over only after you approve the plugin's host values.

The identity needs `cloudwatch:PutMetricData` for metrics, and the
permissions in AWS's `CloudWatchAgentServerPolicy` for logs and spans.
Spans also need X-Ray's Transaction Search turned on in the account.

### Google Cloud

The `google_cloud` plugin sends to Google Cloud's Telemetry API
(`telemetry.googleapis.com`): logs to Cloud Logging, spans to Cloud
Trace and metrics to Cloud Monitoring.

| Setting | Meaning |
| --- | --- |
| `credentials` | Secret. A service account's JSON key file, pasted whole |
| `project_id` | The project to write to. Defaults to the key's project; required without a key |
| `quota_project` | The project billed for the calls. Defaults to `project_id` |
| `region` | Sends to the regional endpoint, such as `europe-west1`, and labels metrics with it |

The plugin signs a token request with the key. Without a key it asks
the metadata server of the Compute Engine, GKE or Cloud Run instance
Bookclerk runs on for its service account's token. The account needs
the Cloud Telemetry Writer role (`roles/telemetry.writer`) on the
project, and Service Usage Consumer on the quota project.

The Telemetry API files data by resource attributes, so the plugin adds
`gcp.project_id` to every resource, and `cloud.region` (`global`
without a region) and `service.instance.id` to metric resources, where
the batch does not already carry them. It takes at most 200 data points
per metrics request, so batches are capped there.

### Azure Monitor

The `azure_monitor` plugin sends through a data collection rule (DCR)
set up for OpenTelemetry: logs and spans to its logs ingestion
endpoint, metrics to its metrics ingestion endpoint.

| Setting | Meaning |
| --- | --- |
| `dcr_id` | Required. The rule's immutable ID (`dcr-` and 32 hex digits) |
| `logs_endpoint` | The logs ingestion endpoint, such as `https://my-dce-a1b2.eastus-1.ingest.monitor.azure.com`. Needed for logs and spans |
| `metrics_endpoint` | The metrics ingestion endpoint, under `metrics.ingest.monitor.azure.com`. Needed for metrics |
| `metrics_stream` | The rule's stream for metrics (default `Custom-Metrics-Otel`) |
| `application_id` | For a rule Application Insights created: the application ID from its connection string. It is sent as the `microsoft.applicationId` resource attribute |
| `tenant_id`, `client_id`, `client_secret` | An app registration (`client_secret` is a secret) |

Logs go to the `Microsoft-OTLP-Logs` stream and spans to
`Microsoft-OTLP-Traces`. Metrics are sent as deltas, which Application
Insights requires, and histograms as exponential histograms, the only
kind its prebuilt dashboards read. A signal whose endpoint is not set
fails its batches, so leave the destination out of that signal's list;
the plugin's health check names the signals it sends.

With an app registration the plugin gets its token from Microsoft Entra
ID. Without one it asks the instance metadata service of the Azure VM
or cluster for the managed identity's token; set only `client_id` to
pick a user-assigned identity. The identity needs the Monitoring
Metrics Publisher role on the rule. The plugin signs in to Azure's
public cloud only.

## Log platforms

Grafana Loki, Splunk, syslog receivers and Graylog take logs in their
own formats rather than OTLP. Each has a plugin that takes logs only:
name it in `logs.destinations`, never in `traces.destinations` or
`metrics.destinations`. Set one up as in
[Set up a destination](#set-up-a-destination), using its id in place of
`otlp`.

These plugins name their server in a setting rather than asking for
every public host. Setting it grants nothing:
`bookclerk plugins approve <id>` (or the consent form in Settings)
approves the one host and port it names, and a changed value waits for
approval again (see [Network settings](../plugins/capabilities.md#network-settings)).
A server on your own network works without adding an address range.

The host hands each batch to the plugin as **records**, one entry per
log line with its time, level, text, attributes and trace and span IDs,
and the plugin writes it in the platform's format with the plugin SDK's
[record helpers](../plugins/abi.md#records-batches). Redaction and
sampling happen before, as for every destination.

### Grafana Loki

The `loki` plugin pushes logs to Loki's push API
(`/loki/api/v1/push`), gzipped, in one request per batch. It works with
Grafana Cloud Logs and a self-hosted Loki.

| Setting | Meaning |
| --- | --- |
| `url` | Required. Loki's address, such as `https://logs-prod-012.grafana.net` or `http://loki.home.arpa:3100`. The push path is added when the URL has none |
| `username`, `password` | HTTP basic sign-in (`password` is a secret). On Grafana Cloud, the stack's numeric Loki user and an access policy token with `logs:write`. A password without a user name is sent as a bearer token |
| `tenant_id` | Sent as `X-Scope-OrgID`, for a Loki that runs with several tenants |
| `labels` | Attributes to send as stream labels besides `service_name` and `level`, separated by commas; at most 8 |
| `structured_metadata` | Default on. Sends the other attributes, the trace and span IDs and the scope as structured metadata. Turn it off for a Loki older than 3.0, which refuses it |

Each distinct label value starts a stream in Loki, so keep `labels` to
attributes with few values.

### Splunk

The `splunk_hec` plugin sends logs to Splunk Enterprise or Splunk Cloud
Platform through the HTTP Event Collector
(`/services/collector/event`), gzipped, one event per log line.

| Setting | Meaning |
| --- | --- |
| `url` | Required. The collector's address, such as `https://http-inputs-acme.splunkcloud.com` or `https://splunk.example.com:8088` |
| `token` | Secret. The collector token |
| `index`, `source`, `sourcetype`, `host` | The events' metadata. `sourcetype` defaults to `bookclerk:log`; the others to what the token sets |

Each event's text is the log line; its level, trace and span IDs,
scope and attributes are indexed fields. When Splunk refuses one event
of a batch, the events before it were indexed and the batch counts as
partly delivered. A busy collector is retried.

### Syslog

The `syslog` plugin sends logs as RFC 5424 messages to rsyslog,
syslog-ng or a SIEM's collector, over TLS (RFC 5425) or plain TCP
(RFC 6587), one connection per batch. Messages are framed by length
(octet counting), which both RFCs allow.

| Setting | Meaning |
| --- | --- |
| `server` | Required. The receiver, as `host` or `host:port`. Port 6514 is used when none is given |
| `tls` | Default on. Speaks TLS and checks the receiver's certificate. Turn it off only on a network you trust |
| `facility` | `user` (default), `daemon` or `local0` to `local7`. The severity comes from each line's level |
| `hostname`, `app_name`, `msgid` | The header fields. Default the node's host name, the service name (`bookclerkd`) and none |
| `max_bytes` | Longest message the receiver takes, 480 to 65536 (default 8192). A longer message loses the end of its text, then its structured data |

The trace and span IDs, the scope and the attributes go in one
structured data element, `bookclerk@32473`. A receiver whose
certificate does not verify, that refuses the TLS handshake, or that
you have not approved fails the batch; any other connection failure is retried. Syslog has no answer,
so a batch counts as delivered once its bytes are written, and a batch
retried after a broken connection may repeat some lines.

### GELF and Graylog

The `gelf` plugin sends logs as GELF 1.1 messages to Graylog or another
GELF receiver.

| Setting | Meaning |
| --- | --- |
| `transport` | `http` (default) for a GELF HTTP input, or `tcp` for a GELF TCP input |
| `url` | For HTTP: the input's address, such as `https://graylog.example.com:12201`. The path `/gelf` is added when the URL has none |
| `auth_header`, `auth_value` | For HTTP: the header the input checks (its Authorization Header Name, default `Authorization`) and its value (a secret) |
| `server` | For TCP: the input, as `host` or `host:port`. Port 12201 is used when none is given |
| `tls` | For TCP. Default on; turn it off only on a network you trust |
| `host` | The messages' `host` field. Defaults to the node's host name |

Over HTTP a batch is one gzipped request of newline-separated messages,
so turn on **Enable Bulk Receiving** on the input; without it Graylog
reads the batch as one message. Over TCP each message ends with a null
byte, as GELF TCP inputs expect. `short_message` is a log line's first
line, `full_message` the whole text when it has more, and the level
name, trace and span IDs, scope and attributes are additional fields.

## The local store

The optional `store` plugin keeps this node's logs, spans, metrics and
plugins' custom data points in
a folder of one of your storage destinations, as Parquet files, and
answers read-only SQL over them. It needs no platform and sends nothing
anywhere: it has no network grant, and its files stay wherever that
storage destination writes.

1. Install and deploy the `store` plugin (see [Managing plugins](plugins.md)).
2. Approve its grant in Settings. The `FILES` bucket asks for a folder of
   a storage destination deployed on this node: pick the local folder to
   keep the files on this machine, and a folder nothing else writes to,
   such as `observability` (see [Buckets](../plugins/capabilities.md#buckets)).
3. Turn observability on. Every signal whose `persist` setting is on (the
   default) goes to the store; it need not be listed in that signal's
   `destinations`:

   ```sh
   bookclerk observability set enabled true
   bookclerk observability set traces.enabled true
   ```

New records wait in memory, where queries already see them, and are
written as zstd-compressed Parquet files under
`<table>/<yyyy>/<mm>/<dd>/<hh>/` in the folder. A query reads records
only within their table's retention (and no more than a day ahead of
now), whether they are in memory, in files or on another node. Once an
hour the store tidies the folder:

1. Files older than their table's retention are deleted.
2. When a table's live files (those no merged file replaces yet) hold
   more than its size cap, its oldest hours are deleted until they fit.
   The files a merged file replaces go before it, and it stays while one
   of them could not be deleted, so no row comes back.
3. An hour's small files that are at least 15 minutes old are merged into
   one file per writer (a node's store gets a new writer each time it
   starts), and metric data points older than 7 days are rolled up to one
   point per series, writer and hour: a gauge keeps its average, least
   and greatest value and its number of points, a counter its total, and
   a cumulative series its last value. A pass merges at most 8 groups per
   table. When more are waiting, each pass starts at a different place in
   the list, so a backlog clears over several hours even when some groups
   can't be merged. A group over 16 MiB of files, or whose rows decode to
   more than 128 MiB, is never merged: its files stay as written until
   retention or the size cap deletes them. A merged file is first written
   under a pending name (its level followed by `p`), which no store reads
   and which replaces nothing. The store then lists the hour again: if a
   file landed that the merge didn't read, it gives up and a later pass
   merges the hour again; if a file it read is gone, because another
   node's store deleted it for retention or the size cap, it gives up
   too. Otherwise it writes the file under its final
   name and deletes the pending one, and deletes the final one as well if
   a last look shows a file it read has gone since (unless that look came
   10 minutes or more after the write began, when the file may have gone
   because the merged one replaced it). A pending file left by a store that
   failed or stopped in between is deleted like a partial file (below).
   The files a merge replaces stay until a pass at least 10
   minutes after the one whose listing first showed them replaced, so a
   query running meanwhile still finds them; until then they take space
   beside the merged file, on top of the size cap. Retention and the size cap don't wait a pass, so a query that
   began just before they ran can fail to read a file they deleted; run
   it again.

A table that fails its pass (a file it can't read, say) doesn't stop the
others; the store's health names the failure until a pass succeeds.

Each file's name records its length. If a write stops short and leaves a
partial file in the folder, every store sees that the file is the wrong
size. That includes other nodes and this one after a restart. No store
reads the partial file, and it never replaces the files it was merging.
The store that wrote it tries to delete it at once. If that fails, a
pass that finds the file partial notes it, and a pass at least 10
minutes later deletes it if it is still partial (a store that restarts
in between starts noting again, and so does a file whose reason to go
changes). Retention deletes a partial file on its own schedule.

The store keeps a copy of the files it writes and reads in a cache on
this node's disk (`cache_mib`), so repeated queries over recent hours
don't read them from the storage destination again. A copy is kept once
it decodes, or when it is refused only because it would decode past the
query's memory budget (the same query refuses it again from the cache). A
file that doesn't decode isn't kept, and a cached copy that doesn't
decode is dropped and read from the destination again.

> [!IMPORTANT]
> The cache lives in the plugin's own state folder, which counts toward
> the plugin's disk grant (512 MiB by default; you may have approved
> more or less). When the folder is past its grant as the store starts, the
> daemon empties the cache first, and refuses to start the store only if the
> rest is still past the grant. With a `cache_mib` near or above the grant,
> the cache can grow until it is lost at the next start. Keep it well below
> the grant: check the grant you approved before keeping the default of 256,
> which leaves room only in a grant of 512 MiB or more.
>
> The cache is in `data/.cache` inside that folder. An earlier build kept it
> in `data/cache`, which is neither moved nor emptied for you. If the store
> is refused for being past its grant after an update, stop the daemon,
> delete `data/cache` and start it again; that is enough when the rest of
> the folder fits the grant.

A store stays running rather than sleep, so what it holds in memory is
not lost. When the daemon stops it on Linux or macOS, the store spends up
to 4 seconds writing what it holds before it exits. On Windows the daemon
stops a guest by closing its connection, so records not yet written are
lost there.

| Setting | Default | Meaning |
| --- | --- | --- |
| `page_out_seconds` | `300` | Longest new records wait in memory before they are written, 10 to 3600 |
| `memory_mib` | `32` | Memory logs, spans, metrics and custom data points may each hold, 1 to 1024. Past it, records are written early; if the folder can't be written, the oldest are dropped |
| `logs_retention_days` | `7` | Days log records are kept |
| `traces_retention_days` | `7` | Days spans are kept |
| `metrics_retention_days` | `90` | Days metric data points are kept |
| `data_points_retention_days` | `90` | Days custom data points are kept as written |
| `logs_max_mib` | `1024` | Most MiB of live log files kept; `0` for no cap |
| `traces_max_mib` | `1024` | Most MiB of live span files kept; `0` for no cap |
| `metrics_max_mib` | `1024` | Most MiB of live metric files kept; `0` for no cap |
| `data_points_max_mib` | `1024` | Most MiB of live custom data point files kept; `0` for no cap |
| `cache_mib` | `256` | MiB of files cached on this node's disk, 0 to 3072; keep it below the plugin's disk grant. `0` turns the cache off |
| `query_memory_mib` | `256` | Most MiB of records one query may hold, 8 to 1024; its sorts and joins may hold half as much again |
| `memory_only` | `false` | Keep records in memory only: nothing is written, the `FILES` bucket need not be granted, and past `memory_mib` per signal the oldest records are dropped |

The store's health says when its folder can't be written, and counts the
records it dropped.

On a short-lived machine whose files would be thrown away anyway, such as
the [hosted demo](../../tools/demo/README.md), turn `memory_only` on and give
`memory_mib` what the machine can spare. Records then last only as long
as the store runs. When another node's query asks for more of its
records than fit the answer, a memory-only store says so instead of
writing them to files.

### Querying the store

A query is one SQL `SELECT` (or `WITH … SELECT`) over four tables, in
the [DataFusion SQL dialect](https://datafusion.apache.org/user-guide/sql/index.html).
Times are UTC timestamps; ids are lower-case hex; `attributes` is the
record's other attributes as one JSON object.

| Table | Columns |
| --- | --- |
| `logs` | `time`, `severity_number`, `level`, `body`, `trace_id`, `span_id` |
| `spans` | `start_time`, `end_time`, `duration_ns`, `trace_id`, `span_id`, `parent_span_id`, `name`, `kind`, `status_code`, `status_message` |
| `metrics` | `time`, `start_time`, `name`, `unit`, `kind`, `value`, `count`, `min`, `max`, `monotonic`, `temporality` |
| `data_points` | `time`, `dataset`, `index1`, `blob1` to `blob20`, `double1` to `double20`, `_sample_interval` |

Every table also has `scope`, `service`, `node` (the node's id),
`plugin` (the plugin a record came from) and `attributes`. In `metrics`,
`value` is a gauge's or sum's value and a histogram's or summary's sum.
`attribute(attributes, 'key')` reads one attribute as text (a number or
boolean as its JSON spelling), or `NULL` when the record has none, so a
query can filter or group by it:

```sql
SELECT attribute(attributes, 'route') AS route, count(*) AS n
FROM spans GROUP BY route ORDER BY n DESC
```

```sh
bookclerk observability query "SELECT time, level, body FROM logs WHERE level = 'ERROR' ORDER BY time DESC"
bookclerk observability query --start 2026-12-09T00:00:00Z \
  "SELECT name, count(*) AS n, avg(duration_ns) / 1e6 AS avg_ms FROM spans GROUP BY name ORDER BY n DESC"
bookclerk observability trace 4bf92f3577b34da6a3ce929d0e0e4736
```

A query reads from `--start` (default: an hour ago; a day ago for
`trace`) up to `--end` (default: now and later), and prints at most
`--max-rows` rows (default 1000, at most 10000). Over HTTP,
`POST /api/observability/query` takes `{sql, start?, end?, max_rows?, store?}`
with RFC 3339 times and returns `{store, columns, rows, truncated, partial}`, and
`GET /api/observability/traces/{trace_id}` returns the trace's `spans`
and `logs` the same way. Both need the operator or an Administrator,
since stored records can name people, books and paths.

Queries can only read: a write, `CREATE`, `DROP` or `SET` is refused. A
query reads at most 64 MiB of files, holding at most `query_memory_mib`
(256 MiB by default) of the rows in range, from files and memory alike, and uses at most half that
for sorts and joins; a range that holds more is refused, so narrow it.
The store writes each file in row groups of at most 2 MiB of records
(a larger record gets a group of its own) and reads only the row groups
whose times overlap the range, so a narrow query over a large hour holds
only those. It checks their page headers
before it decodes them, and refuses a row group whose pages declare
more than 32 MiB, or a file whose pages together declare more than
256 MiB or 16,777,216 rows; only the rows in range count toward `query_memory_mib`. When a query ends, the
store hands the memory it used back to the system, so its size returns
to what it holds between queries. An answer is at most 480 KiB, and `truncated` says when rows were
left out.

### Datasets

The `data_points` table holds every plugin's
[custom metric](#custom-metrics) points as written, before the host
sums them into metrics, much like Workers Analytics Engine keeps them:
`dataset` is the dataset's name, `index1` the point's sampling key,
`blob1` to `blob20` its text values (in the order the plugin's `blobs`
names them) and `double1` to `double20` its numbers. Each kept point
stands for `_sample_interval` points, so weigh sums and counts by it.

Any other lower-case name a query reads, such as `downloads`, is that
dataset alone, with the same columns:

```sql
SELECT blob1 AS store, sum(_sample_interval) AS downloads,
       sum(double1 * _sample_interval) / 1e6 AS megabytes
FROM downloads GROUP BY store ORDER BY downloads DESC
```

A dataset nothing has written to reads as empty. Blobs and indexes pass
the same redaction as attributes. Raw points are never merged into
fewer rows: an hour's small files are merged like the others, and
`data_points_retention_days` and `data_points_max_mib` bound them.

### The Observability page

The **Observability** page in the web app runs the same queries. The
operator, the Owner and Administrators see it in the navigation; nobody
else can open it. A picker at the top chooses how far back it reads: 15
minutes, an hour (the default), 6 hours, a day or 7 days. The address holds
the tab, the range and the query, SQL or trace that is open, so you can
bookmark or share a view, and the browser's Back button returns to the one
before.

- **Explore** is the Query Builder. Pick logs, spans, metrics or
  [custom data points](#datasets), what to
  measure (a count of records, or the average, highest or sum of a number
  such as a span's duration), what splits the chart into lines (a column
  or any attribute) and filters, then choose **Run**. The chart shows one
  point per bucket of the range (a minute in an hour, say) and up to six
  lines; smaller ones are added up as "Other", or left out of averages.
  When the answer hits its row or size limit, the chart says so and
  leaves the latest buckets it did not reach empty. Below it are the
  newest 200 matching records. For custom data points, also pick one
  dataset or every dataset; blobs and doubles are fields to filter,
  measure and split by, and counts, sums and averages are weighted by
  `_sample_interval`.
- **Dashboards** charts the [built-in metrics](#what-is-sent): units of
  work by outcome, how long they took by kind, web requests by status
  class, how long jobs took, and records destinations dropped. The
  metrics are cumulative, so each point is how much a series grew in
  that bucket. A series that began before the range counts from its
  second point; its first bucket is left empty, not drawn as 0.
- **Trace** shows one trace as a waterfall: each span under the span
  that started it, drawn where it ran, with failed spans marked. Spans
  whose parents loop back to them start at their earliest span, marked
  "parent loop", under a warning that the hierarchy may be incomplete. Open a
  span to see its status and attributes; the log lines written inside the
  trace are listed below. A trace id in any table opens it, and so does
  `/observability?trace=<trace id>`.
- **SQL** runs a query of your own over the range and shows its first 200
  rows. It starts with the query behind Explore's list.

The page calls each plugin by its name. The store keeps the plugin's key
instead, the identity it has across upgrades, which for a plugin loaded
from a folder is the path to that folder. A **Plugin** filter in Explore
takes either, and a plugin that was removed goes by the last part of its
key; SQL reads what is stored, so filter there on a part of the
key, such as `strpos(plugin, 'audible') > 0`. Other destinations receive
the key.

Each chart names its lines in a legend, shows every value at a time
when you point at it or use the arrow keys, and offers its numbers as a
table. A line whose name has a meaning keeps the same colour in every
chart, from the same palette as the rest: errors (`ERROR`, `exception`,
`5xx`) are burnt orange and dashed, warnings (`WARN`, `4xx`,
`exceededDeadline`) amber and dotted, successes (`ok`, `2xx`) teal,
`INFO` and `3xx` blue, `DEBUG`, `canceled` and `1xx` lavender, and `TRACE` slate. Other names, such as
plugins or job kinds, take colours none of those use (pink, green, plum,
lime, cyan and raspberry), so they never read as an error or a level. When other
branches didn't hand over their last minutes, the page says which, as
`partial` does.

### More than one node

When the library's [shared branches](branches.md#shared-branches) deploy the store too,
each node runs its own replica, and every replica writes to the same
`FILES` folder. Map that bucket to a storage destination every node
reaches, such as an S3 bucket: a folder on one machine's disk only holds
that machine's history.

A query still sees the last minutes every node holds in memory. Before it
runs, the node that takes it asks each other live replica for its unwritten
records over the queue the nodes already share:

- A replica whose records fit its share sends them with its answer. The
  share is 40 KiB, less when more than six replicas are asked (the share
  is set before the asks go out), since all the answers together go to the store in one query (at most 256 KiB).
- A replica holding more writes them to the folder first and names the
  files, and the asking store reads them from there after everything
  else. If they would take the query past what it may read, it leaves
  them out and lists that replica in `partial` instead of refusing the
  query.
- Each replica's part is what it held when it answered. Records it
  receives after that, even ones timed inside the query's range, are not
  part of this query when it sent any (the asking store skips the files
  they are written to, which repeat the records already sent); the next
  query sees them.
- A replica being stopped is asked until it reports that it has stopped,
  since it still holds records until then.
- A replica that does not answer within 8 seconds, or fails (a page-out
  that fails answers so), is listed in the answer's `partial` field
  (`{node, reason}`), and the CLI prints a note for it. The query still
  answers with everything else.
- A node running another Bookclerk version is not asked, and is listed in
  `partial` too, so a rolling upgrade doesn't make every query wait.
- At most 32 other replicas are asked. Any beyond that are listed in
  `partial` with the reason that they were not asked, so they don't read
  as timeouts.
- When the other replicas cannot be listed, none is asked and `partial`
  names node `*` with the reason.

A replica takes an ask it receives up to a minute past the ask's deadline
by its own clock, so nodes whose clocks disagree by less still answer.
That only decides whether it starts: the asking node still stops waiting
at its own deadline, and an answer that arrives later is not used. Once a node
has handled an ask or an answer, it clears the message's records from the
database's queue rather than keeping them until the queue's retention
removes the message. The hourly event retention pass looks at asks and
answers older than 10 minutes (one whose node stopped before reading it,
or stopped before clearing it). It expires a delivery still waiting to
run. It clears the records of a message once it has been dispatched and
no delivery of it is waiting or running; a delivery that is running keeps
its records until a later pass.

A [branch](branches.md) of another library keeps its own store, so its
records are not part of the library's queries.

## Tail consumers

A tail consumer is a destination plugin that receives every finished
unit of work (a web request, a job, an event delivery, a scheduled pass
or a plugin call) with the log lines and errors recorded while it ran,
as Cloudflare's Tail Workers do. Use one to act on what happens: alert on
failed jobs, keep a request's lines together, or forward errors to a
platform of your own.

1. Install and deploy a plugin whose `[observability]` table carries the
   `tail` signal, and approve its grant (`observability:tail`). The
   [local store](#the-local-store) is never a tail consumer.
2. Name it in `tail_consumers`, shaped as in a Wrangler file:

   ```sh
   bookclerk observability set enabled true
   bookclerk observability set tail_consumers my-tail
   ```

Each item names who ran the work (`scriptName`: `bookclerkd`, or the
plugin's key for a plugin call), what started it (`event`: its kind and,
by kind, the HTTP method, route and status, the job kind, the event
type, the service, or the plugin and its method), when it started and
how long it ran, its `outcome` (`ok`, `exception`, `exceededDeadline` or
`canceled`), its `logs` and `exceptions`, and its trace and span ids.
The plugin SDKs read a batch with `parseTailItems` (TypeScript),
`parse_tail_items` (Python) or `bookclerk_plugin_sdk::tail` (Rust).

- A unit of work takes the lines of its own span and of the spans it
  ran that ended inside it, except those a nested unit of work took:
  a plugin call made by a job is its own item.
- Head sampling does not apply: a tail consumer sees every unit of work.
  The `logs.level` and `logs.targets` filters do, and the logs signal
  need not be on.
- An error is a line logged at `ERROR` (its `error.type` field, when it
  has one, names it) or the error the unit of work ended with.
- The host holds at most 8 MiB of lines waiting for their unit of work
  to end, dropping the least recently active trace first, and drops a
  trace idle for 15 minutes. An item carries at most 1,000 lines and
  fits the plugin's `max_record_bytes`; when lines are cut, or its trace
  was dropped before it ended, its `truncated` flag is set.
- Redaction, batching, sleeping and retries are a destination's: see
  [Redaction](#redaction) and [Delivery](#delivery).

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
    "datasets": true,
    "destinations": [{ "name": "otlp", "temporality": "delta" }]
  },
  "tail_consumers": [{ "service": "my-tail" }],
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
| `metrics.datasets` | `true` | Record the metrics plugins write through [metrics datasets](#custom-metrics) |
| `<signal>.destinations` | none | Destination names, at most 16. A metrics entry may be `{ "name", "temporality" }` with `cumulative` (Prometheus, Mimir, Grafana Cloud) or `delta` (Datadog, New Relic); the plugin's declared temporality applies otherwise |
| `tail_consumers` | none | `[{ "service": "<name>" }]`, at most 16: destinations that receive every finished unit of work (see [Tail consumers](#tail-consumers)) |
| `<signal>.persist` | `true` | Also keep the signal in the [local store](#the-local-store) running on the node, when there is one |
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
  It applies to the attributes of [custom metrics](#custom-metrics)
  too: values that differ only in what it hides are counted together.

### Changing the settings

On the command line, `get` prints the document or one dotted key, and
`set` changes one key. Lists are comma-separated, an empty value clears
a list or an optional value, a metrics destination is `name` or
`name:delta`, and `tail_consumers` takes the names alone:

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
setting to fix, when the settings cannot reach the platform. The
first-party plugins check their settings this way without sending a
request.

## Next steps

- [Logging](operations.md#logging): log levels on stderr and the OS
  facility.
- [ADR: Observability destinations](../adr/observability-destinations.md):
  why destinations are plugins.
