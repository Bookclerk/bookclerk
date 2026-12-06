# ADR: BookclerkSQL v2 transactions and D1 retirement

- **Status:** Proposed
- **Date:** 2026-12-06
- **Supersedes in part:** [SQL database contract](sql-database-contract.md)
  (D1 as a supported backend, host minimums that D1 can satisfy, and the
  host-private interactive `begin` proxy), and the AGENTS.md invariant
  that host writes never open an interactive transaction.
- **Related:** [#1634](https://github.com/Bookclerk/bookclerk/issues/1634),
  [BookclerkSQL v1](../plugins/sql-contract/v1.md),
  [Event delivery model](event-delivery-model.md),
  [Schema versioning](schema-versioning.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

BookclerkSQL v1 was designed around Cloudflare D1 as the most restrictive
primary database. D1 set most of its shape:

- **Minimum limits.** The host connects to any adapter that advertises
  at least 32 binds, 3,667-byte statements (D1's proven payload), 1 KiB
  cells, 4 KiB results, one row per statement and 64 KiB requests. Host
  code pages, chunks and splits values into pieces to fit those
  minimums, and `bookclerk-db-testkit`'s `Profile::Minimum` and
  `Profile::D1` hold every database test to them.
- **No interactive transactions.** D1's HTTP API cannot hold a `BEGIN`
  open across requests, so every host write is one atomic batch or a
  named atomic operation. The Dec 2 backup decision added "never hold a
  transaction across RPC calls" for the same reason.
- **D1-only machinery.** The lowered-statement proof, `RETURNING` limits,
  read-only receipt finalizing, the export dump loader and its fuzz
  target, the staged-database rebind and the D1 token setup exist only
  for D1.

Measurements on Dec 3 showed an idle daemon sends about 366 database
requests a minute. D1's REST quota is 240 a minute per token, so an idle
library already exceeds it. A Worker gateway would remove that transport
limit but not D1's transaction model or its serialized execution. The
owner decided on Dec 6 that D1 is not worth supporting as the library
database, so host SQL is no longer restrained by it.

Removing D1 does not remove every reason for the no-`begin()` rule:

- The database adapter is a separate, jailed process. In an interactive
  transaction each statement is a Cap'n Proto round trip made while locks
  are held.
- SQLite has one writer. A slow host task that holds a write transaction
  blocks every other writer in the library.
- A handle that can stay open makes it easy to hold a transaction across
  a plugin call, an HTTP request or media work by accident.

Today `plugin_host.capnp` already carries a host-private
`HostAdapterDatabaseSession.begin` for the SeaORM proxy, but the workerd
front door refuses it (`unsupported: interactive adapter transactions`),
so it is dead in production and the testkit's `BeginGate` mirrors that
refusal. Backup capture already uses an adapter-held read handle
(`AdapterDatabaseSession.openReadView`, `@11`) that gives one consistent
view across several batches without a host-held transaction.

The SQLite guest runs one connection behind a mutex in `TRUNCATE`
journal mode, so every read waits behind every write. Moving it to WAL
with a reader pool, and replacing internal polling with post-commit
signals, are separate pieces of work that need no contract change.

## Decision

### D1 is no longer a primary database

The library database and plugin databases run on **SQLite and
PostgreSQL**. Another adapter may still load if it meets the v2
semantics and minimums below.

- The `d1` adapter plugin and everything that exists only for it are
  removed in one cleanup pull request: `[database.d1]`,
  `bookclerk config database setup d1` and its token provisioning,
  `DbConnectParams::D1`, the `D1` physical engine, D1 lowering and HTTP
  paths, `Profile::D1`, the `d1_export_dump` fuzz target and its corpus,
  and the D1 pages of the docs.
- There is no migration path, because no release exists. A development
  library on D1 moves with a recovery point restored onto SQLite or
  PostgreSQL before upgrading.
- Generic pieces that D1 also used stay: the `database.credential`
  keystore item (Postgres on a shared branch uses it), and the unit
  handle methods. Whether to keep `replacesInPlace` and host rebind
  without a user is decided in the cleanup pull request, under the ABI
  rules for `plugin.capnp`.
- D1 stays fine where a Worker binds it directly, such as the
  diagnostics collector, or for a separate service such as a future
  public metadata catalog. Those are not library databases.

### Minimum limits come from SQLite and PostgreSQL

The host's compiled minimums are raised so that ordinary host code no
longer has to be written for D1. Every limit is still advertised and
negotiated, host code still chunks to the advertised value, and nothing
assumes an unlimited resource.

| Limit | v1 minimum | v2 minimum | SQLite / PostgreSQL today |
| --- | --- | --- | --- |
| `maxBinds` | 32 | 999 | 32,766 / 65,535 |
| `maxStatements` | 40 | 100 | 100 / 100 |
| `maxPayloadBytes` | 3,667 | 256 KiB | 256 KiB / 256 KiB |
| `maxRequestBytes` | 64 KiB | 256 KiB | 256 KiB / 256 KiB |
| `maxResultRows` | 1 | 1,000 | 1,000 / 1,000 |
| `maxResultBytes`, `maxAtomicResultBytes` | 4 KiB | 256 KiB | 256 KiB / 256 KiB |
| `maxCellBytes` | 1 KiB | 256 KiB | 256 KiB / 256 KiB |
| `maxFunctionArgs` | 32 | 100 | 127 / 100 |
| `maxSchemaColumns` | 64 | 1,000 | 2,000 / 1,600 |
| `maxPatternBytes` | 8 | 4,096 | 50,000 / 50,000 |
| `maxStreamedResultBytes` / `Rows` | not required | 16 MiB / 100,000 | 64 MiB / 250,000 |

256 KiB is the scalar ceiling (`maxScalarBytes`), so the byte limits
that are now at their minimum and maximum together stay advertised only
to keep the v1 shape. Streaming becomes required. `maxLoweredStatementBytes`
stops being checked once no adapter needs it.

`Profile::Minimum` moves to these values and `Profile::D1` goes away.
Keyset paging stays wherever a result is unbounded; paging and
piece-splitting that exist only because of the one-row or 1 KiB
minimums may be removed.

### Atomic batches stay the default

One atomic batch or a named atomic operation is still the first choice
for every host write: one round trip, with guarded updates,
compare-and-set and durable receipts. Most of what an interactive
transaction would buy, a guarded statement in one batch gives. The two
handle kinds below are for work that a batch cannot express.

### Snapshot read handles

An adapter may advertise **snapshot reads** (a new `DbCapabilities`
flag). The host opens a snapshot, runs any number of read-only batches on
it (inline or streamed), and closes it. Every read sees one consistent
point in time: a read transaction under WAL on SQLite, a
`REPEATABLE READ READ ONLY` transaction on PostgreSQL.

- It generalizes the backup read view: the same handle, the same
  `executeOnHandle` and `closeHandle`, plus a deadline set when it is
  opened.
- A snapshot never writes. The adapter refuses any statement that is not
  a `SELECT`.
- The deadline is 30 seconds by default and at most 5 minutes. Backup
  capture asks for its own longer budget. The adapter closes an expired
  handle itself, so a handle never outlives its deadline even if the host
  stops.
- SQLite advertises snapshots only once its WAL work lands, because in
  `TRUNCATE` mode an open reader blocks the writer's commit.
- Host code reaches snapshots through a wrapper on `LibraryStore`, not a
  raw handle.

### Read-write transactions only through a deadline-bound host wrapper

An adapter may advertise **transactions** (a new `DbCapabilities` flag).
Host code reaches them only through one wrapper on `LibraryStore`, and
every rule below holds:

1. **Hard deadline.** The deadline is given when the transaction opens:
   2 seconds by default, at most 10 seconds. The adapter rolls the
   transaction back when it passes, whatever the host is doing, and on a
   lost session. A statement or commit after the deadline answers
   `deadline_exceeded` and nothing is committed.
2. **Database only inside.** The wrapper's closure receives a
   transaction value that runs proven canonical statements and nothing
   else. It has no access to the store, the plugin host, network clients
   or media work. Call sites live in `bookclerk-library`'s store modules
   as named operations, not in daemon or route code.
3. **Automatic rollback.** Returning an error, panicking, being cancelled
   or passing the deadline rolls back. There is no way to leave a
   transaction open.
4. **Retries the wrapper owns.** A serialization or busy failure before
   commit reruns the closure, at most three times with jitter; this is
   safe because the closure can only touch the database. An unknown
   commit outcome is resolved through the transaction's `operationId`
   receipt, written in the same transaction, before any replay, the same
   way atomic batches resolve it today.
5. **Isolation by meaning.** A transaction is at least snapshot isolation
   with write-conflict detection. SQLite meets it with
   `BEGIN IMMEDIATE`; PostgreSQL with `REPEATABLE READ`, or
   `SERIALIZABLE` when the caller asks for serializable. An adapter may
   give stronger isolation than asked, never weaker.
6. **One at a time per session.** A session holds at most one read-write
   handle. On SQLite, waiting for the writer lock counts against the
   deadline.

Raw `sea_orm::TransactionTrait::begin` stays disallowed in
`bookclerk-library`. The host-private `HostAdapterDatabaseSession.begin`
and `AdapterTransaction` in `plugin_host.capnp` are removed and replaced
by the public handle methods.

Use a transaction only when a decision must read before it writes and a
guarded batch cannot express it, for example a cross-row invariant under
contention such as "the last two Owners demoted at once must not leave
zero Owners".

### The ABI shape

Both handle kinds are ordinary methods on `AdapterDatabaseSession` in
`plugin.capnp`, with opaque handle ids, like the backup unit handles.
They cross the workerd front door as typed calls, unlike the old
capability-based `begin`. Each adapter SDK (Rust, TypeScript and Python)
implements them in the same pull request as the schema, and the
adapter conformance suite covers them.

Integration plugins get neither handle kind. A plugin's `env.DB`
binding stays batch-only (`batch()`, `chunk()`, resumable writes with
receipts). Giving guests handles would need its own ADR.

### Contract version

These changes ship as BookclerkSQL v2 (`sqlContractVersion = 2`), a
superset of v1 that is written up as `docs/plugins/sql-contract/v2.md`.
The host requires version 2 once the first-party adapters advertise it.
There is no compatibility path for v1 adapters before the first
release.

### The AGENTS.md invariant

The blocking invariant changes from "never an interactive `begin()`" to:
host writes go to the database plugin as one atomic batch or a named
atomic operation, or, where a batch cannot express the decision, through
the deadline-bound `LibraryStore` transaction wrapper; never a raw
`begin()` on the store connection, and never a transaction held across
anything but database statements.

## Non-goals

- Transaction or snapshot handles for integration plugins, or raw SQL
  connections for anyone.
- Savepoints and nested transactions.
- Engine-specific SQL in the host. Postgres features such as
  `SKIP LOCKED` and `LISTEN`/`NOTIFY` reach the host as contract
  features with a portable meaning.
- A required external queue or broker.
- Replacing polling with post-commit signals, and SQLite WAL with a
  reader pool. Both proceed separately inside the current contract.

## Consequences

- Host code can be written for engines that hold real transactions and
  reasonable limits. Paging and piece-splitting that existed only for
  D1's minimums can go.
- The one rule against long transactions now rests on the wrapper's
  deadline and its narrow API, not on adapters refusing `begin()`.
  Reviewers check that a wrapper closure does database work only.
- Running the library on Cloudflare means Containers with PostgreSQL,
  not D1.
- The work this unlocks, in order:
  1. **Remove D1.** The cleanup pull request above. #1621 (stream D1
     export dumps) becomes moot.
  2. **v2 contract and handles.** `v2.md`, the raised minimums, the
     snapshot and transaction methods in `plugin.capnp` with the three
     adapter SDKs, the `LibraryStore` wrappers, conformance cases
     (last-Owner write skew, deadline rollback, abandoned handles,
     serialization retries, unknown commit outcome) and fuzz coverage of
     the new adapter replies. Snapshots on SQLite wait for WAL.
  3. **Postgres concurrency.** `SKIP LOCKED` job and event claims as a
     contract-level lock hint (PostgreSQL lowers it, SQLite needs nothing
     under its writer lock), and `LISTEN`/`NOTIFY` as a subscription that
     carries hints only, with reconciliation on reconnect, building on
     the single-node post-commit signals.
  4. **Receipts, bulk operations and streaming.** No receipt for
     read-only batches, receipt pruning as scheduled maintenance, an
     execute-many statement form that adapters lower to multi-row
     `INSERT` or `COPY`, and an isolate adapter's streamed reply carried
     through the launcher as a byte source so its advertised budget is
     real (the deferred part of #764). Each is measured first.
