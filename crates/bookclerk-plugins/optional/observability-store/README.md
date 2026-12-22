# Local observability store

An `observabilityDestination` plugin (id `store`) that keeps the node's
logs, spans, metrics and plugins' custom data points as Parquet in a folder of a storage destination
and answers read-only SQL over them. It is a native Rust guest with no
network grant (`[observability] store = true`).

- The host sends it every signal the observability settings mark
  `persist`, as OTLP protobuf. `src/decode.rs` flattens each batch into
  the Arrow rows of the `logs`, `spans`, `metrics` or `data_points`
  table. `data_points` holds plugins' custom metric points as written
  (dataset, `index1`, `blob1`-`blob20`, `double1`-`double20`,
  `_sample_interval`), and `src/query.rs` reads any other lower-case
  table name as one dataset of it. Raw points are compacted like logs,
  never rolled up.
- New rows wait in memory (`src/hot.rs`) for `page_out_seconds`, or until
  a table holds `memory_mib`, then `src/files.rs` writes zstd Parquet
  files per table and hour through the `FILES` bucket (an hour too large
  to decode within one query's budget is split into several files), under
  `<table>/<yyyy>/<mm>/<dd>/<hh>/<first>-<last>-<writer>-<seq>-<bytes>[-<c|h><merge>[p]].parquet`.
  The key carries the file's time range, so a query lists only the days
  it reads and the store needs no index, and its length: an object of
  another size is a write that stopped short, which every store skips
  and the maintenance pass deletes. A failed write keeps the files
  already written and puts only the rows of the unwritten hours back in
  memory, so a row is never both written and held. (A page-out
  cancelled after the bucket took a file but before it answered puts
  that file's rows back too, so they can end up in two stored files and
  a later query, or a merge of the hour, counts them twice; that trade
  keeps them from being lost.) A
  query skips files this process
  started after it read memory, so a page-out running alongside it cannot
  count rows twice.
- `query` (`src/query.rs`) loads the tables a query names, from memory
  and from the files whose range overlaps the request (at most 64 MiB of
  files that decode to at most 256 MiB of rows in range), and runs it in DataFusion with DDL, DML and `SET` refused and a 128 MiB
  memory cap. `src/functions.rs` adds `attribute(attributes, key)`, which
  reads one attribute out of a record's JSON. The web app's built-in
  dashboards (`ui/src/lib/observability-dashboards.json`) run in this
  crate's tests, so a change that breaks one fails here.
  `extraRows` and `skipKeys` add other replicas' unwritten rows.
- `hotRows` answers another node's query with this replica's unwritten
  rows as Parquet when they fit the request's `maxBytes` (the asking
  node's share of 256 KiB for each replica it asks, never more than
  `maxObservabilityHotRowsBytes`; the keys it lists in `skipKeys` count
  toward it), else pages them out and answers `pagedOutFiles` with an
  `after:` key that names every file they went to. The asker reads those
  files last (`pagedOutKeys`) and names the ones past its limits in
  `omittedKeys` rather than refuse the query. A page-out
  that fails, or one that drops rows because memory filled meanwhile,
  answers `unavailable`, and the asker names the node partial. The
  answer is made in a task of its own, so an asker that stops waiting
  never cuts a page-out short.
- Maintenance (`src/maintenance.rs`, once an hour, planned sans-IO)
  deletes files past each table's retention, then the oldest hours past
  its size cap, and merges an hour's files per writer: `-c` compacted, or
  `-h` for metric points older than 7 days rolled up to one point per
  series and hour, either followed by a random id of 16 hexadecimal
  digits that is new for every attempt, so no key is written twice. A merged file with sequence S covers its writer's
  files of that hour with sequence up to S (`files::live_files`). A merge
  is written first under its pending key (a trailing `p`, never complete, so
  read by nothing and covering nothing); the hour is listed again, and
  only if no file it would cover is missing from its inputs, and no input
  from the hour, is it written
  under its final key. The hour is listed once more after that, and the
  file is deleted again if another store has evicted an input since; an
  eviction for the size cap likewise lists the hour again after its
  deletes and removes a merged file of what it deleted. Covered files, pending ones and files of the
  wrong length, are deleted by the first pass at least 10 minutes after
  a pass first saw them so. That grace is only for this cleanup:
  retention and the size cap delete files on the pass that finds them
  due, even one a query may be reading or one just covered. They delete
  covered files first, and keep a merged file while one it covers could
  not be deleted.
- `src/cache.rs` keeps an LRU copy of the files on the node's disk
  (`$HOME/cache`, `cache_mib`, 256 MiB by default and at most 3072 MiB),
  inside the plugin's disk grant. A file is cached once it decodes or is
  refused only for its size (which says nothing against its bytes, so a
  cached copy answers the same refusal); a file that does not decode is
  not cached, and a cached copy that no longer decodes is dropped and
  read again.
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
