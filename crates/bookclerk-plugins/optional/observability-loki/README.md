# Grafana Loki observability destination

An `observabilityDestination` plugin (id `loki`) that pushes the library's
logs to Grafana Loki or Grafana Cloud Logs through Loki's push API. It runs
in `workerd`.

- The host batches and redacts logs and hands them as a records document
  (`encoding = "records"`); the plugin turns each batch into Loki streams
  with the SDK's `lokiPush`, gzips it and makes one `POST` to
  `/loki/api/v1/push`.
- Stream labels are `service_name`, `level` and up to 8 attributes the
  operator names; everything else (attributes, trace and span IDs, the
  scope) goes as structured metadata, which Loki 3 and later accept. Turn
  `structured_metadata` off for an older Loki.
- It signs in with HTTP basic (a user name and password or access policy
  token) or a bearer token, and sends `X-Scope-OrgID` for a multi-tenant
  Loki.
- `health` checks the settings without a request. Nothing is logged: a
  batch is the library's own telemetry and the password is a secret.

The `POST` and the answer's meaning are `@bookclerk/cloud-telemetry`'s.
Setup is in [Observability](../../../../docs/server/observability.md#grafana-loki).

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
bundles it with esbuild, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../cloud-telemetry && npm ci
cd ../../crates/bookclerk-plugins/optional/observability-loki
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```
