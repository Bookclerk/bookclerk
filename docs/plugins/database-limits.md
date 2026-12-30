# Working within database limits

A plugin's `[[databases]]` binding talks to its database through the host,
and every request and reply crosses the plugin boundary as a bounded
message. This page explains which limits apply, how the SDKs keep ordinary
code under them, and what to do when a result or a batch is larger than one
message.

The SQL contract defines the limits themselves; see
[Advertised numeric limits](sql-contract/v1.md#advertised-numeric-limits) and
[Streamed results](sql-contract/v1.md#streamed-results). This page is about
using them from a plugin.

## The limits a plugin meets

Every database session advertises its caps as `DbCapabilities`, and a
binding's `limits()` returns them. The ones that shape plugin code:

| Limit | What it bounds |
| --- | --- |
| `maxRequestBytes` | One encoded request: the statements, their binds and the retry identity |
| `maxStatements` | Statements in one request (`batch()` or `exec()`) |
| `maxPayloadBytes` | One statement: its SQL and bound values together (at least 128 KiB) |
| `maxBinds` | Bind parameters in one statement |
| `maxCellBytes` | One TEXT or BYTES cell in a reply |
| `maxResultRows` / `maxResultBytes` | A reply read inline: rows and encoded bytes per statement |
| `maxAtomicResultBytes` | A reply read inline: encoded bytes for the whole reply |
| `maxStreamedResultBytes` / `maxStreamedResultRows` | A reply read as a stream: bytes for the whole reply and rows per statement. `0` on both means the session does not stream |

First-party sqlite and Postgres stream up to 64 MiB and 250 000 rows. Every
adapter accepts at least the
[contract minimums](sql-contract/v2.md#minimums).

Any cap that is hit fails the whole call with one typed error: a
`PluginError` whose `code` is `limit_exceeded` and whose `limit` carries
`limit` (the capability name), `cap` and `used`. Results are never
truncated, and a batch that fails a cap is not committed.

```ts
try {
  await env.DB.prepare("SELECT * FROM books").all();
} catch (err) {
  if (err instanceof PluginError && err.limit?.limit === "maxStreamedResultBytes") {
    // The result is too large even for the streamed budget: narrow the query.
  }
  throw err;
}
```

In Python the same error is `PluginError` with `err.code == "limit_exceeded"`
and `err.limit.limit`; in Rust it is `PluginError` with
`err.code == PluginErrorCode::LimitExceeded` and `err.limit()`. A workerd
author isolate gets the same typed error even though its binding crosses
Workers RPC to the adapter isolate: the error travels inside the reply (see
[Database errors between the isolates](../internals/workerd-bridge.md#database-errors-between-the-isolates)).

## Reads: `all()` streams when the session can

`prepare(sql).all()`, `raw()`, `first()` and `run()` work as they do on a
Workers D1 binding.
Behind them the SDK fetches the session's limits once per invocation and,
when the session advertises a streamed budget, reads every row-returning
statement through `GuestDatabase.executeStreamed`. The result arrives as a
sequence of frames that the SDK reassembles into the same `D1Result`, so a
page of enriched rows that would not fit one inline reply is one call, one
statement and one snapshot. The code does not change:

```ts
const { results } = await env.DB.prepare("SELECT id, title FROM books").all();
```

On a session that does not stream, or on a host that answers
`executeStreamed` with `unsupported`, the SDK reads inline and the inline
caps apply.

> [!NOTE]
> Streaming changes how a result crosses the boundary, not how much the
> adapter may return. A result past `maxStreamedResultBytes` or
> `maxStreamedResultRows` still fails closed with `limit_exceeded`, and the
> SDK stops decoding as soon as the budget is passed. Statement `maxRows`
> (`as_first()` / `asFirst()`) stays available as a hard row cap.

### Row at a time: `iterate()`

When a plugin walks a large result without needing it all at once, use
`iterate()`. It issues the same single-snapshot streamed read as `all()` but
yields each row as its frame is decoded, so memory stays at one frame
rather than the whole result. There is no key to page by and no `OFFSET`
that skips or repeats rows under concurrent writes.

```ts
for await (const row of env.DB.prepare("SELECT id, path FROM edition_files").iterate()) {
  await check(row.path);
}
```

```python
async for row in self.env.DB.prepare("SELECT id, path FROM edition_files").iterate():
    await check(row["path"]["value"])
```

```rust
let mut rows = db.prepare("SELECT id, path FROM edition_files").iterate(None);
while let Some(row) = rows.next().await {
    check(&row?["path"]).await?;
}
```

The loop fails with the same `limit_exceeded` as `all()` when the result
passes the streamed budget, after handing out the rows that fit. On a
session that does not stream the rows come from one inline `all()`.
`iterate()` is available in all three SDKs. In Rust it returns a
`RowStream` whose `next()` yields each row as a column name to value map;
nothing is sent until the first `next()`, and dropping the stream stops the
read.

## Writes: `batch()` is one transaction, `chunk()` splits a list

`batch([...])` and `exec("...")` run their statements as one transaction,
all or nothing, as D1 documents them. One request is bounded by
`maxStatements` and `maxRequestBytes`, so a long list of statements has to
be split into requests that fit. `chunk()` does only that:

```ts
const inserts = rows.map((r) => env.DB.prepare("INSERT INTO seen (id) VALUES (?)").bind(r.id));
for await (const batch of env.DB.chunk(inserts)) {
  await env.DB.batch(batch);
}
```

```python
inserts = [self.env.DB.prepare("INSERT INTO seen (id) VALUES (?)").bind(r["id"]) for r in rows]
async for batch in self.env.DB.chunk(inserts):
    await self.env.DB.batch(batch)
```

```rust
for batch in db.chunk(inserts, None).await? {
    db.batch(batch, None).await?;
}
```

Each batch is atomic; the loop is not. If a later batch fails, the earlier
ones stay committed, and the plugin decides whether to retry or to record
how far it got (a job checkpoint is the usual place, and
[`writeChunks()`](#resumable-writes) does the bookkeeping). `chunk()` uses the
session's `maxStatements` and `maxRequestBytes` (the binding's own request
cap, when it has one, tightens the latter); pass explicit caps to split
smaller, or when the host predates `limits()`, and explicit zeros to get one
batch. A single statement that is larger than the request cap is yielded on
its own, so `batch()` reports the typed error for that statement instead of
the split hiding it. Batches are sized with the UUID-shaped retry id the
binding mints, so a caller-chosen retry id that is longer leaves that much
less room.

> [!NOTE]
> There is no guest-side transaction API. A plugin that needs several
> statements to commit together puts them in one `batch()`; a plugin that
> needs more statements than one request holds restructures the work, for
> example by inserting from a staging table in one statement.

## Writing many rows

When every statement has the same SQL and only the values change, bind
the rows to one statement instead of preparing one statement per row.
`bindEach(rows)` (`bind_each(rows)` in Python and Rust) makes an
execute-many statement: it runs once per row, in order, as one statement
of its batch, so a thousand inserts take one statement of one request.

Each cell is a tagged `DbValue`, as for `bind()`:

```ts
const insert = env.DB.prepare("INSERT INTO seen (id, title) VALUES (?, ?)").bindEach(
  rows.map((r) => [
    { kind: "int64", value: BigInt(r.id) },
    { kind: "text", value: r.title },
  ]),
);
const [result] = await env.DB.batch([insert]);
// result.meta.changes is the total across every row
```

```python
insert = self.env.DB.prepare("INSERT INTO seen (id, title) VALUES (?, ?)").bind_each(
    [
        [{"kind": "int64", "value": r["id"]}, {"kind": "text", "value": r["title"]}]
        for r in rows
    ]
)
[result] = await self.env.DB.batch([insert])
```

```rust
let insert = db
    .prepare("INSERT INTO seen (id, title) VALUES (?, ?)")
    .bind_each(
        rows.iter()
            .map(|r| vec![DbValue::Int64(r.id), DbValue::Text(r.title.clone())])
            .collect(),
    );
let results = db.batch(vec![insert], None).await?;
```

- `run()` reports the summed `changes`; with `RETURNING`, `all()` returns
  every row's returned rows in row order.
- Each row binds the same type at each position (or `NULL`). Mixing an
  integer and text at one position is refused with `invalid_params`.
- One statement holds at most the session's `maxParameterSets` rows (at
  least 1,000 under v2), and its encoded bytes must fit the request like
  any other statement. Split a longer row list into several `bindEach`
  statements first: `chunk()` splits a list of statements into requests,
  never one statement's rows, so it cannot rescue a statement that is
  over either cap.
- Only writes take rows: a `SELECT` or DDL with `bindEach` is refused.
  An empty row list is refused too, so a forgotten filter cannot turn
  into a silent no-op.
- The result is the same as one statement per row in the same batch.
  Adapters that advertise `bulkInsert` lower a plain `INSERT … VALUES`
  to multi-row inserts; see
  [Execute-many](sql-contract/v2.md#execute-many).

## Resumable writes

`writeChunks()` (`write_chunks()` in Python and Rust) runs the `chunk()`
loop for you and tells you how far it got, so a long write can stop and
carry on later without writing anything twice:

```ts
// `checkpoint.writeKey` was made (a random UUID) and saved before the
// first batch; see step 1 below.
const progress = await env.DB.writeChunks(inserts, {
  key: checkpoint.writeKey,
  from: checkpoint.next ?? 0,
  stop: () => Date.now() > deadline,
});
if (!progress.done) {
  job.suspend({ checkpoint: { writeKey: checkpoint.writeKey, next: progress.next } });
  return;
}
```

```python
progress = await self.env.DB.write_chunks(
    inserts, key=checkpoint["write_key"], start=checkpoint.get("next", 0),
    stop=lambda _next: time.monotonic() > deadline,
)
```

```rust
let progress = db
    .write_chunks(inserts, checkpoint.next, &checkpoint.write_key, None, |_| {
        Instant::now() > deadline
    })
    .await?;
```

1. Give the write a key of its own before its first batch (a random UUID
   works) and save it, for example in the job's checkpoint, so every
   later call passes the same key.
2. Build the same list of statements on every call. `from` (`start` in
   Python) is how many of them are already committed; pass `0` the first
   time.
3. The helper commits the batches `chunk()` makes from that point on.
   Before each batch it asks `stop`; returning true pauses there.
4. It returns `next`, the statements committed so far, and `done`. Store
   `next` in your checkpoint and pass it back as `from` to resume.
5. When a batch fails, the error carries `next` too (`WriteChunksError`).

Each batch is sent with an operation id made from `key` and the batch's
offset, so a resent batch has the same id as the first try. If a batch
committed but its reply was lost, resuming from the last `next` sends it
again and the host replays the stored result instead of writing the rows a
second time. For that to hold, `key` must name one write on every run
(at most 256 bytes), and the list and the caps must stay the same between
calls with that key. Otherwise a resent batch no longer matches what was
stored and the host answers `conflict`. A key must also never name a
second write: the job's idempotency key repeats for every fire of a
schedule, so on its own it would replay an earlier fire's receipts, and
the job's `id` names one attempt and changes on resume. A UUID saved
before the first batch is neither; one made fresh on a retry would not
find the earlier receipts.

> [!NOTE]
> The host keeps a batch's receipt for 24 hours. A batch resent after that
> finds no receipt and runs again, so a write that may pause for longer
> should use statements that are safe to repeat (`INSERT OR IGNORE`, an
> upsert, or an update to fixed values) or record its own progress in the
> same batch as its rows.

The id is the first 16 bytes of SHA-256 over
`bookclerk-write-chunks`, a zero byte, the key, a zero byte and the offset
in decimal, written as a UUID. Every SDK derives the same id, and it is
the same length as the ids the binding mints, so batches are sized the same
way as `chunk()` sizes them.

## Sizing before sending

`limits()` returns the session's `DbCapabilities`, cached for the
invocation, so a plugin can size its own work: how many binds a statement
may carry, how many statements a request holds, how large a cell may be.
Once the session's limits are known (or the binding was created with a
request cap of its own), the SDK checks the encoded request against
`maxRequestBytes` before sending it, so an oversized request fails locally
with the same typed error the host would raise. When both caps are known the
tighter one applies, the same cap `chunk()` splits to.

```ts
const caps = await env.DB.limits();
const perStatement = Math.floor(caps.maxBinds / COLUMNS);
```

Caps on replies matter for writes too. A TEXT value up to `maxPayloadBytes`
can be written on a session whose `maxCellBytes` is smaller (the minimum
advertisement allows 128 KiB statements but 64 KiB cells), and the
row it lands in can then never be read back. Check what you store against
`maxCellBytes` before sending it.

## Interactive transactions

Host code writes as one atomic batch (`LibraryStore::execute_host_batch`),
as a named atomic operation, or as a **named store transaction** through
`LibraryStore::run_store_transaction`. Prefer the batch when one round trip
does the job; reach for a store transaction when the guarded-SQL version
would need control rows or statements nobody can review.

A store transaction:

- names the operation and its version, and carries a stable operation id
  and a fingerprint of its inputs (`StoreOperation::new`);
- runs on an adapter transaction handle, `SERIALIZABLE` on PostgreSQL and
  `BEGIN IMMEDIATE` on SQLite, that lives 2 seconds by default and 10
  seconds at most (`with_lifetime`); the adapter rolls it back when it
  expires;
- claims its receipt as its first write and records the result with it,
  so a retry or a second caller with the same id gets the committed result
  back (`StoreOutcome::replayed`) instead of running the body again. A
  receipt answers for 24 hours from when the successful attempt claimed it
  (`STORE_RECEIPT_HORIZON_HOURS`); after that the same id runs the body
  again, so a caller that may retry later than that needs its own guard
  against repeating the write;
- retries only an abort the engine marks retryable (`transaction_aborted`:
  a serialization failure, a deadlock victim, SQLite busy), at most 4
  attempts inside one operation deadline, 10 seconds unless the operation
  sets another with `with_deadline`. No attempt sends its commit once that
  deadline has passed; a commit sent just before it may reach the adapter
  and land just after it (the handle's lifetime, granted from the time left
  when the attempt began, still bounds it), and its receipt settles it;
- answers `LibraryError::OutcomeUnknown` with the operation id when commit
  was sent and no answer came back and the receipt cannot settle it yet;
  calling again with the same id resumes it.

The body runs database statements only: no plugin call, HTTP request,
media work or clock wait inside it, and side effects happen only once
`run_store_transaction` confirms the commit (it answers `Ok`, not
`OutcomeUnknown`) or through the outbox. Values a retry must
see unchanged (ids, timestamps, random tokens) are computed before the
call. `scripts/check-db-plugin-isolation.py` flags a store transaction
opened outside `bookclerk-library`'s store modules, a body passed by name
rather than inline as a closure (it could not be checked), and a body that
reads the clock, draws a random id, sleeps, fetches or spawns.

`crates/bookclerk-library/clippy.toml` still disallows
`sea_orm::TransactionTrait::begin` in the library crate, so a raw
interactive transaction fails Clippy; the store transaction's native path
(a store with no database plugin), the native-connection tools (backend
migration, backup restore) and the in-process fallbacks a store without an
atomic backend takes carry a narrow allow with the reason beside it. On an
adapter-backed connection a raw `begin()` opens a transaction handle with
the 10-second cap rather than failing, so code outside the library crate
that still uses one must start its commit within that time. A commit that
starts before the cap may finish after it.

See [transaction handles](sql-contract/v2.md#read-write-transaction-handles)
for what the adapter guarantees.

A store with no database plugin (a local tool, or a test outside the kit)
runs named atomic operations on its own SQLite connection. It holds each
plan to the shipped SQLite adapter's advertisement, request limits and
result budgets alike: a reply over `maxAtomicResultBytes`, `maxResultBytes`,
`maxResultRows` or `maxCellBytes` rolls back with the same typed
`limit_exceeded` the adapter would answer.

The backend copier below runs only against isolated test databases. A
live library is moved with the offline backup and restore in
[Switch backends](../server/database.md#switch-backends); the migrate
command and API only preview source row counts.

The copier reads tables in primary-key order, one result page at a time
(up to 256 rows). Each multi-row insert fits the destination bind limit.
When the destination refuses a multi-row insert's payload, the copier
retries it with fewer rows in the same transaction. A refused single row
ends the copy and rolls back the whole row transaction.

Plugin archives are copied one archive at a time through the chunked
writer, before the row transaction. A failed row copy leaves archives
already written in place.

## Reading columns by name in host code

The host reaches the database plugin through SeaORM's proxy connection,
and SeaORM keeps a proxy row as a map sorted by column name. A positional
read therefore sees the columns in alphabetical order, not in `SELECT`
order: `select_only().column(uuid).column(product_id).into_tuple()` puts
`product_id` in the tuple's first slot. The adapters return their columns
in order; the order is lost on the host side.

Host code reads columns by name instead:

- Several columns: a `#[derive(FromQueryResult)]` struct read with
  `into_model::<T>()`.
- One column of an entity query: `SelectColumnExt::into_column(column)`
  from `bookclerk_library::column_read`, which selects only that column.
- The only column of a raw statement's row, such as `SELECT COUNT(*)`:
  `column_read::only_column(&row)`, which refuses a row with more than one
  column.

The store code lives in `bookclerk-library`, whose `clippy.toml` disallows
`Select::into_tuple`, `QueryResult::try_get_by_index` and
`QueryResult::try_get_many_by_index` (and their trait forms), so a
positional read there fails Clippy. The workspace `clippy.toml` disallows
the tuple readers (`into_tuple`, `try_get_many_by_index`) in every crate,
since a `FromQueryResult` struct works on any connection. Adapters and the
engine executor read their own engine rows, which keep `SELECT` order, so
they may still read a single cell by index.

## Paging reads in host code

The host's own proxy reads do not stream: a read that returns more rows
than the plugin's `maxResultRows`, or more bytes than its
`maxResultBytes`, is refused with `limit_exceeded`. Host code that can
read an unbounded number of rows reads them in pages, using the helpers in
`bookclerk-library`'s `store::keyset`:

- `read_keyset` reads every row of an unordered select in keyset pages of
  at most one result page, ordered by columns that are unique together and
  `NOT NULL`. A composite key is compared as an `OR` of prefix matches,
  since row-value comparisons are outside SQL v1.
- `read_keyset_limit` reads the first `limit` rows the same way, walking
  the key in ascending or descending order: what `ORDER BY key LIMIT n`
  reads in one reply where the plugin allows it.
- `read_keyset_column` reads one unique text column of the selected rows
  as a projection, for walks that only need ids.
- `find_chunked_paged` reads a one-to-many lookup (the credits of many
  works, the listings of many editions) in chunks of ids that fit the
  bind and size limits, and each chunk in keyset pages by such a key.

A lookup by a unique key returns at most one row per key, so it reads in
chunks no wider than one reply's rows. A paged API whose caller passes a
page size reads that page in keyset pages of one reply each.

Every `IN (...)` list, read or write, starts as wide as the plugin's
`maxBinds` allows (up to 900 ids, leaving a few binds for the other
predicates) and is narrowed only until the statement fits `maxPayloadBytes`
and `maxRequestBytes` (`find_chunked`, `find_chunked_paged` and
`store::holdings::fitting_chunks`). No host code keeps a fixed narrow width
sized for the retired D1 adapter, so a large library is read in a tenth of
the statements a 90-id chunk cost.

These helpers halve a page the plugin refuses as too large and keep the smaller
size. They page by key, never by `OFFSET`: a row deleted between two page
reads would shift the later rows, and the next offset would skip one.

A value wider than one cell or statement is stored in pieces: a new
version's pieces go in first, then the owning row names that version, so a
reader never sees a version whose pieces are not all in. Plugin artifacts,
window books, the stored Discover feed and configuration documents are kept
this way. A work's description, subjects and categories go to pieces only
when one is wider than a piece or would make the work's row wider than one
reply; the row then names the pieces' version and holds an empty string for
each such text, and readers join them again
(`LibraryStore::complete_work_texts`). Titles, subtitles and cover URLs stay
in their rows.

A host write of many statements is cut into batches no larger than the
plugin's `maxStatements` and request size (`store::write_batches`), never
into a fixed number of rows per batch. Rows of one table go in as one
multi-row `INSERT` where the statement fits, rather than one statement per
row. When
the statements must commit together with a marker, such as a branch's
catalog cursor, the marker goes in the last batch, after every statement
it covers, and each earlier batch is safe to apply twice.

## Testing against the limits

A plain in-memory SQLite connection accepts `begin()` and never hits a cap,
so a test that passes on one can still fail on an external adapter. The
`bookclerk-db-testkit-store` crate opens an in-memory library that behaves
like the adapter instead (it re-exports `bookclerk-db-testkit`, which holds
the profiles, fixtures, binding database and adapter suite and does not
depend on the store):

```rust
use bookclerk_db_testkit_store::{fixtures, Profile, TestDatabase};

let db = TestDatabase::open(Profile::Minimum).await?;
let store = db.store(); // a LibraryStore: begin() is refused, batches are checked
// ... run the code under test ...
assert_eq!(db.refused_begins(), 0);
```

- **Profiles.** `Profile::FirstParty` is the shipped sqlite and Postgres
  advertisement, and `Profile::Minimum` the smallest advertisement the
  host connects to (`DbCapabilities::host_minimum()`: 128 KiB results,
  64 KiB cells, 1,000 rows and 999 binds per statement, 128 KiB statement
  payloads, 100 statements and 256 KiB per request, 100 function
  arguments, streamed reads at 16 MiB and 100,000 rows, 1,000
  execute-many sets, and one transaction or snapshot handle with the
  default lifetimes). Run host and plugin database code under
  both (`Profile::ALL`): what works on the shipped adapters
  has to work when a plugin advertises only the minimums.
- **Refused `begin()`.** The connection's `begin()` is refused the way the
  adapter refuses it, and `refused_begins()` counts the attempts. A host
  write that works on an external adapter leaves the count at zero.
- **Named atomic operations.** Job admission and claims, outbox publish
  and dispatch, user security changes and listing links go the way the
  plugin host sends them to an adapter: compiled to one typed batch,
  admitted against the profile, run through the same executor and read
  back from the typed reply. They never take the in-process `begin()`
  fallback a store without a database plugin uses, so a named operation
  the adapter would refuse fails in the test too.
- **Plain reads held to the result caps.** A read outside a batch is held
  to the profile's `maxResultRows`, `maxResultBytes` (the streamed budget
  when the profile streams) and `maxCellBytes`, the way the plugin host's
  proxy holds it, so a listing that returns more rows than one reply
  allows, or a value stored wider than one cell, fails in the test with
  the adapter's `limit_exceeded`. Page such reads by key (see
  [Paging reads in host code](#paging-reads-in-host-code)) and store such
  values in pieces. A test's own look at the tables, which no plugin
  serves in production, goes through `uncapped(...)`.
- **Plain statements type-checked.** A read or write outside a batch is
  checked against the host schema before SQLite sees it, as the plugin
  host's proxy checks it. SQL that SQLite runs but the
  [SQL contract](sql-contract/v1.md) leaves out, such as
  `COUNT(DISTINCT x)`, fails in the test instead of in production. The
  simpler libraries tests open (`open_memory`, `open_library`,
  `open_store` and `open_store_memory`) make the same check. A test's own
  SQL that only SQLite understands goes through `uncapped(...)`.
- **Every cap applied.** Each host batch is admitted against the profile
  (`maxStatements`, `maxBinds`, `maxPayloadBytes`, `maxRequestBytes`), run
  as one transaction under its result caps and its reply checked, so a
  test sees the same typed `limit_exceeded` error the adapter answers.
  `batch_sizes()` lists the statement count of every batch sent.
- **Round trips.** `read_tally()` counts the store's plain reads so far:
  statements, rows and encoded bytes, leaving out a test's own `uncapped`
  reads. A test takes one before and one after the code it measures and
  holds the difference (`ReadTally::since`) to a budget, so a change that
  reads more of the library fails there; with the length of
  `batch_sizes()` it is every round trip the store made.
- **Faults.** `lose_next_replies(n)` applies the next `n` batches but loses
  their replies, so the caller sees `unavailable` and a retry has to be
  idempotent; `lock_next_requests(n)` refuses the next `n` batches with
  SQLite lock contention before anything is applied.
- **Fixtures.** `fixtures::description_near_cell_cap`,
  `fixtures::multibyte_text` and `fixtures::rows_over_result_cap` build
  rows sized from the advertisement (multibyte text so byte and character
  counts differ, wide JSON so a listing exceeds `maxResultBytes`), and
  `paging::assert_pages_match_full` checks that a paged listing returns
  what the unpaged one does (`assert_pages_match_full_within` bounds the
  walk for a listing that skips rows it cannot read).
- **Plugin batches.** `execute_batch(request)` runs one host-authored
  `ExecuteRequest` through the profile, for tests that drive the adapter
  contract directly.

Inside `bookclerk-library` the same kit is `test_support::ProfileStore`,
which the store tests open their fixtures from, and
`test_support::paging` holds the paged-listing checks the kit re-exports.
Every paged listing of the store (book pages, job claim candidates,
dispatched and missing-delivery events, storage-scan identities, Discover
candidates) has a test that walks it under every profile and compares the
walk with the unpaged read. Ordinary SeaORM reads through the connection
are held to the engine proxy's first-party caps, as on the shipped sqlite
adapter.

### Starting from the finished schema

Applying the library schema to an empty database is most of a short
database test. `bookclerk-plugin-database-sqlite` (feature `host-helpers`)
does it once per test binary, keeps the result under
`target/tmp/library-schema/`, and copies it for every test after that.
`TestDatabase`, `ProfileStore` and the other kits start this way. A test
that needs a connection of its own calls one of these instead of opening
an empty database and applying the schema:

- `open_memory()`: an in-memory library.
- `open_library(path)`: a library file, created when it is missing. An
  existing file is opened as it is.

The copy belongs to one build of one test binary, so a schema change never
meets an old one. A test of the schema or of a migration still opens an
empty database with `sqlite::open` and applies the schema itself.

### A plugin's own binding

A plugin's `env.DB` is a `[[databases]]` binding: an isolated unit the host
serves through the deployed adapter, scoped to the plugin's own tables.
`bookclerk_db_testkit::BindingDatabase` opens one in memory under a
profile, applies the plugin's `databaseMigrations` registration the way
enrollment does, and serves the `GuestDatabase` methods the host serves,
so a plugin's SQL meets the caps, the typed `limit_exceeded` error and the
binding-owned scope before it meets a real adapter.

Each migration is applied as one batch of its operations plus three host
statements, held to the profile's `maxStatements` as enrollment holds it
to the adapter's. Under `Profile::Minimum` a migration of more than 97
operations is refused with `limit_exceeded` and told to split. The SDKs
check a registration the same way without a database:
`require_plugin_migration_apply_fits` (Rust),
`requirePluginMigrationApplyFits` (TypeScript) and
`require_plugin_migration_apply_fits` (Python), against the host minimum
unless you pass an adapter's cap.

The TypeScript and Python SDKs reach the same binding from a test suite.
`createTestDatabase({ profile })` spawns the `bookclerk-db-testkit` binary
(`cargo build -p bookclerk-db-testkit` in the workspace; `BOOKCLERK_DB_TESTKIT`
names it, else it is looked up on `PATH`), which serves the binding over
the granted channel a workerd isolate already speaks and exits when the
test closes it:

```ts
import { createTestDatabase, TEST_DATABASE_PROFILES } from "@bookclerk/plugin-sdk/testkit";

for (const profile of TEST_DATABASE_PROFILES) {
  const db = await createTestDatabase({ profile, migrations: MIGRATIONS });
  try {
    await db.binding.prepare("INSERT INTO notes (id, body) VALUES (?, ?)").bind(id, body).run();
    const { results } = await db.binding.prepare("SELECT id, body FROM notes ORDER BY id").all();
  } finally {
    await db.close();
  }
}
```

```python
from bookclerk_plugin_sdk.testkit import TEST_DATABASE_PROFILES, create_test_database

for profile in TEST_DATABASE_PROFILES:
    async with await create_test_database(profile=profile, migrations=MIGRATIONS) as db:
        await db.binding.prepare("INSERT INTO notes (id, body) VALUES (?, ?)").bind(id, body).run()
        rows = (await db.binding.prepare("SELECT id, body FROM notes ORDER BY id").all())["results"]
```

`db.binding` is the D1-shaped binding the plugin gets on `env`; `db.limits()`
is the profile's advertisement. The default profile is `minimum`, the
strictest; run the suite under both. A registration that fails the
BookclerkSQL proof, or a profile the kit does not know, is refused before
the binding is handed out, with the kit's message.

### The suite under every profile

`bookclerk-plugin test <dir>` (`cargo plugin -- test <dir>` in a Bookclerk
checkout) runs the plugin's own test runner once per profile. It picks
`npm test` when `package.json` has a `test` script, else `python -m pytest`
when `pyproject.toml` exists, else `cargo test`, and hands each run
`BOOKCLERK_DB_TESTKIT` (the kit binary: `BOOKCLERK_DB_TESTKIT` itself, a
`bookclerk-db-testkit` beside the CLI, or one on `PATH`) and
`BOOKCLERK_DB_TESTKIT_PROFILE`, which `createTestDatabase()` and
`create_test_database()` take as their default profile, and which a Rust
suite reads with `bookclerk_db_testkit::selected_profile()` before it
opens its `TestDatabase` or `BindingDatabase`. So a suite written with the
default profile runs under `first-party` and `minimum`; one that
opens a fixed profile passes both runs while testing only that one:

```sh
cargo build -p bookclerk-db-testkit
cargo plugin -- test examples/plugins-echo-workerd-ts
cargo plugin -- test examples/plugins-echo-workerd-python   # pytest, with the Python SDK importable
cargo plugin -- test examples/plugins-echo-native-rust      # cargo test
cargo plugin -- test . --profile minimum -- --grep notes   # one profile, runner arguments after --
```

Every profile runs even after one fails, and the report names the ones
that did. CI runs `bookclerk-plugin test` on every example that declares
`[[databases]]` and has a suite the command can run, a `test` script in
`package.json`, a `pyproject.toml` or a `Cargo.toml` (the
`plugin_examples` check; see [CI](../contributing/ci.md)).

`cargo test-staged` covers the migrations of every staged plugin
the same way: the registration each `[[databases]]` binding answers is
applied on a plugin-owned unit under every profile, so a migration the
minimum advertisement refuses fails there rather than at enrollment on an
operator's adapter.

### A worked example

`examples/plugins-echo-workerd-ts/` keeps a `notes` table on its `DB`
binding and follows this page end to end:

- `src/notes.ts` registers the table through `databaseMigrations`, writes
  with `chunk()` and `batch()` (reporting how many notes the committed
  batches stored when a later one fails), refuses a note past
  `maxCellBytes` before sending it, and handles `limit_exceeded` by its
  `limit`.
- Its `listNotes()` reads with one `iterate()` when the session streams.
  When it does not, it pages by `id` (never `OFFSET`), sized from
  `maxResultRows`, halved when a page passes `maxResultBytes` and grown
  back after a full page.
- `test/notes.test.ts` and `test/index.test.ts` open the binding with
  `createTestDatabase()` and size every assertion from `db.limits()`, so
  the same suite passes under `first-party` and `minimum`.

`examples/plugins-echo-workerd-python/` is the same example in Python:
`modules/notes.py` registers the table through `database_migrations`,
handles a refusal by `PluginError.limit`, and reads with `iterate()` or
the same key-paged walk. Its `tests/` open the binding with
`create_test_database()` and run under pytest, which `bookclerk-plugin
test` picks from its `pyproject.toml`.

`examples/plugins-echo-native-rust/` is the native Rust version:
`src/notes.rs` answers `database_migrations` for the `DB` binding, reads
`PluginError::limit()`, and its `NotesReader` reads with
`PreparedStatement::iterate()` or the same key-paged walk. Its `tests/`
open the binding with `bookclerk_db_testkit::BindingDatabase` under
`selected_profile()` and run under `cargo test`.

### A database adapter's own suite

The profiles above serve code that *uses* a database. An adapter plugin
(an `entrypoints = ["databaseAdapter"]` guest) is held to the same contract
from the other side by `bookclerk_db_testkit::adapter`. Point it at the
adapter open on an empty unit and it drives that unit through the public
`Database` / `AdapterDatabaseSession` surface the way the host drives a
plugin's binding: it applies the binding bootstrap and a migration, then
runs every guest batch through the host's authorization, receipt wrap and
reply checks.

```rust
use bookclerk_db_testkit::assert_adapter_conforms;

// `database` is any `bookclerk_plugin_abi::Database`: the adapter value in
// process, or the RPC client of the spawned guest.
assert_adapter_conforms(&database).await;
```

`run_adapter_suite` returns the report instead of panicking. Each case
passes, fails with the reason, or is skipped when an earlier case it needs
failed or the advertisement makes it unreachable. The host checks every
reply against the caps as well, so the limit cases also fail an adapter
that returns an oversized result and leaves the refusal to the host:

| Case | The adapter must |
| --- | --- |
| `capabilities` | Meet the host minimums, declare `schemaMigrations`, and answer the same advertisement on every call and every session |
| `bootstrap` | Apply the binding bootstrap and a plugin migration as typed atomic batches |
| `values` | Return every value as the variant it was written: `Int64` extremes, `Float64`, multibyte and `b64:` text, bytes, `Boolean` and typed NULL |
| `atomic_batch` | Leave nothing of a batch whose last statement fails |
| `max_statements` / `max_binds` | Accept a batch of exactly `maxStatements` statements, and a statement with `maxBinds` binds, or with as many as `maxPayloadBytes` / `maxRequestBytes` admit when that is fewer (as on every first-party adapter) |
| `result_rows` | Return `maxResultRows` rows, refuse one more with `limit_exceeded` (`maxResultRows`) instead of truncating or returning it, refuse a retry under the same operation id the same way, and serve that retry once the data fits |
| `cell_bytes` / `result_bytes` | Round-trip a cell as wide as one bind can carry (up to 32 KiB), and refuse a cell built past `maxCellBytes` or a result past the inline byte caps with `limit_exceeded` |
| `streamed` | Answer `executeStreamed` with the same rows as `execute`, and with a result past `maxResultRows` (an advertisement without a streamed budget already fails `capabilities`, since v2 requires one) |
| `receipt_replay` / `receipt_conflict` | Replay a retried batch's first reply without applying it again (the retry after a lost reply), and refuse the same operation id with another request as `conflict` |
| `transaction` | Show a transaction handle its own uncommitted writes, publish them only on `commitTransaction`, discard them on `rollbackTransaction` and `closeHandle`, and treat rolling back an ended id as success ([v2 handles](sql-contract/v2.md#read-write-transaction-handles)) |
| `snapshot` | Read through a snapshot handle, refuse a write on it with `invalid_params`, and keep its point in time while another batch commits. Skipped when that batch cannot commit while the snapshot is open (one SQLite connection serializes it) |
| `handle_security` | Refuse an ended, a forged and another session's handle id with `not_found` on `executeOnHandle` and `commitTransaction` |
| `close` | Close the session cleanly |

To run it against the shipped artifact rather than the adapter value,
`adapter::NativeAdapter::spawn` starts a native guest binary, `open`s its
`databaseAdapter` with the connect params you pass (for a binding, the
same `DbConnectParams` the host sends) and hands back the RPC client. It
runs the guest unconfined and without the `bookclerk-workerd` front door,
so it is for tests only.

The first-party adapters run the suite in CI: sqlite in process and as its
guest binary, Postgres as its guest binary against every supported major
(the `postgres` check's `adapter_conformance` step).

## Checklist

- Read with `all()`; the SDK streams when it can, and the result is still
  one snapshot.
- Walk a large result with `iterate()` instead of paging with `OFFSET`.
- Split long writes with `chunk()` and keep each `batch()` to what must
  commit together.
- Handle `limit_exceeded` by its `limit`, not by matching the message.
- Prefer narrower queries over larger budgets: the caps are the adapter's,
  and another adapter's may be as small as the minimums.
- Test under every `bookclerk-db-testkit` profile, and keep
  `refused_begins()` at zero.
- In host code, read columns by name, never by position, and page any read
  that can return more than one result page by key.
- Writing an adapter: pass `bookclerk_db_testkit::assert_adapter_conforms`
  on an empty unit.
