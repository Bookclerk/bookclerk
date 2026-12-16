# @bookclerk/cloud-telemetry

The code Bookclerk's observability destination plugins share, as
TypeScript source each guest bundles into its own `modules/index.js` at
build time. The cloud destinations (`cloudwatch`, `google_cloud` and
`azure_monitor`) use:

- `send`: posts one host-encoded OTLP protobuf batch, gzipped, and maps the
  receiver's answer to an observability outcome.
- `oauth`: reads an OAuth 2.0 access-token reply (Google's token endpoint
  and metadata server, Microsoft Entra ID and the Azure instance metadata
  service all answer in this shape) and caches the token in the isolate
  until shortly before it expires.
- `resource`: adds OTel resource attributes a platform files data by
  (Google's project and location, Application Insights' application ID)
  to a host-encoded export request without decoding the rest of it.

The records destinations (`loki`, `splunk_hec`, `syslog` and `gelf`) use:

- `destination`: the server a network setting names once the operator
  approved it, URL and `host:port` parsing, and a host batch read as a
  records document.
- `http`: posts one body, optionally gzipped, and judges the answer by its
  status (`2xx` taken; `408`, `429`, `500`, `502`, `503` and `504` retried
  after `Retry-After`; anything else refused).
- `stream`: writes one batch over a TCP or TLS connection from the SDK's
  `connect()`, mapping a refused destination or certificate to `failed`
  and anything else to `retry`.

Nothing here loads at run time on its own; the host provides only the plugin
SDK. The Google Cloud guest's tests and fuzz targets
(`crates/bookclerk-plugins/optional/observability-google-cloud/test/`)
cover the cloud modules; the syslog guest's `test/telemetry.test.ts`, the
Splunk HEC guest's `hec_answer` fuzz target and the records guests'
entrypoint tests cover the rest.
