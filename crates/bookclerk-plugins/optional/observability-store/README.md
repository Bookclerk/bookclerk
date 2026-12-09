# Local observability store

An `observabilityDestination` plugin (id `store`) that keeps the node's
logs, spans and metrics as Parquet in a folder of a storage destination
and answers read-only SQL over them. It is a native Rust guest with no
network grant (`[observability] store = true`).

- The host sends it every signal the observability settings mark
  `persist`, as OTLP protobuf. `src/decode.rs` flattens each batch into
  the Arrow rows of the `logs`, `spans` or `metrics` table.
- New rows wait in memory (`src/hot.rs`) for `page_out_seconds`, or until
  a table holds `memory_mib`, then `src/files.rs` writes one zstd Parquet
  file per table and hour through the `FILES` bucket, under
  `<table>/<yyyy>/<mm>/<dd>/<hh>/<first>-<last>-<writer>-<seq>.parquet`.
  The key carries the file's time range, so a query lists only the days
  it reads and the store needs no index. A failed write keeps the files
  already written and puts only the rows of the unwritten hours back in
  memory, so no row is ever in both. A query skips files this process
  started after it read memory, so a page-out running alongside it cannot
  count rows twice.
- `query` (`src/query.rs`) loads the tables a query names, from memory
  and from the files whose range overlaps the request (at most 64 MiB of
  files that decode to at most 256 MiB of rows in range), and runs it in DataFusion with DDL, DML and `SET` refused and a 128 MiB
  memory cap.
- Retention deletes files older than each table's days once an hour.
- The host keeps the store running rather than asleep. When the host
  stops it (SIGTERM on Unix), the store spends up to four seconds writing
  what it holds while its bucket still answers (`src/main.rs`). On
  Windows the host stops a guest by closing its transport, so rows not
  yet paged out are lost there.

Setup, the settings, the tables and the query routes are in
[Observability](../../../../docs/server/observability.md#the-local-store).

## Develop

```sh
cargo test -p bookclerk-plugin-observability-store
cargo plugin -- check crates/bookclerk-plugins/optional/observability-store
```
