# ADR: The Postgres adapter keys its schema check on an event-trigger revision

- **Status:** Accepted (decided with the maintainer on 2026-12-07)
- **Date:** 2026-12-07
- **Related:** [BookclerkSQL v2](bookclerk-sql-v2.md),
  [SQL database contract](sql-database-contract.md),
  [Database](../server/database.md#how-the-postgres-guest-checks-the-schema)

## Context

Every typed batch is checked against a snapshot of the library's schema:
the binding catalog (`bookclerk_sql_catalog`, `bookclerk_sql_schema`) and,
for host batches, the live tables. The adapter remembers the snapshot and
reads a key before each batch to see whether it is still current. Changes
made outside Bookclerk must be seen by the next batch: the catalog is the
boundary a plugin binding's SQL is authorized against.

SQLite has `schema_version`, a counter every schema change bumps. Postgres
has nothing like it, so the key digested the rows the snapshot is built
from. On a library-sized schema (150 tables, 1,350 catalog rows, Postgres
16) that statement took 3.8 ms of a 4.3 ms batch: 2.3 ms for the column
digest, of which scanning `pg_attribute` alone is 1.2 ms, and 1.0 ms for the
catalog digest. Any check over those rows grows with the schema. Cheaper
per-table signals miss real changes: renaming a column or widening a
`varchar` leaves the table's `pg_class` row untouched.

Only the server sees every change, so constant-time detection needs the
server to record one. An event trigger can, but only a superuser can create
one. A rule that only Bookclerk changes the schema would also allow a
counter, but it would trade exact detection for a convention nothing
enforces.

## Decision

1. Where the adapter's role is a superuser, the Postgres adapter installs a
   **schema revision**: a random token kept as the comment of the
   `bookclerk_schema_revision` event trigger. The trigger fires on
   `ddl_command_end` for every role, and a statement trigger on each binding
   catalog table fires on row writes. Both only mark the transaction; a
   deferred constraint trigger writes the new token when it commits. The
   token rolls back with its transaction and never comes back.
2. The key statement reads the token and checks that both triggers are as
   installed: enabled for every session, the expected functions, deferral
   and events, no tag filter, no column list or `WHEN` clause. When they
   are, the token is the key, and no digest runs.
3. When anything differs, the key falls back to the digests: entirely when
   the event trigger is missing or altered, and for the catalog alone when
   its tables lack their statement triggers (a restore into fresh tables).
   A role that isn't a superuser keeps the digests unless an operator
   installs the event trigger once; the adapter then adds the catalog
   triggers itself, as the tables' owner.
4. Inside a transaction that has changed the schema itself, the token still
   names the state before that change, so no key is read there and the
   transaction loads the snapshot it sees afresh. In other transactions a
   remembered snapshot is reused when its key matches, but never stored.
5. The adapter installs the event trigger only when none exists, and never
   re-enables or replaces one: an operator pauses the revision by disabling
   it. The key carries both triggers' row versions with the token, so
   turning either back on starts a revision no process has remembered, and
   schema changes made during the pause are never missed. The functions run with `search_path = pg_catalog, pg_temp` and
   qualified names, and the install refuses a schema or table of theirs
   owned by a role that isn't a superuser.
6. Independently of the revision, the binding catalog and the live tables
   are remembered under keys of their own, and a plugin binding's batch,
   which never reads the live tables, never reads their key.

This is adapter-owned physical execution: the host's schema, contract and
SQL stay engine-neutral.

## Consequences

- With the revision installed, the key statement costs about 0.17 ms
  (prepared), down from 3.8 ms, and does not grow with the schema.
- Detection stays exact for every change any connection commits. A
  superuser who disables event triggers on purpose is outside what the
  adapter can detect, as a superuser can bypass any check in the database.
- The adapter creates objects in the library's database: a schema, four
  functions, a table, an event trigger and two table triggers.
  Operators who don't want them run the library with a role that isn't a
  superuser and don't install the script.
- Concurrent transactions that change the schema queue briefly on the
  token when they commit. The token is written last, so they never
  deadlock on it.
- The digests stay as the fallback, so both paths are tested.
