# Architecture

Bookclerk is a Cargo workspace of library crates plus binaries:

| Binary | Crate | Role |
| --- | --- | --- |
| `bookclerk` | `bookclerk-cli` | One-shot operator CLI |
| `bookclerkd` | `bookclerkd` | Scheduled jobs + authenticated HTTP API / GUI |
| `bookclerk-media-worker` | `bookclerk-media-worker` | Confined child process running one codec job |
| `bookclerk-jail` | `bookclerk-jail` | Applies a confinement policy, then `exec`s a plugin guest |
| `bookclerk-workerd` | `bookclerk-workerd` | Jailed Cloudflare workerd isolate launcher for script plugins |
| *(lib)* | `bookclerk-tray` | In-process tray linked into `bookclerkd` (not a default-member) |

Both share the same core: sources, library DB, acquire pipeline, storage, and
integrations.

## Data flow

```mermaid
flowchart TB
  Source["Content source<br/>(per store)"] -- scan --> DB[("library.db<br/>(SQLite)")]
  Source -- fetch_title --> Cache["cache/ temp<br/>(plugin DRM)"]
  Cache -- "pack (plain)" --> Acquire["Acquire pipeline"]
  DB -- "title ids / status" --> Acquire
  Acquire -- put --> Dest["Destinations<br/>local / S3"]
  Acquire -- book_acquired --> Int["Integrations<br/>(ABS scan, portal, …)"]
```

1. **Scan** — each enabled source upserts owned titles into `library.db`.
2. **Enrich** (optional) — held editions without an ASIN may gain one via
   the installed plugins that know ASINs, storefronts and metadata
   providers alike (`library.match_editions`), after a scan or an upload. An
   `edition_match` job also fills the details they lack from the metadata
   providers.
3. **Acquire** — fetch Plain → package/encode → name → write every enabled
   destination. Decode, encode, and packaging do not run in the host: they are
   dispatched to a bounded pool of `bookclerk-media-worker` processes, each
   confined to the paths its job declared, so the C codecs never share an
   address space with the master key or `library.db`. See [media.md](../server/media.md).
4. **Integrations** — durable `book_acquired` outbox deliveries to the live
   per-node subscriber catalog (`event_subscriber_nodes`); each VPS claims only locally loaded
   PluginKeys, with a library-wide per-plugin in-flight cap from
   `[events.concurrency]` (named transaction lock at claim; Audiobookshelf scan notify, Echo examples). Duplicate
   outbox keys are namespaced by `(account_id, source, event_type, dedup_key)`.
   Publish is commit + notify; claimed wake slices drain parked deliveries.
   One plugin failure
   never blocks others. See [jobs.md](jobs.md) and [plugins.md](../plugins/README.md).
5. **Daemon** — admits scan / auto-acquire / listen-sync as durable `jobs`
   rows (API and scheduler use the same queue) and runs the event dispatcher /
   delivery worker beside the job workers. See [jobs.md](jobs.md).

## Plugin kinds

Bookclerk uses four first-class plugin roles (in-process and/or external):

| Kind | Trait / host | Examples |
| --- | --- | --- |
| **Source** | `ContentSource` | `audible`, `libro`, `chirp`, `graphicaudio`, `librivox` |
| **Output / destination** | storage backends under `[output.*]` | `local`, `s3`, `r2`, `b2` |
| **Database** | SeaORM connection under `[database]` | `sqlite` (default), `postgres` |
| **Integration** | `Integration` | `audiobookshelf`, SPA portal claim helpers |

Third-party plugins are separate executables discovered via `plugin.toml` and
spoken to over the product ABI (`api_version = 3` object-capability Workers
RPC) on stdio (native Cap'n Proto) or via `bookclerk-workerd` (script isolates
keep `RpcTarget` stubs). Each guest is started by
`bookclerk-jail`, which confines it to its own install directory (read-only),
`$FILES_DIR/plugin-state/<PluginKey fs-id>/data`,
`$FILES_DIR/plugin-state/<PluginKey fs-id>/tmp` (its own scratch; fetched files
stream back to the host, which writes them where no guest can reach),
and — for the sqlite guest — file-level grants for `library.db` and its journal
sidecars (never the files-dir parent / `master.key`). See [plugins.md](../plugins/README.md).
Database backends are selected via `[database].plugin` (see [database.md](../server/database.md));
external `databaseAdapter` guests are **required** (no in-process fallback).
Guests speak BookclerkSQL only. The host owns schema, admission, typing,
authorization, and proofs; adapters lower the proven request to SQLite,
or PostgreSQL 16+
([ADR: SQL database contract](../adr/sql-database-contract.md)).

