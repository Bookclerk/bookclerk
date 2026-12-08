# OTLP observability destination

An `observabilityDestination` plugin (id `otlp`) that sends the library's
logs, traces and metrics to any OTLP/HTTP receiver. It runs in `workerd`
and only ever posts to the URL its settings build.

- The host batches, redacts and encodes each signal as one OTLP protobuf
  export request; the plugin gzips it (unless `gzip` is off) and makes one
  `POST`, never following a redirect.
- `2xx` is delivered, or a partial success when the receiver refused some
  records; `408`, `429`, `502`, `503`, `504` and network failures are
  retried after `Retry-After` or the host's backoff; anything else fails.
- A **preset** fills in the receiver's paths and the header that carries
  the `token` secret, and the host when the platform has one. **Custom**
  takes a base URL, a path per signal, a Bearer token and any extra
  headers (the `headers` secret, one `Name: value` per line), so a
  receiver missing from the list never needs a new plugin.
- A preset that does not take a signal (Splunk Observability Cloud and
  logs, Prometheus and traces) fails that signal's batches: leave the
  destination out of that signal in the observability settings.
- `health` checks the settings without a request.
- Nothing is logged: the token and headers are secrets.

Setup and the preset table are in
[Observability](../../../../docs/server/observability.md).

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
regenerates `modules/`, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../../crates/bookclerk-plugins/optional/observability-otlp
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```

See [Dynamic plugins](../../../../docs/plugins/README.md#first-party-plugins).
