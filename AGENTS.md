# AGENTS.md

Instructions for anyone, human or agent, changing this repository. The
contributing workflow and review guidelines come first; environment, build and
product facts follow.

## Contributing workflow

### Scope

Every pull request states its intent and scope in its description (the
[pull request template](.github/pull_request_template.md) has the headings).
Changes and review fixes stay inside that scope.

### Code standards

Write code that passes the lints the first time; CI turns every warning into
an error (`RUSTFLAGS="-D warnings"` for rustc and Clippy,
`CARGO_BUILD_WARNINGS=deny` for Cargo's own warnings such as unused
dependencies).

Documentation is enforced by `missing_docs` and
`clippy::missing_docs_in_private_items`, by `# Errors` / `# Panics` sections on
the publish crates, by TypeDoc and lint checks on the TypeScript SDK and
`ui/src/lib`, and by Google-style docstring checks on the Python SDK:

- Document **every** item, public and private, including struct fields and enum
  variants, in the style described in
  [`docs/contributing/code-documentation.md`](docs/contributing/code-documentation.md).
- Start with a one-sentence summary, then details. Say what the value means,
  its units and its invariants; never restate the identifier (`/// Path.` is
  rejected).
- Functions get `# Arguments`, `# Returns`, `# Errors` and `# Panics` whenever
  they are not obvious from the signature.
- No crate- or module-wide `allow(missing_docs)`; narrow allows only for
  generated code that cannot carry comments.

Types:

- Encode meaning in types: newtypes for ids, keys, units and secrets instead of
  bare `String`, `u64` or `Vec<u8>`; enums instead of string or boolean flags;
  parse untrusted input into a validated type at the boundary.
- No lossy `as` casts on sizes, offsets or durations (use `try_from`) and no
  `unwrap` / `expect` outside tests. Where an invariant truly guarantees
  success, use a narrow `#[allow(clippy::expect_used)]` with the reason in a
  comment, and don't add new sites under a crate-level allow.
- Exhaustive `match` on project enums (no catch-all `_` that would hide a new
  variant).
- Host crates start tasks and threads through `bookclerk_config::task`, so
  log lines keep their trace ids: `spawn`, `spawn_blocking`, `thread` and
  the `JoinSetExt` methods run work inside the caller's span;
  `spawn_service` starts a long-lived loop in a span of its own, and each
  unit of work it handles (a pass, a job, a delivery) opens a root span
  (`pass_span`, `root_span!`). Never hold `span.enter()` across an
  `.await`; use `.instrument(span)`. Their `clippy.toml` refuses a bare
  `tokio::spawn` or `std::thread::spawn`.
- TypeScript is `strict` with no `any`; Python has type hints on every
  function.
