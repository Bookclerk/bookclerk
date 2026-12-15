# Syslog observability destination

An `observabilityDestination` plugin (id `syslog`) that sends the library's
logs to a syslog receiver such as rsyslog, syslog-ng or a SIEM's collector,
as RFC 5424 messages over TLS (RFC 5425) or plain TCP (RFC 6587). It runs
in `workerd`.

- The host batches and redacts logs and hands them as a records document
  (`encoding = "records"`); the plugin formats each record with the SDK's
  `syslogLine`, frames it by octet counting (`syslogFrame`) and writes the
  whole batch over one connection opened with the SDK's `connect()`.
- PRI is the `facility` setting and the record's level; HOSTNAME and
  APP-NAME default to the node's host name and the service name. One
  structured data element (`bookclerk@32473`) carries the trace and span
  IDs, the scope and each attribute. A message longer than `max_bytes`
  loses the end of its text, then its structured data.
- With `tls` on (the default) the host's egress relay speaks TLS and checks
  the receiver's certificate; a certificate that does not verify, a
  receiver that refuses the handshake or one the operator has not
  approved fails the batch. Any other connection failure, a handshake cut
  short included, is retried. Syslog over a stream has no answer, so a
  batch whose bytes were all written counts as delivered.
- `health` checks the settings without connecting. Nothing is logged: a
  batch is the library's own telemetry.

The connection handling is `@bookclerk/cloud-telemetry`'s `sendStream`.
Setup is in [Observability](../../../../docs/server/observability.md#syslog).

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
bundles it with esbuild, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../cloud-telemetry && npm ci
cd ../../crates/bookclerk-plugins/optional/observability-syslog
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```