## Workspace crates (by concern)

| Concern | Crates |
| --- | --- |
| Config / paths / logging | `bookclerk-config` |
| Source trait + registry (host side) | `bookclerk-source` (re-exports `bookclerk-storefront`) |
| Storefront guest types | `bookclerk-storefront` (DTOs, ABI conversions, listing helpers; no database, ORM, config or OpenAPI) |
| Store adapters (plugins) | `bookclerk-plugins/optional/source-audible` (lib + guest bin; links only the SDK, `bookclerk-storefront`, `bookclerk-audible-catalog` and `bookclerk-mp4`); `source-chirp`, `source-libro` and `source-graphicaudio` are TypeScript workerd guests on the SDK's storefront helpers, HTML reader and `ScanDelta`; `source-librivox` is one too, with no accounts and nothing to scan |
| Scan deltas for stores with no change feed (plugins) | `bookclerk-scan-delta` (fingerprints in the plugin's own `SCAN_STATE` database, read through a keyed reader; links only the SDK) |
| ABS integration (plugin) | `bookclerk-plugins/optional/integration-audiobookshelf` (TypeScript workerd guest, no Cargo package; user watch and listening memory in its own `LISTENING_STATE` database) |
| Discord bot (plugin) | `bookclerk-plugins/optional/integration-discord` (TypeScript workerd guest, no Cargo package; its sign-in, connected servers and waiting posts in its own `DISCORD_STATE` database); the hosted half is `tools/discord` |
| Media jobs (host side) | `bookclerk-media` (job types, the worker pool and its frames, `capabilities`; no codecs) |
| Codecs and media files | `bookclerk-codecs` (decode, encode, remux, tag and chapter writing; no DRM; linked only by `bookclerk-media-worker`) |
| Reference decoders for tests | `bookclerk-libav` (pinned FFmpeg built decoders-only from source, behind a C shim; a Linux dev-dependency of `bookclerk-codecs`, in no package) |
| MP4 container plumbing | `bookclerk-mp4` (shared with store plugins, plus the Audible brand-trim helpers; no cryptography) |
| Process confinement | `bookclerk-sandbox` (Landlock+seccomp / Seatbelt / AppContainer) |
| Path resolution in and out of a jail | `bookclerk-paths` (`canonicalize`, which `std`'s does not do in an AppContainer; shared by the sandbox, storage and the plugin SDK, so it is permissive like the SDK) |
| Guest jail launcher | `bookclerk-jail` (applies a policy, then `exec`s the guest) |
| Workerd isolate launcher | `bookclerk-workerd` (pinned Cloudflare workerd + bridge/egress) |
| Acquire orchestration | `bookclerk-acquire` |
| Naming templates | `bookclerk-naming` |
| Sign-in provider answers | `bookclerk-oidc` (ID token, key set, discovery and profile checks for SSO sign-in; no network) |
| Branch-node protocol | `bookclerk-node-proto` (node socket frames, handshake signatures, key checks) |
| Branch-node client | `bookclerk-node-client` (enrollment, pinned owner socket, claimed work, write-back, wakes, resume) |
| Library DB | `bookclerk-library` (SeaORM plugins + rusqlite store) |
| Library schema | `bookclerk-library-schema` (host schema and migrations, entities, the canonical SQL plans and named atomic operations, the backup format; works on a bare connection, below the store, which re-exports it at the old `bookclerk_library` paths) |
| Control plane | `bookclerk-control-plane` (identity, enrollment, branches and links, deployments, configuration and the planners above the store; depends on `bookclerk-library`, never the reverse) |
| Search | `bookclerk-search` |
| Discovery / recommendations | `bookclerk-discover` (via registered `ContentSource` catalog APIs) |
| Storage backends | `bookclerk-storage` (local); the `s3`, `r2` and `b2` plugins are TypeScript workerd guests on the SDK's storage helpers, so no build links an AWS SDK |
| TLS provider and HTTP client | `bookclerk-tls` (one rustls provider, aws-lc-rs; see [tls.md](tls.md)) |
| OS keychain | `bookclerk-keystore` (the item that holds the library key on a keychain install; see [Master key store](../adr/master-key-store.md)) |
| Keys and sealing | `bookclerk-secrets` (`master.key` and the process DEK, the key derived from it for each purpose, the local identity proof, `sealed-v2` sealing and the unseal cache, password and token hashing, recovery codes, the database credential; no database: the `encrypted_secrets` table and the operator token stay in `bookclerk-library`, which re-exports these modules at their old paths) |
| Public Audible catalog | `bookclerk-audible-catalog` (unauthenticated search, genres, ratings and reviews; linked by the Audible guest alone, since the core calls no store) |
| Catalog enrichment | `bookclerk-enrich` (matches editions to an ASIN through the plugins that know ASINs, and merges metadata providers' records) |
| Integrations framework + portal | `bookclerk-integrations` (traits / registry / portal; ABS lives in its plugin) |
| External plugin host | `bookclerk-plugin-host` |
| Plugin ABI | `bookclerk-plugin-abi` (hand-written DTOs and the Cap'n Proto RPC glue; re-exports the two crates below at their old paths, so dependents name only this one), `bookclerk-plugin-abi-sql` (BookclerkSQL types, grammar and guest admission), `bookclerk-plugin-abi-wire` (the `capnpc` output and `generated.rs`; it compiles the schemas in `bookclerk-plugin-abi/schema/` and changes only with them) |
| Libation migrate/export | `bookclerk-migrate` |
| Daemon | `bookclerkd` on `bookclerkd-core` and the feature crates `bookclerkd-auth`, `-works`, `-media`, `-node`, `-link` (see [Daemon crates](#daemon-crates)) |

## Daemon crates

The daemon is split into crates so no one crate's compile needs more memory
than a small machine has. Each crate may depend only on crates before it in
this order; nothing calls upward:

```text
bookclerkd-core < bookclerkd-auth < bookclerkd-works < bookclerkd-media
  < bookclerkd-node < bookclerkd-link < bookclerkd
```

| Crate | Holds |
| --- | --- |
| `bookclerkd-core` | What every feature needs: `AppState` and the types of its fields, caller resolution and the auth middleware, job admission (`admit`, `queue_limits`, `notify_queue_limits`, `job_cancelled`), `JobExecCtx` and `JobCommand`, the OpenAPI helpers, HTTP error shapes, cross-origin and CSRF layers, the cover, sample and vector caches, the live socket, the node transport gate and session table |
| `bookclerkd-auth` | Sign-in and sessions (operator and portal login, elevation, user admin), OIDC as provider and relying party, passkeys, TOTP and recovery codes, account recovery and password reset, profiles, account mail, unsubscribe, master-key recovery, local wake, admin controls, notification settings and the `notify_send` job |
| `bookclerkd-works` | Works and the library pages, the library index and search, entity pages, collections and tags, follows, edition lookup, catalog fill and Discover (its jobs and events, the taste radar, My Taste, embeddings, reranking, wish intake) |
| `bookclerkd-media` | Playback, the player, listening stats, samples, uploads, intake, chapters and file probes, and the node's output destinations and the streaming of a stored file that they and the node routes read through |
| `bookclerkd-node` | The node API (enrollment, the node and clerk sockets, offers and copies, uploads, the host's answers to work frames, the node API's TLS listener) and the relay ingress |
| `bookclerkd-link` | Library links (joining, consent, the catalog and person syncs, interlibrary requests, the window mode, copies taken from a library), clerk links and the branch and download requests |
| `bookclerkd` | The router, the job dispatcher, the workers and schedulers, configuration, observability and the binary |

Moved code keeps its paths: `bookclerkd-core` names its modules after the daemon
modules they came from, and the daemon module re-exports them
(`pub use bookclerkd_core::jobs::*;`), so callers still write `crate::jobs::admit`.

Each crate registers its own routes. Its `routes::route_groups` returns its
handlers grouped by who may call them (an `Access` such as `OperatorOrUser`),
and the daemon's `api::route_groups` collects its own groups and every feature
crate's in one list.

Two consumers read that list. `api::router` wraps each group in the auth layer
its access names (`api::guarded`), and the OpenAPI builder reads the same
groups, plus the node API's and a few other public routes, through
`api::documented_groups`, so the document and the router cannot disagree about
a route's access.

The composition order is fixed (by access, then core, auth, works, media, link,
node) because the document lists paths in registration order. The groups that
single modules register (OIDC, passkeys, TOTP, recovery, the player and the
like, each crate's `routes::module_route_groups`) come last.

The `router` test target's `route_access` test compares every route's access
with a committed snapshot (`crates/bookclerkd/tests/router/route_access.txt`),
so a route that moves to a looser group shows up as a reviewed diff;
`UPDATE_ROUTE_ACCESS=1` rewrites it.

Where core code must start something only the daemon can do, it calls
through `bookclerkd_core::hooks::DaemonHooks`, which the daemon installs on
`AppState` when it builds the state: reconciling deployments, taking an
offered branch copy, and starting stored-copy jobs. A state without the hooks
fails these softly (an error, a refused take, or a warning).

Tests travel with their code. A test that drives the router stays in
`bookclerkd`, since only the daemon builds the router, but outside the
daemon's unit tests: the `router` test target (`crates/bookclerkd/tests/router`)
holds them under `router_tests/<area>/`, so that no single compiler process
builds the daemon and all of its tests at once. Shared test state comes from
`bookclerkd_core::test_support` (and, for the signed-in harness and the mail
notifier fixture, `bookclerkd_auth::test_support`) behind each crate's
`test-support` feature. A feature crate whose code a router test must pause
mid-request does the same: `bookclerkd_works::test_support` holds the library
works page's pause point, and `bookclerkd_link::test_support` the linked
window's pause point and the switch that lets tests join without database
guests. Code that a test build changes (such as the catalog sync's small test
page size) checks `cfg(any(test, feature = "test-support"))`, so the router
tests see the same behavior they did when the code lived in the daemon.

The test target links `bookclerkd` with its own `test-support` feature, which
keeps the OpenAPI contract check on the router, and reaches the daemon's
`api`, `jobs` and the other modules it needs through `pub` modules hidden from
the docs. Its crate root names every module by the path the daemon's files
use: a module with router tests through its test folder (`crate::auth` is
`router_tests::auth`, which re-exports `bookclerkd_auth::auth` and adds its
`tests`), every other module from its crate. The unit tests of the daemon's
own `api` and `config_authority` modules, which build the router too, run
there the same way (`crate::api` re-exports `bookclerkd::api` and adds its
`tests`), so the daemon's items they reach are `pub` only with
`test-support`.

The daemon has no other test target: each one would link another
daemon-sized binary. The check that the production log setup keeps
WebSocket frame payloads out of every sink (`websocket_trace_logs`) needs a
process in which no other test has installed a `log` logger, so it runs
there too and starts the test binary again to run its body alone.

`bookclerk-library` keeps most of its store and schema tests out of its own
unit-test build, so that compile stays small: they run as two integration-test
targets of the same crate, `tests/store` (the store's tests) and
`tests/schema` (host schema, migrations, configuration documents, backups and
the SQL plan). Each target mirrors the crate's module tree. Its crate root
re-exports the library (`pub use bookclerk_library::*;`), and a small file per
module re-exports that module and declares its tests beside it, so a moved
test file keeps its name, its `use super::*` and its test path
(`store::tests::...`). The targets depend on the library with its
`test-support` feature, which turns the crate-private modules these tests
reach into hidden public ones (the `test_visible_mod!` list in `lib.rs`) and
turns on the test hooks they set, gated like the daemon's on
`cfg(any(test, feature = "test-support"))`. A test that needs a private field
or a type no module path reaches stays in the library's unit tests.

The schema layer lives one crate lower, in `bookclerk-library-schema`:
migrations, host schema, entities, the SQL plans, named atomic operations,
backups and the record types and statement builders they need (live-topic
bumps, lease rows, the plugin database registry). It depends on the ABI and
the database executor only and never names the store; `bookclerk-library`
depends on it and re-exports each module and item at its old path, so
dependents keep writing `bookclerk_library::migrations` and so on. Its
`test-support` feature follows the library's. Schema tests that need the
store or its domain types (the schema check-constraint tests, the
column-read tests) run in the library's `tests/schema` target; the rest stay
in the schema crate.

The database test kits follow the same line. `bookclerk-db-testkit` (the
binding database, the adapter conformance suite, fixtures and the capability
profiles) and `bookclerk-db-guest` depend on the schema crate, and the sqlite
plugin's `host-helpers` feature (`open_memory`) only applies the host schema
and checks statements against it,
so none of them rebuild when the store changes. Anything that needs a
`LibraryStore` (the profile store `TestDatabase`, and the in-process sqlite
store openers `sqlite::open_store` / `open_store_memory`) is in
`bookclerk-db-testkit-store`, above the library. Shipped binaries and
helpers never link a database plugin crate or a test kit:
`scripts/check-plugin-architecture.sh` and
`scripts/check-db-plugin-isolation.py` fail if one appears in their normal or
build graph.

## Files directory layout

`$BOOKCLERK_FILES_DIR` (env or `--bookclerk-files`) is the unit of state.
Without either, it is the platform's data directory for the app:

- Linux: `$XDG_DATA_HOME/bookclerk` (`~/.local/share/bookclerk`).
- macOS: `~/Library/Application Support/app.Bookclerk.bookclerk`.
- Windows: `%APPDATA%\Bookclerk\bookclerk\data`.

Its layout:

```text
BookclerkFiles/
  config.toml
  library.db          # incl. encrypted_secrets (store sign-ins + S3 keys)
  cache/
  search_index_works/
  plugins/            # host-local trees (immutable to guests)
    .versions/<digest>/        # materialized installed versions, shared by instances
    <plugin-key-fs-id>/        # platform guests, dev trees, older installs
  plugin-state/       # host-local mutable guest state
    <plugin-key-fs-id>/data/   # one guest's HOME inside the jail
    <plugin-key-fs-id>/tmp/    # one guest's TMPDIR inside the jail
  install-ledger.json # trust anchor for host-local installs
  plugin-packages/    # operator-placed packages, published as releases
  .plugin-mutation.lock
  logs/               # reserved (Bookclerk does not rotate log files)
```

Runtime credentials are **not** stored as files under the files dir:
Audible/Libro.fm/Chirp/GraphicAudio auth (with whatever a plugin seals beside it) and S3 destination
keys live in the `encrypted_secrets` DB table; bootstrap secrets (passphrase,
DB/API tokens) come from the environment. There is no `Accounts/` directory.

A relative `root` on the `local` destination plugin resolves under this directory.

## Identity model

- Library rows are keyed by a stable **UUID**.
- Store identifiers (ASIN, ISBN, product id) are indexed attributes.
- `library acquire` / search accept UUID, ASIN, ISBN, or source product id.
- Scan inclusion is **per account** in SQLite (`auth set-scan`), not a TOML flag.

## Control plane (`bookclerkd`)

Default listen: both loopbacks
`["127.0.0.1:8787", "[::1]:8787"]` (`BOOKCLERK_DAEMON_LISTEN` / `daemon.listen`;
string or array / comma-separated). IPv6 uses bracketed form: `[::1]:8787`.
The desktop app serves the same routes there while the computer is a branch
([Install setup](../adr/install-setup.md)).

Operator auth (`[daemon.auth]`, DB-sealed token / `BOOKCLERK_OPERATOR_TOKEN`) gates
the API. Config reload swaps auth before listen rebind. See [sign-in.md](../server/sign-in.md) and
[operations.md](../server/operations.md).

| Method | Path | Auth | Notes |
| --- | --- | --- | --- |
| `GET` | `/health` | no | Liveness |
| `POST` | `/api/auth/login` | no | Operator token → session cookie |
| `POST` | `/api/local/identity` | no | Proof, for the CLI on the same machine, that this daemon holds the library's key |
| `GET` | `/api/auth/me` | yes | SPA bootstrap |
| `PATCH` | `/api/auth/profile` | yes | Self-service display name / email / picture source |
| `PUT`/`DELETE` | `/api/auth/profile/avatar` | yes | Self-service uploaded profile picture |
| `GET` | `/api/users/{id}/avatar` | yes | Stored JPEG/PNG/WebP avatar |
| `GET` | `/api/status`, `/status` | yes | Counts + listen |
| `GET` | `/api/jobs`, `/jobs` | yes | Job list |
| `POST` | `/api/library/scan`, `/scan` | yes | Queue scan |
| `POST` | `/api/library/acquire`, `/acquire` | yes | Queue acquire |
| `POST` | `/api/library/convert` | yes | Queue a convert (add a copy to stored books) |
| `POST` | `/api/library/fill` | yes | Queue a fill (give destinations the stored books they lack) |
| `GET` | `/api/library/works` | yes | Works from the page index, by cursor, or matching a search (`q`) |
| `GET` | `/api/library/works/{id}` | yes | One work with editions, listings, holdings and own state |
| `PUT`/`DELETE` | `/api/library/listings/{id}/pin` | Administrator | Pin a listing to an edition (moves it now), or drop the pin |
| `POST` | `/api/library/works/{id}/split` | Administrator | Move expressions to a new, isolated work |
| `GET` | `/api/library/conflicts` | Administrator | Conflicts the resolver recorded, by cursor |
| `GET` | `/api/library/editions/{id}/cover` | yes | Best-effort local cover of an acquired edition |
| static | `/` | no | Built React UI (`ui/dist`) when present |

Portal claim sessions use `bookclerk_portal_session` (`Path=/`) via `/api/portal/*`.
