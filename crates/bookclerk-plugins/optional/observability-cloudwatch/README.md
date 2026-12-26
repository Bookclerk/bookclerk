# Amazon CloudWatch observability destination

An `observabilityDestination` plugin (id `cloudwatch`) that sends the
library's logs to CloudWatch Logs, its spans to X-Ray and its metrics to
CloudWatch, through each service's OTLP endpoint. It runs in `workerd`.

- The host batches, redacts and encodes each signal as one OTLP protobuf
  export request; the plugin gzips it and makes one `POST` per batch,
  never following a redirect.
- Requests are signed with SigV4 (services `logs`, `xray` and
  `monitoring`) using the access key in the settings or, without one,
  the AWS credentials the host shares (`BOOKCLERK_PLUGIN_CLOUDWATCH__AWS_*`
  variables, `~/.aws` files, the ECS or EC2 role). A CloudWatch API key
  set for a signal is sent as a bearer token instead.
- Logs need a log group that exists; spans go to `aws/spans` unless a
  group of your own is set.
- `health` checks the settings without a request. Nothing is logged.

The credential chain and signer are `@bookclerk/bucket-store`'s, shared
with the `s3` plugin; the `POST` is `@bookclerk/cloud-telemetry`'s.
Setup is in [Observability](../../../../docs/server/observability.md#amazon-cloudwatch).

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
bundles it with esbuild, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../bucket-store && npm ci
cd ../cloud-telemetry && npm ci
cd ../../crates/bookclerk-plugins/optional/observability-cloudwatch
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```
