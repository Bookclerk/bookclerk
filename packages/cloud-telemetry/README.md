# @bookclerk/cloud-telemetry

The code the cloud observability destination plugins (`cloudwatch`,
`google-cloud` and `azure-monitor`) share, as TypeScript source each guest
bundles into its own `modules/index.js` at build time:

- `send`: posts one host-encoded OTLP protobuf batch, gzipped, and maps the
  receiver's answer to an observability outcome.
- `oauth`: reads an OAuth 2.0 access-token reply (Google's token endpoint
  and metadata server, Microsoft Entra ID and the Azure instance metadata
  service all answer in this shape) and caches the token in the isolate
  until shortly before it expires.
- `resource`: adds OTel resource attributes a platform files data by
  (Google's project and location, Application Insights' application ID)
  to a host-encoded export request without decoding the rest of it.

Nothing here loads at run time on its own; the host provides only the plugin
SDK. The Google Cloud guest's tests and fuzz targets cover this package
(`crates/bookclerk-plugins/optional/observability-google-cloud/test/`).
