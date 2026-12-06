# ADR: BookclerkSQL v2 transactions and D1 retirement

- **Status:** Proposed
- **Date:** 2026-12-06
- **Supersedes in part, once accepted:**
  [SQL database contract](sql-database-contract.md) (D1 as a supported
  backend, host minimums that D1 can satisfy, the host-private interactive
  `begin` proxy, and slot rows as the only exclusion primitive). The
  AGENTS.md rule against interactive host transactions changes only when
  the wrapper below and its conformance tests land.
- **Related:** [#1634](https://github.com/Bookclerk/bookclerk/issues/1634),
  [BookclerkSQL v1](../plugins/sql-contract/v1.md),
  [Event delivery model](event-delivery-model.md),
  [Schema versioning](schema-versioning.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

The guiding rule: **BookclerkSQL defines portable semantic guarantees. The
host defines domain operations and resource policies. Adapters may use
native concurrency, transactions and optimizations wherever those
guarantees hold.**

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
requests a minute. The D1 adapter goes through Cloudflare's REST API,
whose general limit is 1,200 requests per five minutes for a user's
tokens (240 a minute on average), so an idle library already exceeds
it. A Worker gateway would remove that transport
limit but not D1's transaction model or its serialized execution. The
owner decided on Dec 6 that D1 is not worth supporting as the library
database, so host SQL is no longer restrained by it.

Removing D1 does not remove every reason to be careful with
transactions:

- The database adapter is a separate, jailed process. In an interactive
  transaction each statement is a Cap'n Proto round trip made while locks
  are held.
- SQLite has one writer, so a slow write transaction blocks every other
  writer in the library.
- A handle that stays open makes it easy to hold a transaction across a
  plugin call, an HTTP request or media work by accident.

What the code does today:

- `plugin_host.capnp` carries a host-private
  `HostAdapterDatabaseSession.begin` for the SeaORM proxy, but the workerd
  front door refuses it (`unsupported: interactive adapter transactions`),
  so it is dead in production, and the testkit's `BeginGate` mirrors that
  refusal.
- Backup capture already uses an adapter-held read handle
  (`AdapterDatabaseSession.openReadView`, `@11`) that gives one consistent
  view across several batches without a host-held transaction.
- Atomic batches on PostgreSQL run at the default `READ COMMITTED`, and
  invariants are held by guarded statements and `bookclerk_slots` rows.
- The shared guest library (`bookclerk-db-guest`) takes one
  process-wide transaction gate (`txn_gate`) around every operation on
  the shared library connection: ordinary atomic batches (read-only ones
  included), streamed batches, top-level transactions, and backup read
  views, which hold it for their whole life. The PostgreSQL adapter
  routes library work through these paths, so **today's v1 library
  batches already run one at a time per guest process**, in front of
  PostgreSQL's pool, and an open backup view blocks ordinary library
  reads and writes. Plugin-binding connections take separate paths that
  bypass the gate. The SQLite adapter has its own connection mutex and
  transaction gate besides.
- In front of the guest, the host serializes too: each plugin session's
  RPC loop (`rpc_session.rs`) awaits a whole database call, stream
  collection included, before it takes the next one from an unbounded
  queue, for the library and for bindings alike. So one long query holds
  up every other database call through that session.
- The typed executor reloads the schema and type catalog before every
  batch on PostgreSQL (`catalog_env_for_typed`; only SQLite has a memo),
  which is a full `pg_catalog` read per request.
- A streamed reply is collected whole at both ends: the guest builds the
  full reply and then frames it, and the host reassembles the frames into
  one reply. That is framed transport, not incremental consumption.
- The SQLite guest runs one connection behind a mutex in `TRUNCATE`
  journal mode, so every read waits behind every write.

## Decision

### D1 is no longer a primary database

The library database and plugin databases run on **SQLite and
PostgreSQL**. Another adapter may load only if it meets every v2
requirement below.

- The `d1` adapter plugin and everything that exists only for it are
  removed in one cleanup pull request: `[database.d1]`,
  `bookclerk config database setup d1` and its token provisioning,
  `DbConnectParams::D1`, the `D1` physical engine, D1 lowering and HTTP
  paths, `Profile::D1`, the `d1_export_dump` fuzz target and its corpus,
  and the D1 pages of the docs.
- No dedicated migration tool is built, because no release exists. The
  path off D1 is a recovery point restored onto SQLite or PostgreSQL.
  **Before any D1 code is deleted**, that path is shown end to end, D1
  to SQLite and D1 to PostgreSQL: library and plugin databases (including
  rebinding), identity high-water values, encrypted secrets with
  master-key recovery, row-level validation, and a failed restore that
  leaves the source usable. The D1 removal pull request links that run.
- Generic pieces that D1 also used stay: the `database.credential`
  keystore item (Postgres on a shared branch uses it), and the unit
  handle methods. Whether to keep `replacesInPlace` and host rebind
  without a user is decided in the cleanup pull request, under the ABI
  rules for `plugin.capnp`.
- D1 stays fine where a Worker binds it directly, such as the
  diagnostics collector, or for a separate service such as a future
  public metadata catalog. Those are not library databases.

### What every v2 primary adapter must provide

These are required for conformance. An adapter that lacks one is refused
at capability negotiation; the host has no per-adapter fallback and no
second domain execution path.

| Required | Meaning |
| --- | --- |
| Atomic batches | As in v1. |
| Read-write transactions | Interactive handles with the outcomes and isolation below. |
| Serializable isolation | A read-write transaction asked for as serializable behaves as one. |
| Consistent snapshot reads | Read-only handles that see one point in time. |
| Streamed results | End to end, with bounded memory, backpressure, cancellation and an advertised budget the adapter can actually deliver. |

These stay engine-dependent and are advertised separately: concurrent
writers, native subscriptions (`LISTEN`/`NOTIFY`), skip-locked claims,
native transaction-scoped locks and bulk acceleration (`COPY`). Each has
a portable meaning, so the host never branches on engine identity.
An adapter may implement a guarantee more strongly than asked.

SQLite meets the snapshot requirement only once its WAL work lands; until
then the v2 contract is not switched on. That is a transitional state,
not a permanent optional feature.

### Minimum limits come from SQLite and PostgreSQL

The host's compiled minimums are raised so that host code is no longer
written for D1. Every limit is still advertised and negotiated, host code
still chunks to the advertised value, and nothing assumes unlimited
resources.

The byte limits are separate concepts that compose:

- **Cell:** one TEXT or BYTES value, as stored.
- **Statement payload:** the canonical SQL text plus its encoded binds.
- **Request:** one encoded request message: every statement's payload,
  proofs, the receipt wrapping and framing.
- **Inline reply:** one encoded reply message.
- **Stream frame and streamed total:** one frame of a streamed reply, and
  the whole streamed reply.

The scalar ceiling (`maxScalarBytes`, 256 KiB today) bounds one message,
so the limits inside a message must leave room for the rest of it. A
largest-allowed cell has to fit in a statement, and a statement in a
request, with its overhead.

| Limit | v1 minimum | v2 minimum | SQLite / PostgreSQL today |
| --- | --- | --- | --- |
| `maxBinds` | 32 | 999 | 32,766 / 65,535 |
| `maxStatements` | 40 | 100 | 100 / 100 |
| `maxCellBytes` | 1 KiB | 64 KiB | 256 KiB / 256 KiB |
| `maxPayloadBytes` | 3,667 | 128 KiB | 256 KiB / 256 KiB |
| `maxRequestBytes` | 64 KiB | 256 KiB | 256 KiB / 256 KiB |
| `maxResultRows` | 1 | 1,000 | 1,000 / 1,000 |
| `maxResultBytes`, `maxAtomicResultBytes` | 4 KiB | 128 KiB | 256 KiB / 256 KiB |
| `maxFunctionArgs` | 32 | 100 | 127 / 100 |
| `maxSchemaColumns` | 64 | 1,000 | 2,000 / 1,600 |
| `maxPatternBytes` | 8 | 4,096 | 50,000 / 50,000 |
| `maxStreamedResultBytes` / `Rows` | not required | 16 MiB / 100,000 | 64 MiB / 250,000 |

`v2.md` states the minimum stream frame budget, derived from the scalar
and envelope overhead, so a largest-allowed cell can be carried in a
frame. The first-party adapters' own advertisements are re-derived in
the contract pull request so that a maximum-size cell really fits in a
maximum-size request; today both are set to the scalar ceiling. The
contract tests cover boundary sizes: binary cells and multibyte UTF-8
cells at the cap, proof metadata, and request and reply envelopes with
receipt wrapping. Nothing here commits a batch to fit one scalar forever;
raising or splitting the message ceiling is a later decision.
`maxLoweredStatementBytes` stops being checked once no adapter needs it.

`Profile::Minimum` moves to these values and `Profile::D1` goes away.
Keyset paging stays wherever a result is unbounded. Paging and
piece-splitting that exist only because of the one-row or 1 KiB
minimums may be removed.

### Choosing between a batch and a transaction

Prefer one atomic batch or a named atomic operation when it is clear and
efficient: it is one round trip, with guarded updates, compare-and-set
and durable receipts. Use a bounded read-write transaction when it
materially improves correctness, maintainability or performance, for
example when the guarded-SQL version of an operation would need control
rows or statements nobody can review. Either way, raw `begin()` stays
disallowed, and no transaction is held across work outside the database.

### Isolation and invariants

- A read-write transaction is **serializable by default**. A caller may
  ask for a weaker level only with a reason written beside the call. On
  PostgreSQL that is `SERIALIZABLE`; on SQLite, `BEGIN IMMEDIATE` (one
  writer is serializable).
- Serializable is a correctness guarantee, not sequential execution:
  PostgreSQL still runs independent transactions at the same time.
- A transaction's isolation protects only against transactions at the
  same level. Every write that takes part in an invariant, atomic batches
  included, must use one compatible protocol, and the protocol must cover
  **what each participant sees after it gets in**, not only mutual
  exclusion. On PostgreSQL a `REPEATABLE READ` or `SERIALIZABLE`
  snapshot is taken at the transaction's first statement and is not
  refreshed by a lock acquired later, so a transaction that waits on a
  lock can still decide from data older than the commit it waited for.
  Acceptable protocols:
  - every participant runs serializable;
  - a constraint the engine checks at commit;
  - a shared guard-row mutation (the `bookclerk_slots` `UPDATE` pattern),
    which forces a conflict and a retry on a stale snapshot; or
  - a lock taken before the invariant's reads by participants whose
    statements each take a fresh snapshot (`READ COMMITTED`).
  The contract pull request lists each invariant the host keeps, such as
  at least one Owner, with its protocol.
- Tests cover mixed batch and transaction writers, two simultaneous
  last-Owner demotions, and a deterministic mixed-isolation case where
  the waiting transaction's snapshot predates the competing commit, on
  **PostgreSQL**. SQLite's single writer can hide
  write skew, so it is not enough on its own.

### Locks and claims

The v1 rule of slot rows as the only exclusion primitive is revisited.

- A transaction may take a **named, transaction-scoped lock** through a
  contract primitive. PostgreSQL may lower it to
  `pg_advisory_xact_lock` or a row lock; SQLite meets it with its writer
  lock. The contract specifies lock scope, a fixed acquisition order,
  deadlock outcomes (a confirmed abort the wrapper may retry) and bounded
  waits.
- A pure advisory lock gives exclusion only, not a fresh view (see
  [Isolation and invariants](#isolation-and-invariants)), so it never
  replaces a slot `UPDATE` mechanically.
- Constraints and guarded updates stay the first choice where they are
  enough. `bookclerk_slots` locks are measured, and stay until a
  replacement is shown to keep the same guarantee under the mixed-writer
  tests.
- **Skip-locked** is an optimization. On every engine, choosing the
  candidate and claiming it happen in the same write transaction or an
  equivalent atomic primitive. PostgreSQL may add `SKIP LOCKED` so that
  claimers don't queue; SQLite gets the same exclusion from its writer
  lock. Jobs still run outside the claim transaction, and leases, fencing
  and retries are kept.

### Snapshot read handles

A snapshot is a read-only handle: the host opens it, runs any number of
read-only batches on it (inline or streamed), and closes it.

- **One point in time, fixed at open.** The adapter establishes the
  snapshot before `openSnapshot` returns (on PostgreSQL by running a
  statement inside the `REPEATABLE READ READ ONLY` transaction straight
  away, rather than at the first host statement; on SQLite by a real read
  of the target database inside the transaction, since a deferred
  `BEGIN` takes no snapshot until it reads a table and a constant-only
  `SELECT` does not count). Conformance opens a snapshot, commits a change
  on another connection, and checks that the handle's first read still
  sees the old version.
- It generalizes the backup read view: the same handle mechanics and
  `executeOnHandle` / `closeHandle`. A snapshot never writes; the adapter
  refuses anything that is not a `SELECT`.
- **Two policies.** Ordinary snapshots get a host default of 30 seconds.
  Maintenance snapshots (backup capture) are a separate privileged kind
  with an explicit lifetime cap, admission control (at most one at a
  time per unit), cancellation, and a failure path that never publishes
  an incomplete recovery point as complete.
- Long snapshots hold back SQLite WAL checkpoints and PostgreSQL old row
  versions. Snapshots count against the aggregate budgets below, and
  the adapter closes an expired handle itself.

### Read-write transaction handles

#### States and outcomes

A transaction handle moves through explicit states: **active**,
**committing**, **rolling back**, then one terminal state. The terminal
outcome is one of:

- **Committed:** confirmed by the engine.
- **Aborted:** confirmed rolled back (an error, a rollback, a
  serialization failure or deadlock, or expiry before commit was sent).
- **Unknown:** commit was sent and no confirmation came back.

The rules:

- After the deadline passes, the adapter refuses new statements and any
  commit not yet sent, cancels running statements where the engine allows
  it (PostgreSQL query cancel, `sqlite3_interrupt`), and rolls back. If
  the engine can't confirm the rollback, the handle's connection is
  quarantined and closed rather than reused.
- **Once commit has been sent, expiry, cancellation and session loss
  never turn the outcome into "aborted".** A commit sent just before the
  deadline may still become durable and lose its reply. The outcome is
  then unknown, and it is resolved through the receipt (below) before
  anything is replayed.
- If the host disappears, the adapter rolls back every handle still
  active and closes them; a handle that was committing keeps whatever
  outcome the engine reaches. If the adapter restarts, every handle id it
  issued is invalid.
- The contract pull request specifies, and tests, the races between
  commit, expiry, cancellation, session loss and adapter restart.

#### Deadlines and budgets

- The deadline is a **host policy value carried in the call**, not an ABI
  constant. The starting policy is 2 seconds for a transaction and 10
  seconds at most, to be checked against a remote PostgreSQL before it is
  relied on. An adapter advertises the longest lifetime it accepts.
- One **logical operation deadline** covers pool waits, every attempt and
  the backoff between them, so retries don't multiply the caller's
  latency. Transaction lifetime, statement budget and the time allowed to
  resolve an unknown outcome are separate; resolution may outlive the
  caller's deadline.

#### Sessions, connections and concurrency

- A handle is pinned to one physical connection for its whole life, and
  statements on one handle run in order.
- A logical `AdapterDatabaseSession` may hold several independent handles
  at once, up to an advertised bound. PostgreSQL runs them on separate
  pooled connections concurrently; SQLite may run one writer at a time
  and wait for the writer lock within the deadline.
- The adapter enforces aggregate budgets per session and per adapter:
  open transactions, snapshots, streams and pooled connections, with fair
  acquisition and backpressure when a budget is full.
- The RPC dispatch path must not serialize independent handles behind a
  global mutex, and conformance tests check that independent handles
  really overlap on PostgreSQL.
- **Bounded end-to-end database multiplexing is v1-compatible work**
  that lands on its own, before the handles, because today's batches
  already queue twice: in the host's per-session RPC loop and behind the
  guest's shared-library gate. It covers every layer: host admission and
  a bounded queue, vat dispatch, the SDK client, workerd's native
  forwarding, the guest, and the pool.
  - It uses independently owned session capabilities or a bounded set of
    session lanes, never unbounded spawning, and keeps authority fencing,
    per-handle ordering, cancellation, shutdown, exclusive maintenance and
    binding isolation.
  - Queue waits count against the request's deadline, and an expired or
    cancelled request is dropped before dispatch. Control and lifecycle
    calls stay responsive when the database lanes are full.
  - Narrowing the guest gate starts with an audit of every gate user and
    the state it protects (per-operation execution, deadline and fault
    state, backup and restore, schema migration, invariant protection).
    The gate is not simply deleted. SQLite keeps a topology of its own
    (one writer, a reader pool under WAL), so its connection gate stays.
  - Tests overlap ordinary queries through the real host, workerd and
    native PostgreSQL path, not only guest helpers: two bindings, streams,
    a backup view and ordinary writes. Correctness is the test, not a
    benchmark.
- **Catalog reuse is also v1-compatible work.** The typed executor keeps
  an immutable type environment scoped to the database identity and its
  schema generation, instead of reading the full catalog per batch. The
  schema revision stays authoritative: migration, restore and rebind
  fence it, other nodes see it change, a transaction's own DDL gets a
  transaction-local view that a rollback discards, and an unverified
  host cache is never trusted. A cheap revision check, if one is needed,
  counts in the request's query budget. Proof authorization is not
  loosened, and tests count the physical queries per request.

#### Host-side operations, retries and receipts

- Host code reaches transactions only through **named store operations**
  in `bookclerk-library`'s store modules, each with explicit inputs and
  outputs, reviewed as one unit. Daemon, route and plugin-host code never
  open one.
- The types cannot prove a closure only touches the database: a Rust
  closure can capture state, read the clock or call the network. The
  rule is held by architecture (the operation's dependencies are only the
  transaction and its inputs), by tooling (the architecture lint in
  `scripts/check-db-plugin-isolation.py` is extended to flag forbidden
  calls inside store transactions), and by review. Values a retry must
  see unchanged, such as ids, timestamps and random tokens, are computed
  before the first attempt and passed in.
- No irreversible side effect happens before a confirmed commit. Events
  go through the durable outbox in the same transaction.
- The wrapper retries only on a **confirmed abort** that the engine marks
  retryable: serialization failure (including one reported at commit),
  deadlock victim, or SQLite busy or locked after a confirmed rollback.
  Errors are typed, never matched by message text. Constraint and
  authorization errors are not retried. An unknown outcome is resolved,
  not retried.
- **Receipts identify the logical request**, not the SQL sequence, which
  can change after intermediate reads. A receipt binds a stable
  operation id to the operation's name and version, the database scope,
  a fingerprint of its inputs and its committed result. Every attempt
  reuses the id; reusing it with a different fingerprint is refused.
- The receipt row is **claimed as the first write** of each attempt and
  written with the result in the same transaction. The operation body
  runs only when that claim succeeds. A concurrent retry's claim then
  waits on, or conflicts with, the attempt still in flight.
- A collision on the receipt identity, or a serialization failure while
  claiming it, is a **replay outcome**, not a domain error: the attempt
  aborts, the receipt is read in a fresh transaction, its scope and
  fingerprint are checked, and the original committed result is
  returned. If the fresh read finds no receipt (a serialization failure
  can happen with none committed), the operation runs again only through
  the same claim protocol after the abort is confirmed. A receipt that is
  absent from one read is never permission to run the body.
- An unknown outcome is resolved durably, even when the caller has timed
  out or the host restarts: the caller sees an "outcome unknown" answer
  carrying the operation id, and the same id can be resumed later. An
  unresolved operation's receipt protection does not expire, and its id
  is not reused, within the supported replay horizon, which `v2.md`
  defines. Tests cover delayed commit, lost reply, competing retries,
  receipt expiry, and crash and restart.

### Handle security

- A handle id is unguessable and scoped to the authenticated caller and
  session, the database binding, the adapter instance and its
  generation, the handle kind and its lifetime. A stale id never aliases
  a newer handle.
- The handle methods are typed methods on `AdapterDatabaseSession` in
  `plugin.capnp`, but defining them there grants nothing: only the host
  holds an adapter session. Integration plugins reach the database
  through their `env.DB` binding, which stays batch-only (`batch()`,
  `chunk()`, resumable writes with receipts). Giving guests handles would
  need its own ADR.
- Tests and fuzzing cover forged, expired, stale, wrong-kind,
  cross-session and cross-database ids, cancellation, and resource
  exhaustion, in every SDK. The new adapter replies are an untrusted
  boundary and get a fuzz target.

### The ABI shape

Snapshots and transactions are ordinary methods on
`AdapterDatabaseSession` in `plugin.capnp` with opaque handle ids, like
the backup unit handles, so they cross the workerd front door as typed
calls. The host-private `HostAdapterDatabaseSession.begin` and
`AdapterTransaction` in `plugin_host.capnp` are removed. Raw
`sea_orm::TransactionTrait::begin` stays disallowed in
`bookclerk-library`. Each adapter SDK (Rust, TypeScript and Python)
implements the methods in the same pull request as the schema, and the
adapter conformance suite covers them.

**Streaming is a prerequisite, not just an advertisement.** An isolate
(workerd) adapter can't stream past one scalar today, because its
streamed reply crosses the launcher inline (the deferred part of #764),
and native adapters frame a reply that both ends hold whole. v2 is
switched on only when streaming works end to end for every adapter kind
the SDKs support, from the engine through the guest, the bridge and the
host to the consuming repository code: bounded memory with aggregate
limits, backpressure for a slow consumer, cancellation and fair
scheduling, and an advertised budget the adapter can deliver. A batch
that writes never streams tentative results as committed; it uses
bounded, validated buffering or spooling, and streaming of large results
belongs to read-only batches and snapshots.

### Event-driven execution

Replacing polling stays part of #1634 and is tracked with it, though it
ships separately and needs no v2 contract.

- Notifications are post-commit wake-up hints for the durable jobs and
  events that already exist. They are not a second durable event system.
- A subscriber subscribes before it reconciles, so a change between the
  two is not missed. On startup and reconnect it reconciles; wake-ups are
  coalesced in bounded queues; timers fire for the next due job or lease
  expiry; and a low-frequency safety sweep remains.
- Necessary leases and external polling (stores with no webhooks) stay.
- Idle traffic is measured and attributed by subsystem. The issue's 90%
  reduction is an illustration, not a gate.

### SQLite WAL

WAL with a reader pool is the biggest single latency win and is already
under way inside the current contract. It is a prerequisite for SQLite's
snapshots. It keeps the durability level explicit: it does not silently
lower `synchronous`, and it covers the jail's `-wal` and `-shm` files,
checkpoints, per-connection setup, backup and restore, and crash
recovery.

### Contract version

These changes ship as BookclerkSQL v2 (`sqlContractVersion = 2`), a
superset of v1 written up as `docs/plugins/sql-contract/v2.md`. The host
requires version 2 once the first-party adapters advertise it. There is
no compatibility path for v1 adapters before the first release.

### The AGENTS.md invariant

When the transaction wrapper and its conformance tests land, the blocking
invariant changes from "never an interactive `begin()`" to: host writes
go to the database plugin as an atomic batch, a named atomic operation,
or a named store transaction through the deadline-bound `LibraryStore`
wrapper; never a raw `begin()` on the store connection, and never a
transaction held across anything but database statements. Until then the
current rule stands, with a pointer to this record.

## Non-goals

- Transaction or snapshot handles for integration plugins, or raw SQL
  connections for anyone.
- Savepoints and nested transactions.
- Engine-specific SQL in the host. Native features reach the host as
  contract features with a portable meaning.
- A required external queue or broker.

## Consequences

- Host code can rely on real transactions and reasonable limits on every
  supported engine, with one domain execution path. Paging and
  piece-splitting that existed only for D1 can go.
- The rule against long transactions rests on adapter-enforced deadlines,
  named store operations, tooling and review, not on adapters refusing
  `begin()`.
- Running the library on Cloudflare means Containers with PostgreSQL,
  not D1.
- The work this unlocks, in order (independent pieces overlap):
  1. **Baseline and D1 recovery check.** Measure idle traffic by
     subsystem, audit the guest session topology, and run the D1 to
     SQLite and D1 to PostgreSQL recovery described above.
  2. **SQLite WAL, polling, multiplexing and catalog reuse.** WAL and
     polling are already under way; end-to-end database multiplexing
     (host dispatch and the guest gate) and catalog reuse, described
     above, join them as v1-compatible work.
  3. **D1 removal, the v2 spec and transport prerequisites.** The
     cleanup pull request (#1621 becomes moot), `v2.md` with the limits
     and invariant protocols, and isolate streaming through the
     launcher.
  4. **Transaction and snapshot handles.** `plugin.capnp`, the three
     adapter SDKs, the guest session rework, the `LibraryStore`
     operations, receipts and the conformance and race tests above.
  5. **Locks and claims.** The lock primitive, skip-locked claims, and
     measuring `bookclerk_slots`.
  6. **Subscriptions and timers.** `LISTEN`/`NOTIFY` hints on PostgreSQL,
     building on the single-node post-commit signals.
  7. **Receipts, bulk and Discovery.** No receipt for read-only batches,
     scheduled receipt pruning, execute-many lowered to multi-row
     `INSERT` or `COPY`, and Discovery projections. Each is measured
     first.
