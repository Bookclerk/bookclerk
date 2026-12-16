# Splunk HTTP Event Collector observability destination

An `observabilityDestination` plugin (id `splunk_hec`) that sends the
library's logs to Splunk Enterprise or Splunk Cloud Platform through the
HTTP Event Collector. It runs in `workerd`.

- The host batches and redacts logs and hands them as a records document
  (`encoding = "records"`); the plugin turns each record into one HEC
  event with the SDK's `hecEvents`, gzips the newline-separated events and
  makes one `POST` to `/services/collector/event` with the collector's
  token.
- Each event's `time` is the record's time in seconds, its `event` the
  log body, and its `fields` the severity, trace and span IDs, scope and
  attributes (indexed fields). `index`, `source`, `sourcetype` (default
  `bookclerk:log`) and `host` come from the settings.
- An answer of `400` that names an invalid event as a number inside the
  batch is a partial success: the events before it were indexed. Server
  busy answers (codes 9 and 23) and the usual retryable statuses are
  retried; the rest fail.
- `health` checks the settings without a request. Nothing is logged: a
  batch is the library's own telemetry and the token is a secret.

The answer parser is fuzzed (target `hec_answer` in `fuzz/`).
Setup is in [Observability](../../../../docs/server/observability.md#splunk).

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
bundles it with esbuild, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../cloud-telemetry && npm ci
cd ../../crates/bookclerk-plugins/optional/observability-splunk-hec
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```
