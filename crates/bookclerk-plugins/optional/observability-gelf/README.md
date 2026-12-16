# GELF observability destination

An `observabilityDestination` plugin (id `gelf`) that sends the library's
logs to Graylog, or any receiver of the Graylog Extended Log Format, as
GELF 1.1 messages. It runs in `workerd`.

- The host batches and redacts logs and hands them as a records document
  (`encoding = "records"`); the plugin turns each record into a GELF
  message with the SDK's `gelfMessage`.
- Over `http` (the default) the batch goes in one gzipped `POST` of
  newline-separated messages to a GELF HTTP input with **Enable Bulk
  Receiving** on, with an optional header the input checks (its
  Authorization Header Name and Value). Over `tcp` it goes over one
  connection to a GELF TCP input, each message ended by a null byte, with
  TLS on by default.
- `short_message` is the first line of the log, `full_message` the whole
  body when it has more lines, `level` the syslog severity and
  `timestamp` the record's time; the level name, trace and span IDs,
  scope and attributes are additional fields (`id` becomes `_id_`, as GELF
  reserves `_id`).
- `health` checks the settings without a request. Nothing is logged: a
  batch is the library's own telemetry and the header value is a secret.

The `POST`, the connection handling and the answer's meaning are
`@bookclerk/cloud-telemetry`'s. Setup is in
[Observability](../../../../docs/server/observability.md#gelf-and-graylog).

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
bundles it with esbuild, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../cloud-telemetry && npm ci
cd ../../crates/bookclerk-plugins/optional/observability-gelf
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```
