# Database plugins

This page explains where Bookclerk keeps its library: how to choose and
configure a database, how to switch, and how secrets are stored in it. The
second half describes how the host and the database plugins split the
work, for contributors.

## How the database works

Bookclerk stores library state (accounts, books, portal, discovery) in a
**database plugin**.

- Exactly one backend is active, unlike destinations, which may fan out.
- Supported backends are **SQL-like only**: SQLite and PostgreSQL 16 or
  later. Document and key-value stores are out of scope and must fail
  capability negotiation (see
  [ADR: SQL database contract](../adr/sql-database-contract.md)).

| Backend | When to use it |
| --- | --- |
| SQLite (`sqlite`, the default) | One server. A local file, `$BOOKCLERK_FILES_DIR/library.db` |
| PostgreSQL (`postgres`) | A shared database, for example for [shared branches](branches.md#shared-branches) |

> [!IMPORTANT]
> Cloudflare D1 is no longer a library database
> ([ADR: BookclerkSQL v2](../adr/bookclerk-sql-v2.md)). A configuration
> that still names `d1` is refused when it loads, with a pointer here.
> No release ever shipped the D1 adapter, so there is no migration path.
> Workers that bind D1 directly, such as the diagnostics collector, are
> unaffected.

Which backend to open is **bootstrap** configuration: `[database]` and the
database environment variables. Once the connection is up, library
identity, host registration and the `[events]` configuration domain live
in this database. See [ADR: Control plane](../adr/control-plane.md).

> [!NOTE]
> SQLite is the single-host database, not a shared-disk library.

## Configure the database

```toml
[database]
# Active plugin: "sqlite" (default) | "postgres"
plugin = "sqlite"

[database.sqlite]
# Relative to BOOKCLERK_FILES_DIR, or absolute. Default: library.db
# path = "library.db"

[database.postgres]
# Standard postgres:// connection URL. The URL contains credentials —
# prefer url_file or BOOKCLERK_DATABASE_POSTGRES_URL (registered for redaction).
# url = "postgres://user:password@localhost:5432/bookclerk"
# url_file = "/run/secrets/postgres_url"   # path to a file containing the URL
# stored_credential = true   # the URL is sealed in database.credential (set by a shared branch join)
```

### Database credentials on a shared branch

The database plugin's credential is the one secret that can't live in the
library database, because the library needs it to open that database.
Storage plugins' keys and store logins are sealed in the database itself,
so a shared branch has them as soon as it opens it.

A shared branch that joins a library gets the database credential along
with the library's key: the PostgreSQL URL the library uses. It keeps
that credential in `database.credential`, sealed with the key and in the
same store as `master.key` (beside `master.key` on a file install, or in
the OS keychain or a `systemd-creds` credential, with `database.credential`
then holding only a pointer), tagged with the plugin it belongs to. The
branch's `config.toml` then says `stored_credential = true` instead of
naming a URL or a file, so nothing needs setting by hand (see
[Shared branches](branches.md)). `bookclerk config master-key move` takes
the credential along with the key.

These environment variables override the file:

| Variable | Role |
| --- | --- |
| `BOOKCLERK_DATABASE_PLUGIN` | `sqlite` or `postgres` |
| `BOOKCLERK_DATABASE_SQLITE_PATH` | SQLite path override |
| `BOOKCLERK_DATABASE_POSTGRES_URL` | Postgres connection URL (registered as a secret) |
| `BOOKCLERK_DATABASE_POSTGRES_URL_FILE` | Path to a file containing the Postgres URL |

## The database plugins

The first-party guests are:

- `bookclerk-plugin-database-sqlite` (platform);
- `bookclerk-plugin-database-postgres` (optional).

Each is a full Workers-RPC guest with its own binary and `plugin.toml`.

To install them:

1. Install platform sqlite under
   `$BOOKCLERK_FILES_DIR/plugins/<plugin-key-fs-id>/`. It is verified
   against `$BOOKCLERK_FILES_DIR/install-ledger.json`.
2. Stage the optional database guests with
   `cargo stage-plugins --optional`.

> [!IMPORTANT]
> Hosts must install or stage the active database guest. A missing guest
> is a hard error: there is no in-process engine fallback.

### Local SQLite

Local SQLite is a **platform-shipped guest**, under
`plugins/<plugin-key-fs-id>/` for the platform sqlite adapter. Occupancy
defaults to `[database].plugin = "sqlite"` until stamped to a PluginKey.

- The host grants `library.db` (and its journal sidecars) in the jail
  allowlist, and passes the path as `BOOKCLERK_SQLITE_PATH` and context
  `sqlitePath`.
- The library runs in SQLite's WAL mode. One writer connection runs every
  write. Three read-only connections serve reads from the last committed
  snapshot, so they never wait for an open write.
- A read on its own, outside any transaction, goes to a read connection. So
  does a batch whose every statement is a `SELECT` that returns rows. The
  host sends those batches to the guest side by side rather than one at a
  time.
- A `SELECT` inside a write transaction stays on the writer connection, so
  it sees that transaction's own uncommitted changes.
- A write waits its turn for the writer connection, but no longer than its
  deadline. A write whose deadline passes while it waits fails with
  `deadline_exceeded` and never runs.
- A backup read view runs on a read connection too, so writes keep
  committing while a backup is captured. Its snapshot is taken when the
  view opens. It waits up to 30 seconds for a free read connection, then
  fails with `unavailable`, and it is rolled back after 15 minutes, even
  in the middle of a read, so a stuck backup can't keep the WAL from being
  checkpointed.
- The guest may write those files but not delete anything in the files
  directory. Its connections go through a file layer that empties a journal
  file instead of deleting it, and they keep `library.db-wal` and
  `library.db-shm` when they close. The WAL is trimmed back to 8 MiB after a
  checkpoint and emptied when the last connection closes.
- After a crash or power cut in the middle of a write, the next start replays
  the WAL. A library still on the older rollback journal has that journal
  rolled back first (without deleting it), then moves to WAL.
- When the daemon stops (Ctrl+C, SIGTERM, or the desktop window closing), it
  stops plugin guests first and the database guest last. No new plugin
  guest starts once the stop has begun, and one that was starting is
  stopped as soon as it is up.
- Database calls already sent get up to 3 seconds to answer. Each guest is
  then asked to stop (SIGTERM on Linux and macOS; on Windows its connection
  to the daemon is closed) and gets up to 6 seconds to exit before it is
  killed. A native guest is asked first and the launcher that fronts it
  after, so a guest still writing on its way out keeps its connection.
- On its way out the SQLite guest rolls back any write still open, refuses
  later statements, and tries to copy the WAL into `library.db`. If a reader
  still holds the WAL, the copy stops short and the next start replays what
  is left.
- The database guest keeps 10 seconds of the daemon's 20-second stop
  allowance, however long the plugins take.
- Plugin processes run apart from the daemon's terminal (without its console
  on Windows), so a Ctrl+C there stops the daemon first, not them.
- The guest runs with `[sandbox].network = none`.

### PostgreSQL and other adapters

External `databaseAdapter` guests also load for **Postgres** and
third-party adapters when they are discovered and `[database].plugin`
matches the plugin id.

- SeaORM proxy calls (`db.query` and `db.execute`) forward through the
  guest. `master.key` never leaves the host.
- First-party ids (`sqlite`, `postgres`) receive host-private
  connect parameters, with paths and secrets injected by the host.
- Any other database plugin id receives the public
  `DatabaseAdapterConfig` payload: `pluginDataDir` plus its granted
  `[database.<id>]` settings.

## PostgreSQL

`plugin = "postgres"` connects to a PostgreSQL **16+** server, using the
sqlx-postgres driver inside SeaORM. Connecting fails closed when
`server_version_num < 160000` or when `server_encoding` isn't UTF8.

The connection URL is standard libpq style:
`postgres://user:password@host:5432/dbname`. One of `url`, `url_file` or
`stored_credential` is required (`url_file`, then `url`, wins when more
than one is set):

```toml
[database]
plugin = "postgres"

[database.postgres]
# Option A: inline URL (registered as secret for log redaction)
url = "postgres://bookclerk:secret@db.example.com/bookclerk"

# Option B: file containing the URL (preferred for production)
url_file = "/run/secrets/postgres_url"
```

Or with the environment:

```sh
BOOKCLERK_DATABASE_PLUGIN=postgres
BOOKCLERK_DATABASE_POSTGRES_URL=postgres://user:pass@host/db
# Or:
BOOKCLERK_DATABASE_POSTGRES_URL_FILE=/run/secrets/postgres_url
```

> [!TIP]
> Prefer `url_file` in production, so the password isn't in
> `config.toml`.

### TLS

A connection to another machine uses TLS unless its URL turns it off, and
by default Bookclerk checks the server's certificate before it sends the password. A connection
to this machine (`localhost`, `127.0.0.0/8` or `::1`) needs no TLS.
`sslmode` in the URL picks something else:

| `sslmode` | Server on another machine | Server on this machine |
| --- | --- | --- |
| not set, `prefer` or `allow` | Same as `verify-full` | No TLS |
| `disable` | No TLS (logs a warning) | No TLS |
| `require` | TLS, but any certificate is accepted (logs a warning) | The same |
| `verify-ca` or `verify-full` | TLS; the certificate must come from a trusted authority and name the server | The same |

`prefer` and `allow` normally mean "TLS if the server offers it". Someone
on the network can answer "no" for the server, so Bookclerk treats them as
not set. `verify-ca` normally skips the name, but the public authorities
are always trusted and give a certificate to anyone, so Bookclerk checks the
name for it too.

A server in another container or on a private network counts as another
machine, whatever its address. The usual PostgreSQL container has TLS turned
off, so a Compose setup with one needs `sslmode=disable` in the URL:

```toml
[database.postgres]
url = "postgres://bookclerk:secret@postgres:5432/bookclerk?sslmode=disable"
```

> [!WARNING]
> With `sslmode=disable`, anyone on the network between Bookclerk and the
> server can read the password and the library's data. Use it only on a
> network that nobody else is on, such as a Compose project's own network.

#### A certificate from a private authority

The public certificate authorities are trusted already. Many servers use
their own authority instead, including self-hosted ones and some managed
services (Amazon RDS, for example, publishes a certificate bundle for each
region). Add that authority's certificate with `sslrootcert`:

```toml
[database.postgres]
url = "postgres://bookclerk:secret@db.example.com/bookclerk?sslrootcert=postgres-ca.pem"
```

- The path is a PEM file, relative to the files folder unless it is
  absolute.
- Bookclerk reads the file at startup and passes only its certificates to
  the database plugin, never a private key that shares the file. They can
  be at most 24 KiB of PEM.
- Shared branches receive the certificates with the connection URL, so they
  need no copy of the file.
- With `sslrootcert` set, `sslmode=require` checks the certificate too, as
  `verify-full` does.
- `sslrootcert=system` names the public authorities.

A server that signs its own certificate works too: name that certificate in
`sslrootcert`. It has to name the server and must not be a certificate
authority itself, which `openssl` makes it unless told otherwise:

```sh
openssl req -new -x509 -days 825 -nodes -newkey rsa:4096 \
  -keyout server.key -out server.crt -subj "/CN=db.example.com" \
  -addext "subjectAltName=DNS:db.example.com" \
  -addext "basicConstraints=critical,CA:FALSE"
```

Use `IP:` in place of `DNS:` when the URL names an address.

Restart the daemon after you change the certificate file. Client
certificates (`sslcert`, `sslkey`) are not supported.

#### Connections set up before this rule

Earlier builds turned TLS off unless the URL asked for `require` or
stronger. An existing URL now behaves like this:

- **Server on this machine**: nothing changes.
- **Another machine, no `sslmode` (or `prefer` or `allow`)**: the
  connection now needs TLS with a certificate Bookclerk trusts. If the
  server has none, the library does not open and the error says what is
  missing. Turn on TLS on the server (`ssl = on`), and add `sslrootcert`
  if its authority is private. On a network you trust, such as a Compose
  project's own, `sslmode=disable` keeps the connection as it was.
- **Another machine, `sslmode=disable`**: still works, and now logs a
  warning.
