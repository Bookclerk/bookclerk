# Design decisions

This shelf is the decision log: one architecture decision record (ADR)
for each choice that shapes Bookclerk. Each record keeps the usual form, a
**Status** line, then **Context**, **Decision** and **Consequences**. When
a later change supersedes one, its **Status** says so.

## Records

- [Plugin capabilities v3](plugin-capabilities-v3.md): entrypoints,
  triggers, typed Cap'n Proto and `env.EVENTS`.
- [Workers RPC and workerd](plugin-workers-rpc-workerd.md): jail,
  isolation and the workerd pin (partly superseded by v3).
- [First-party identity](first-party-identity.md): Owner, Administrator
  and Member, passkeys and OIDC.
- [Plugin-provided OIDC clients](plugin-oidc-clients.md): players declare
  identity-provider clients.
- [SQL database contract](sql-database-contract.md): host-resolved
  canonical SQL, adapter-owned lowering.
- [BookclerkSQL v2](bookclerk-sql-v2.md): D1 retires, v2 adapters must
  provide transactions, snapshots and streaming, and host code reaches
  transactions only through named, deadline-bound store operations.
- [Postgres schema revision](postgres-schema-revision.md): the Postgres
  adapter keys its schema check on an event-trigger revision, with digests
  as the fallback.
- [Schema versioning](schema-versioning.md): frozen schema numbers,
  checksums and backups.
- [Control plane](control-plane.md): the bootstrap boundary, host
  identity and library coordination.
- [Untrusted-input fuzzing](untrusted-input-fuzzing.md): every untrusted
  boundary ships a fuzz target.
- [Security advisory automation](security-advisory-automation.md): draft
  advisories for shipped code.
- [Logging and tracing](observability.md): trace everything, keep TRACE
  for diagnostics, show each output its own level.
- [Observability destinations](observability-destinations.md): logs,
  traces and metrics go to named destination plugins, with the host
  tapping, redacting and batching.
- [Library data model](library-data-model.md): FRBR works, expressions
  and editions, holdings and edition files.
- [Web API contract checks](web-api-contract-checks.md): the document is
  checked against examples in tests and against real responses in CI.
- [Project licensing](licensing.md): AGPL for the project, MIT OR
  Apache-2.0 for the plugin SDKs, a CLA and a trademark policy.
- [FDK AAC and the license exception](fdk-aac-exception.md): the AAC
  library stays under an added permission, and only the media worker links
  codecs.
- [Audio codecs in Rust](rust-audio-decoders.md): every codec but the
  MP3 encoder is Rust, and FFmpeg, FDK AAC and libopus in C are only test
  references.
- [Responsive on small servers](responsive-small-servers.md): background
  jobs give way to pages, reads are made once, and repeated work is paced
  by what it costs.
- [Event delivery model](event-delivery-model.md): events fan out to
  every subscriber, jobs have one handler, and subscriptions follow
  deployments.
- [Host event names](host-event-names.md): one event states one fact,
  names fit every kind of book, and the host consumes its own events.
- [Library catalog network](library-catalog-network.md): a branch of
  several libraries, what each library owns, and how libraries list and
  lend books.
- [Metadata claims and file sync](metadata-claims-and-file-sync.md): every
  value is a claim with its source, one resolver decides, works are grouped
  by evidence, and tags and sidecar files sync both ways.
- [Edition chapters](edition-chapters.md): chapters belong to the
  edition, each source's list is a claim, and Bookclerk's aligned result
  wins unless an Administrator edits or pins.
- [Audio streams](audio-streams.md): every audio stream of a file
  (languages, commentary, qualities) is recorded and kept, one row per
  stream.
- [Cover fingerprints](cover-fingerprints.md): a 64-bit perceptual hash
  of every processed cover, stored per image and found by band lookups.
- [Contributing audio fingerprints](fingerprint-contribution.md): how the
  `catalog` plugin sends the fingerprints of store audiobooks to the global
  catalog, with a key the library makes
- [Audio fingerprints](audio-fingerprints.md): an acoustic fingerprint of
  every stored audio file, computed in the background from the media
  worker's decoded samples.
- [Patron scopes and linked sign-in](patron-scopes.md): which part of the
  library a Member sees, and how a linked server's permissions and
  suspensions follow one authority.
