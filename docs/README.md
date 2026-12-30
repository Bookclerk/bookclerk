# Bookclerk documentation

Bookclerk is your personal book clerk: it gives every reader the freedom to
discover, buy, organize and enjoy books across formats, stores and devices,
starting with audiobooks.

The docs are grouped by what you want to do. Start with the first group; the
others go deeper.

## Use Bookclerk

- [Use Bookclerk](guide/README.md): the shelf for people who buy audiobooks
- [What is Bookclerk?](guide/what-is-bookclerk.md): what it does, whether it is ready, and how to try the demo
- [Getting started](guide/getting-started.md): install Bookclerk, create your account, connect a store and bring in your books
- [Stores](guide/stores.md): Libro.fm, Chirp, GraphicAudio, LibriVox and others
- [Where your books go](guide/where-books-go.md): folders, cloud storage and file names
- [Discover and wishlist](guide/discover.md): suggestions, catalog search and the wishlist
- [The web app](guide/web-app.md): the screens, roles and ways to sign in
- [Listen in the web app](guide/listening.md): the player, bookmarks, the sleep timer and media keys
- [Stats](guide/stats.md): your listening, everyone's, and the library's numbers
- [Sharing with your household](guide/sharing.md): invites, what is shared, and Audiobookshelf
- [Join a library as a branch](guide/branches.md): let a second computer help
- [Coming from Libation](guide/from-libation.md): bring over an existing library
- [Troubleshooting](guide/troubleshooting.md): common problems and fixes
- [Glossary](guide/glossary.md): the words Bookclerk uses

## Run a server