- **`sslmode=require`**: still works, and now logs a warning because the
  certificate isn't checked. Remove `sslmode`, or add `sslrootcert`.
- **`verify-full`**: still works, and `sslrootcert` now works with it.
- **`verify-ca`**: now also needs a certificate that names the server.

A [shared branch](branches.md) keeps its own copy of the URL, from when it
joined, so changing the library's URL doesn't change the branch's. If its
library no longer opens, put the new URL in a file on the branch and set
`[database.postgres].url_file` there, or join again.

### String literals

Every connection turns on PostgreSQL's `standard_conforming_strings`,
whatever the server, database or role sets, and refuses to continue if the
server doesn't accept it. Bookclerk checks each plugin's SQL before it
runs, and that check depends on a backslash inside `'...'` being an
ordinary character.

### The PostgreSQL role

Give Bookclerk a role and a database of its own. The role needs no more
than this:

```sql
CREATE ROLE bookclerk LOGIN PASSWORD '…' CREATEDB;
CREATE DATABASE bookclerk OWNER bookclerk;
```

`CREATEDB` is only for plugins that keep a database of their own (see
[Plugin databases](#plugin-databases)). Leave it out when none does.

> [!IMPORTANT]
> Bookclerk opens plugins' databases with this same role. Each one is a
> separate PostgreSQL database, and PostgreSQL has no query that reaches
> across databases, so a plugin's SQL can't see the library. The role is
> not a second barrier behind that: a superuser role could read files or
> run programs on the database server through SQL. Don't use a superuser,
> and don't share the role with another application.

A superuser role would also install the schema revision on its own. Without
one, [install it once](#how-the-postgres-guest-checks-the-schema) by hand,
or leave it out.

The daemon keeps using the URL it opened, including for plugin bindings.
Reload refuses a changed or unreadable URL, even when `url_file` still
names the same file. Restart the daemon to use a rotated credential. To
move the library to another database, follow [Switch backends](#switch-backends).

### Connection budget

Each host that opens a PostgreSQL library runs its own Postgres guest, and
every server connection that guest opens comes out of one budget, set in
`[database.postgres.connections]`:

```toml
[database.postgres.connections]
max = 20                  # every pool and reserve of this host together
library = 10              # the library pool (at least 1)
per_binding = 2           # most connections one plugin database binding holds (at least 1)
maintenance = 2           # set aside to create and drop binding databases and stage restores
listener = 1              # set aside for the listener that hears other hosts' commits (0 turns it off)
idle_timeout_secs = 300   # close a connection idle this long (0 keeps them)
acquire_timeout_secs = 30 # wait this long for a connection, then fail with `unavailable`
```

The values shown are the defaults.

> [!NOTE]
> When `listener` is left out, it is 1 only if that still leaves plugin
> database bindings at least `per_binding` connections, and 0 otherwise.
> A budget sized before the listener existed keeps its binding room; set
> `listener` to choose for yourself.

- The library pool holds up to `library` connections. Library batches run
  on them side by side (see
  [How the Postgres guest runs library work](#how-the-postgres-guest-runs-library-work)).
- Every pool that runs batches has at least 1 connection. A batch needs
  only the connection it runs on, even to describe an empty result.
- `maintenance` and `listener` connections are set aside. When every
  maintenance connection is busy, maintenance borrows unused binding room.
  The daemon opens its one listener connection when it starts (see
  [Wake-ups across hosts](#wake-ups-across-hosts)); the CLI never opens it.
- Plugin database bindings share what's left
  (`max - library - maintenance - listener`, 7 by default). A binding's
  pool opens on first use with up to `per_binding` connections, or fewer
  (never below 1) when the room is short.
- When a binding needs room and none is free, the guest closes the least
  recently used binding pool that nothing is using: no batch running, no
  transaction, backup read view or staged restore open. That pool opens
  again on its next use, so a library can have more bindings than the
  budget has room for.
- A caller that finds no room within `acquire_timeout_secs`, or before its
  request's deadline when that's sooner, fails with `unavailable` and can
  retry.
- Connections report `application_name = bookclerk` unless the URL sets
  one, so `pg_stat_activity` shows which connections are Bookclerk's.
- The budget is read when the guest starts. A config reload that changes
  it is refused; restart the host to change it.
- At startup the guest logs a warning when `max` is larger than the
  server's `max_connections` leaves for ordinary roles, or than the role's
  `CONNECTION LIMIT` leaves free.

> [!IMPORTANT]
> The budget is per host. Every shared branch has its own, and so does the
> CLI while it runs beside the daemon. Size the server for their sum.

#### Sizing for a small managed PostgreSQL

Small managed plans allow 20 to 25 connections and keep a few for the
provider. To serve one library from two hosts on a plan with 25
connections:

1. Find what the role can use. Subtract the provider's reserved
   connections from the plan's limit: for example 25 - 3 = 22.
2. Leave room for the CLI and for your own `psql` session: 22 - 4 = 18.
3. Split the rest between the hosts: 9 each.
4. Give each host this budget:

   ```toml
   [database.postgres.connections]
   max = 9
   library = 4
   per_binding = 2
   maintenance = 1
   listener = 1
   idle_timeout_secs = 60
   ```

   Each host keeps 4 library connections, sets 1 aside for maintenance and
   1 for its listener, and shares 3 among its plugin databases. A
   shorter idle timeout gives connections back to the server sooner.

5. Restart both hosts, then check the total with
   `SELECT count(*) FROM pg_stat_activity WHERE application_name = 'bookclerk';`.

The smallest budget that still serves plugin databases is
`max = 2, library = 1, maintenance = 0` (the listener then defaults to 0): one library
connection and one binding pool of one, which creating a plugin database
borrows while the binding is idle. Staging a restore of a plugin database
needs 1 more connection, from `maintenance = 1` or a larger `max`. With
`max = 1, library = 1` the library works, but plugin
databases and restores fail at once with an error that names
`[database.postgres.connections]`. Without a listener, work another host
queues waits for the one-minute safety sweep.

#### Wake-ups across hosts

When several hosts serve one PostgreSQL library (shared branches, or the
CLI beside the daemon on another machine), a job one host queues wakes the
others at once rather than at their next one-minute sweep.

- Each write the host commits names the worker topics it touched (`jobs`,
  `events`, `deliveries`, `control`, `links`, `person`). Inside the same
  transaction, the guest publishes each topic whose statements changed a
  row with `NOTIFY` on the channel `bookclerk_<topic>`. PostgreSQL delivers
  a notification only when its transaction commits, so a rolled-back write
  wakes no one.
- The daemon subscribes to every topic when it starts, through the one
  `listener` connection, then has its workers look for work once, so a
  commit made before it was listening is not missed. Each notification
  then wakes the workers of its topic. A host ignores the echo of its own
  commits, which already woke its workers.
- A notification is only a hint: woken workers re-read the database, and
  hints that arrive together fold into one wake.
- When the listener connection drops (a server restart, a network blip),
  the guest reconnects with a growing pause and the daemon has every
  worker look for work again, since hints may have been missed meanwhile.
- The one-minute safety sweep, the timer for the next waiting job, and
  lease renewals stay as they were.
- With `listener = 0` the guest offers no subscriptions, and other hosts'
  work is found by the sweep. SQLite serves one host, whose own commits
  wake its workers.

### How the Postgres guest runs library work

Library batches run side by side, each on its own pooled connection.

- The guest runs library batches, streamed reads, transactions and backup
  read views side by side, up to as many as its library pool has
  connections (10 by default, see [Connection budget](#connection-budget)).
  Each one needs only the connection it runs on, even to describe a result
  with no rows. Past that they wait their turn.
- A batch with a deadline that passes while it waits fails with
  `deadline_exceeded` and never reaches the server.
- A backup read view takes one connection for as long as it is open and
  holds up nothing else: writes still commit, and the view keeps reading
  the snapshot it took when it opened. A view waits up to 30 seconds for a
  connection, then fails with `unavailable`, and it is rolled back after 15
  minutes.
- Correctness doesn't depend on running one batch at a time. Several
  hosts (a shared branch, the CLI beside the daemon) already write to one
  PostgreSQL library at once, so guarded statements, slot rows and
  receipts in the database keep it consistent.
- A plugin's database binding gets lanes of its own the same way, sized to
  the binding's pool (at most `per_binding` connections): its batches,
  streamed reads, envelopes and backup read views share them. Its
  transactions take no lane.
- The daemon keeps up to 32 database calls in flight to the guest and
  lets up to 1,024 more wait, carrying at most 64 MiB of SQL and
  parameters between them, with no binding holding more than three
  quarters of any of these. Past that a call fails at once with
  `unavailable`
  (see
  [Calls arrive side by side](../plugins/abi.md#calls-arrive-side-by-side)).

### How the Postgres guest checks the schema

Each batch is checked against the library's schema: its tables, columns and
the binding catalog. The guest remembers the schema between batches and
reads one small key first to see whether it is still current. Changes made
outside Bookclerk, from `psql` or another program, are seen by the next
batch either way.

- **With the schema revision** the key is a single token, and the check
  costs about as much as `SELECT 1`. An event trigger replaces the token in
  the same transaction as every `CREATE`, `ALTER`, `DROP` or other DDL
  command any role runs in the database. A trigger on each binding catalog
  table does the same when its rows change. A rolled-back change takes its
  token change with it, and a token never comes back.
- **Without it** the key digests the schema's columns and catalog rows,
  which takes a few milliseconds on a library-sized schema. A plugin
  binding's batch digests only its catalog.

The guest installs the schema revision on its own when its role is a
superuser, because only a superuser can create an event trigger. It
creates:

- the `bookclerk_schema_revision` schema, with its functions and a
  `pending` table;
- the `bookclerk_schema_revision` event trigger, which keeps the token as
  its comment;
- a `bookclerk_schema_revision` trigger on `bookclerk_sql_catalog` and
  `bookclerk_sql_schema`.

When the role isn't a superuser, an operator can install the revision once:

1. As a superuser, connect to the library's database and run the script
   below.
2. Restart the daemon, or wait a minute. The guest then adds the catalog
   tables' triggers itself, as their owner.

```sql
BEGIN;
SELECT pg_advisory_xact_lock(hashtext('bookclerk_schema_revision'));
CREATE SCHEMA IF NOT EXISTS bookclerk_schema_revision;
CREATE TABLE IF NOT EXISTS bookclerk_schema_revision.pending (txid xid8 PRIMARY KEY);
DO $owner$
BEGIN
    IF NOT (SELECT r.rolsuper FROM pg_catalog.pg_namespace n
            JOIN pg_catalog.pg_roles r ON r.oid = n.nspowner
            WHERE n.nspname = 'bookclerk_schema_revision')
        OR NOT (SELECT r.rolsuper FROM pg_catalog.pg_class c
            JOIN pg_catalog.pg_roles r ON r.oid = c.relowner
            WHERE c.oid = 'bookclerk_schema_revision.pending'::pg_catalog.regclass) THEN
        RAISE EXCEPTION 'bookclerk_schema_revision is owned by a role that is not a superuser';
    END IF;
END $owner$;
CREATE OR REPLACE FUNCTION bookclerk_schema_revision.mark() RETURNS void
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $mark$
BEGIN
    PERFORM pg_catalog.set_config('bookclerk.schema_changed', 'on', true);
    IF pg_catalog.current_setting('transaction_read_only') = 'off' THEN
        INSERT INTO bookclerk_schema_revision.pending (txid)
            VALUES (pg_catalog.pg_current_xact_id()) ON CONFLICT DO NOTHING;
    END IF;
END $mark$;
CREATE OR REPLACE FUNCTION bookclerk_schema_revision.on_ddl() RETURNS event_trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $ddl$
BEGIN
    PERFORM bookclerk_schema_revision.mark();
END $ddl$;
CREATE OR REPLACE FUNCTION bookclerk_schema_revision.on_write() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $write$
BEGIN
    PERFORM bookclerk_schema_revision.mark();
    RETURN NULL;
END $write$;
CREATE OR REPLACE FUNCTION bookclerk_schema_revision.on_commit() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $commit$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_catalog.pg_event_trigger
            WHERE evtname = 'bookclerk_schema_revision') THEN
        EXECUTE pg_catalog.format('COMMENT ON EVENT TRIGGER bookclerk_schema_revision IS %L',
            pg_catalog.gen_random_uuid()::text);
    END IF;
    DELETE FROM bookclerk_schema_revision.pending WHERE txid = NEW.txid;
    RETURN NULL;
END $commit$;
REVOKE ALL ON FUNCTION bookclerk_schema_revision.mark() FROM PUBLIC;
REVOKE ALL ON FUNCTION bookclerk_schema_revision.on_ddl() FROM PUBLIC;
REVOKE ALL ON FUNCTION bookclerk_schema_revision.on_commit() FROM PUBLIC;
REVOKE ALL ON TABLE bookclerk_schema_revision.pending FROM PUBLIC;
GRANT USAGE ON SCHEMA bookclerk_schema_revision TO PUBLIC;
GRANT EXECUTE ON FUNCTION bookclerk_schema_revision.on_write() TO PUBLIC;
DO $install$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_catalog.pg_trigger
            WHERE tgname = 'bookclerk_schema_revision'
            AND tgrelid = 'bookclerk_schema_revision.pending'::pg_catalog.regclass) THEN
        CREATE CONSTRAINT TRIGGER bookclerk_schema_revision
            AFTER INSERT ON bookclerk_schema_revision.pending
            DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
            EXECUTE FUNCTION bookclerk_schema_revision.on_commit();
        ALTER TABLE bookclerk_schema_revision.pending
            ENABLE ALWAYS TRIGGER bookclerk_schema_revision;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_catalog.pg_event_trigger
            WHERE evtname = 'bookclerk_schema_revision') THEN
        CREATE EVENT TRIGGER bookclerk_schema_revision ON ddl_command_end
            EXECUTE FUNCTION bookclerk_schema_revision.on_ddl();
        ALTER EVENT TRIGGER bookclerk_schema_revision ENABLE ALWAYS;
    END IF;
    EXECUTE pg_catalog.format('COMMENT ON EVENT TRIGGER bookclerk_schema_revision IS %L',
        pg_catalog.gen_random_uuid()::text);
END $install$;
COMMIT;
```

To remove it, run `DROP EVENT TRIGGER bookclerk_schema_revision;` and
`DROP SCHEMA bookclerk_schema_revision CASCADE;` as a superuser. A guest
whose role is a superuser installs it again on its next batch, so either
run the library with a role that isn't one, or disable the trigger instead
with `ALTER EVENT TRIGGER bookclerk_schema_revision DISABLE;`.

> [!NOTE]
> The guest checks that both triggers are enabled for every session, with
> nothing narrowing what they fire on. When anything differs (a disabled
> trigger, a catalog table restored without its trigger) it reads the
> digests instead, so a missing or altered trigger costs speed, never
> correctness. It never re-enables or replaces an event trigger that
> exists: to pause the revision, disable the trigger. Turning it back on
> starts a new revision, so schema changes made while it was off are never
> missed. A superuser who turns
> event triggers off for a session on purpose is outside what it can
> detect.

The script refuses to run when a role that isn't a superuser already owns
a `bookclerk_schema_revision` schema or `pending` table, because the
functions write to that table with superuser rights.

### How the Postgres guest reaches the server

The guest is native-behind-workerd.

- The sibling `NetPolicy::Deny` jail blocks ambient TCP. sqlx talks to a
  guest-local Unix socket that the SDK splices through the inherited
  CONNECT mux (Linux and macOS).
- At spawn, the host overlays TCP plus the loopback and private CIDRs
  implied by `[database.postgres].url` onto the guest selected by
  `[database].plugin` (a canonical PluginKey, or an unambiguous kind
  token such as `postgres` or `pg`). The overlay isn't persisted as
  invented structural authority.
- The grant is built only at spawn, so the host refuses to start a
  first-party Postgres guest whose URL it can't read yet. The command
  fails with "the configured PostgreSQL connection could not be read";
  make the credential readable and run it again.
- A second install that reuses `id = "postgres"` doesn't receive the
  operator URL when `[database].plugin` names the other PluginKey.
- On Windows the guest uses the same sibling Deny plus the inherited
  `handle:` mux for SDK HTTP. Postgres Unix-socket mediation is Unix-only,
  so when `BOOKCLERK_SOCKET_PROXY` is set on Windows the guest fails closed
  rather than dialing ambient TCP (sqlx has no Unix-socket rewrite there).

## Switch backends

A backend cutover needs exclusive access from the last source write through
verification and restart on the destination. A live copy can silently drop a
configuration change, queued job or published event acknowledged during the
copy. Bookclerk refuses the CLI copy and apply operations because its database
adapters cannot prove that every writer has stopped. The daemon returns
HTTP 409 for a copy or apply. Settings and config reload also refuse changes
that would replace the running database connection.

To preview the source row counts, use the CLI or send
`{"to":"postgres","dry_run":true}` to `POST /api/database/migrate`. A
preview does not open the destination. On first use, the CLI installs and
discovers the bundled adapters. It opens an existing SQLite source read-only.
If the source file or its parent directory is missing, the preview fails
without creating either one. Counts can change as writers run.

A preview that can't count the source answers HTTP 400 with an `error`
code and a `message` that says what to change. Adapter and engine
details stay in the daemon log:

| `error` | Meaning |
| --- | --- |
| `invalid_adapter` | `from` or `to` doesn't name a distinct, installed database adapter. |
| `source_missing` | The source database doesn't exist. Check its path or connection settings. |
| `source_unreadable` | The source exists but can't be opened read-only. |

The preview never changes the source or its directory. A SQLite file in
WAL mode whose `-wal` and `-shm` files are missing can't be opened
read-only without creating them, so the preview refuses it. Stop every
writer, let SQLite close the database cleanly (or switch it to
`journal_mode=TRUNCATE`), then preview again. Bookclerk's own SQLite
library uses WAL mode and keeps both files when it closes, so it previews
as it is.

```sh
bookclerk config database migrate --from sqlite --to postgres --dry-run
```

An offline recovery-point cutover requires `consistentBackupRead` on the
source and `atomicUnitRestore` on the destination. The bundled SQLite and
PostgreSQL adapters advertise both capabilities.

Proceed only after the source CLI creates and verifies the archive. If
capture, verification or a later step fails, stop the cutover and keep
all nodes on the original configuration, database and credential.

In the commands below, `$source_files` and `$source_config` are the
running installation's files directory and configuration file.
`$destination_files` is a new directory for the destination's adapter
and `config.toml`. Use each installation's own database and authentication
environment when running its commands, since environment variables can
override the file.

1. Stop every daemon, worker and CLI writer on every node.
2. Restrict access to both databases to the cutover operator until
   verification and cutover are complete.
3. Create a recovery point using the source installation. The flag includes
   every registered plugin database.

   ```sh
   bookclerk --bookclerk-files "$source_files" --config "$source_config" \
     db backup create --path ./cutover.tar.gz --include-plugin-databases
   ```

4. Verify the archive.

   ```sh
   bookclerk --bookclerk-files "$source_files" --config "$source_config" \
     db backup verify --from ./cutover.tar.gz
   ```

5. Export the source master key to a new, private recovery file. Enter a
   recovery password at the prompt and keep it separate from the file.

   ```sh
   bookclerk --bookclerk-files "$source_files" --config "$source_config" \
     config master-key export --out ./cutover-recovery.key
   ```

6. Prepare the destination's `config.toml` with its database adapter,
   connection settings and intended key store. Keep the source
   configuration and its database credential available for rollback.
7. Check that the resolved destination library database is empty and
   distinct from the source.
8. Check that each included plugin binding resolves outside every source
   database. SQLite bindings need
   a separate `plugin-databases/` directory under the destination files
   directory. For a PostgreSQL-to-PostgreSQL move with bindings, use a
   separate cluster because plugin and binding IDs determine database names.
9. Import the source master key before opening the destination library.
   The destination files directory must have no `master.key` yet. Enter
   the recovery password at the prompt.

   ```sh
   bookclerk --bookclerk-files "$destination_files" --config "$destination_files/config.toml" \
     config master-key import --from ./cutover-recovery.key
   ```

   The recovery point includes sealed secrets, such as store sign-ins,
   that need this key. For a file-backed source key (`BCK1` or `BCK2`),
   `import --from` also accepts a private copy of the source `master.key`.
   For a wrapped file, enter the source file's wrapping password.
10. Restore the archive into the destination. Restore replaces the library
    and each included plugin database at their resolved locations.

    ```sh
    bookclerk --bookclerk-files "$destination_files" --config "$destination_files/config.toml" \
      db restore --from ./cutover.tar.gz
    ```

11. Verify the destination's library identity, configuration revisions,
    jobs and data against the stopped source. Keep the source and the
    archive available for rollback.
12. Point every node at the verified destination before restarting writers.
    Keep stale nodes disconnected from the source.

See [Recovery points](backups.md#recovery-points) for backup and restore
commands and adapter limitations.

## Plugin databases

Plugins that declare `[[databases]]` bindings (`binding = "DB"` and so on)
get Workers-style **named database bindings**: one isolated database per
binding.

- The active adapter provisions each one: a SQLite file or a PostgreSQL
  **database**. It is recorded in the
  host's `plugin_databases` registry.
- A SQLite file is
  `$BOOKCLERK_FILES_DIR/plugin-databases/<plugin>/<BINDING>.db`, and the
  registry keeps its path from the files directory on. You can move or copy
  the whole directory: each library opens the files in its own. An older
  library's registry holds full paths; they are read the same way.
- On PostgreSQL they open with the library's own role, not one role per
  plugin (see [The PostgreSQL role](#the-postgresql-role)).
- These SQL bindings don't replace `[[kv_namespaces]]`.
- Bindings are consented per name (`database:<NAME>` grant entries).
- Jobs never receive the host library as guest SQL.

To list or remove them:

```sh
bookclerk plugins db list
bookclerk plugins db drop <plugin> [binding]
```

`drop` deletes the database itself (the SQLite file or `DROP DATABASE`),
then the registry row. Unknown adapters fail closed.

> [!IMPORTANT]
> A running plugin keeps its databases open. Stop Bookclerk before you drop
> one. The plugin makes a new, empty database when it next starts.

For plugin authors, see
[ABI → Isolated plugin database bindings](../plugins/abi.md#isolated-plugin-database-bindings).

## Encrypted secrets

Store credentials and other runtime secrets are stored in the
`encrypted_secrets` table, not in files:

- store credentials for Audible, Libro.fm, Chirp and GraphicAudio;
- the Widevine device file of an Audible account, inside its store
  credentials, or [your own](stores.md#your-own-device-file) as the Audible
  plugin's `widevine_device` setting;
- S3 destination keys, which are `secret` settings of the `s3` plugin
  instance. With none set, the guest uses the AWS credentials the operator
  shares with it (see
  [Credentials](output.md#credentials)).
- R2 destination keys and its queue API token, which are `secret`
  settings of the `r2` plugin instance.
- The B2 destination's application key, which is a pair of `secret`
  settings of the `b2` plugin instance.

> [!NOTE]
> Bookclerk no longer creates or reads an `Accounts/` directory.

### The master key

Every secret is stored as **`sealed-v2`**: XChaCha20-Poly1305 with a random
24-byte nonce, and a key derived from the process-wide **Data Encryption Key
(DEK)**.
There is **no per-row key derivation** (Argon2).

The row's identity (`kind`, `provider`, `account_type`, `account_id` and
`name`) is authenticated with the value. A sealed value copied onto another
row doesn't open. See the [Sealed values ADR](../adr/sealed-values.md) for
what that does and doesn't stop.

The DEK is loaded at startup by `bookclerk_library::configure_master_key`
from `$BOOKCLERK_FILES_DIR/master.key`, or from the OS keychain item that
file names. `master.key` has one of three formats:

| Header | Contents |
| --- | --- |
| `BCK1` | The raw 32-byte DEK, unprotected. For development and testing only |
| `BCK2` | The DEK wrapped with `BOOKCLERK_AUTH_PASSWORD`, through Argon2id and XChaCha20-Poly1305 |
| `BCK3` | No key: a pointer to the OS keychain item that holds the `BCK1` or `BCK2` envelope, and the DEK's SHA-256 fingerprint |

> [!IMPORTANT]
> Set `BOOKCLERK_AUTH_PASSWORD` (or `[auth].password`) in production, so
> `master.key` is wrapped at rest.

When a password is set and the key is a raw `BCK1` (in `master.key` or in
its keychain item), Bookclerk re-wraps it as `BCK2` in the same place.
That happens at startup, on `bookclerk config master-key wrap`, or on a
daemon reload (SIGHUP or `POST /api/config/reload`).
`bookclerk config set auth.password` is refused, because other users of the
machine can read a command's arguments.

**Fail-closed:** if a record exists but can't be unsealed (a wrong master
key, a corrupt nonce, or a missing DEK), Bookclerk returns an error rather
than falling through to an unencrypted fallback.

### Libraries sealed by an older build

Builds from before 2026-12-25 sealed secrets as `sealed-v1`, which was not
bound to its row. Bookclerk refuses those values and doesn't convert them:
the error names the value and says to connect or set it again.

The library's schema changed in the same build, so such a library doesn't
open at all (see [Schema versions](#schema-versions)). Start a new one with
`cargo reset --yes` in a development checkout, or with an empty files
directory. Then connect the store accounts, enter plugin settings and
secrets, and make webhook addresses and branch links again.

### The key in the OS keychain

`[auth].key_store` chooses where a new key is kept:

| Value | Where | Default for |
| --- | --- | --- |
| `keychain` | macOS Keychain, Windows Credential Manager, or the Secret Service on a Linux desktop | The desktop window |
| `systemd-creds` | Sealed with `systemd-creds` (TPM2, or the host key) beside `master.key`, or a unit credential the administrator sealed | Nothing (set it on a Linux server) |
| `file` | `master.key` itself | `bookclerkd` and the CLI |

On a keychain or `systemd-creds` install `master.key` only names the
item (`BCK3` for the keychain, `BCK4` for `systemd-creds`), so a copy of
the files directory no longer carries a usable key. The item holds the
same `BCK1`/`BCK2` envelope, so a password still wraps it when set.

- **Loading follows `master.key`.** A `BCK3` or `BCK4` file reads the item
  and checks the key against the fingerprint. A missing item, a locked
  keychain or a different key is an error; Bookclerk never mints a new key
  in its place.
- **The desktop window moves its key.** On start it moves a key still in
  `master.key` into the keychain, unless `[auth].key_store` is set. If the
  keychain can't take it, the key stays in the file and the window starts.
- **Servers move only when asked:**
  `bookclerk config master-key move keychain` (or `move file` to go back).
  The key itself doesn't change, so sealed secrets stay readable. The
  command also sets `[auth].key_store`. Stop `bookclerkd` first.
- **`systemd-creds` seals on start.** With `key_store = "systemd-creds"`,
  `bookclerkd` moves a key still in `master.key` into a `systemd-creds`
  credential when it starts, and seals a new key there. It always falls
  back: if sealing fails for any reason, the key stays in the file with a
  warning. See
  [Running Bookclerk → Sealing the key with systemd-creds](operations.md#sealing-the-key-with-systemd-creds),
  which also covers sealing it yourself on an older systemd.
- **A set `key_store = "keychain"` is required.** With `keychain`
  configured, a keychain that can't be reached stops a first start
  instead of writing the file.
  A config reload applies a changed `key_store` to the next key placed (a
  shared-branch join); it does not move an existing key.

> [!NOTE]
> A headless Linux server usually has no Secret Service (no session
> D-Bus, nothing to unlock a collection at boot). Use `systemd-creds`
> there, or keep the file wrapped with a password; see
> [Running Bookclerk → systemd](operations.md#systemd).

Back up a keychain or `systemd-creds` key with a recovery copy:

```sh
bookclerk config master-key export --out ./bookclerk-recovery.key
bookclerk config master-key import --from ./bookclerk-recovery.key
```

`export` wraps the copy with a password read from stdin (never argv).
`import` restores it, or a copied `master.key`, on an install that has no
key yet, into that install's store. `bookclerk config master-key status`
shows the store and whether the key is wrapped. When the key's store
can't be read (a locked keychain, or a `systemd-creds` credential that no
longer unseals), it prints why, includes it as `read_error` in `--format
json`, and exits non-zero, so a health check can catch it.

The operator can also save a recovery copy from the web app:

- **The desktop window asks once.** Starting a library in the window
  asks for a recovery password (at least 12 characters) and downloads
  `bookclerk-recovery-key.bck`, wrapped with it. The step can be skipped
  after a warning.
- **Settings reminds.** While the key is in the keychain or sealed with
  `systemd-creds` and no copy is recorded as saved, Settings → Address and
  safety shows a reminder with the same form, for the desktop window and
  for a server with `key_store = "keychain"` or `"systemd-creds"`. An Owner sees the
  reminder in Your account, with a pointer to **Operator access**.
- **Being signed in as the operator isn't enough to get the key.** The
  daemon makes a copy only on the computer that holds the key: in the
  desktop window, or in a browser there that opens Bookclerk at
  `localhost`. Where `config.toml` names a reverse proxy
  (`daemon.trusted_proxies` or a public origin), no browser counts, since a
  proxy on that computer can pass for one. Then, and from anywhere else,
  Settings shows the `master-key export` command to run on that computer. A key wrapped
  with the auth password can be copied from anywhere, but only by sending
  that password as well; wrong ones are throttled like sign-ins.
- **The answer is per key.** It is kept in `master-key-recovery.json`
  beside `master.key`, with the key's fingerprint, so a restored or
  replaced key asks again. The file holds no secret.

The routes behind it: `GET /api/config/master-key` (the operator or an
Owner) reads the status; `POST /api/config/master-key/recovery-copy` (the
passwords go in the body) and `PUT
/api/config/master-key/recovery-copy/state` are the operator's. See the
[Web API](api/README.md) reference.

### Bootstrap secrets stay outside the database

These are needed to open the database or unwrap the master key, so they
can't be stored in it:

- `BOOKCLERK_AUTH_PASSWORD` (or the file `BOOKCLERK_AUTH_PASSWORD_FILE`
  names, or a `bookclerk-auth-password` systemd credential) or
  `[auth].password`, which wraps the key at rest (the environment is
  preferred), and `[auth].key_store`, which says
  where new keys go;
- `BOOKCLERK_DATABASE_POSTGRES_URL` (or `database.credential` and the key
  store it points into, on a shared branch), the database connection;
- `BOOKCLERK_OPERATOR_TOKEN`, an optional override for the durable
  operator API token, at least 32 characters (otherwise it is sealed in `encrypted_secrets`; see
  `bookclerk daemon token`);
- `config.toml` itself, which stays on disk.

## How it works (for contributors)

The rest of this page is for people changing Bookclerk's database code.

### Who owns what

| Crate | Owns |
| --- | --- |
| [`bookclerk-library-schema`](../../crates/bookclerk-library-schema) | Greenfield DDL ([`migrations`](../../crates/bookclerk-library-schema/src/migrations.rs)), SeaORM entities, host-owned atomic SQL plans, schema application after connect, backups; works on a bare connection |
| [`bookclerk-library`](../../crates/bookclerk-library) | Domain invariants and [`LibraryStore`](../../crates/bookclerk-library) CRUD (`from_connection` only); re-exports the schema crate at its old paths |
| `bookclerk-plugin-database-{sqlite,postgres}` | Connection and transport, capability advertisement, bind encoding, generic query, execute and atomic batch, error and timing normalization. **Not** Bookclerk table names, schema version selection, or named domain operations |
| Host (`bookclerk-plugin-host`) | Spawns the guest, mediates secrets into tagged `DbConnectParams`, negotiates capabilities, applies remaining DDL, compiles plans, validates result envelopes, interprets statement results, forwards SeaORM through the RPC proxy |

Core stays database-agnostic. It sees a migrated `DatabaseConnection`, and
the host always attaches
[`AtomicTxnBackend`](../../crates/bookclerk-library) (a generic atomic
plan on the guest, and host `interpret_plan` on the result) for atomic
security, job and event operations. Domain names stay in host code.

The guest returns a bootstrap `{ "engine" }` for diagnostics only. The
host always builds the SeaORM RPC proxy as SQLite-shaped canonical SQL
(`?` placeholders), and never admits or rejects a guest based on its
physical engine.

### Why SeaORM

Bookclerk used to use hand-written `rusqlite` SQL in `bookclerk-library`.
To keep schema and queries maintainable the way a TypeScript app uses
Prisma, these Rust options were compared:

| Option | What it is | Prisma-like DX | SQLite | Cloudflare D1 | Fit with Bookclerk |
| --- | --- | --- | --- | --- | --- |
| **SeaORM** | Async ActiveRecord-style ORM (entities, `ActiveModel`, relations, migrations) | Closest maintained match (TypeORM/Prisma ergonomics) | `sqlx-sqlite` | First-class `ProxyDatabaseTrait` (HTTP / Workers) | **Chosen** |
| **Diesel** | Sync compile-time query DSL | Strong types; steeper DSL; less “entity CRUD” feel | Excellent | `diesel-d1` is experimental, WASM Workers-only; HTTP API not ready | Strong for SQLite-only; weak for D1 from `bookclerk`/`bookclerkd` |
| **SQLx** | Compile-checked SQL, not an ORM | Far from Prisma | Yes | No first-class driver | Good toolkit, not the maintainability target |
| **prisma-client-rust** | Generated Prisma client for Rust | Most Prisma-like | Yes | Via Prisma ecosystem | **Unmaintained**, rejected |
| **Stay on rusqlite** | Thin SQLite wrapper | None | Native | Would be bespoke HTTP | Status quo; no ORM win |

SeaORM 2 was chosen because:

- its entity and `ActiveModel` workflow is closest to Prisma Client usage;
- the same `DatabaseConnection` serves local SQLite and D1 (through the
  proxy);
- the schema stays SQL-first (one greenfield version-1 pack) while queries
  use typed entities.

D1 has since been retired as a library database
([ADR: BookclerkSQL v2](../adr/bookclerk-sql-v2.md)); the comparison is
kept as the record of why SeaORM's proxy backend was chosen.

**Why not Diesel?** Diesel's compile-time guarantees are excellent, and
the old `LibraryStore` was sync-friendly. D1 is the deal-breaker for an
in-process daemon and CLI:

- The official path to remote D1 from native binaries is the Cloudflare
  **HTTP** query API.
- SeaORM already supports custom backends through
  `Database::connect_proxy`.
- Diesel custom backends need
  `i-implement-a-third-party-backend-and-opt-into-breaking-changes` and a
  full `Backend`/`Connection` stack, and `diesel-d1` today is Workers WASM
  plus binding only.

### One SQLite link

SeaORM's `sqlx-sqlite` driver needs `libsqlite3-sys` `<0.38`. Upstream
`audible-rs` pins `rusqlite` 0.40 (`libsqlite3-sys` `^0.38`). Cargo can't
link two `links = "sqlite3"` crates in one binary, so Bookclerk:

- Pins workspace `rusqlite` to **0.39**, so it shares `libsqlite3-sys`
  0.37 with a single SQLite link. Host schema apply no longer uses
  `rusqlite_migration`.
- Vendors `audible-rs` under
  [`third_party/audible-rs`](../../third_party/audible-rs) (see
  `BOOKCLERK_PATCH.md` there). The plugin uses audible-rs as a library
  (`default-features = false`). Its optional `cli` feature still pins
  `rusqlite` 0.39, so a CLI rebuild would share the same SQLite link.
- Uses SeaORM's **`proxy`** backend for local SQLite (a rusqlite
  wrapper).

`sqlx-postgres` and `runtime-tokio` are enabled on the `sea-orm`
workspace dependency. Postgres TLS comes from sqlx's `tls-rustls-aws-lc-rs`
feature, which `bookclerk-db-guest` enables (see
[One TLS backend](../internals/tls.md)). `sqlx-sqlite` is deliberately left out, because
SeaORM 2.0's driver currently fails to compile against `sea-query` 1.0.x
(the `Value` payload boxing change).

### LibraryStore

The operator-facing [`LibraryStore`](../../crates/bookclerk-library) is
**SeaORM-backed and async**: it holds a `DatabaseConnection`, and every
method is an `async fn` returning `Result<…>`.

- Production opens go through `bookclerk_plugin_host::open_library_store`
  (an external guest is required).
- Tests may use `bookclerk_plugin_database_sqlite::open_memory` (a
  dev-dependency on the plugin crate with `host-helpers`) for a bare
  connection with the host schema, or
  `bookclerk_db_testkit_store::sqlite::open_store_memory` /
  `open_store` (a dev-dependency on `bookclerk-db-testkit-store`) for a
  `LibraryStore`. All of them refuse a statement outside the SQL contract
  (see [Testing against the limits](../plugins/database-limits.md#testing-against-the-limits)).

CRUD runs on typed **SeaORM entities** (see
[`crate::entities`](../../crates/bookclerk-library-schema/src/entities)): one
`DeriveEntityModel` per table (`accounts`, `holdings`, `works`,
`title_requests`, `title_request_sources`, `encrypted_secrets`, …).

- Reads use `Entity::find()` with `QueryFilter` and `QueryOrder`.
- Writes use `ActiveModel` insert and update.
- Upserts that used to rely on `ON CONFLICT … COALESCE(…)` are
  load-then-merge in Rust, so the same behavior holds on every backend.
- Entity integer columns are `i64`, reals `f64`, blobs `Vec<u8>`, and
  text (including RFC 3339 timestamps) `String`.

The SQLite proxy in the database plugin returns **typed** SQL `NULL`s, so
SeaORM `Option<T>` decoding works. It reads each column's declared type
(rusqlite `decl_type`) and emits the matching `Value::*(None)`.

### Insert ids

The typed execute ABI has no last-insert-id, because engines can't report
a portable one. The proxy's SQLite backend also doesn't use SeaORM
`RETURNING`: `ActiveModel::update` would then emit an unbounded
`UPDATE … RETURNING`, which the host can't bound.

Instead, `db.execute` sends a single-tuple `INSERT … VALUES (…)` into a
table with an `INTEGER PRIMARY KEY AUTOINCREMENT` column as
`… RETURNING <identity>`, with host-proven `maxRows = 1`. It reports the
returned key as `last_insert_id`. So `ActiveModel::insert` and
`Entity::insert(..).exec` see the real key on every engine. Other writes,
including `ON CONFLICT` upserts, report `last_insert_id = 0`.

### Atomic operations

Host code never opens an interactive transaction on the store connection
([`begin()` is refused](../plugins/sql-contract/v2.md#choosing-between-a-batch-and-a-transaction)).
Atomic library operations use the typed atomic `execute` on every bundled
backend. They include claim redeem, last-owner demote, disable and delete,
password rotation, TOTP enroll and disable, consume-once OIDC RP state and
WebAuthn challenges, job admit and claim, and event publish, dispatch and
claim.

1. The **host** compiles a bounded generic SQL plan: statements, binds,
   outcome selectors and receipt wrapping.
2. The SQLite and PostgreSQL guests run that plan in one native local
   transaction.
3. Every guest returns the same generic batch result: per-statement
   `rows` and `rowsAffected`.
4. The host interprets receipts and application status (`ok`, `empty`,
   `lastOwner`, …). Guests don't parse Bookclerk operation names or table
   names.

Each call carries an `operationId` and a `requestHash`. Host-authored SQL
writes a durable receipt in the same transaction, so a committed result
whose HTTP or RPC response is lost can be retried without a second
mutation.

Structured statuses include `ok`, `empty`, `lastOwner`, `claimInvalid`,
`passwordRequired`, `notFound` and `idempotencyConflict`. Consume-once
operations use `DELETE … RETURNING`, so a missing or expired row can't be
observed twice.

A consume-once operation (OIDC sign-in state, WebAuthn challenge) keys
its receipt on the row and on an id the daemon picks for each HTTP
request. When a reply is lost, the daemon retries the same request up to
three times in all under that id, and the retry gets the payload back.
A different request that presents the same state or challenge, even
inside the receipt's lifetime, finds it already used.

### Capabilities and limits

After `openSession` the host calls the typed
`AdapterDatabaseSession.capabilities`, and stores the negotiated
`DbCapabilities`.

- Host schema markers use `schemaMigrations` (required). `timing` isn't
  host policy.
- Every numeric cap must be at least the
  [BookclerkSQL v2 minimum](../plugins/sql-contract/v2.md#minimums); a
  guest below one isn't loaded.
- The host rejects plans that exceed `maxStatements`, per-statement
  `maxBinds` or `maxPayloadBytes`, or that have out-of-range selectors.
- A statement that yields more than `maxResultRows` **fails the plan**.
  Nothing is silently truncated.
- Guests also advertise `maxResultBytes`, `maxCellBytes`,
  `maxRequestBytes` and `maxAtomicResultBytes`. `0` means unspecified and
  fails closed. Batch request and result caps are at or below the scalar
  limit.
- Guests that stream results advertise `maxStreamedResultBytes` and
  `maxStreamedResultRows` (each at least its inline counterpart; `0` on
  both means no streaming). The host reads every standalone library
  batch, such as a catalog page or a Discover feed, through
  `executeStreamed` when the guest streams, so a page of enriched rows
  arrives whole instead of being re-read in smaller pieces. On a native
  guest (such as first-party sqlite and Postgres), a read-only batch's
  rows stream from the engine as they are produced, and a plugin's reads
  on database bindings that guest serves reach it the same way. An
  isolate (workerd) guest built on the TypeScript or Python SDK streams
  too: its batch runner sends a read's rows as a `ByteSource` while the
  batch runs, and inlines only a reply that fits one scalar. First-party
  sqlite and Postgres stream up to 64 MiB and 250 000 rows. A result past the streamed budget still fails
  closed with `limit_exceeded`. Against a guest that doesn't stream, those
  reads fall back to pieces, halving a piece whose inline result would
  exceed `maxResultBytes` or whose rows would exceed the guest's
  `maxResultRows`.
- Guests that omit `returning`, or advertise `0` row, payload or atomic
  caps, aren't loaded.

### Errors, cancellation and deadlines

Guest failures are classified from SQLSTATE and `SQLITE_*` codes, not by
matching English words such as `"unique"`:

| Cause | Error |
| --- | --- |
| Constraint | `conflict` |
| Busy or serialization | `unavailable` (the same `operationId` is retried) |
| Timeout | `deadline_exceeded` |
| Syntax | `invalid_params` |

Cancel and deadlines stay at the RPC and session level.
`deadlineUnixMs` on the atomic request is transport metadata and isn't
hashed.

- A cancel or deadline seen before `BEGIN`, or between statements, is `cancelled` or `deadline_exceeded`.
- One seen around `COMMIT` is `unavailable`, because
  the outcome is ambiguous. Ambiguity wins over a cap: a reply that may
  have committed stays `unavailable` even when it reports a
  `limit exceeded: …` failure, and the canonical limit text stays in the
  message for the host to read back.

### Schema versions

Schema state is **host-owned**. Guests connect and ping only. After
`db.connect` and capability negotiation the host reads the schema state
and sends the remaining DDL as generic execute.

There is no production freeze yet:

- [`migrations.rs`](../../crates/bookclerk-library-schema/src/migrations.rs)
  exposes `current_canonical_schema()` as frozen ups plus
  `unreleased_ops`. Today the frozen plan is empty
  (`host_migration_plan()` is empty), so that helper equals
  `unreleased_sql()`. Don't treat that equality as permanent.
- Postgres receives the same pack, lowered mechanically
  ([`schema_postgres.rs`](../../crates/bookclerk-db-exec/src/schema_postgres.rs))
  to `BIGINT` identity and `BYTEA` at execute, never `BIGSERIAL`.
- There is no live incremental chain. Land new DDL as already-separated
  `MigrationOp`s in `unreleased_ops` until a **release cut** copies them
  into a `HostMigrationStep`. See
  [ADR: Schema versioning](../adr/schema-versioning.md).
- The SQL contract version (`SQL_CONTRACT_VERSION = 2`, BookclerkSQL v2)
  is the SQL grammar and ABI, not a library schema freeze.

Opening the library compares the explicit
[`SchemaState`](../../crates/bookclerk-library-schema/src/schema_state.rs).
`SCHEMA_VERSION = 0` means there are **no frozen schema revisions**, not
that a database is "at schema zero".

| State found | What happens |
| --- | --- |
| Uninitialized | Apply the current canonical schema (frozen ups plus unreleased) and persist `Unreleased { base_version: SCHEMA_VERSION, checksum }` |
| Matching `Unreleased { base_version, checksum }` | Nothing |
| Mismatched checksum, frozen base or malformed markers | Fail closed (`cargo reset --yes`) |
| `Frozen` | Verify checksums, apply remaining frozen steps, then the current unreleased bucket if any |
| Frozen newer than this binary | Fail closed, never auto-downgrade. Restore a backup |

Unreleased state records its frozen base (`unreleased@base0+…` today).

### One migrator at a time

Only one starter migrates a shared database.

- A start that finds the schema already matching just checks it.
- One with DDL to apply creates `library_leases` and takes the
  `schema.migrate` lease. The lease lasts 120 s, is renewed while it
  works, and is checked before every DDL batch.
- Other starters wait for the schema to match, take the lease over if the
  migrator dies, and fail closed after 300 s.

The lease row keeps the last migrator's holder and token.
`GET /api/library-status` shows it with the schema state
(`library.schema`).

`bookclerk db version|backup|restore|migrate` inspects the state and walks
frozen revisions without applying on connect. A `migrate` walk that writes
(a backup or DDL) takes the same `schema.migrate` lease, with the same
wait, renewal and per-batch check.

- The version shows as `uninitialized`, `unreleased@base<n>+<checksum>`
  or `frozen@<version>+<checksum>`.
- With an empty frozen plan, `migrate --to` does nothing, and restore is
  time travel.

### Recovery point format

A Bookclerk **recovery point** is one complete logical database state.
Portable backups are canonical Bookclerk recovery points, not VACUUM or
`pg_dump`. For the commands, see
[Backups](backups.md).

The backup **repository** may reuse immutable canonical objects from
earlier recovery points: logically full, physically incremental. Restore
never replays older manifests. The layout under
`$BOOKCLERK_FILES_DIR/backups/` is:

```text
manifests/<recovery-point-id>.json
manifests/<recovery-point-id>.sha256
objects/ab/cdef…   # SHA-256 of uncompressed canonical JSON
```

- Objects are gzip-compressed on disk (`flate2`). The content address is
  the SHA-256 of the uncompressed canonical JSON, so identical logical
  content keeps the same identity whatever the compression settings.
- Table data is chunked at a 256 KiB uncompressed-JSON target (a 128–512
  KiB band). That is large enough to avoid heavy per-object overhead, and
  small enough for a small VPS's working set and for `maxResultRows`
  paging.

**Capture** streams `ORDER BY` pages (`LIMIT`/`OFFSET`) through one
consistent read view the adapter holds (a SQLite read transaction on a
WAL read connection, a PostgreSQL `REPEATABLE READ READ ONLY` transaction),
fixed when the view opens and closed by the adapter after 15 minutes,
even in the middle of a read: the engine stops a statement still running
then (PostgreSQL through `statement_timeout`, SQLite through its progress
check). Closing it frees its connection lane whether or not the host has
closed the handle, and closing a handle whose view already ended succeeds.
The host never holds
a transaction open across calls; it holds the view's handle. Row order is the primary key, else a unique key, else
a full-row sort of declared columns. It is never physical, heap or
`rowid` order.

**Restore** verifies every referenced object (schema admission, typed
`DbValue` cells, completeness) before it writes anything. It then loads
the admitted canonical DDL, rows, indexes and identity into a fresh
staging unit the adapter creates beside the live one, checks every
constraint, and asks the adapter to swap it in atomically. A failure at
any step discards the staging unit and leaves the live unit as it was.

| Adapter | Staging unit | Swap |
| --- | --- | --- |
| SQLite | A new file in the guest's temporary directory. | SQLite's online backup copies it over `library.db` in one journaled write. |
| PostgreSQL | A `bookclerk_restore_*` schema in the same database. | One transaction renames the live schema away, renames the staging schema into its place and drops the old one. |

> [!NOTE]
> A PostgreSQL restore needs a role with `CREATE` on the database that
> owns the live schema. Restore fails before it changes anything when the
> role lacks either.

A third-party adapter whose staging unit is a new unit is refused before
the restore writes anything, because its opens cannot name the new unit.

A recovery point captured through one supported SQL adapter restores
through another compatible adapter. Native snapshots and PITR don't define the portable format (see the
[SQL database contract ADR](../adr/sql-database-contract.md#backup-and-restore-through-unit-handles)).

### Inside a plugin database

Inside a binding, host bookkeeping is always `bookclerk_`-prefixed (such
as `bookclerk_receipts`, for retry-token replay), and that prefix is the
only reserved name space. A plugin may create its own `schema_migrations`.
Plugins get full DML on ordinary execute, but durable `CREATE` and `DROP`
only through the host-controlled `databaseMigrations` sequence, registered
at startup.

### Plugin databases in backups

Plugin databases are enumerated from the `plugin_databases` registry when
`--include-plugin-databases` is set. Every registered binding must be
captured, or the backup fails.

- Bindings are opened through the **active adapter session**, not a
  sqlite or postgres switch.
- Logical identity is `(plugin_id, binding)`. A source `unit_ref` is
  never the portable restore target.
- A library-only restore **preserves** the target registry and leaves
  physical plugin databases untouched.
- An included restore **rebuilds and rebinds** registry rows to the
  target adapter's placement.
- Plugin schema migration stays plugin-owned. Restore writes the captured
  rows (including a plugin's own version marker) and doesn't run plugin
  migrations.

Each logical database unit has complete replacement semantics.

> [!WARNING]
> A multi-database bundle isn't transactionally atomic across independent
> databases. A later unit's failure can leave earlier units restored.

Adapters without `consistentBackupRead` or `atomicUnitRestore` fail
closed. Manual backups are never pruned automatically. Automatic
pre-migrate recovery points keep the last five, then reachability garbage
collection deletes unreferenced objects.

### Tables

Base statements use `CREATE TABLE/INDEX IF NOT EXISTS`. The tables are
`accounts`, `ignored_titles`, `saved_filters`,
`users`, `portal_identities`, `claim_tickets`, `portal_sessions`,
`operator_sessions`, `account_links`, `patron_controls`, `admin_controls`, `patron_scopes`,
`patron_scope_keys`, `account_shares`, `account_credential_revisions`, `listening_progress`, `title_requests`, `title_request_sources`, `catalog_intake`,
`store_entities`, `catalog_fill_calls`,
`person_lookups`, `person_profiles`, `person_biographies`,
`embeddings`, `discover_candidates`, `discover_store_calls`,
`discover_store_call_hits`, `discover_feeds`, `discover_feed_parts`, `discover_tastes`, `discover_taste_generations`, `discover_taste_parts`, `discover_input_revisions`,
`discover_taste_axis_choices`, `discover_taste_exclusions`, `discover_taste_settings`, `discover_fetches`,
`discover_request_queue`, `patron_follows`,
`followed_shows`, `show_follows`, `show_episodes`,
`edition_progress`, `playback_furthest`, `playback_sessions`, `playback_queue`, `bookmarks`, `patron_sharing`,
`listening_slots`, `listening_settings`, `listening_history_reads`,
`player_passwords`, `player_cards`, `player_card_tokens`,
`user_preferences`, `encrypted_secrets`, `jobs`,
`job_temp_paths`, `domain_events`, `event_deliveries`,
`event_subscriber_nodes`, `event_outbox_stats`, `bookclerk_slots`,
`theme_revisions`, `theme_logos`,
`plugin_databases` and `bookclerk_schema_migrations`, plus the library
model tables below.

`theme_revisions` holds the look the library uses and those it replaced, for at
least 30 days, by the SHA-256 of its document, and `theme_logos` its PNGs. The choice is
the `core.theme` library document (see [The library's look](look.md)).

`catalog_intake` holds store work a route accepted and the `intake_drain`
job has not done yet: today, the store lookups of a new wish (see
[Batched intake](../internals/discovery.md#batched-intake)). Its rows are
transient, so a database migration does not copy them; a wish whose
lookups are lost keeps its card's own rows.

`store_entities` holds what a store says about one of its series or people
(name, blurb or biography, image, page, book count), or that one of its
listings has a related list to read (`kind` `related`), keyed like the
`series_identifiers` and `contributor_identifiers` row that names the
entity, and when the `catalog_fill` job wanted and last listed it;
`catalog_fill_calls` counts that job's listing calls per store and day (see
[Catalog fill](../internals/discovery.md#catalog-fill)). Both are derived,
so a database migration does not copy them.

`person_profiles` holds what each metadata provider says about an author
or narrator: a biography, a picture's address or both, each with its
source, page, licence and credit. `person_lookups` says when each person
was last looked up with each provider and is due again. Both are derived too.
`person_biographies` holds the biographies this library wrote itself, one
per person, and is copied (see
[Biographies and pictures](../internals/discovery.md#biographies-and-pictures)).

A configuration document (`configuration_documents`) wider than one piece
the database plugin carries (the smallest of its cell, statement and
result limits) is stored in `configuration_document_parts` pieces under a
set id unique to the write that staged them. The document row's
`document_json` then holds that set id, and `document_parts` its piece
count. A write commits only while every piece it staged is still stored.
It drops only the set it replaced and, when it did not commit, its own
set, and only while no row names it, so it never removes pieces another
write is still staging. Each write and each clean-up first locks the
pieces of the sets it decides on, so two that overlap see each other's
outcome. Work texts in `work_text_parts` follow the same rules.

`patron_controls` holds the member controls an Administrator set for one
Member, as JSON naming only the controls that differ from the library's
default (the `core.member_controls` configuration document); a Member
with no row follows the default for every control (see
[Sharing](../guide/sharing.md#limit-what-a-patron-may-do)).
`admin_controls` holds the Administrator switches an Owner or the
operator set for one Administrator, the same way: JSON naming only the
switches that differ from the library's default (the
`core.admin_controls` configuration document), removed with the user (see
[Sharing](../guide/sharing.md#limit-what-an-administrator-may-do)). `patron_scopes` holds a
Member's own patron scope as JSON; a Member with no row follows the
library's default scope (see [Sharing](../guide/sharing.md#limit-what-a-patron-sees)). `patron_scope_keys`
holds a scope's include and exclude values as rows, keyed by a hash of
the whole value set, so the Library filter joins them with a fixed
number of parameters however many rules a scope has; the rows are
written the first time a scope is used and never change. `account_shares` records each
account a person's join sent to a branch (`sent`, peer `node:<id>`) or
received from a library (`received`, peer `link:<library id>`); it is
removed with the account. `account_credential_revisions` holds, per account
and peer, the newest sign-in revision of a single-keeper account: on a
library the last one applied from its keeper branch, on that branch the
last one sent to each library, with a fingerprint of the sign-in sent
(`observed`), and on a library's keeper row the time it asked the keeper
to refresh an expired sign-in (`refresh_wanted_at`, cleared when a push
applies). It is removed with the account. When an
account is taken back with no link left, its `node:` rows in both tables
go too, so the library picks its next keeper afresh. Writes that link a
signed-in store account, take back a refused sign-in, or revoke a link
are serialized per account by the `bookclerk_slots` row
`store-account:<plugin key length>:<plugin key>:<account id>`, which is
kept once created. A patron's request for a new verification
link is serialized the same way, by the row
`account-mail:<kind>:<user id>`, so overlapping requests record one
message.

The library model ([ADR](../adr/library-data-model.md)) stores what the
library holds as works, expressions and editions:

- `works`, `expressions` and `editions`, with `work_identifiers` and
  `edition_identifiers` (a strong identifier is unique through
  `strong_key`); an edition records which metadata provider last filled
  its gaps (`enrich_source`, `enrich_confidence`, `enrich_updated_at`), and
  `edition_enrich_attempts` records an ask that left gaps open
  (`partial` or `unmatched`), so gap-filling waits before asking again
  ([Metadata gap-fill](../internals/discovery.md#metadata-gap-fill-open-library-compliance)),
  and a work's description, subjects or categories too wide for one cell
  of the database plugin, or for the work's row to fit one reply, are
  stored in `work_text_parts` pieces that the work's `text_version` names;
- `store_listings` (one per plugin, marketplace and product, with the
  store's own text for it: synopsis, cover, credits as printed, series and
  the store's own series or show product id, ratings, and `is_explicit`
  when the store marks the edition as explicit or clean; a scan fills it from
  the title it lists, writing only a field that changed; a cover in a
  store's text also becomes the cover of the edition the listing sells
  when that edition has none, so the first store to report one sets it),
  `listing_offers` (its price per audience, `non_member` or `member`, with
  the usual price and end of a sale and the price in credits),
  `listing_price_history` (what it cost before: one row per stretch of time
  the price stayed the same, kept for two years) and
  `holdings` (who holds each listing: an account or a branch library, in
  typed columns whose foreign keys drop the holding with its account or
  node; a holding a scan no longer lists, of a revoked account, or of a
  branch that no longer shares the title, is removed with a
  `holding_removed` event; a branch's holding also keeps the title as it
  shared it and whether its files arrived). A
  listing with no holding is a catalog title a store returned to Discover;
  Discover's candidates and its storefront call cache refer to listings
  instead of keeping their own copies
  ([Shared listing pool](../internals/discovery.md#shared-listing-pool)),
  and `listing_relations` keeps a store's related list for one of its
  listings, in the store's order (derived: the catalog fill reads it
  again, so a database migration does not copy it; see
  [Catalog fill](../internals/discovery.md#catalog-fill));
- `contributors` and `credits`, `series` and `series_entries`, with
  `contributor_identifiers` and `series_identifiers` (the store ids that
  join records into one person or series) and `entity_merges` (rows merged
  into another, and works joined into another: an address that names the retired id opens the survivor).
  For when two records are one, see
  [Series and contributor identity](../adr/entity-identity.md), and
  [Library data model](../adr/library-data-model.md) for works;
- `resolution_overrides` (an Administrator's pins and splits; a pin is
  made with `PUT /api/library/listings/{id}/pin`, which moves the listing
  to the edition in the same batch, and a split with
  `POST /api/library/works/{id}/split`, which moves the expressions to a
  new work and isolates it in the same batch, after locking the original
  work's row so two splits of one work cannot both pass their checks on
  Postgres; each write of the row gets a new `revision`) and `resolution_conflicts` (identifier clashes the resolver
  recorded instead of merging, listed by `GET /api/library/conflicts` and
  dropped when the listing is pinned);
- `metadata_claims`, `chapter_lists`, `chapter_list_entries` and
  `edition_chapters`: an edition's chapters as claims, one per source
  (an Administrator's edit, Bookclerk's aligned result, a metadata
  provider, the store's markers or part names), each naming a chapter
  list by SHA-256 digest. A list's chapters are written in batches the
  database plugin accepts and its `chapter_lists` head row last, so a list
  with a head row is complete and a claim on an unfinished list never
  wins. `edition_chapters` holds the list the resolver chose; it is
  written only when no claim changed since the resolver read them (the
  edition's highest claim `revision`), with an `edition_updated` event
  in the same batch (see [Chapters](playback.md#chapters)). Claims and
  resolved lists carry a `locale`: empty for the edition's own language,
  else the language of a delivered stream whose own chapters were
  measured on another timeline, and each language resolves on its own.
  A list no claim and no resolved row names any more is deleted, head row
  and chapters in one batch, by hourly maintenance; a claim is written
  only while its list is whole, and both batches lock the head row first,
  so a claim that takes a list up again at that moment never finds it
  half gone;
- `edition_files`: every key an acquire wrote, per
  destination, with the edition it belongs to (a branch's delivered
  title's included), its role (`audio`, `part`,
  `chapter`, `pdf`, `cover`, `sidecar`, `transcript`, `epub`) and, for an
  upload, the file's SHA-256. An audio file's row also holds what a
  probe of the file found: its media type (`content_type`, from the
  container, not the file name), its average bitrate (`bitrate_kbps`),
  whether the encoding is lossless (`lossless`), the store the copy came
  from (`source_store`) and when it was probed (`probed_at`), and its
  place among the audio files written with it (`play_order`, from 1;
  empty when the writer didn't say), which sets playing order whatever
  the files are named. What the
  probe found about each audio stream is in `edition_file_streams`, with the
  expression each reading stream reads (`expression_id`). The acquire
  that writes a file probes it; an upload carries the sender's values and
  they are stored when it commits. `probed_at` is empty for a file that
  was never probed (it is not audio, the media worker was unavailable, or
  it was stored before probes were recorded), and the other four columns
  are then empty too, and the file has no streams, until the daily `file_probe` job of a node that
  runs the destination probes it. See [What a stored file's row
  says](media.md#what-a-stored-files-row-says). An audio file an acquire
  writes also names the library copy it belongs to (`copy_format`, such
  as `m4b` or `mp3`, and `copy_quality`, such as `original` or
  `64k-mono`; see [Keeping several
  copies](output.md#keeping-several-copies)); both are empty for
  sidecars and the PDF. `writer` is the acquire run that wrote the key
  last (`acquire:<32 hex>`, one id per run, including a run that took
  the copy a branch's acquire job offered; the offer's upload id for a
  run that took a branch's catalog offer; `acquire` for a title a branch
  imports from a library it joined). An acquire records each key just
  before writing it, and when the write fails it removes a record it
  had just made, so a later upload of the same title may claim the key.
  An audio key recorded that way, by an acquire or a library upload, has
  `write_complete` 0 until the write that recorded it probes the bytes it
  wrote (or clears the probe when it cannot, or wrote them by stream or
  copy with no local file to probe). Only that write, named by the row's
  `writer`, can complete it, so an earlier write of the same key never
  completes a later one's row. The `file_probe` walk reads and writes only
  rows with `write_complete` 1, so it never stores a probe of bytes a
  write is replacing. A row still at 0 a day after its key was recorded
  belongs to a write that ended without completing it (the node stopped,
  or that last update failed): the walk probes and completes it too.
  The primary audio's row also holds how much of the store's timeline
  the copy leaves out (`lead_in_cut_ms` from the start, `tail_cut_ms`
  from the end), as the store download that made it reported; both are
  empty when unknown, as for a copy taken from another library. They are
  written with the file, so a run that stops before the copy is recorded
  doesn't lose them.
  The same row names the branch the audio came from and the person who
  owned it then (`supplied_by_node`, `supplied_by_user`). A copy made from
  a branch's, by a convert or for another destination, names the same
  branch. Both are empty for the library's own download, which clears them
  when it replaces a branch's copy.
- `edition_file_fingerprints`: the acoustic fingerprint of a stored audio
  file, one row per `(destination, storage_key, stream_index)`, made by
  the `file_fingerprint` job (see [Audio
  fingerprints](media.md#audio-fingerprints)). `written_at` copies the
  file row's stamp when the file was read, and a row whose stamp differs
  from its file's is stale. `status` is `ok`, or `unreadable` for audio
  the media worker could not decode. An `ok` row holds the `algorithm`
  (`chromaprint-1`), the number of `hashes`, the audio's `duration_ms`,
  the number of `segments` and a `digest` (SHA-256 of the hashes, the
  same for any two files with the same decoded audio). The hashes are in
  `edition_file_fingerprint_segments`, one row per run of at most 2,048
  hashes (`seq` from 0, `data` in Chromaprint's compressed form, at most
  25,348 bytes). Both tables' rows go with their file row.
- `edition_file_transcripts`: the transcript of a stored audio file, one
  row per `(destination, storage_key)`, made by the `transcribe` job (see
  [Transcripts](media.md#transcripts)). A transcript is of a whole copy,
  so the rows of a copy's files share a `write_id`, are written with
  `complete = 0` and are all set to `complete = 1` in one statement; a
  reader takes only complete rows. `mode` is `sample` or `full`, `status`
  is `ok`, or `unreadable` for a copy the media worker could not decode.
  A row holds the `model` and `revision` that wrote the text, the
  `transcript_key` of the file beside the audio (empty when nothing was
  said in what was listened to), where the file starts in the copy
  (`offset_ms`), its `duration_ms`, how much of it was listened to
  (`covered_ms`) and the number of `words`. `written_at` copies the file
  row's stamp when the audio was read. Rows go with their file row.
- `edition_transcript_requests`: the editions someone asked a full
  transcript of, one row per edition, which the `transcribe` job reads
  to decide how much of a copy to hear.
- `edition_transcript_words`: the words of an edition's transcript for the
  search index, one row per segment of at most 24 KiB (`seq` from 0): each
  word once, in byte order, with how often it is said. `write_id` names the
  transcript they are of. Segment 0 is written last, so words without one
  are an unfinished write, and words whose `write_id` no complete
  transcript has are not read and removed within the hour.
- A transcript's vectors are rows of `embeddings` with `target_kind`
  `transcript` (the book, `target_id` the edition's id) and `section`
  (one two-minute window, `target_id` `<edition id>:<write_id>:<start_ms>`), in the
  space of the library's text-embedding model. Their `text_hash` holds
  the transcript's `write_id`, so the job finds the transcripts that
  have no vectors yet and removes the vectors of a write that is gone.
- `edition_copies`: each output copy of an edition on each destination,
  one row per copy (`copy_format` and `copy_quality`, spelled as in
  `edition_files`; both empty when the row names none, as for an upload
  or a destination that was unreachable) and per language of a copy made
  once per language (`copy_language`): `stored`
  with the copy's primary audio key there, `pending` with the last
  error and when the next background attempt is due, `failed` after 8
  failed attempts in a row, or `missing` when its file disappeared from
  the destination and `output.missing_files` is `mark_missing`. An acquire records each destination's outcome
  before it marks the title acquired, a branch's offered copy included,
  since the library's own acquire takes it. Acquire runs read it to visit an acquired
  edition a destination still lacks a copy of (see [Several
  destinations](output.md#several-destinations)). A stored copy also
  carries the timeline cut of its audio file (`lead_in_cut_ms`,
  `tail_cut_ms`), so copies and destinations that hold differently trimmed
  audio each keep their own. Recording a copy whose cut differs from the one it
  replaces moves every listener's position measured on the replaced audio
  onto it, in the same batch, unless another stored copy still holds audio
  cut the same way. Every write of a copy
  sets a fresh `write_id`, so a pass that read a copy changes it only
  while it is still that version, even when two writes fall in the same
  second.
- `destination_objects`: the last state Bookclerk saw of each file at
  each destination (size, change signature, modification time), with the
  destination's change sequence when it last changed. A removed file
  stays as a tombstone for 30 days so readers can page what changed. It
  is not copied by a database migration; the next listing rebuilds it
  (see [Noticing changes made outside
  Bookclerk](output.md#noticing-changes-made-outside-bookclerk)).
- `destination_feeds`: each destination's change sequence, change feed
  state (`off`, `healthy`, `gap`, `failing`) and cursor, its listing in
  progress and schedule, and the number of files it held. Not copied by
  a database migration either.
- `edition_acquisitions`: each edition's acquire state (status, primary
  storage key, last error) and the account holding (`holding_id`) whose
  title's write set it, written with the title's own status. Only that
  holding changes an acquired edition while it sells it, so a sibling
  title's failed attempt never hides its files. The one exception is an
  acquire that replaced the stored copy: once its key is recorded in
  `edition_copies` and the row's key no longer is, the row takes the new
  key, whichever title acquired the edition first. A write applies only
  while its holding still holds the edition when it runs, so a status read
  before a revoke or rescan cannot name a holding that is gone. An acquire
  is bound to the edition it started for: when the title's listing is
  linked to another edition meanwhile, the acquire fails and marks neither
  edition acquired. The relink itself clears a queued, downloading or
  failed state from the edition the listing left. Once the
  acquiring holding is gone or sells another edition, the edition has no
  owner and any title that
  holds it (reconcile included) may change it. An edition that loses its
  last stored copy turns not acquired even when no title sells it any
  more. The companion PDF's state
  (`pdf_status`, `pdf_storage_key`) and the holding that set it
  (`pdf_holding_id`) follow the same rule. Every write of this row
  (a title's status, its PDF, a branch's upload, an imported file) is
  one batch that first takes the row's lock, so it decides against what
  the previous writer committed on every engine, PostgreSQL included.
  The one exception, marking a crashed acquire failed after its holding
  is gone, is a single update fenced on the row as it was read, so it
  changes nothing once another writer has taken the edition.
  `announce_round` is the id of the edition's last
  acquire event other than `book_acquired`, set by the batch that publishes it. A
  `book_acquired` dedup key ends with the round, so an acquire that only
  repeats one already announced publishes nothing, while the next
  acquire after a reset, a queue or a failure publishes again, in the
  order the batches took the lock. When `mark_missing` releases an
  edition whose copies are gone, the batch writes not acquired only
  while no destination holds a stored copy other than the lost copy as
  it was read, and the row, the event and the outcome all follow the one
  decision the event's insert makes. So an acquire's copy recorded
  meanwhile keeps the edition acquired.
- `library_work_rows`: the page index, one row per top-level work that
  has ever been held (title and author sort keys, first series, cover
  edition, media kinds, furthest acquire state, edition and holding
  counts, newest holding time, and the series, runtime and purchase-time
  sort keys); pages skip rows with no holding left. It
  is derived data, refreshed by edition, holding and acquire events (not
  by a credit or series write alone) and rebuilt
  when `library_index_builds` has no row for the current layout; see
  [Library index](../internals/jobs.md#library-index).
- `library_work_facets`: the page index's filter values, one row per
  author, narrator, series, genre, publisher, source or library tag a
  held top-level work has, keyed by the lower-cased value (a genre by its
  vocabulary concept id, ancestors included), plus each source genre label
  as written under `genre_label`, which patron scopes and genre filters
  for a store's word (not a concept id or name) match beside the concepts. Written with the work's
  `library_work_rows` row and fenced by its refresh stamp; an unheld work
  has none. A refresh's facets can span several batches, so the row's
  `facets_ready` is 0 until the last of them is written, and a patron
  scope admits only rows at 1.
- `taste_work_rows` and `taste_work_row_parts`: what Discover reads of
  each work for a taste, one row per work a refresh has looked at. A held
  work's row (`held` 1) carries its title record as JSON (authors,
  narrators, series, genres, identifiers, holders and the edition that
  stands for it), its SHA-256 and how many pieces it is cut into; a title
  wider than one piece continues in `taste_work_row_parts`. An unheld
  work keeps an empty row as the refresh fence. `rev` is the `*held`
  revision as of the row's last change, which lets a daemon read only
  the rows changed since its last read. Derived data, written by
  the page index refresh and rebuilt with it; see
  [the held works' titles](../internals/discovery.md#the-held-works-titles).
- `taste_row_marks`: held works whose taste row a write asked to refresh,
  one row per work with the time and a fresh token of the latest marking
  write. The write adds the mark in its own batch and the refresh removes
  it, if it still carries the token the refresh read first, in the batch
  that writes the row, so a mark left behind means that refresh failed;
  the heartbeat refreshes those works. Derived data.
- `patron_follows`: the series and people a person follows,
  keyed `(subject_key, entity_kind, entity_id)` with the Discover subject
  key, with whether they are notified, the series track new entries are
  wished in, since when the entries the series had at the start are still
  to be wished for, and when the follow was last checked for new titles (see
  [Follows](../internals/discovery.md#follows)). Removed with its user.
- `followed_shows`: the shows somebody in the library follows or followed,
  one row per `(plugin_key, product_id)`, with the name and site to show,
  the store's token from the last whole read, the next check, and how often
  reading failed in a row and why. The address is a row of
  `encrypted_secrets` of kind `show_address`, never a column.
- `show_follows`: who follows a show, keyed `(show_id, subject_key)`, with
  whether they are notified and which episodes are downloaded. Removed with
  its user.
- `show_episodes`: every episode a followed show lists, keyed
  `(show_id, product_id)`, with the store's record as JSON. An episode has a
  work of its own only once it is downloaded
  ([ADR](../adr/followed-shows.md)).
- `user_title_state`: one user's finished flag, ratings (half stars, 0.5
  to 5), tags, reading status (`want_to_read`, `reading`, `read`,
  `did_not_finish`) and the days they started and finished a work, keyed
  `(user_id, work_id)`, with a change time per group for store sync. Fields imported for an account reach
  every user linked to that account, and each user edits their own with
  `PUT /api/library/works/{id}/state`. Discover reads its taste from here.
- `user_reviews`: one user's review of a work (headline and text),
  keyed `(user_id, work_id)`, with whether the user asked to post it on
  their store (`post_to_store`, null while they never chose, which posts
  nothing). Other patrons who can see the work read it
  through `GET /api/works/{work_id}/reviews`, unless its writer, the reader
  or the library hides reviews (`patron_sharing`). Written with
  `PUT /api/library/works/{id}/state` and by store sync. Removed with its
  user or work.
- `store_personal_sync`: per store account (`plugin_key`, `account_id`),
  whether [store sync](stores.md#store-sync) is on, the patron it last
  synced for, the store's sync token, when it last pulled and pushed, and
  the last error. Removed with its account.
- `account_cdm_consent`: per store account (`plugin_key`, `account_id`),
  the outside service a download needed for a
  [Widevine device file](stores.md#the-widevine-cdm) and the owner's answer
  (null until they give one), with the id of the question, new for each
  service, and the portal identity that answered. An
  answer counts only while that identity is linked to the account. Removed
  with its account, or when the account is revoked.
- `store_personal_baseline`: per store account and product id, the
  position, finished mark, ratings, review, reading status and dates both
  sides last agreed on, and the store's own reference for a store matched
  by identifiers (JSON), which the three-way merge compares each side against. Dropped
  when the account's linked patron changes; removed with its account.
- `store_wanted_titles`: per store account, each entry of its want-to-read
  list by the store's own reference, with the wish it stands for
  (`title_requests.uuid`, none for a book the library held) and whether the
  store's list has it. The
  [wishlist sync](stores.md#want-to-read-books-on-the-wishlist) compares
  both sides against it to tell a new book from a removed one. An entry
  goes when the book is off both lists, when the account's linked patron
  changes, and with its account.
- `user_work_tags`: one user's tags on a work, one row per tag, written
  in the same batch as `user_title_state.tags` so the library page can
  filter by a tag.
- `work_tags`: library tags on a top-level work, which everyone sees, one
  row per tag and source (`admin` for tags set in Bookclerk, `sidecar`
  for tags read from a metadata file), keyed by the lower-cased tag.
  Replacing the `admin` tags (`PUT /api/library/works/{id}/tags`) leaves
  the sidecar ones, and refreshes the work's page index row so the
  Library filter (facet `library_tag`) and patron scopes see the change
  at once. A split copies them to the new work.

The library's collections are not a table: they live in the
`core.collections` configuration document (names and storage key
prefixes). A work with a store listing marked explicit
(`store_listings.is_explicit`) carries facet `explicit`, which a patron
scope that hides explicit books excludes. The page index stores each work's collections as facet
`collection`, read from its editions' files (`edition_files`), so a
change to the document drops the finished index build and the next
rebuild recomputes every work.

Per-person rows point at works instead of copying a title:
`listening_progress` (one row per listener and work, with the edition when
the item's identifier named one) and `title_requests` (every wish names its
work and, when known, its edition) keep no title, authors, ASIN or ISBN of
their own; readers take those from the work and the wish's store sources.
A wish for a book the library does not hold creates a catalog work and
edition with no listing or holding.

The built-in player keeps its own rows, each pointing at an edition and
removed with its user (see [Playback reference](playback.md)):
`edition_progress` (one row per user and edition: position, the
language it was measured in, reported runtime and finished flag),
`playback_furthest` (the furthest place a user has heard, one row per
edition and language, which only rises),
`playback_sessions` (one row per stretch of listening, with the language
it plays and where its unbroken listening began, kept as history after
it closes), `playback_queue` (the books a user put up next, one row per
place in the list), `bookmarks` (places a user
marked, each with the language it was measured in) and `patron_sharing`
(whether a user shows the others their place in a book, `places`, the
reviews they wrote, `reviews`, and their listening, `stats`; a user with no
row does all three). The library-wide switches for those are the
`core.patron_sharing` configuration document (see
[Other patrons' places](playback.md#other-patrons-places) and
[Sharing reviews](playback.md#sharing-reviews)). The
[stats](stats.md) add up `listening_slots` (time heard, one row per
session, user and quarter hour); `listening_settings` holds a user's time
zone and goal, `listening_history_reads` how far each integration's
history was read, and the `core.listening_goal` document the library's
shared goal. A position, a furthest place and a session also
hold the timeline cut of the
copy they were measured on (`lead_in_cut_ms`, `tail_cut_ms`), which
[store sync](stores.md#store-sync) shifts positions by. A new position
that arrives from a linked library names no cut, so its cut is empty.
`listening_progress` stays what other servers reported.

Player apps ([Player apps](player-apps.md)) sign in with player cards. A
card is a `portal_sessions` row of kind `player`, so it is listed and
signed out with the patron's other sessions. `player_cards` names the app
and the player password that made the card, `player_card_tokens` holds the
SHA-256 digests of its access and refresh tokens, and `player_passwords`
holds the digests of the passwords patrons made for their apps. Removing a
password removes its cards.

A book is acquired once per edition: the account rows of one edition share
its files, and an acquire of one is marked acquired at the key the
edition's acquiring title recorded (`edition_acquisitions`) when every
destination already holds it. The companion PDF is shared the same way
once it is on the primary destination. Storage matching and reconcile
walk the titles accounts hold and record what they find on the edition,
once per edition; only the acquiring title clears or converts it. An acquire
never writes a key another edition holds: the write is refused before it
reaches storage. A book with
no edition (a listing the resolver refused or has not resolved yet) is not
acquired until a scan resolves it. A branch's copy offer names the title by
its holding, and one that resolves to no edition is refused
(`unknown_title`).

Every stored title is linked into its work, expression, edition,
identifiers, listing and holding in one guarded batch (`linkListing`); a
batch that lost a race answers `retry` and the title is resolved again, up
to three times. Its contributors, credits, series and series entries follow
in separate batches, so a scan that stops between them can leave a linked
title without them; the next scan writes what is missing. A title that still cannot be resolved
is not stored, is logged as a warning, and is resolved again on
the next scan, so one title never stops the rest of a scan. A work takes
its titles' description, subjects, categories and cover where it has none
yet, and an episode stored before its show is linked to the show once the
show has been scanned. A work first stored from a listing that named no
author gains its matching key once a listing names one, so other stores'
listings of the same book can find it. The matching key ignores a trailing
edition marker in the title (`First Family - Abridged` keys as
`First Family`). A title's series and contributors are the rows its
store ids name, else the rows of the same name already on its work, else
new rows. About half a minute after new names were stored, after a scan that
brought titles, and hourly, the library looks for rows that turned out to be
one: people of one name (when a store lists two of that name, only those in
one store's series, with one co-author, or in a role it lists one in), series of
one name by one author, and books two stores title differently at one place in
a series (see
[Series and contributor identity](../adr/entity-identity.md)). Series
names are compared with `&` read as `and` after a trailing edition marker
and the word "Series" are removed, so on one work `King and Maxwell` and
`King & Maxwell Series` are one series. Likewise, an expression first
stored without a language, an abridgement or a narrator gains them from a
later scan that names them, so another store's listing with the same ISBN
can join its edition; values already known are never overwritten.

- The `jobs` table is the durable daemon queue (see
  [Jobs](../internals/jobs.md)).
- Domain events use a durable outbox with fenced deliveries, per-node
  catalogs, and a named transaction lock per plugin and class for the
  in-flight cap (see
  [Locks and claims](../plugins/sql-contract/v2.md#locks-and-claims)).
- Isolated plugin binding databases are registered in `plugin_databases`.
  Plugins own their own DDL inside those units.

Event wake-ups work like this:

- Wake registration (`wake_event_type`, `wake_filter_json`,
  `wake_grants_json`) is cleared when a matching event is accepted, so a
  retry isn't woken again.
- The wake page size is derived from the guest's negotiated `maxBinds`
  (at least 999), minus the fenced UPDATE's fixed binds.
- Claim uses this node's catalog (type, schema and filter) in **host**
  code. The atomic mutation is a compare-and-set on a concrete delivery
  id. Library dispatch still unions live nodes.

### The encrypted_secrets table

The `encrypted_secrets` table is part of the greenfield schema, and
replaced the old file-based `Accounts/*.auth` files:

```sql
CREATE TABLE encrypted_secrets (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL,        -- 'source_auth' | 's3' | 'totp' | …
  provider TEXT,             -- 'audible' | 'libro' | 'chirp' | 'graphicaudio' | 'local' | null
  account_type TEXT NOT NULL DEFAULT 'integration',  -- 'integration' | 'operator' | 'user'
  account_id TEXT,           -- per-provider account stem or null
  name TEXT NOT NULL,        -- file-stem equivalent
  format TEXT NOT NULL,      -- 'sealed-v2'
  ciphertext BLOB NOT NULL,  -- sealed for this row's identity
  kdf_algorithm TEXT,        -- the kdf_* columns are unused (null)
  kdf_salt BLOB,
  kdf_m_cost INTEGER,
  kdf_t_cost INTEGER,
  kdf_p_cost INTEGER,
  cipher_algorithm TEXT,     -- 'xchacha20poly1305'
  cipher_nonce BLOB,         -- 24-byte XChaCha20 nonce
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  UNIQUE(kind, provider, account_type, account_id, name)
);
```

`account_type` keeps **operator-owned** destination secrets apart from
**integration** (store account) secrets:

- `integration`: store or portal account credentials (Audible, Libro.fm,
  Chirp, GraphicAudio). `delete_secrets_for_account`
  purges these when a store account is revoked. They use an `account_id`
  matching the store account stem.
- `operator`: destination and control-plane secrets (S3 keys). These
  outlive any store account, and `delete_secrets_for_account` **never**
  touches them. S3 credentials are stored with `account_id = "default"`
  and `name = "default"`.

Only `sealed-v2` is read. Any other `format` is refused, because an older
one isn't bound to its row (see
[Libraries sealed by an older build](#libraries-sealed-by-an-older-build)).

### SecretStore API

```rust
use bookclerk_library::{
    SecretStore, EncryptedSecretRecord, secret_kind, secret_account_type,
    build_sealed_record, unseal_secret, upsert_secret,
    configure_master_key, require_master_key,
};

// At startup: configure_master_key(&paths.files_dir)?;

// Seal and upsert a new credential:
let record = build_sealed_record(
    &plaintext_bytes,
    secret_kind::SOURCE_AUTH,
    "chirp",
    secret_account_type::INTEGRATION,
    account_id,
    "alice.chirp.auth",
)?;
upsert_secret(db, &record).await?;

// Load and unseal:
let store = SecretStore::new(db);
let record = store.get(secret_kind::SOURCE_AUTH, Some("chirp"), secret_account_type::INTEGRATION, Some("alice"), "alice.chirp.auth").await?;
let plain = unseal_secret(&record)?;
```

## Next steps

- [Backups, updates, import and export](backups.md): recovery points and
  moving between backends.
- [Configuration](configuration.md#bootstrap-files): the other bootstrap
  files.
- [ADR: SQL database contract](../adr/sql-database-contract.md) and the
  [SQL-v1 contract](../plugins/sql-contract/v1.md): the SQL every adapter accepts.
- [Libraries and branches](branches.md): sharing one database between
  a library and its branches.