- [Uploads and ingest batches](uploads-and-ingest.md): one batch per
  upload, patron holdings for uploaded books, identification by strong
  identifiers only, and archives expanded under caps in the media worker.
- [Storage destinations](storage-destinations.md): every storage plugin
  instance is a destination with its own template and filter,
  opportunistic change feeds and host-held webhooks.
- [Desktop window identity](desktop-window-identity.md): the desktop
  window is the person signed in to the computer's OS account, whose session its
  branch keeps sealed, and elevates like anyone else.
- [Store sign-in from apps](store-sign-in-from-apps.md): a clerk or the
  desktop app opens a store's sign-in in the system browser, the library
  finishes it, and a `bookclerk://` link only brings the app back.
- [Install setup](install-setup.md): an install is a clerk or a branch, and
  a branch runs its server, in the desktop app too.
- [What needs the operator](owner-and-operator.md): the rule for which
  actions need elevation, and the switches an Owner sets on each
  Administrator.
- [Playback](playback.md): playback is a host feature with one core
  (progress, sessions, one rights check, one stream route) that the web
  player, the desktop window and app-compatible clients share.
- [Listening stats](listening-stats.md): listening is kept by quarter hour,
  so totals are exact in every time zone, and patrons share them behind a
  switch of their own.
- [Master key store](master-key-store.md): the library key can live in
  the OS keychain, `master.key` then only points at it, and recovery
  copies replace copying the file.
- [Local operator access](local-operator-access.md): one key per purpose,
  and what a program on the same computer must prove before it gets or uses
  operator access.
- [Ingress plugins](ingress-plugins.md): one action gives an install a
  stable public address, through relay or dynamic DNS plugins.
- [Hosted dashboard](hosted-dashboard.md) (accepted, not built): a hosted relay gives
  each library an address on a separate domain, a clerk answers while the
  library is away, and an account site holds the subscription.
- [Direct connections](direct-connections.md) (accepted, not built): a signed-in page
  talks to the install over WebRTC, with TURN as the fallback for audio, and
  a library introduces its branches and clerks to each other.
- [Notifications](notifications.md): the host routes events into send
  jobs by administrator rules and patron preferences, notifier plugins
  send them, and account mail carries reset and recovery.
- [Link attribution](link-attribution.md): readable campaign links and the
  library's own opt-in records measure what suggestions lead to, with no
  redirect and no outside service.
- [One-click unsubscribe](one-click-unsubscribe.md): a signed link in each
  patron notification turns that type off at that address, with no
  sign-in.
- [Drop folders](drop-folders.md): a storage instance can be a watched
  drop folder instead of a destination, settled by the host and added by
  the ingest job.
- [Player API](player-api.md): the host serves apps made for
  Audiobookshelf servers at `/player`, with player cards and no account
  password.
- [Book samples](book-samples.md): a book's details play a short sample,
  cut by the media worker from a held edition or fetched from a
  storefront's public sample, which never counts as listening.
- [Model plugins and the AI binding](ai-models.md): models run in jailed
  plugins behind an `ai` entrypoint, every caller reaches them through
  one `AI` binding, and the host loads no model.
- [The embedder in Rust](rust-embedder.md): the embedder plugin runs one
  8-bit model with a Rust runtime and a Rust tokenizer, without C or C++,
  to use less time and memory.