- [Run a server](server/README.md): the shelf for whoever runs Bookclerk
- [Install, update and remove](server/install.md): packages for each system, updating, going back and uninstalling
- [Running Bookclerk](server/operations.md): the daemon, systemd, Docker and logs
- [Configuration](server/configuration.md): `config.toml`, environment variables and plugin settings
- [Security checklist](server/security.md): keys, TLS, sign-in and isolation before you expose a server
- [Database](server/database.md): SQLite or PostgreSQL, and encrypted secrets
- [Stores reference](server/stores.md): store plugins, formats and settings
- [Output and destinations reference](server/output.md): local and S3 destinations, naming and packaging
- [Drop folders](server/drop-folders.md): a watched folder whose books Bookclerk adds to the library
- [Web app and sign-in reference](server/sign-in.md): roles, sign-in methods, routes and screens
- [Integrations and sign-in](server/integrations.md): Audiobookshelf, invites and identity providers
- [Managing plugins](server/plugins.md): install, approve, configure and place plugins; isolation modes
- [Libraries and branches](server/branches.md): join a library, shared branches and consent
- [The library's look](server/look.md): choose a theme for the web app and email
- [Notifications](server/notifications.md): channels, routes, patron choices, the inbox and the delivery log
- [Public address](server/ingress.md): reach the library from the internet through an ingress plugin, with no port forwarding
- [Media worker](server/media.md): the confined process that handles audio files
- [Uploads](server/uploads.md): adding books from files, folders and archives, limits and review
- [Playback reference](server/playback.md): what the daemon stores and serves for players
- [Listening stats](server/stats.md): how listening is counted, and who sees whose
- [Player apps](server/player-apps.md): listen in apps made for Audiobookshelf servers, through `/player`
- [Backups, updates, import and export](server/backups.md): native backups, schema backups, updating, Libation and PostgreSQL export
- [Diagnostics](server/diagnostics.md): opt-in error reports
- [Observability](server/observability.md): send logs, traces and metrics to an observability platform through destination plugins
- [CLI reference](server/cli-reference.md): every built-in `bookclerk` command and option (generated)
- [Web API](server/api/README.md): every route the daemon serves, with example requests and responses (generated)

## Build plugins

- [Plugins](plugins/README.md): the plugin model, SDKs, local development and examples
- [plugin.toml](plugins/manifest.md): package layout, identity, entrypoints and settings
- [Capabilities and consent](plugins/capabilities.md): what a plugin may ask for and how it is approved
- [Entrypoints, events and the ABI](plugins/abi.md): the Workers RPC surface, events, KV and queues
- [Themes](plugins/themes.md): write a theme for the web app and email, with colors, fonts and a logo
- [Workers compatibility](plugins/compatibility.md): which Workers features work, are clamped or are refused on the pinned `workerd`
- [Plugin registry](plugins/registry.md): crate naming, archives and installing without Rust
- [SQL contract](plugins/sql-contract/README.md): the canonical SQL that database adapters implement ([v1](plugins/sql-contract/v1.md), [v2](plugins/sql-contract/v2.md))
- [Working within database limits](plugins/database-limits.md): what the caps are, how `all()` streams, `iterate()` and `chunk()`
- [Plugin SDKs](plugins/sdk/README.md): choose an SDK and a runtime
- [TypeScript plugin SDK](plugins/sdk/typescript/README.md), [Python plugin SDK](plugins/sdk/python/README.md) and [Rust plugin SDK](plugins/sdk/rust/README.md): a guide for each, followed by the reference generated from its code

## How it works

- [How it works](internals/README.md): the shelf for contributors reading the code
- [Architecture](internals/architecture.md): how the pieces fit
- [Discovery design](internals/discovery.md): how suggestions are found and ranked
- [Library search](internals/library-search.md): how one search box finds books by their names and by what they are about
- [Embedding model benchmarks](internals/embedding-benchmarks.md): how candidate models match taste across languages, and what they cost to run
- [Taste evaluation](internals/taste-evaluation.md): how the taste profile's scoring is measured on real vectors, and what the measurements say
- [Training the embedding model](internals/embedding-training.md): how the model behind Discover and search by meaning was trained, and how to train the next one
- [Embedding model packs](internals/model-packs.md): how a model is stored on disk, how the `embedder` plugin runs it, and how it was checked
- [Speech model packs](internals/speech-model-packs.md): how a speech-to-text model is stored on disk, how the optional `transcriber` plugin runs it, and how it was checked
- [Durable job queue](internals/jobs.md): admission, leases and crash recovery
- [Bounded storage](internals/storage-bounds.md): size caps, streams, paged scans and checkpoints
- [The guest jail](internals/guest-jail.md): why plugins run as jailed processes, and how each platform confines them
- [workerd bridge](internals/workerd-bridge.md): the wire between the launcher and a plugin isolate
- [Node API and the live socket](internals/node-api.md): how hosts of one library talk, and how the web app hears about changes
- [One TLS backend](internals/tls.md): the one crypto provider every TLS connection uses, and where it is set
- [Windows AppContainer](internals/windows-appcontainer.md): confinement notes for Windows
- [Rust crates](internals/crates/README.md): every workspace crate, from its doc comments (generated)

## Contribute

- [Contribute](contributing/README.md): the shelf for contributors sending a change
- [Build from source and use the CLI](contributing/build-from-source.md): build the binaries and drive Bookclerk from the command line
- [Dev Container](contributing/devcontainer.md): a ready-made build environment
- [Web UI development](contributing/ui/README.md): the React app, the tray, brand assets, and the UI library reference (generated)
- [Visual and accessibility testing](contributing/ui/visual-testing.md): Storybook stories, website and collector pages, axe-core checks and screenshot baselines in CI
- [Continuous integration](contributing/ci.md): the planner, the jobs and `CI Gate`
- [Tracking work](contributing/tracking-work.md): the project board, its statuses and views, and the review teams
- [Fuzzing](contributing/fuzzing.md): fuzz targets in CI and crash triage
- [Repository automation](contributing/automation.md): dependency updates, advisories, docs publishing and Worker deploys
- [Release packaging](contributing/packaging.md): platform bundles and release CI
- [Code documentation](contributing/code-documentation.md): how to document Rust, TypeScript, Python and shell
- [Writing docs](contributing/writing-docs.md): how to write a docs page people can read quickly
- [Licensing and the CLA](contributing/licensing.md): which license covers what, the contributor agreement and the trademark policy
- [Research notes](contributing/research/README.md): [store candidates](contributing/research/source-candidates.md) and [Libation parity](contributing/research/libation-parity.md)

Build and agent conventions for this repository live in
[`AGENTS.md`](../AGENTS.md).

## Design decisions

- [Design decisions](adr/README.md): the decision log
- [Plugin capabilities v3](adr/plugin-capabilities-v3.md): entrypoints, triggers, typed Cap'n Proto and `env.EVENTS`
- [Workers RPC and workerd](adr/plugin-workers-rpc-workerd.md): jail, isolation and the workerd pin (partly superseded by v3)
- [What the Linux jail needs from the kernel](adr/linux-jail-kernels.md): an allow-list of socket families, the minimum kernel, and why there is no network namespace
- [Giving a jailed plugin a GPU](adr/plugin-gpu-access.md): a declared capability whose device files the host names; CUDA first, then Vulkan, then the CPU
- [First-party identity](adr/first-party-identity.md): Owner, Administrator and Member, passkeys and OIDC
- [Plugin-provided OIDC clients](adr/plugin-oidc-clients.md): players declare identity-provider clients
- [SQL database contract](adr/sql-database-contract.md): host-resolved canonical SQL, adapter-owned lowering
- [BookclerkSQL v2](adr/bookclerk-sql-v2.md): D1 retires, v2 adapters must provide transactions, snapshots and streaming, and host code reaches transactions only through named, deadline-bound store operations
- [Postgres schema revision](adr/postgres-schema-revision.md): the Postgres adapter keys its schema check on an event-trigger revision, with digests as the fallback
- [Schema versioning](adr/schema-versioning.md): frozen schema numbers, checksums and backups
- [Control plane](adr/control-plane.md): the bootstrap boundary, host identity and library coordination
- [Untrusted-input fuzzing](adr/untrusted-input-fuzzing.md): every untrusted boundary ships a fuzz target
- [Security advisory automation](adr/security-advisory-automation.md): draft advisories for shipped code
- [Logging and tracing](adr/observability.md): trace everything, keep TRACE for diagnostics, show each output its own level
- [Observability destinations](adr/observability-destinations.md): logs, traces and metrics go to named destination plugins, with the host tapping, redacting and batching
- [Library data model](adr/library-data-model.md): FRBR works, expressions and editions, holdings and edition files
- [Web API contract checks](adr/web-api-contract-checks.md): the document is checked against examples in tests and against real responses in CI
- [Project licensing](adr/licensing.md): AGPL for the project, MIT OR Apache-2.0 for the plugin SDKs, a CLA and a trademark policy
- [FDK AAC and the license exception](adr/fdk-aac-exception.md): why the AAC library stays, the added permission, and codecs only in the media worker
- [Audio codecs in Rust](adr/rust-audio-decoders.md): every codec but the MP3 encoder is Rust, and FFmpeg, FDK AAC and libopus in C are only test references
- [Responsive on small servers](adr/responsive-small-servers.md): background jobs give way to pages, reads are made once, and repeated work is paced by what it costs
- [Event delivery model](adr/event-delivery-model.md): events fan out to every subscriber, jobs have one handler, subscriptions follow deployments
- [Host event names](adr/host-event-names.md): one event states one fact, names fit every kind of book, and the host consumes its own events
- [Plugin consent scopes](adr/plugin-consent-scopes.md): an Administrator approves what a plugin learns and sends scope by scope, and who an event is about is a scope of its own
- [Plugin activity bindings](adr/plugin-activity-bindings.md): a plugin looks up and changes what patrons do with books through `env.ACTIVITY`, and a patron links their outside account to themselves through `env.PATRONS`
- [Plugin link codes](adr/plugin-link-codes.md): a person makes a short code in the web app and types it where a plugin serves them, to link their account or connect a shared place to the library
- [Plugin library bindings](adr/plugin-library-bindings.md): a plugin looks up books, downloads and holdings and asks for downloads through `env.LIBRARY`, and searches the stores and reads recommendations through `env.DISCOVER`
- [Library catalog network](adr/library-catalog-network.md): a branch of several libraries, what each library owns, and how libraries list and lend books
- [Metadata claims and file sync](adr/metadata-claims-and-file-sync.md): every value is a claim with its source, one resolver, evidence-based works, and two-way sync with tags and sidecar files
- [Edition chapters](adr/edition-chapters.md): chapters belong to the edition, each source's list is a claim, and Bookclerk's aligned result wins unless an Administrator edits or pins
- [Audio streams](adr/audio-streams.md): every audio stream of a file (languages, commentary, qualities) is recorded and kept, one row per stream
- [Cover fingerprints](adr/cover-fingerprints.md): a 64-bit perceptual hash of every processed cover, stored per image and found by band lookups
- [Contributing audio fingerprints](adr/fingerprint-contribution.md): how the `catalog` plugin sends the fingerprints of store audiobooks, and what stores say about their editions, to the global catalog, with a key the library makes
- [Audio fingerprints](adr/audio-fingerprints.md): an acoustic fingerprint of every stored audio file, computed in the background from the media worker's decoded samples
- [Patron scopes and linked sign-in](adr/patron-scopes.md): which part of the library a Member sees, and how a linked server's permissions follow one authority
- [Desktop window identity](adr/desktop-window-identity.md): the window is the person signed in to the computer, named by a per-account profile
- [Store sign-in from apps](adr/store-sign-in-from-apps.md): a clerk or the desktop app opens a store's sign-in in the system browser, and a `bookclerk://` link only brings the app back
- [Install setup](adr/install-setup.md): an install is a clerk or a branch, and a branch runs its server, in the desktop app too
- [Playback](adr/playback.md): playback is a host feature with one core that the web player, the desktop window and app-compatible clients share
- [Listening stats](adr/listening-stats.md): listening is counted from quarter hours, in any time zone, and patrons share it by choice
- [Player API](adr/player-api.md): the host serves apps made for Audiobookshelf servers at `/player`, with player cards and no account password
- [Book samples](adr/book-samples.md): a book's details play a short sample, from a held edition or a storefront, that never counts as listening
- [Storage destinations](adr/storage-destinations.md): every storage plugin instance is a destination with its own template and filter, opportunistic change feeds and host-held webhooks
- [Master key store](adr/master-key-store.md): the library key can live in the OS keychain, with `master.key` as a pointer and recovery copies
- [Local operator access](adr/local-operator-access.md): one key per purpose, and what a program on the same computer must prove before it gets or uses operator access
- [Uploads and ingest batches](adr/uploads-and-ingest.md): one batch per upload, patron holdings for uploaded books, strong identifiers only, archives expanded under caps
- [What needs the operator](adr/owner-and-operator.md): the rule for which actions need elevation, and the switches an Owner sets on each Administrator
- [Ingress plugins](adr/ingress-plugins.md): one action gives an install a stable public address, through relay or dynamic DNS plugins
- [Global themes](adr/global-themes.md): a library's look is data without code, checked by the host and frozen when it is chosen
- [Hosted dashboard](adr/hosted-dashboard.md) (accepted, not built): a hosted relay gives each library an address on a separate domain, a clerk answers while the library is away, and an account site holds the subscription
- [Direct connections](adr/direct-connections.md) (accepted, not built): a signed-in page talks to the install over WebRTC, with TURN as the fallback for audio, and a library introduces its branches and clerks to each other
- [Notifications](adr/notifications.md): the host routes events into send jobs, notifier plugins send them, and account mail carries reset and recovery
- [Link attribution](adr/link-attribution.md): readable campaign links and the library's own opt-in records measure what suggestions lead to, with no tracker
- [One-click unsubscribe](adr/one-click-unsubscribe.md): a signed link in each patron notification turns that type off at that address, with no sign-in
- [Drop folders](adr/drop-folders.md): a storage instance can be a watched drop folder instead of a destination, settled by the host and added by the ingest job
- [Model plugins and the AI binding](adr/ai-models.md): models run in jailed plugins behind an `ai` entrypoint, and every caller reaches them through one `AI` binding
- [The embedder in Rust](adr/rust-embedder.md): the embedder plugin runs one 8-bit model with a Rust runtime and tokenizer, without C or C++
- [Bookclerk's own embedding model](adr/own-embedding-model.md): the embedder runs a model the project trained from Bekko on catalog descriptions
- [Transcripts](adr/transcripts.md): speech to text is a task of the `ai` entrypoint, served by an optional plugin; a transcript stays with its audio and only vectors leave
- [Genre vocabulary](adr/genre-vocabulary.md): one curated vocabulary in four facets; plugins send store labels and ladders unchanged, and the host matches them
- [Open stores](adr/open-stores.md): a store whose titles are free needs no accounts, and a patron adds them one at a time
- [Sealed values](adr/sealed-values.md): a sealed secret opens only in the row it was stored in, and older formats are refused
- [Plugin host values](adr/plugin-host-values.md): a plugin reads host variables (only under `BOOKCLERK_PLUGIN_<ID>__`) and files read-only (outside protected system folders), through consent
- [Plugin account permissions](adr/plugin-account-permissions.md): a storefront asks an account's owner before it uses a service the store doesn't run, and one store's settings stay out of the core
- [Copy sources](adr/copy-sources.md): every copy into storage goes through the receiver's acquire, and an offer carries the whole edition in playing order
- [Sealed CI reports](adr/sealed-ci-reports.md): private output of the fuzzing and OSV advisory workflows goes to the diagnostics collector, encrypted at rest, for repository maintainers only
- [Sealed report lifetimes](adr/sealed-report-lifetimes.md): the collector keeps a sealed CI report only while a maintainer may need it, and public logs say the same thing whatever a run found
- [Diagnostics MCP server](adr/diagnostics-mcp.md): agents a member approves read diagnostics through a read-only MCP server, with untrusted report text kept apart and cleaned
- [Series and contributor identity](adr/entity-identity.md): when two series or people are one: by a store id, a work, a series or a co-author they share, and people also by their name
- [Work formats and shared pages](adr/work-formats.md): a format is worked out from a title's records, every page has one row of format tabs, and one card and one page show a book in all its formats
- [One page per person](adr/person-pages.md): someone who writes, reads and hosts has one page and one follow, and every work on it says what they did
- [Store state syncs both ways](adr/store-personal-state.md): a patron's position, finished mark, ratings and review sync with their store account through a three-way merge, and a review posts to the store only when the patron asks
- [Storefront feeds](adr/storefront-feeds.md): storefronts publish ranked lists as feeds, a catalog-only storefront has no sign-in, and each feed with audiobook entries is a Discover shelf in list order (print and ebook lists make no shelf yet)
- [Store prices](adr/store-prices.md): every price a store quotes is kept in its own currency with its sale and credit terms, answers before the store is asked again, and becomes a price history
- [Global catalog](adr/global-catalog.md): a shared catalog of book facts, Open Library's dumps as Parquet files in a private Backblaze B2 bucket plus D1 for ratings, reviews and pending contributions, read by identifier in batches through one Worker
- [Sign-in relay](adr/sign-in-relay.md): one registered OAuth redirect at `link.<DOMAIN>` relays a provider's callback, sealed, to the library that started the sign-in, and never holds a secret or a verifier
- [Sign-ins finish where they started](adr/sign-ins-finish-where-they-started.md): a finish code typed into the person's own library ends every relay sign-in, and a store's sign-in pages open only for the person who started them
- [Discord bot](adr/discord-bot.md): one hosted bot on a Worker passes Discord commands to the library a person linked, over a WebSocket the library opened, and keeps only who linked what
- [State that follows the person](adr/person-state.md): a person's progress, bookmarks, reading status, ratings, reviews, follows and taste choices travel to every library their account is linked to; events stay in their library