- Cloudflare Worker code (`tools/site`, `tools/demo`,
  `tools/diagnostics-collector`, `tools/catalog`, `tools/link`,
  `tools/discord`, `tools/search-words`), its build scripts and its
  tests are strict TypeScript too: only `.ts` modules (never new `.js` /
  `.mjs`), no build
  step (except `tools/search-words`, whose `npm run build` compiles its Wasm
  module from Rust; Wrangler bundles the sources; Vitest runs the tests, the Worker's
  own inside the Workers runtime through `@cloudflare/vitest-plugin`, and
  `npm run coverage` adds V8 coverage). Each Worker's `npm run typecheck` runs `tsc` on `tsconfig.json`
  (everything, Workers and Node types) and `tsconfig.worker.json` (the
  Worker's own sources, Workers types only); its CI check and its deploy
  workflow both run it first. Browser scripts a Worker serves are not Worker
  code and may stay JavaScript.
- Run the formatters before committing rather than formatting by hand:
  `cargo fmt` for Rust, Prettier for TypeScript, JavaScript, JSON, YAML and
  CSS, and `ruff format` for the Python SDK. Markdown passes
  markdownlint with the repository's relaxed settings; a line that must
  break a rule disables it in place, never for the whole file (see
  [`docs/contributing/writing-docs.md`](docs/contributing/writing-docs.md#markdown-lint)).

Untrusted input ([ADR](docs/adr/untrusted-input-fuzzing.md)):

- Every boundary that parses, decodes or authorizes bytes the host did not
  produce (guest RPC and HTTP, store downloads and metadata, plugin packages
  and archives, node-to-node frames, confined-helper replies) ships with a
  `cargo-fuzz` target in `fuzz/`, a seed corpus in `fuzz/corpus/<target>/`
  and a replay test in the owning crate, in the same pull request that adds
  or widens the boundary. Targets assert the boundary's invariant against an
  independent oracle where one exists, not only "no panic". A boundary in
  non-Rust tooling (CI scripts, Workers) instead ships with a sans-IO
  parser, seed corpus, replay test and fuzzing in its own language, checked
  against an oracle (ADR decision 6). The boundary list lives in
  [`docs/contributing/fuzzing.md`](docs/contributing/fuzzing.md); keep it current.
- Write boundary parsing sans-IO (a function over a byte slice or a state
  machine fed by one) so the fuzzer and the unit tests drive the same code
  the server does.
- A crash from scheduled fuzzing is a security report: fix it first and land
  the minimized input as `fuzz/corpus/<target>/regression_*` with the fix.

### Documentation

The docs under `docs/` describe what is on `main`, so they change in the same
pull request as the behavior they describe:

- A change to behavior, configuration, the CLI, an API (web, plugin ABI or
  SDK), a workflow or a decision updates every affected page under `docs/`.
  If no page is affected, the description's **Docs** section says why.
- Pages follow [`docs/contributing/writing-docs.md`](docs/contributing/writing-docs.md):
  Markdown that GitHub renders (the site renders the same files), short
  paragraphs, numbered steps and `> [!NOTE]`-style callouts. ADRs under
  `docs/adr/` keep the standard ADR format (a **Status** line, then
  **Context**, **Decision** and **Consequences**) instead.
- A new architecture decision gets an ADR; when a later change supersedes
  one, update that ADR's **Status** rather than rewriting its body.
- A new page is listed in [`docs/README.md`](docs/README.md), in its shelf's
  `README.md` and in the site navigation (`NAV` in `tools/site/render.ts`).
  A page with child pages is its folder's `README.md`; no page is named
  `index.md` (see [`docs/contributing/writing-docs.md`](docs/contributing/writing-docs.md#files-and-folders)).
- Generated references are regenerated, never edited by hand:
  - CLI reference ([`docs/server/cli-reference.md`](docs/server/cli-reference.md)):
    `UPDATE_CLI_REFERENCE=1 cargo test -p bookclerk-cli cli_reference`
    (`cli_reference_is_current` fails when it is stale).
  - Web API reference: commit the daemon's OpenAPI document with
    `cargo run -p bookclerkd -- --print-openapi > crates/bookclerkd/openapi.json`
    and its OpenAPI 3.0 copy with
    `cargo run -p bookclerkd -- --print-openapi 3.0 > crates/bookclerkd/openapi-3.0.json`
    (`the_committed_document_is_current` and
    `the_committed_v30_document_is_current` fail when they are stale); the docs
    pipeline renders it.
  - SDK and crate references come from doc comments (see
    [`docs/contributing/code-documentation.md`](docs/contributing/code-documentation.md)),
    so update the comments.

### Before every push

- `cargo fmt --all -- --check` and
  `CARGO_BUILD_WARNINGS=deny cargo clippy --workspace --all-targets -- -D warnings`.
- Prettier and markdownlint when non-Rust files changed: `npm ci --prefix
  tools/lint`, then `node tools/lint/node_modules/prettier/bin/prettier.cjs
  --check .` and `node tools/lint/node_modules/markdownlint-cli2/markdownlint-cli2-bin.mjs`
  (the `lint` check; see [`docs/contributing/ci.md`](docs/contributing/ci.md#formatting-and-markdown-lint)).
- Tests for what changed (`<base>` is the pull request's target branch,
  usually `origin/main`): `python3 scripts/ci-plan.py --base <base> --head HEAD
  --format summary` shows the plan; `python3 scripts/ci-exec.py resolve
  --selective 1 --base <base> --head HEAD --run-id local` writes it, then
  `python3 scripts/ci-exec.py run <check> --run-id local` runs each planned
  check (`rust_test` runs under cargo-nextest: `cargo install cargo-nextest
  --locked`). Run `cargo test --workspace` when the plan says full suite.
- Where available: the cross-platform CI emulation for platform-specific
  changes, a dependency vulnerability scan when a lockfile changed, and static
  analysis for security-surface changes. Where they are not available, CI runs
  them.
- Docs updated for what changed (see [Documentation](#documentation)).
- Review your own diff against `<base>`, including a security pass for
  security-surface changes, and fix what you confirm.

### Pull requests

- Open pull requests as drafts. Mark ready only when the `CI Gate` check is
  green and no review thread is unresolved.
- Automated reviewers re-review new pushes, though some skip drafts, run on a
  quota, or pause after many commits; request a review when one you need does
  not start. Let a round of reviews land, then address it in one push.
- Answer every review thread with the fixing commit, the follow-up issue, or
  why it stays, then resolve it.
- Never skip or disable a test, push an empty commit, or close and reopen a
  pull request to re-run CI.
- A pull request from an author without write access needs a maintainer's
  approval of its current head commit before it can merge (the
  `Maintainer review` check; see
  [`docs/contributing/automation.md`](docs/contributing/automation.md#maintainer-review)).
- Every commit must be signed, and show as **Verified** on GitHub, before the
  default branch accepts it; the `Signed commits` check lists the ones that
  aren't and says how to re-sign them (see
  [`docs/contributing/automation.md`](docs/contributing/automation.md#signed-commits)).
- Every author, maintainers included, must have accepted the
  [CLA](CLA.md); the `CLA` check says how. Only bots and AI coding
  assistant accounts are exempt.

### Licensing

The project is AGPL-3.0-or-later; the plugin SDKs (TS, Python and the Rust
`bookclerk-plugin-sdk`, `bookclerk-plugin-abi`, `bookclerk-plugin-manifest`,
`bookclerk-paths`) are MIT OR Apache-2.0; `examples/` is MIT; code ported from GPL-3.0 projects keeps
GPL-3.0-only. Keep `LICENSE` the verbatim AGPL text. A new crate inherits the
workspace license unless plugins link it; a port of someone else's code sets
the upstream license in `Cargo.toml` and names its source in the module docs.
See [`docs/contributing/licensing.md`](docs/contributing/licensing.md).

### Security surface

`bookclerk-jail`, `bookclerk-sandbox`, `bookclerk-workerd`,
`bookclerk-plugin-host`, `bookclerk-plugin-abi` (`plugin.capnp`),
`bookclerk-db-exec`, `docs/plugins/sql-contract/`, `bookclerk-media-worker`, `bookclerk-codecs`,
`bookclerk-mp4`, `bookclerk-keystore`, `bookclerk-secrets`, secrets / `master.key` / operator-token code, and
`.github/workflows/`.

## Review guidelines

### Judge against the declared scope

Read the pull request's **Intent**, **In scope** and **Out of scope** first,
and review the change against them:

- Does the change do what the intent says, completely? Missing pieces of the
  stated scope are findings.
- Does it change anything the scope does not cover? Unexplained changes are
  findings.
- Does it break behavior outside its files? That is in scope.
- Does it add or widen an untrusted-input boundary without a fuzz target,
  seed corpus and replay test? That is a finding inside the scope.
- Does it leave a page under `docs/` describing the old behavior, or skip a
  generated reference? Stale or missing docs for what the change touches are
  a finding inside the scope, unless the **Docs** section gives a reason that
  holds.

Findings that are substantially different from the pull request's intent
(pre-existing problems, other features, redesigns, "while you're here"
improvements) do not belong in the pull request. Mark them as out of scope.
The author opens an issue for each one (labeled `review-followup`, linking the
review comment) and addresses it in a follow-up pull request. A real security
problem found out of scope still gets an issue right away. If a finding shows
the declared scope itself is wrong, the author updates the scope in the
description rather than widening the change silently.

### Invariants (blocking)

- No in-process fallback for plugins, database adapters, or codecs; missing
  helpers fail closed (`media.isolation` / `plugins.isolation = "required"`).
- Secrets never on argv, in env vars forwarded to guests, or in logs; new
  secret paths register with redaction.
- Guests get only their declared capabilities; network access only through
  approved `[capabilities.network]` grants (`domains` for workerd fetch, `tcp`
  for native sockets, operator-added hosts or CIDRs).
- Host SQL goes through the canonical SQL-v1 contract
  ([`docs/plugins/sql-contract/v1.md`](docs/plugins/sql-contract/v1.md)), never engine-specific
  SQL. Host writes go to the database plugin as an atomic batch, a named
  atomic operation, or a named store transaction through the
  deadline-bound `LibraryStore::run_store_transaction` wrapper; never a raw
  `begin()` on the store connection (`crates/bookclerk-library/clippy.toml`
  disallows it), and never a transaction held across anything but database
  statements (see the [BookclerkSQL v2 ADR](docs/adr/bookclerk-sql-v2.md)
  and [interactive transactions](docs/plugins/database-limits.md#interactive-transactions)).
  Database code is tested under every `bookclerk-db-testkit` profile (see
  [`docs/plugins/database-limits.md`](docs/plugins/database-limits.md#testing-against-the-limits)).
- `plugin.capnp` changes ship with the TS SDK. From the v1 freeze it is
  append-only (new ordinals only); before it, a change that removes or
  renumbers fields updates every first-party plugin and SDK in the same pull
  request ([data model ADR](docs/adr/library-data-model.md)).
- Plugin configuration lives in the database; no new `[sources.*]`-style TOML
  tables or `BOOKCLERK_*` env overrides. The one route from the host's
  environment or files to a plugin is consented
  [host values](docs/adr/plugin-host-values.md): variables only under
  `BOOKCLERK_PLUGIN_<ID>__`, files read-only and never inside a protected
  folder, read by the host.
- Prefer a plugin entrypoint or job/event over host special-casing.

### Low priority

Formatting and lints already enforced by rustfmt and Clippy.

## Environment and services

This is a Rust workspace (edition 2021, `rust-toolchain.toml` pins the `stable`
channel with `rustfmt` + `clippy`). The [Dev Container](docs/contributing/devcontainer.md)
(`.devcontainer/`) provides a matching Linux toolchain; it inherits host
`git config` and signs via the host SSH agent socket (the private key never
enters the container), applying any signing tweaks to project-local
`.git/config` only.

Workspace-local caches (gitignored; travel with the bind-mounted checkout):

| Path | Role |
| --- | --- |
| `.cargo-home/` | `CARGO_HOME` (registry + git) inside the Dev Container (`remoteEnv`). Local hosts use the default `~/.cargo`. |
| `target/` | `CARGO_TARGET_DIR` (also `[build].target-dir` in `.cargo/config.toml`) |
| `BookclerkFiles/` | default `$BOOKCLERK_FILES_DIR` for `cargo dev` |

`cargo reset --yes` wipes `BookclerkFiles/` (not `target/` / `.cargo-home/`).

Product docs live under [`docs/`](docs/README.md). Bookclerk is a
**multi-storefront** audiobook library manager (sources + destinations +
integrations), not an Audible-only Libation fork. Public APIs use
[Google-style inline docs](docs/contributing/code-documentation.md); regenerate HTML with
`./scripts/generate-api-docs.sh` into `target/api-docs/`; the published
docs carry the same reference as Markdown beside the hand-written pages
(see [`docs/contributing/automation.md`](docs/contributing/automation.md#docs-publishing)).

### Services / binaries

Four binaries (the workspace `default-members`):

- `bookclerk-cli` (binary `bookclerk`) — headless library manager CLI
  (Audible, Libro.fm, Chirp, GraphicAudio, plugins).
- `bookclerkd` — long-running daemon with an authenticated HTTP API / GUI.
- `bookclerk-media-worker` — confined child process that runs one codec job.
  Ship it beside the hosts: both look for it there and, with the default
  `media.isolation = "required"`, refuse media work when it is missing rather
  than decode untrusted audio in-process. See `docs/server/media.md`.
- `bookclerk-jail` — launcher that applies a confinement policy to itself and
  then `exec`s an external plugin guest, so the jail is host-imposed rather than
  requested from the plugin. Also ships beside the hosts; with the default
  `plugins.isolation = "required"` a plugin that cannot be jailed is not loaded.
  Policy travels as JSON in `BOOKCLERK_JAIL_SPEC`. See
  `docs/internals/guest-jail.md#the-guest-jail`.
- `bookclerk-workerd` — the front door every plugin is spawned through: loads
  `runtime = "workerd"` isolates and fronts `runtime = "native"` guests as a
  sibling jail joined by inherited `fd:` / `handle:` links; ships beside
  hosts with the pinned `workerd` binary, and both are required in every
  isolation mode (direct native spawn is
  `SpawnTransport::DirectNativeDiagnostic`, tests only).

Optional companion (workspace member, not a default-member):

- `bookclerk-tray` — in-process tray library linked into `bookclerkd` (opens the
  web UI in the browser; Linux StatusNotifierItem over `zbus`; Windows/macOS
  `tray-icon` with GTK features off). See `docs/contributing/ui/README.md`.

Frontend sources live in `ui/` (Vite/React); `cargo dev` / `cargo build-app --platform`
rebuild `ui/dist` when SPA sources are newer than the last Vite output. Manual:
`npm ci && npm run build` in `ui/` so `bookclerkd` can serve `ui/dist`.

Optional desktop window (workspace member, not a default-member):

- `bookclerk-desktop` — Tauri 2 window that runs the host in-process
  (`bookclerkd::embedded`) and serves the web app over the `bookclerk`
  custom scheme; it also serves `daemon.listen` while the install is a
  branch (`docs/adr/install-setup.md`). Behind its `window` feature (needs
  WebKitGTK 4.1 development files on Linux). Its gtk-rs graph needs no OSV
  ignores of its own; see
  `docs/contributing/ui/README.md#advisories-the-desktop-window-brings-in`.

### Build / lint / test (mirrors `.github/workflows/ci.yml`)

Prefer the [Dev Container](docs/contributing/devcontainer.md) (`.devcontainer/`) when the host
lacks OpenSSL headers or a matching toolchain — `target/` and `.cargo-home/`
stay on the bind mount so you can run built Linux binaries on the host afterward.

- Build: `cargo build --workspace`
- Format check: `cargo fmt --all -- --check`
- Lint: `CARGO_BUILD_WARNINGS=deny cargo clippy --workspace --all-targets -- -D warnings`
  (CI treats warnings as errors via `RUSTFLAGS="-D warnings"`, and Cargo's
  own warnings via `CARGO_BUILD_WARNINGS=deny`).
- Test: `cargo test --workspace`
- CI planner (selective PR checks): `python3 scripts/ci-plan.py --paths <file>… --format summary`
  (or `--base <sha> --head <sha>`); reproduce a check locally with
  `python3 scripts/ci-exec.py resolve --selective 1 --paths <file>…` then
  `python3 scripts/ci-exec.py run <check> --run-id local`. Tests:
  `python3 scripts/tests/test_ci_plan.py`, `test_ci_relations.py`, and
  `test_ci_contract.py` (needs PyYAML from `scripts/tests/requirements.txt`).
  Relationships Cargo cannot see (embedded SDK files, cross-package test
  inputs, executables tests launch) go in `scripts/ci_plan/relations.toml` —
  see [`docs/contributing/ci.md`](docs/contributing/ci.md). Branch protection should require the stable
  **`CI Gate`** job (not every matrix child).
- Release binaries: `cargo build --release -p bookclerk-cli -p bookclerkd
  -p bookclerk-media-worker -p bookclerk-jail -p bookclerk-workerd`
  (helpers are not optional — see above)
- Confinement tests no-op without a backend, so demand enforcement when it is
  expected: `BOOKCLERK_SANDBOX_REQUIRE_ENFORCEMENT=1 cargo test --workspace`
  (CI sets this on Linux/macOS for self-confine tests; Windows also sets
  `BOOKCLERK_SANDBOX_REQUIRE_SPAWN_ENFORCEMENT=1` for AppContainer jail/media).
  Plugin-host tests also launch `bookclerk-jail`, `bookclerk-workerd` and the
  sqlite/postgres guests, which `cargo test --workspace` builds but
  `cargo test -p bookclerk-plugin-host` does not (`cargo build -p …` them
  first; `BOOKCLERK_REQUIRE_TEST_GUESTS=1` turns a missing guest into a failure).

### External plugins (local dev)

Hosts default to **external guests only** (jailed subprocesses — including
platform `sqlite` / `local` / `embedder` / `media_download` / `metadata_files`). Product storefronts are optional; reference Echo
examples under `examples/` are CI/dev-only (never packaged).

```bash
cargo reset --yes             # wipe BookclerkFiles/ (stale DB / config)
cargo dev                     # platform: hosts + helpers + platform guests + UI, then bookclerkd
cargo dev --optional          # also build/stage optional storefronts
cargo dev --examples          # also stage reference Echo examples
cargo dev --skip-build        # install/stage + exec when target/ is already warm
cargo dev-cli -- version      # same platform build, then CLI
cargo build-app --platform --optional --examples
cargo ensure-workerd          # pinned Cloudflare workerd beside helpers
cargo install-platform --skip-build
cargo stage-plugins --optional --examples --skip-build
cargo stage-plugins --plugin libro --skip-build   # individual guest(s) by plugin.toml id
cargo test-staged             # describe/health conformance (bookclerk-plugin-e2e) against installed + staged guests
cargo test-staged --plugin libro                  # platform + only libro
cargo plugin -- check <dir>   # author CLI (crate bookclerk-plugin-tools); `test <dir>` runs a plugin's suite under every database profile
```

See `docs/plugins/README.md` and `crates/bookclerk-dev/README.md`.

`cargo dev` defaults `BOOKCLERK_FILES_DIR` to `<workspace>/BookclerkFiles`
(override with the env var). On first use the app creates `library.db` (SQLite
by default via the `[database]` plugin — see `docs/server/database.md`; PostgreSQL
optional), plus `cache/`, `logs/` (reserved; Bookclerk does not rotate log
files), `search_index/`, and `plugins/` under it. Third-party plugins are discovered from `plugin.toml` under
`plugins/` (and `BOOKCLERK_PLUGIN_DIRS`); enablement and settings live in
the database (see `docs/server/plugins.md`). A guest is confined to its install
directory (read-only), `plugin-state/<PluginKey fs-id>/data` (its `HOME`) and `plugin-state/<PluginKey fs-id>/tmp` (its
`TMPDIR`), and never gets the download cache root; on a branch, a joined library's guests use
`plugin-state/link-<32 hex>/<PluginKey fs-id>/` instead. Network consent uses
`[capabilities.network]` domains (approve before enable); redirect hops after an
allowed initial host do not require re-approval.
Logging goes to stderr and, when available, the OS facility (journald /
macOS os_log / Windows Event Log); secrets are always redacted (exact values
from config/env/auth including percent-encoded forms, plus patterns; uploads
abort if a registered secret remains). Opt-in reports: `diagnostics.share_reports
= true` with URL from `BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL` at `cargo build` (CI
sets `https://diagnostics.<DOMAIN>`, else `DIAGNOSTICS_COLLECTOR_BASE_URL`) or `collector_url` in config. The
diagnostics ring always keeps TRACE+; stderr/OS facility honor `BOOKCLERK_LOG` /
`RUST_LOG`. Each upload gets a Worker `report_id` UUID (B2 object name). See
`docs/server/diagnostics.md`.

- CLI: `cargo run -p bookclerk-cli -- <cmd>` (or `cargo dev-cli -- <cmd>`).
  Examples: `version`, `library accounts`, `library list`.
- Daemon: `cargo run -p bookclerkd` (or `cargo dev`). Listens on `127.0.0.1:8787`
  and `[::1]:8787` by default (override with `BOOKCLERK_DAEMON_LISTEN` or
  `daemon.listen` in `config.toml`; string, array, or comma-separated). Operator
  auth defaults on (token sealed in `encrypted_secrets`, or
  `BOOKCLERK_OPERATOR_TOKEN`). Control plane: `GET /health`,
  `POST /api/auth/login`, authenticated `/api/status`, `/api/jobs`,
  `/api/library/*` (legacy `/status` `/scan` `/acquire` `/jobs` also gated).
  `POST` bodies require the `Content-Type: application/json` header (send `{}`
  for defaults), otherwise the request is rejected. Show/rotate the Bearer token
  with `bookclerk daemon token` / `bookclerk daemon token rotate`. Print a
  loopback operator sign-in URL with `bookclerk login` (requires a running
  daemon).

### Live store / storage testing constraints

When exercising real store credentials in this cloud environment:

- Connect stores via the **User SPA Accounts** UI (administrator/member session
  from a claim ticket or integration login), not the removed `bookclerk auth`
  CLI. Prefer interactive OAuth/password connect in Accounts when testing
  Audible login itself (not a pre-baked `.auth` file).
- Amazon accounts with **2FA/MFA require OTP** during the browser OAuth step
  (audible-rs has no password CLI). Use a TOTP seed or complete the challenge
  in the Desktop pane; see README / `crates/bookclerk-plugins/optional/source-audible/README.md`.
- Password stores: enter credentials in Accounts (never put passwords on argv).
  Guests receive the stored password as a sealed secret; no
  `BOOKCLERK_*_PASSWORD` env var is read by Bookclerk or forwarded to a guest.
- Keep `library.auto_acquire = false` in `$BOOKCLERK_FILES_DIR/config.toml`.
- Connecting an account queues one scan of that account, which downloads
  nothing. After login, **disable the account for scans**:
  `bookclerk library set-scan <account> --scan false`.
  (Scan inclusion is per-account in SQLite, not a TOML key.)
- Do **not** acquire the full library. Cap at **one** book:
  - Audible: `bookclerk library acquire --asin <ASIN>`
  - Libro.fm / others: `bookclerk library acquire --isbn <ISBN>` (or UUID / product id)
- Drive verification with the **CLI**, not `bookclerkd` job triggers (`POST
  /scan` / `/acquire`), so nothing can bulk-queue work. `library scan` /
  `library acquire` queue jobs for a running `bookclerkd` and wait for them
  (`--no-wait` only queues); `--account <id>` and `--asin <ASIN>` still
  queue exactly one job.
- One-shot library sync without flipping scan back on: pass an explicit
  account (`bookclerk library scan --account <id>`). Explicit account targets
  bypass `scan_enabled`; bare `library scan` / daemon scheduled scans honor
  it and will skip disabled accounts. Optional
  `--source audible|libro|chirp|graphicaudio` limits which store is scanned.

### Non-obvious gotchas

- Scanning/acquiring requires real store credentials for the sources in use.
  Without a configured account, `scan`/`acquire` jobs fail with "no accounts
  configured" — expected; the daemon + control plane still run for everything
  else. Tokens live in the `encrypted_secrets` DB table (Audible, Libro.fm,
  GraphicAudio, Chirp), sealed with the process DEK from `master.key`
  (XChaCha20-Poly1305, `sealed-v2` format, bound to the row). Set `BOOKCLERK_AUTH_PASSWORD`
  (preferred) or `[auth].password` to wrap `master.key` at rest — strongly
  recommended for production. A later password wraps existing BCK1 via
  `bookclerk config master-key wrap` or daemon config reload.
- Audible Adrm/Widevine decrypt is native inside the Audible plugin (sources
  always return Plain). Packaging is `bookclerk-codecs` (MP3 via
  Symphonia+LAME, AAC via FDK AAC, metadata fix-up, chapter remux), which
  only `bookclerk-media-worker` links: a host that linked it would mix FDK
  AAC with code under the GPL alone (`docs/contributing/licensing.md`). WMA, AC-3/E-AC-3
  and AMR decode in Rust (`karbon-audio`). No installed `ffmpeg`
  or `aaxclean-cli` is required; test builds on Linux compile a pinned,
  decoders-only FFmpeg from source to compare those decoders with
  (`bookclerk-libav`, needs `curl`, `tar`, `make`), and no package holds
  it. Widevine is the Audible plugin's alone: its settings (`widevine`,
  `xhe_aac`, `strip_brand_audio`, `device_service`) are the plugin's, and
  `scripts/check-store-free-hosts.sh` refuses the names in the core. L3
  CDMs come from classic Libation's AudibleCdm service on an account's first
  Widevine fetch, only after the account's owner allows it on the Accounts
  page (the plugin's `[[account_permissions]]`), and are sealed in its credentials (Accounts connect registers as
  Android). Spatial/Atmos (L1) is not available. Neither a CDM nor
  an installed ffmpeg is required to build, test, or run non-acquire
  commands.
- Plugin configuration is **database only**. A plugin declares its settings in
  `plugin.toml` `[[settings]]` and a semver `version`; enrollment pins that
  schema under the version (newest wins and documents are reconciled to it on every enrollment pass; an
  older installed package is not enrolled or spawned) and creates the
  default instance; `bookclerk plugins config get|set|unset <plugin> <key>`
  edits the instance document (`--secret` reads the value from stdin and
  seals it); `bookclerk plugins deploy|undeploy <plugin> [--node <id>]` sets
  the deployment (`present` = runs on that node). `bookclerk plugins deploy
  <plugin> --replicas N|all --on <label>` hands an instance to the library
  scheduler instead, which writes `placed`/`unplaced` rows on the live nodes
  with the most budget headroom (each daemon heartbeats capacity, budget,
  reservations, and use into `node_status` every 15 s; budgets and drain
  via `bookclerk nodes set`, labels via `bookclerk nodes label`);
  per-node deploy/undeploy then refuse it until `plugins deploy --manual`.
  `bookclerk plugins install` records a library-wide installed version (nodes
  materialize it under `plugins/.versions/<digest>`); it no longer writes
  `plugins/<fs-id>`. There are no `[sources.*]`,
  `[output.local]`, `[output.s3]`, or `[integrations.<id>]` tables and no
  `BOOKCLERK_SOURCE_*` / `BOOKCLERK_OUTPUT_*` / `BOOKCLERK_S3_*` /
  `BOOKCLERK_AWS_*` / `BOOKCLERK_ABS_*` env overrides. Only `[database]`,
  `master.key`, `node-identity.json`, and `daemon.listen` stay bootstrap.
- S3/MinIO: `bucket`, `region`, `endpoint`, `force_path_style`, `prefix` and
  the `access_key_id` / `secret_access_key` / `session_token` secrets are the
  `s3` plugin's settings (a TypeScript workerd guest). With no sealed keys
  it reads consented host values (`BOOKCLERK_PLUGIN_S3__AWS_*` variables,
  `~/.aws/credentials` and `~/.aws/config`), then ECS and EC2 metadata.
  `endpoint` may be host-only; `https://` is prepended for a bare hostname,
  and a custom endpoint is always addressed path style. Local output root is the `local` plugin's
  `root` setting. Every destination deployed on the host receives each
  acquire.
- Accounts are keyed `(plugin_key, account_id)` and are not tied to a plugin
  instance or host. `library set-scan` / `revoke-account` take `--source`
  when an id exists on two plugins; `library scan|acquire --instance` pins a
  non-default instance.