- [Bookclerk's own embedding model](own-embedding-model.md): the embedder
  runs a model the project trained from Bekko on catalog descriptions,
  published in the project's registry.
- [Transcripts](transcripts.md): speech to text is a task of the `ai`
  entrypoint, served by an optional plugin and run by a background job;
  a transcript stays with its audio, and only vectors leave the library.
- [Genre vocabulary](genre-vocabulary.md): one curated vocabulary in four
  facets; plugins send store labels and ladders unchanged, and the host
  matches them.
- [Plugin consent scopes](plugin-consent-scopes.md): an Administrator
  approves what a plugin learns and sends scope by scope, and who an event is
  about is a scope of its own
- [Plugin activity bindings](plugin-activity-bindings.md): a plugin looks
  up and changes what patrons do with books through `env.ACTIVITY`, and a
  patron links their outside account to themselves through `env.PATRONS`.
- [Plugin link codes](plugin-link-codes.md): a person makes a short code in
  the web app and types it where a plugin serves them, to link their account
  or connect a shared place to the library.
- [Plugin library bindings](plugin-library-bindings.md): a plugin looks up
  books, downloads and holdings and asks for downloads through
  `env.LIBRARY`, and searches the stores and reads recommendations through
  `env.DISCOVER`.
- [Open stores](open-stores.md): a store whose titles are free needs no
  accounts, and a patron adds them one at a time.
- [Sealed values](sealed-values.md): a sealed secret opens only in the row
  it was stored in, and older formats are refused.
- [Plugin host values](plugin-host-values.md): a plugin reads host
  variables (only under `BOOKCLERK_PLUGIN_<ID>__`) and files read-only,
  never inside a protected folder, through consent, and the host reads
  them for it.
- [Plugin account permissions](plugin-account-permissions.md): a storefront
  asks an account's owner before it uses a service the store doesn't run,
  and one store's settings stay out of the core.
- [Copy sources](copy-sources.md): every copy into storage goes through
  the receiver's acquire, and an offer carries the whole edition in
  playing order.
- [Sealed CI reports](sealed-ci-reports.md): private output of the fuzzing
  and OSV advisory workflows goes to the diagnostics collector, encrypted
  at rest, and only repository maintainers can download it.
- [Sealed report lifetimes](sealed-report-lifetimes.md): the collector
  keeps a sealed CI report only while a maintainer may need it, and public
  logs say the same thing whatever a run found.
- [Diagnostics MCP server](diagnostics-mcp.md): agents a member approves
  read diagnostics through a read-only MCP server, with untrusted report
  text kept apart and cleaned.
- [Series and contributor identity](entity-identity.md): when two
  series or people are one: by a store id, a work, a series or a co-author
  they share, and people also by their name.
- [Work formats and shared pages](work-formats.md): a format is worked out
  from a title's records, every page has one row of format tabs, and one
  card and one page show a book in all its formats.
- [One page per person](person-pages.md): someone who writes, reads and hosts
  has one page and one follow, and every work says what they did in it.
- [Store state syncs both ways](store-personal-state.md): a patron's
  position, finished mark, ratings and review sync with their store
  account through a three-way merge; reviews post only when asked.
- [Storefront feeds](storefront-feeds.md): storefronts publish ranked
  lists as feeds, a catalog-only storefront has no sign-in, and each feed
  with audiobook entries is a Discover shelf in list order (print and
  ebook lists make no shelf until cross-format matching lands).
- [Store prices](store-prices.md): every price a store quotes is kept in
  its own currency with its sale and credit terms, answers before the
  store is asked again, and becomes a price history.
- [Global catalog](global-catalog.md): a shared catalog of book facts,
  Open Library's dumps as Parquet files in a private R2 bucket plus D1
  for ratings, reviews and pending contributions, read in batches through
  one Worker.
- [State that follows the person](person-state.md): a person's progress,
  bookmarks, ratings, follows and taste choices travel to every library
  their account is linked to as versioned records; events stay in their
  library.
- [Sign-ins finish where they started](sign-ins-finish-where-they-started.md):
  a finish code typed into the person's own library ends every relay
  sign-in, the relay no longer redirects to a library, and a store's sign-in
  pages open only for the person who started them.
- [Sign-in relay](sign-in-relay.md): one registered OAuth redirect at
  `link.<DOMAIN>` relays a provider's callback to the library that started
  the sign-in, by redirect or sealed for an unreachable library to fetch.
- [Global themes](global-themes.md): a library's look is data without
  code, checked by the host, and frozen in the database when it is chosen.
- [Discord bot](discord-bot.md): one hosted bot on a Worker passes Discord
  commands to the library a person linked, over a WebSocket the library
  opened, and keeps only who linked what.
- [What the Linux jail needs from the kernel](linux-jail-kernels.md): an
  allow-list of socket families, the minimum kernel, and why there is no
  network namespace.
- [Giving a jailed plugin a GPU](plugin-gpu-access.md): a
  declared capability whose device files the host names, automatic for
  first-party model plugins, with CUDA first, then Vulkan, then the CPU.

## Adding a record

A new architecture decision gets a new file here, listed above and in
the site navigation. [Writing docs](../contributing/writing-docs.md) has
the format.
