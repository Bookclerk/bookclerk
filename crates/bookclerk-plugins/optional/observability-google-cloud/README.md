# Google Cloud observability destination

An `observabilityDestination` plugin (id `google_cloud`) that sends the
library's logs, traces and metrics to Google Cloud's Telemetry API
(`telemetry.googleapis.com`). It runs in `workerd`.

- The host batches, redacts and encodes each signal as one OTLP protobuf
  export request; the plugin adds the resource attributes the API files
  data by (`gcp.project_id`, and for metrics `cloud.region` and
  `service.instance.id`), gzips it and makes one `POST` per batch.
- It signs in with a service account key (an RS256 JWT exchanged at
  `oauth2.googleapis.com`) or, without one, the instance's service
  account from the metadata server. The token stays in memory and is
  replaced before it expires.
- `health` checks the key and settings without a request. Nothing is
  logged: the key and tokens are secrets.

The token reader and cache and the `POST` are
`@bookclerk/cloud-telemetry`'s; this plugin's tests and fuzz target
(`fuzz/oauth_token_reply/`) cover that package.
Setup is in [Observability](../../../../docs/server/observability.md#google-cloud).

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
bundles it with esbuild, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../cloud-telemetry && npm ci
cd ../../crates/bookclerk-plugins/optional/observability-google-cloud
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```
