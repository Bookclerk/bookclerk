# Database plugins

This page explains where Bookclerk keeps its library: how to choose and
configure a database, how to switch, and how secrets are stored in it. The
second half describes how the host and the database plugins split the
work, for contributors.

## How the database works

Bookclerk stores library state (accounts, books, portal, discovery) in a
**database plugin**.

- Exactly one backend is active, unlike destinations, which may fan out.
- Supported backends are **SQL-like only**: SQLite, PostgreSQL and
  Cloudflare D1. Document and key-value stores are out of scope and must
  fail capability negotiation (see
  [ADR: SQL database contract](../adr/sql-database-contract.md)).

| Backend | When to use it |
| --- | --- |
| SQLite (`sqlite`, the default) | One server. A local file, `$BOOKCLERK_FILES_DIR/library.db` |
| PostgreSQL (`postgres`) | A shared database, for example for [shared branches](branches.md#shared-branches) |
| Cloudflare D1 (`d1`) | Being retired; see [Cloudflare D1](#cloudflare-d1) |

Which backend to open is **bootstrap** configuration: `[database]` and the
database environment variables. Once the connection is up, library
identity, host registration and the `[events]` configuration domain live
in this database. See [ADR: Control plane](../adr/control-plane.md).

> [!NOTE]
> SQLite is the single-host database, not a shared-disk library.

## Configure the database

```toml
[database]
# Active plugin: "sqlite" (default) | "d1" | "postgres"
plugin = "sqlite"

[database.sqlite]
# Relative to BOOKCLERK_FILES_DIR, or absolute. Default: library.db
# path = "library.db"

[database.d1]
account_id = "your-cloudflare-account-id"
database_id = "your-d1-database-uuid"
# The token comes from `bookclerk config database setup d1` (sealed beside
# master.key) or from BOOKCLERK_D1_API_TOKEN / CLOUDFLARE_API_TOKEN.
# api_base = "https://api.cloudflare.com/client/v4"

[database.postgres]
# Standard postgres:// connection URL. The URL contains credentials —
# prefer url_file or BOOKCLERK_DATABASE_POSTGRES_URL (registered for redaction).
# url = "postgres://user:password@localhost:5432/bookclerk"
# url_file = "/run/secrets/postgres_url"   # path to a file containing the URL
# stored_credential = true   # the URL is sealed in database.credential (set by a shared branch join)
```

The Cloudflare API token comes from `BOOKCLERK_D1_API_TOKEN` (falling
back to `CLOUDFLARE_API_TOKEN`) when either is set, and otherwise from the
credential the guided setup stored.

### Set up D1 with a pasted token

For a new D1 installation, choose a fresh Bookclerk files directory
(`$new_files`) and a distinct D1 database name. If you already run a
library, keep its configuration, master key and database credential in
their original locations. Install the [D1 guest](#the-database-plugins)
in the new files directory before setup.

D1 setup writes account and database IDs to the selected configuration
and stores a credential for that installation.

1. Create an API token in the Cloudflare dashboard with **Account > D1 >
   Edit** and **Account > Account API Tokens > Edit**.
2. Run setup for the new installation, replacing `NEW_DATABASE_NAME`
   with its intended D1 database name. Paste the token at the stdin prompt.

   ```sh
   bookclerk --bookclerk-files "$new_files" --config "$new_files/config.toml" \
     config database setup d1 --database-name NEW_DATABASE_NAME
   ```

   Pass `--account-id` when the token can see more than one account, and
   `--jurisdiction eu` or `--jurisdiction fedramp` to keep a new database's
   data there.
3. Check the new configuration's `[database.d1].account_id` and
   `database_id` against the intended Cloudflare database.
4. Set `[database].plugin = "d1"` in that configuration before starting
   the new installation.

Setup finds or creates the named database and mints a D1-only token on
first use. For an existing library, see the adapter requirements in
[Switch backends](#switch-backends) before changing its configuration.

The token you pasted is used for this run only. The minted token is
sealed with the library's data-encryption key and kept in the same store
as the master key: in `database.credential` beside `master.key` on a file
install, or in the OS keychain or a `systemd-creds` credential (the TPM)
on a keychain or `systemd-creds` install, with `database.credential` then
holding only a pointer. `bookclerk config master-key move` takes the
credential along with the key.

Running the setup again keeps the token the previous run minted, because
shared branches of the library hold a copy of it. It only updates the
database ids. To replace the token, pass `--rotate-token`: the setup mints
a new one and deletes the old one. Each shared branch then needs to join
again. Choosing a different account always mints a new token. The setup
never deletes the database.

### Database credentials on a shared branch

The database plugin's credential is the one secret that can't live in the
library database, because the library needs it to open that database.
Storage plugins' keys and store logins are sealed in the database itself,
so a shared branch has them as soon as it opens it.

A shared branch that joins a library gets the database credential along
with the library's key: the PostgreSQL URL, or the D1 token the library
uses. It keeps that credential in `database.credential`, sealed with the
key and in the same store as `master.key`, tagged with the plugin it
belongs to. A PostgreSQL branch's `config.toml` then says
`stored_credential = true` instead of naming a URL or a file, and a D1
branch's token comes from there. Either way, nothing needs setting by
hand (see [Shared branches](branches.md)).

These environment variables override the file:

| Variable | Role |
| --- | --- |
| `BOOKCLERK_DATABASE_PLUGIN` | `sqlite`, `d1` or `postgres` |
| `BOOKCLERK_DATABASE_SQLITE_PATH` | SQLite path override |
| `BOOKCLERK_D1_ACCOUNT_ID` | Cloudflare account id |
| `BOOKCLERK_D1_DATABASE_ID` | D1 database UUID |
| `BOOKCLERK_D1_API_TOKEN` / `CLOUDFLARE_API_TOKEN` | D1 API token |
| `BOOKCLERK_D1_API_BASE` | API base URL override |
| `BOOKCLERK_DATABASE_POSTGRES_URL` | Postgres connection URL (registered as a secret) |
| `BOOKCLERK_DATABASE_POSTGRES_URL_FILE` | Path to a file containing the Postgres URL |

## The database plugins

The first-party guests are:

- `bookclerk-plugin-database-sqlite` (platform);
- `bookclerk-plugin-database-d1` and `bookclerk-plugin-database-postgres`
  (optional).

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
  killed.
- On its way out the SQLite guest rolls back any write still open, refuses
  later statements, and tries to copy the WAL into `library.db`. If a reader
  still holds the WAL, the copy stops short and the next start replays what
  is left.
- The database guest keeps 10 seconds of the daemon's 20-second stop
  allowance, however long the plugins take.
- Plugin processes on Windows run without the daemon's console, so a Ctrl+C
  there stops the daemon first, not them.
- The guest runs with `[sandbox].network = none`.

### D1 and PostgreSQL

External `databaseAdapter` guests also load for **D1** and **Postgres**
when they are discovered and `[database].plugin` matches the plugin id.

- SeaORM proxy calls (`db.query` and `db.execute`) forward through the
  guest. `master.key` never leaves the host.
- First-party ids (`sqlite`, `d1`, `postgres`) receive host-private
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

The daemon keeps using the URL it opened, including for plugin bindings.
Reload refuses a changed or unreadable URL, even when `url_file` still
names the same file. Restart the daemon to use a rotated credential. To
move the library to another database, follow [Switch backends](#switch-backends).

### How the Postgres guest runs library work

Library batches run side by side, each on its own pooled connection.

- The guest runs library batches, streamed reads, transactions and backup
  read views side by side, up to half as many as its connection pool has
  connections (5 of the default 10). A batch may need a second connection
  to describe an empty result, so each one has room for two. Past that
  they wait their turn.
- A batch with a deadline that passes while it waits fails with
  `deadline_exceeded` and never reaches the server.
- A backup read view takes one connection for as long as it is open and
  holds up nothing else: writes still commit, and the view keeps reading
  the snapshot it opened with. A view never waits for a connection: when
  none is free it fails at once with `unavailable` instead of stalling the
  daemon's link to the guest.
- Correctness doesn't depend on running one batch at a time. Several
  hosts (a shared branch, the CLI beside the daemon) already write to one
  PostgreSQL library at once, so guarded statements, slot rows and
  receipts in the database keep it consistent.
- A plugin's database binding gets lanes of its own the same way, sized to
  the binding's pool: its batches, streamed reads, envelopes and backup
  read views share them. Its transactions take no lane.
- The daemon keeps up to 32 database calls in flight to the guest and
  queues the rest (see
  [Calls arrive side by side](../plugins/abi.md#calls-arrive-side-by-side)).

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

## Cloudflare D1

> [!WARNING]
> D1 is being retired as a library database (see
> [BookclerkSQL v2](../adr/bookclerk-sql-v2.md)): its request quota is
> below what an idle library sends, and it can't hold a transaction. A
> later release removes the `d1` plugin, once moving a library off D1
> with a [recovery point](backups.md) has been checked end to end.

D1 is SQLite-compatible but reached over HTTP, so latency is higher than
a local `library.db`. Each HTTP request is its own connection.

> [!NOTE]
> Cloudflare Time Travel isn't used. It is a **database-wide restore**,
> not a per-request rollback: it can't exclude other writers, and a crash
> before restore leaves partial writes committed. Bookclerk
> [recovery points](backups.md) on D1 use other means instead: a backup
> reads a D1 export of the database, and a restore stages into a new D1
> database that the library is then pointed at.

How atomic operations work on D1 is described in
[Atomic operations](#atomic-operations) below.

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
source and `atomicUnitRestore` on the destination. The bundled SQLite,
PostgreSQL and D1 adapters advertise both capabilities.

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

- The active adapter provisions each one: a SQLite file, a PostgreSQL
  **database**, or a Cloudflare D1 database by name. It is recorded in the
  host's `plugin_databases` registry.
- These SQL bindings don't replace `[[kv_namespaces]]`.
- Bindings are consented per name (`database:<NAME>` grant entries).
- Jobs never receive the host library as guest SQL.

To list or remove them:

```sh
bookclerk plugins db list
bookclerk plugins db drop <plugin> [binding]
```

`drop` deletes the database itself (the SQLite file, `DROP DATABASE`, or
the D1 delete), then the registry row. Unknown adapters fail closed.

For plugin authors, see
[ABI → Isolated plugin database bindings](../plugins/abi.md#isolated-plugin-database-bindings).

## Encrypted secrets

Store credentials and other runtime secrets are stored in the
`encrypted_secrets` table, not in files:

- store credentials for Audible, Libro.fm, Chirp and GraphicAudio;
- Widevine CDMs;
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

All new writes use **`sealed-v1`**: XChaCha20-Poly1305 with a process-wide
**Data Encryption Key (DEK)** and a random 24-byte nonce. There is **no
per-row key derivation** (Argon2) for new rows.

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
That happens at startup, on `bookclerk config master-key wrap` or `config set auth.password`, or on a
daemon reload (SIGHUP or `POST /api/config/reload`).

**Fail-closed:** if a record exists but can't be unsealed (a wrong master
key, a corrupt nonce, or a missing DEK), Bookclerk returns an error rather
than falling through to an unencrypted fallback.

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
  `systemd-creds` and no copy is recorded as saved, Settings → Server
  Settings shows a reminder with the same form, for the desktop window and
  for a server with `key_store = "keychain"` or `"systemd-creds"`. An Owner sees the reminder under Account,
  with a pointer to **Elevate to Operator**.
- **The answer is per key.** It is kept in `master-key-recovery.json`
  beside `master.key`, with the key's fingerprint, so a restored or
  replaced key asks again. The file holds no secret.

The routes behind it: `GET /api/config/master-key` (the operator or an
Owner) reads the status; `POST /api/config/master-key/recovery-copy` (the
password goes in the body) and `PUT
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
- `BOOKCLERK_DATABASE_POSTGRES_URL` and the D1 API token (from the
  environment, or `database.credential` and the key store it points into),
  the database connection;
- `BOOKCLERK_OPERATOR_TOKEN`, an optional override for the durable
  operator API token (otherwise it is sealed in `encrypted_secrets`; see
  `bookclerk daemon token`);
- `config.toml` itself, which stays on disk.

## How it works (for contributors)

The rest of this page is for people changing Bookclerk's database code.

### Who owns what

| Crate | Owns |
| --- | --- |
| [`bookclerk-library`](../../crates/bookclerk-library) | Greenfield DDL ([`migrations`](../../crates/bookclerk-library/src/migrations.rs)), SeaORM entities, domain invariants, host-owned atomic SQL plans, schema application after connect, [`LibraryStore`](../../crates/bookclerk-library) CRUD (`from_connection` only) |
| `bookclerk-plugin-database-{sqlite,d1,postgres}` | Connection and transport, capability advertisement, bind encoding, generic query, execute and atomic batch, error and timing normalization. **Not** Bookclerk table names, schema version selection, or named domain operations |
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
- Uses SeaORM's **`proxy`** backend for both local SQLite (a rusqlite
  wrapper) and D1 (HTTP).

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
- Tests may use `bookclerk_plugin_database_sqlite::open_memory` or
  `open_store_memory` (a dev-dependency on the plugin crate), then
  `LibraryStore::from_connection` when needed.

CRUD runs on typed **SeaORM entities** (see
[`crate::entities`](../../crates/bookclerk-library/src/entities)): one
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
(rusqlite `decl_type`) and emits the matching `Value::*(None)`. D1 (JSON,
with no type metadata) falls back to a guess from the column name.

### Insert ids

The typed execute ABI has no last-insert-id, because D1 and Postgres can't
report a portable one. The proxy's SQLite backend also doesn't use SeaORM
`RETURNING`: `ActiveModel::update` would then emit an unbounded
`UPDATE … RETURNING`, which D1 refuses.

Instead, `db.execute` sends a single-tuple `INSERT … VALUES (…)` into a
table with an `INTEGER PRIMARY KEY AUTOINCREMENT` column as
`… RETURNING <identity>`, with host-proven `maxRows = 1`. It reports the
returned key as `last_insert_id`. So `ActiveModel::insert` and
`Entity::insert(..).exec` see the real key on every engine. Other writes,
including `ON CONFLICT` upserts, report `last_insert_id = 0`.

### Atomic operations

D1's HTTP API can't keep a classic interactive `BEGIN` open across RPCs.
So the D1 guest leaves the host-private interactive-transaction interface
unsupported: `begin` fails, and there is no `commit` or `rollback`.
Ordinary autocommit statements use the documented REST body
`{ "sql", "params" }`.

Atomic library operations use the typed atomic `execute` on every bundled
backend. They include claim redeem, last-owner demote, disable and delete,
password rotation, TOTP enroll and disable, consume-once OIDC RP state and
WebAuthn challenges, job admit and claim, and event publish, dispatch and
claim.

1. The **host** compiles a bounded generic SQL plan: statements, binds,
   outcome selectors and receipt wrapping.
2. The D1 plugin runs that plan as **one** `{ "batch": [...] }` REST
   request (a real SQL transaction). SQLite and PostgreSQL guests run the
   same plan in a native local transaction.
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
- D1 reports `maxBinds: 100` and advertises `consistentBackupRead` and
  `atomicUnitRestore`.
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
  arrives whole instead of being re-read in smaller pieces. First-party
  sqlite and Postgres stream up to 64 MiB and 250 000 rows; D1 up to
  8 MiB and 50 000 rows. A result past the streamed budget still fails
  closed with `limit_exceeded`. Against a guest that doesn't stream, those
  reads fall back to pieces, halving a piece whose inline result would
  exceed `maxResultBytes` or whose rows would exceed the guest's
  `maxResultRows`.
- Guests that omit `returning`, or advertise `0` row, payload or atomic
  caps, aren't loaded.

D1 refuses `RETURNING` unless host-IR `maxRows` is `1`, and rejects
multi-tuple `VALUES` and semicolon-joined SQL, before HTTP. An overflow or
an oversized body after the HTTP commit is `unavailable`.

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

- A cancel or deadline seen before `BEGIN` or HTTP, or between
  statements, is `cancelled` or `deadline_exceeded`.
- One seen around `COMMIT` or the HTTP return is `unavailable`, because
  the outcome is ambiguous. Ambiguity wins over a cap: a reply that may
  have committed stays `unavailable` even when it reports a
  `limit exceeded: …` failure, and the canonical limit text stays in the
  message for the host to read back.
- On D1, a batch that only reads (on a binding, a guest batch whose own
  statements are all reads) has committed nothing it asked for, so a
  result past a cap there is `limit_exceeded`. D1 finalizes the host's
  receipt as a read-only one first; if it cannot, the answer stays
  `unavailable`.

### Schema versions

Schema state is **host-owned**. Guests connect and ping only. After
`db.connect` and capability negotiation the host reads the schema state
and sends the remaining DDL as generic execute. On D1, the unreleased
apply and each future frozen step is one host-compiled
`{ "batch": [...] }`.

There is no production freeze yet:

- [`migrations.rs`](../../crates/bookclerk-library/src/migrations.rs)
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
- SQL-v1 (`SQL_CONTRACT_VERSION = 1`) is the SQL grammar and ABI, not a
  library schema freeze.

Opening the library compares the explicit
[`SchemaState`](../../crates/bookclerk-library/src/schema_state.rs).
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
Portable backups are canonical Bookclerk recovery points, not D1 REST
export, VACUUM or `pg_dump`. For the commands, see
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
consistent read view the adapter holds (a SQLite read transaction, a
PostgreSQL `REPEATABLE READ READ ONLY` transaction, or a D1 export loaded
into a local SQLite file). The host never holds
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
| D1 | A new D1 database in the live database's jurisdiction. Each batch written to it defers its foreign-key checks, so a row may name a parent a later batch restores; the whole-unit constraint check catches what is left. | The host points the library (`[database.d1].database_id` in `config.toml`) or the binding (its `plugin_databases` row) at the new database. |

> [!NOTE]
> A PostgreSQL restore needs a role with `CREATE` on the database that
> owns the live schema. Restore fails before it changes anything when the
> role lacks either.

> [!NOTE]
> A D1 library restore leaves the previous D1 database in place and says
> which one it was. Delete it in the Cloudflare dashboard once you no
> longer need it. For a plugin binding, the host tries to delete the
> previous D1 database once the registry names the restored one, but only
> when this install's registry named it before the restore: a database
> named by the backup or by default may belong to another install on the
> same account, so it is kept. A kept or undeletable database stays in
> place, and the host logs a warning that names it.

Only D1 restores into a new unit that the host repoints. A third-party
adapter whose staging unit is a new unit is refused before the restore
writes anything, because its opens cannot name the new unit.

A recovery point captured through one supported SQL adapter restores
through another compatible adapter. Native snapshots, PITR, Time Travel
and D1 export don't define the portable format; D1's export is only how
its adapter takes a consistent read (see the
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
  sqlite, postgres or d1 switch.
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
`embeddings`, `discover_candidates`, `discover_store_calls`,
`discover_store_call_hits`, `discover_feeds`, `discover_feed_parts`, `discover_tastes`, `discover_taste_generations`, `discover_taste_parts`, `discover_input_revisions`,
`discover_taste_axis_choices`, `discover_taste_exclusions`, `discover_taste_settings`, `discover_fetches`,
`discover_request_queue`,
`playback_progress`, `playback_sessions`, `bookmarks`,
`player_passwords`, `player_cards`, `player_card_tokens`,
`user_preferences`, `encrypted_secrets`, `jobs`,
`job_temp_paths`, `domain_events`, `event_deliveries`,
`event_subscriber_nodes`, `event_outbox_stats`, `bookclerk_slots`,
`plugin_databases` and `bookclerk_schema_migrations`, plus the library
model tables below.

`catalog_intake` holds store work a route accepted and the `intake_drain`
job has not done yet: today, the store lookups of a new wish (see
[Batched intake](../internals/discovery.md#batched-intake)). Its rows are
transient, so a database migration does not copy them; a wish whose
lookups are lost keeps its card's own rows.

`store_entities` holds what a store says about one of its series or people
(name, blurb or biography, image, page, book count), keyed like the
`series_identifiers` and `contributor_identifiers` row that names the
entity, and when the `catalog_fill` job wanted and last listed it;
`catalog_fill_calls` counts that job's listing calls per store and day (see
[Catalog fill](../internals/discovery.md#catalog-fill)). Both are derived,
so a database migration does not copy them.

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
  `listing_offers` (its price per audience, `non_member` or `member`) and
  `holdings` (who holds each listing: an account or a branch library, in
  typed columns whose foreign keys drop the holding with its account or
  node; a holding a scan no longer lists, of a revoked account, or of a
  branch that no longer shares the title, is removed with a
  `holding_removed` event; a branch's holding also keeps the title as it
  shared it and whether its files arrived). A
  listing with no holding is a catalog title a store returned to Discover;
  Discover's candidates and its storefront call cache refer to listings
  instead of keeping their own copies
  ([Shared listing pool](../internals/discovery.md#shared-listing-pool));
- `contributors` and `credits`, `series` and `series_entries`, with
  `contributor_identifiers` and `series_identifiers` (the store ids that
  join records into one person or series) and `entity_merges` (rows a
  store id merged into another). A name alone never joins two records:
  see [Series and contributor identity](../adr/entity-identity.md);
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
  in the same batch (see [Chapters](playback.md#chapters));
- `edition_files`: every key an acquire wrote, per
  destination, with the edition it belongs to (a branch's delivered
  title's included), its role (`audio`, `part`,
  `chapter`, `pdf`, `cover`, `sidecar`, `transcript`, `epub`) and, for an
  upload, the file's SHA-256. An audio file's row also holds what a
  probe of the file found: its media type (`content_type`, from the
  container, not the file name), its average bitrate (`bitrate_kbps`),
  whether the encoding is lossless (`lossless`), the store the copy came
  from (`source_store`) and when it was probed (`probed_at`). An acquire's
  probe also stores the encoding (`codec`), the AAC profile
  (`aac_profile`), `channels`, `sample_rate_hz` and the running time a
  player sees (`duration_ms`, empty when unknown, never 0). The acquire
  that writes a file probes it; an upload carries the sender's values and
  they are stored when it commits. `probed_at` is empty for a file that
  was never probed (it is not audio, the media worker was unavailable, or
  it was stored before probes were recorded), and the other four columns
  are then empty too, until the daily `file_probe` job of a node that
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
  write is replacing.
- `edition_copies`: each edition's copy on each destination: `stored`
  with the edition's primary audio key there, `pending` with the last
  error and when the next background attempt is due, `failed` after 8
  failed attempts in a row, or `missing` when its file disappeared from
  the destination and `output.missing_files` is `mark_missing`. An acquire records each destination's outcome
  before it marks the title acquired, a branch's offered copy included,
  since the library's own acquire takes it. Acquire runs read it to visit an acquired
  edition a destination still lacks (see [Several
  destinations](output.md#several-destinations)). Every write of a copy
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
  holding changes an acquired edition while it exists, so a sibling
  title's failed attempt never hides its files. A write applies only
  while its holding still holds the edition when it runs, so a status read
  before a revoke or rescan cannot name a holding that is gone. Once the
  acquiring holding is gone, the edition has no owner and any title that
  holds it (reconcile included) may change it. The companion PDF's state
  (`pdf_status`, `pdf_storage_key`) and the holding that set it
  (`pdf_holding_id`) follow the same rule. Every write of this row
  (a title's status, its PDF, a branch's upload, an imported file) is
  one batch that first takes the row's lock, so it decides against what
  the previous writer committed on every engine, PostgreSQL included.
  The one exception, marking a crashed acquire failed after its holding
  is gone, is a single update fenced on the row as it was read, so it
  changes nothing once another writer has taken the edition.
  `announce_round` is the id of the edition's last
  `edition_acquire_changed` event, set by the batch that publishes it. A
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
- `user_title_state`: one user's finished flag, ratings and tags for a
  work, keyed `(user_id, work_id)`. Fields imported for an account reach
  every user linked to that account, and each user edits their own with
  `PUT /api/library/works/{id}/state`. Discover reads its taste from here.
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
`playback_progress` (one row per user and edition: position, reported
runtime and finished flag), `playback_sessions` (one row per stretch of
listening, kept as history after it closes) and `bookmarks` (places a
user marked). `listening_progress` stays what other servers reported.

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
new rows; a name alone never reaches another work's row (see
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
  catalogs, and portable `bookclerk_slots` (no PostgreSQL advisory
  locks).
- Isolated plugin binding databases are registered in `plugin_databases`.
  Plugins own their own DDL inside those units.

Event wake-ups work like this:

- Wake registration (`wake_event_type`, `wake_filter_json`,
  `wake_grants_json`) is cleared when a matching event is accepted, so a
  retry isn't woken again.
- The wake page size is derived from the guest's negotiated `maxBinds`
  (100 on D1), minus the fenced UPDATE's fixed binds.
- Claim uses this node's catalog (type, schema and filter) in **host**
  code. The atomic mutation is a compare-and-set on a concrete delivery
  id. Library dispatch still unions live nodes.

### The encrypted_secrets table

The `encrypted_secrets` table is part of the greenfield schema, and
replaced the old file-based `Accounts/*.auth` files:

```sql
CREATE TABLE encrypted_secrets (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL,        -- 'source_auth' | 's3' | 'widevine' | 'totp' | …
  provider TEXT,             -- 'audible' | 'libro' | 'chirp' | 'graphicaudio' | 'local' | null
  account_type TEXT NOT NULL DEFAULT 'integration',  -- 'integration' | 'operator' | 'user'
  account_id TEXT,           -- per-provider account stem or null
  name TEXT NOT NULL,        -- file-stem equivalent
  format TEXT NOT NULL,      -- 'sealed-v1' | 'json-encrypted' (legacy read) | 'audible-rs-auth' (legacy read)
  ciphertext BLOB NOT NULL,  -- sealed ciphertext or legacy encrypted payload
  kdf_algorithm TEXT,        -- null for sealed-v1; 'argon2id' for legacy json-encrypted
  kdf_salt BLOB,
  kdf_m_cost INTEGER,
  kdf_t_cost INTEGER,
  kdf_p_cost INTEGER,
  cipher_algorithm TEXT,     -- 'xchacha20poly1305' (used by both sealed-v1 and json-encrypted)
  cipher_nonce BLOB,         -- 24-byte XChaCha20 nonce
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  UNIQUE(kind, provider, account_type, account_id, name)
);
```

`account_type` keeps **operator-owned** destination secrets apart from
**integration** (store account) secrets:

- `integration`: store or portal account credentials (Audible, Libro.fm,
  Chirp, GraphicAudio, Widevine CDMs). `delete_secrets_for_account`
  purges these when a store account is revoked. They use an `account_id`
  matching the store account stem.
- `operator`: destination and control-plane secrets (S3 keys). These
  outlive any store account, and `delete_secrets_for_account` **never**
  touches them. S3 credentials are stored with `account_id = "default"`
  and `name = "default"`.

Older formats are still read, but never written:

- `json-encrypted`: a key derived with Argon2id from
  `BOOKCLERK_AUTH_PASSWORD`. Still readable, for migration.
- `audible-rs-auth`: raw audible-rs envelope bytes. The outer seal is
  applied on write-back.
- `json` plaintext is rejected on read. Migrate it by saving again with a
  master key configured.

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
