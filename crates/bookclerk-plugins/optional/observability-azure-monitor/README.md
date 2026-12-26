# Azure Monitor observability destination

An `observabilityDestination` plugin (id `azure_monitor`) that sends the
library's logs, traces and metrics to Azure Monitor through a data
collection rule's OTLP streams. It runs in `workerd`.

- The host batches, redacts and encodes each signal as one OTLP protobuf
  export request (metrics as deltas, with exponential
  histograms); the plugin gzips it and makes one `POST` per batch to the rule's stream for the signal. For a rule
  Application Insights created, `application_id` adds the
  `microsoft.applicationId` resource attribute it files data by.
- It signs in with an app registration's client secret at Microsoft
  Entra ID or, without one, the machine's managed identity from the
  instance metadata service. The token stays in memory and is replaced
  before it expires.
- `health` checks the settings without a request. Nothing is logged: the
  secret and tokens are secrets.

The token reader and cache and the `POST` are
`@bookclerk/cloud-telemetry`'s, tested and fuzzed by the Google Cloud
plugin. Setup is in [Observability](../../../../docs/server/observability.md#azure-monitor).

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
bundles it with esbuild, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../cloud-telemetry && npm ci
cd ../../crates/bookclerk-plugins/optional/observability-azure-monitor
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```
