# plugin.toml

This page describes the manifest every plugin ships: the package layout,
identity, runtime, entrypoints, triggers, and the `[[settings]]` the
operator fills in.

## Two files, two jobs

| File | Role |
| --- | --- |
| `plugin.toml` (next to the binary or `modules/`) | **Install and discovery**: id, runtime, command or `[workerd]`, capabilities and entrypoints |
| The plugin instance document (in the database) | **Operator settings**: values for the manifest's `[[settings]]`, sealed secrets, and a deployment per host (`present` = enabled) |

How a plugin gets from disk to running:

1. The plugin (or its installer) drops a folder under a search root.
2. Bookclerk scans for `plugin.toml` and enrolls it: it pins the schema
   and creates the default instance.
3. When this host's deployment is present, Bookclerk spawns
   `bookclerk-workerd`, which fronts the native `command` or loads the
   isolate, with the instance document as `CONFIG`.

Nothing about a plugin is written to `config.toml`.

## Layout

Install trees are immutable and named from the key
(`plugins/<PluginKey fs-id>/`, a `pk-*` leaf). Mutable guest state is
**not** nested in the install folder.

A native plugin:

```text
$BOOKCLERK_FILES_DIR/
  plugins/pk-<fs-id>/
    plugin.toml
    bookclerk-plugin-echo-native-rust   # executable
  plugin-state/pk-<fs-id>/
    data/                               # host-created: guest state, its HOME
    tmp/                                # host-created: guest scratch, its TMPDIR
    session-<nonce>/                    # host-created: gateway only; removed on drop
```

A workerd plugin (a script archive, with no per-OS binary):

```text
$BOOKCLERK_FILES_DIR/
  plugins/pk-<fs-id>/
    plugin.toml
    modules/
      index.js
  plugin-state/pk-<fs-id>/
    data/
    tmp/
```

- The host creates `plugin-state/.../data` and `tmp` at spawn, so a plugin
  archive shouldn't ship them.
- Deleting one plugin's state means deleting that PluginKey's
  `plugin-state` tree. The install folder itself stays read-only.
- `BOOKCLERK_PLUGIN_DIRS` (an OS path list) adds more roots. A guest
  staged under one of those still keeps its state under the files folder,
  so an upgrade that replaces the staging tree doesn't take the plugin's
  state with it.

## Examples

A native Echo:

```toml
api_version = 3
id = "echo"
name = "Echo Integration"
description = "Answers with what it is sent."   # shown in Settings
version = "0.1.0"               # required semver; pins the [[settings]] schema
# logo = "https://example.com/icon.png"   # or "assets/logo.png" (host-served)
runtime = "native"
command = "./bookclerk-plugin-echo-native-rust"
entrypoints = ["cli"]           # storefront | storage | remoteLibrary | databaseAdapter | cli | oidc | metadata | mediaDownload | metadataFiles | notifier | ingress | provisioning | ai

[capabilities.network]
mode = "deny"

[vars]                          # `env.CONFIG`: [[settings]] defaults under the instance document

[[settings]]                    # operator settings schema (see below)
key = "greeting"
label = "Greeting"
type = "string"
default = "hi"

[[databases]]                   # plugin-owned isolated database → `env.DB`
binding = "DB"

[[events.consumers]]            # `event(batch)` trigger on the default export
type = "book_acquired"
schema_versions = [1]
supports_suspend = false
reason = "Counts new books."    # shown to the operator, who may turn it down

# Optional: CLI help without spawning (describe / cliDescribe win at invoke)
[cli]
[[cli.commands]]
name = "ping"
about = "Probe echo plugin"
[[cli.commands.args]]
name = "message"
long = "message"
kind = "string"
default = "hi"

# Optional: Bookclerk-as-IdP client templates without spawning
# (`oidcClients` RPC wins when the guest is loaded)
[[oidc.clients]]
client_id = "my-player"
display_name = "My Player"
callback_path = "/auth/openid/callback"
public_client = true
default_scopes = ["openid", "profile"]
issue_refresh_token = true
origin_config_key = "integrations.echo.base_url"
```

A workerd Echo (TypeScript, Python or Rust/Wasm under
[`examples/plugins-echo-workerd-*`](../../examples); the TOML shape
matches TypeScript):

```toml
api_version = 3
id = "echo"
name = "Echo Integration"
version = "1.0.0"
runtime = "workerd"
entrypoints = ["cli"]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"
entrypoint = "default"

[workerd.limits]
cpu_ms = 30000
subrequests = 50

[capabilities.network]
mode = "deny"

[vars]

[[kv_namespaces]]
binding = "KV"

[[databases]]
binding = "DB"

[[events.consumers]]
type = "book_acquired"
schema_versions = [1]
supports_suspend = true
```

## Identity and runtime

- `runtime` is `native`, `workerd` or `data`. A `data` plugin has no code:
  it is a [theme](themes.md), its `[theme]` table names the document
  (`file = "theme.json"`), and it declares no `command`, `[workerd]`,
  entrypoints, settings, events or capabilities.
- There is **no** `protocol` or `kind` key. `api_version` must be `3`.
- The handler family shown in the UI is derived from `entrypoints`,
  `[[events.consumers]]` and `[triggers]`.
- A plugin can belong to more than one family, such as a storefront or
  storage plugin that also declares `[[events.consumers]]` or
  `[[queues.consumers]]`. It still runs as one guest: the host spawns it
  for its `storefront`, `storage` or `ingress` entrypoint and delivers its
  events and queue messages to that same process. Such a guest stays
  running rather than sleeping when idle. A storage plugin in the
  integration family runs under the host's shared isolation key rather
  than the operator's, because a guest that receives integration
  deliveries never runs as the operator. Its `[sockets]`, when declared,
  are that guest's too. A plugin that declares both `storefront` and
  `storage` also runs as one guest, spawned for its storefront. It must
  answer storage calls while a `fetchTitle` is running, and remove the files
  that a stopped `fetchTitle` left in its `TMPDIR`: the host can't tell them
  from those of its storage calls.
- Unknown capability keys are parse errors, not silent defaults. A typo in
  a security-relevant field must not read as "whatever we would have
  picked".
- `[capabilities.network]` takes `mode`, `domains` (workerd), `tcp`,
  `address_cidrs`, `allow_undeclared_public_redirects` and an optional
  `[capabilities.network.own_user_agent]` table for hosts that need the
  plugin's own `User-Agent`. See
  [Capabilities and consent](capabilities.md#declaring-what-a-plugin-needs).
- `[capabilities.host_env]` (`names`, `reason`) and
  `[capabilities.host_files]` (`paths`, `reason`) ask for read-only values
  from the computer the plugin runs on. See
  [Values from the host](capabilities.md#values-from-the-host).
- `[capabilities.media_hosts]` (`hosts`, `reason`) lists the hosts, beyond
  the plugin's network grant, that serve the covers, pictures and samples
  its replies name. See
  [Covers and samples on other hosts](capabilities.md#covers-and-samples-on-other-hosts).
- `[capabilities.gpu]` (`reason`) asks for the node's graphics card. Only
  a `runtime = "native"` plugin may ask. See
  [A graphics card](capabilities.md#a-graphics-card).

### `credentials` (storefronts)

A storefront says whether its store sign-in may be refreshed in more than
one place. A person's store connections follow them to the branches they
join either way; the declaration decides who refreshes them.

```toml
entrypoints = ["storefront"]
credentials = "shareable"   # or "single_keeper" (the default)
```

- `shareable`: the store's token is not refreshed or rotated, or several
  copies may refresh it on their own. Libro.fm, Chirp and GraphicAudio
  declare it, and so does LibriVox, which has no sign-in.
- `single_keeper` (the default, also when the key is left out): one place
  keeps and refreshes the sign-in, so a copy refreshing on its own would
  break it. Audible is a single keeper. A branch keeps such an account for
  each library it shares it with and pushes its newer sign-ins there (see
  [One refresh keeper](../server/branches.md#one-refresh-keeper)). Such a
  storefront should honor `refreshKeptElsewhere` and answer
  `refreshCredentials` (see
  [Refreshed credentials](abi.md#refreshed-credentials)).

A plugin counts as shareable only when every copy of it the install knows
says `shareable`.

The key is refused on a plugin without the `storefront` entrypoint.

### `[media]` (storefronts and metadata providers)

A storefront or metadata provider says which kinds of work and which
edition carriers it works with. The table is required for those plugins
and has no default: one without it, or with an empty `works` or `lists`,
is refused at install and at spawn. Every other plugin must leave it out.

```toml
entrypoints = ["storefront"]

[media]
works = ["book", "podcast"]   # book | podcast
lists = ["audio"]             # audio | ebook | print
fetches = ["audio"]           # what fetchTitle can deliver
```

- `works`: the work kinds the plugin reports.
- `lists`: the carriers its scans, catalog search and metadata records
  report.
- `fetches`: the carriers it can download, a subset of `lists`.
  Storefronts only; a metadata provider leaves it out.

`describe()` returns the same declaration, and the host refuses records
outside it. See [Declaring media](abi.md#declaring-media) for the rules.

### `[source_ids]` (a source's own ids)

Books carry ids that only one source gives out, such as a LibriVox
number. A storefront, metadata provider or `metadataFiles` plugin may
report them as `sourceEdition` and `sourceWork`
[identifiers](abi.md#source-ids) once it declares their labels here. The
table is optional.

```toml
[source_ids]
editions = ["librivox"]    # labels whose ids name an edition
works = ["goodreads"]      # labels whose ids name a work
```

- A label is 1 to 64 lower-case letters, digits, `-` or `_`, and a list
  holds at most 32 of them. Use the label other plugins already use for
  the same source: two plugins that say `librivox:47` name one recording.
- One label may stand in both lists when the source numbers works and
  editions apart.
- `isbn`, `asin`, `oclc`, `lccn`, `olid`, `openlibrary`, `hardcover` and
  `catalog` are reserved. Those with a scheme of their own go in that
  scheme.
- Declare only ids of a public catalogue, the same for everyone. Never
  declare an order, licence or account id.

The host drops and logs a source id whose label is not declared for its
level.

### `[acquire]` (download pace)

A storefront can say how fast Bookclerk should download from one store
account. The table is optional, and only a plugin with the `storefront`
entrypoint may carry it.

```toml
[acquire]
downloads_per_day = 100   # 1 to 10000, over a rolling 24 hours
min_gap_seconds = 30      # 0 to 86400, between two downloads
cooldown_seconds = 86400  # 1 to 604800, pause after the store says slow down
```

- `downloads_per_day`: how many downloads Bookclerk starts on its own for
  one account in any 24 hours. Leave it out for no daily limit.
- `min_gap_seconds`: the shortest time between two downloads Bookclerk
  starts on its own. Leave it out for no gap.
- `cooldown_seconds`: how long the account rests after `fetchTitle` fails
  with `rate_limited` and no `retryAfterMs`. It defaults to one hour. When
  the store sends `retryAfterMs`, the account rests that long instead (at
  most a week).

The pace holds only downloads Bookclerk starts itself: auto-acquire and
requests from other libraries. A download a person starts is counted
toward the day but never held. The account's person (on **Accounts**) or
the operator (`bookclerk library set-pace`) can replace the declared pace
for one account with a custom pace or no limit. See
[Download pacing](../internals/jobs.md#download-pacing).

### `[[account_permissions]]` (outside services)

A storefront that may need to send something about a store account to a
service the store doesn't run declares it here, one row for each kind of
service, at most eight. Only a plugin with the `storefront` entrypoint may
carry them.

```toml
[[account_permissions]]
key = "cover_lookup"
title = "Look up covers"
description = "Sends the titles of your books to this service. It doesn't get your sign-in."
```

- `key`: names the permission in the plugin's code: up to 64 lower-case
  letters, digits and `_`, starting with a letter. The owner's answer is
  kept under it.
- `title`: what the plugin wants to do, on one line of up to 120
  characters. The Accounts page shows the service's name after it.
- `description`: what the service would get and why, on one line of up to
  600 characters. The account's owner reads it before they decide, so say
  what the service could do with it.

Declaring a permission allows nothing. The owner is asked the first time a
download needs the service, and answers for one service at a time. See
[Account permissions](abi.md#account-permissions) for the plugin's side.
The plugin also needs a [network grant](capabilities.md) for the service's
host.

### `[metadata_files]` (metadata file dialects)

A plugin with the `metadataFiles` entrypoint lists the file formats it
reads, one `[[metadata_files.dialects]]` row each. The table is required
for that entrypoint, with at least one dialect, and every other plugin
must leave it out.

```toml
entrypoints = ["metadataFiles"]

[[metadata_files.dialects]]
id = "abs_metadata_json"
name = "Audiobookshelf metadata.json"
file_names = ["metadata.json"]
fields = ["title", "subtitle", "description", "publisher", "publishedAt", "language", "genres", "tags", "identifiers", "credits", "series", "chapters"]
credit_roles = ["author", "narrator"]
writes = true

[[metadata_files.dialects]]
id = "opf"
name = "OPF package"
suffixes = [".opf"]
fields = ["title", "description", "credits"]
credit_roles = ["author", "narrator"]
```

- `id`: `[a-z][a-z0-9_]{0,63}`, unique within the plugin. The host passes
  it back to `parse` and `render`.
- `name`: shown in settings and on a book's file list.
- `file_names` and `suffixes`: the files the dialect claims. Each is a
  plain ASCII file name; a suffix starts with `.`. Both compare without
  ASCII case, an exact name wins over a suffix and the longest suffix
  wins. A name or suffix may be claimed once per plugin, and a row needs
  at least one of them.
- `fields`: what the format carries, by wire name (`title`, `subtitle`,
  `description`, `publisher`, `publishedAt`, `language`, `genres`,
  `tags`, `abridgement`, `expressionKind`, `identifiers`, `credits`,
  `series`, `chapters`, `duration`, `explicitness`). Never empty, no repeats.
- `credit_roles`: the roles the format carries. Required exactly when
  `fields` names `credits`.
- `writes`: whether `render` can write the format. Defaults to false, for
  read-only formats such as a store's own catalog JSON.

The host refuses a parsed record that states anything outside its row.
See [Metadata file dialects](abi.md#metadata-file-dialects) for the
methods and limits.

### `[metadata]` (lookup accounts)

A metadata provider whose service answers only signed-in requests can run
its lookups as one account it links. The table is optional, and only a
plugin with both the `metadata` and `storefront` entrypoints may carry it:
the `storefront` entrypoint links the account (see
[Lookup accounts](abi.md#lookup-accounts)).

```toml
[metadata]
account = "lookup"          # calls carry the lookup account's credential
units_per_day = 5000        # 1 to 10000000: the service's daily allowance
daily_share_percent = 40    # 1 to 100, default 40: the part lookups may spend

[metadata.call_units]       # 0 to 1000 each, default 1
lookup = 2
search = 1
chapters = 1
editions = 1
```

- `account = "lookup"` needs one `type = "account"` entry in
  `[[settings]]`; the account it names is the one calls run as.
- `units_per_day` is the allowance the service grants one account a day,
  in the service's own units. It needs `account`. Leave it out for no
  daily budget.
- `daily_share_percent` is the part of that allowance Bookclerk's lookups
  may spend, so the rest stays free for the person's own use of the
  account. It needs `units_per_day`.
- `[metadata.call_units]` says what one call of each method costs. It
  needs `units_per_day`.

Bookclerk counts the units per account per UTC day, and refuses a call
that would go past the share as `rate_limited` until the next UTC
midnight, without calling the plugin.

### `[notifier]` (notifiers)

A plugin with the `notifier` entrypoint says what it sends to. The table
is required for that entrypoint, and every other plugin must leave it out.

```toml
entrypoints = ["notifier"]

[notifier]
destinations = ["channel", "personal"]
account_mail = true
formats = ["text", "html"]
deliverability_check = true

[[notifier.address_fields]]
key = "email"
label = "Email address"
required = true
```

- `destinations`: `channel` (one shared target the operator sets up in
  the instance's settings, such as a Slack webhook) and `personal` (each
  patron's own address). At least one, no repeats.
- `account_mail`: whether the plugin can carry account mail (invites,
  password resets, recovery notices). It needs a required, non-secret
  `email` address field. Defaults to false.
- `formats`: the bodies the service shows, from `text`, `markdown` and
  `html`. Must include `text`. Defaults to `["text"]`.
- `deliverability_check`: whether the plugin answers
  `checkDeliverability`, which puts **Does the mail arrive** on the
  instance's page in Settings. Defaults to false.
- `delivery_reports`: what the plugin can say about a message after its
  service accepted it, from `delivered`, `delayed`, `bounced` and
  `complaint`. Declaring any grants `env.NOTIFY`, whose `report` takes only
  the kinds listed. Defaults to none, and then the admin pages say
  "accepted" and never "delivered" later on. See
  [Delivery reports](abi.md#delivery-reports).
- `[[notifier.address_fields]]`: the fields of a personal address, at most
  16, required exactly when `destinations` names `personal`. `key` is
  `[a-z][a-z0-9_]{0,63}` and unique; `label` is shown to the patron;
  `required` and `secret` default to false. At least one field is
  required. A `secret` value (a personal token) is sealed at rest and never
  shown again.

See [Notifiers](abi.md#notifiers) for the methods and limits.

### `[[notifications.types]]` (notifications a plugin raises)

Any plugin may declare the notification types it raises through
`env.NOTIFY`. Each type adds a `notify:<id>` token to the consent request,
and the plugin may raise only the types approved. No other binding may be
named `NOTIFY`.

```toml
[[notifications.types]]
id = "sync_failed"
audience = "operational"
severity = "warning"
title = "Library sync failed"
```

- `id`: `[a-z][a-z0-9_]{0,63}`, unique within the plugin. The host names
  the type `<plugin id>:<id>` in routing rules.
- `audience`: `operational` (routed by the administrators to library
  channels) or `patron` (sent to the one patron a raise names, by that
  patron's preferences). `account` is reserved to Bookclerk.
- `severity`: `info`, `warning` or `critical`.
- `title`: one line of 1 to 256 bytes, shown in notification settings.

At most 64 types. See [Raising notifications](abi.md#raising-notifications)
for the binding.

### `[ingress]` (public address)

A plugin with the `ingress` entrypoint says how it gives the library a
public `https` address. The table is required for that entrypoint, and
every other plugin must leave it out.

```toml
entrypoints = ["ingress"]

[ingress]
kind = "relay"
```

- `kind = "relay"`: the provider holds the public address and delivers
  each request to the plugin, which hands it to the library through
  `env.ORIGIN` (a tunnel or relay service).
- `kind = "direct"`: the public address points at the daemon itself, by
  port mapping or dynamic DNS. The plugin only keeps the address current
  and never gets `env.ORIGIN`.

See [Public addresses](abi.md#public-addresses-ingress) for the methods
and the rules on each request.

### `[provisioning]` (guided setup)

A plugin with the `provisioning` entrypoint offers a guided setup: the
operator pastes a token from the provider and the plugin creates what it
needs and fills in its own settings. The table is required for that
entrypoint, and every other plugin must leave it out.

```toml
entrypoints = ["storage", "provisioning"]

[provisioning]
provider = "cloudflare"
grants = ["api_token"]
token_url = "https://dash.cloudflare.com/?to=/:account/api-tokens"
token_permissions = [
    "Account > Workers R2 Storage > Edit",
    "Account > Account API Tokens > Edit",
]
inputs = ["account_id", "jurisdiction", "bucket", "prefix"]
outputs = ["account_id", "jurisdiction", "bucket", "access_key_id", "secret_access_key"]
deprovision = true
```

- `provider`: lowercase letters, digits and hyphens, up to 32 characters.
- `grants`: what the operator hands over; `api_token` (a pasted token) is
  the only one today.
- `token_url`: an `https` page where the operator creates the token.
- `token_permissions`: what the token needs, one line each (at most 16
  lines of 120 characters), shown on the setup screen.
- `inputs`: non-secret, non-table settings the screen asks for first.
- `outputs`: the settings, secret or not (but not table settings), the
  plugin may write back; at least one.
- `deprovision`: whether the plugin can remove what it created.

A database plugin has no library instance, because it must work before the
library opens, and no first-party database plugin offers a guided setup:
its connection is bootstrap configuration (see
[Database](../server/database.md)).

The guided setup runs under the plugin's normal
[`[capabilities.network]`](capabilities.md#network-rules) grant, so the provider's
API host must be listed there. See
[Guided setup](abi.md#guided-setup-provisioning) for the methods.

### `[observability]` (observability destinations)

A plugin with the `observabilityDestination` entrypoint says which
signals it carries and how it wants its batches. The table is required
for that entrypoint, and every other plugin must leave it out.

```toml
entrypoints = ["observabilityDestination"]

[observability]
signals = ["logs", "traces", "metrics"]
encoding = "otlp-protobuf"      # "otlp-json" (the default) or "records"
temporality = "cumulative"      # or "delta": metrics sums and histograms
histograms = "explicit"         # or "exponential": the histograms' buckets
max_batch_bytes = 491520        # 64 KiB to 480 KiB (the default)
max_batch_records = 10000       # 1 to 100000; default 10000
max_record_bytes = 262144       # 1 KiB to max_batch_bytes; default 256 KiB
flush_interval = 10             # seconds, 1 to 60; default 10
store = false                   # true: a local store (see below)
```

- `signals`: `logs`, `traces`, `metrics`, `data_points` and `tail`, each
  at most once and at least one. Only a store (`store = true`) may list
  `data_points`, the [custom metric](abi.md#metrics-datasets) points as
  plugins wrote them, and a store may not list `tail`, which makes the
  plugin a [tail consumer](abi.md#tail-batches). Each is a grant the operator approves (see
  [Plugins that receive observability data](capabilities.md#plugins-that-receive-observability-data)).
- `encoding`: how the host encodes each batch: an OTLP export request in
  `otlp-json` or `otlp-protobuf`, or `records`, one JSON document of log
  records for a platform that does not speak OTLP (see
  [Records batches](abi.md#records-batches)). `records` carries logs
  only: its `signals` must be `["logs"]`, and a store may not use it.
- `temporality`: what the plugin's platform expects for metrics, when the
  observability settings do not choose for a destination.
- `histograms`: the buckets of the histograms in a metrics batch.
  `explicit` (the default) sends OTLP histograms with fixed bucket
  bounds. `exponential` sends OTLP exponential histograms, whose bounds
  follow the values (at most 160 buckets for the positive values and 160
  for the negative ones), for a platform that reads those. It covers the built-in metrics
  and [custom metrics](abi.md#metrics-datasets), and changes nothing for
  counters and gauges.
- `max_batch_bytes`, `max_batch_records`: the platform's request limits;
  the host never sends a larger batch.
- `max_record_bytes`: a larger record (a log record, a span or one metric
  data point) is dropped and counted.
- `flush_interval`: longest a record waits before its batch is sent.
- `store`: the plugin is a local store. The host sends it every signal
  the settings mark `persist` and lets it answer
  [queries](abi.md#local-stores). A store binds a
  [bucket](abi.md#buckets) and has no network grant.

A destination does only this job: besides `observabilityDestination`
it may export only `provisioning`, and it consumes and produces no events
or queues, runs no jobs or crons, serves no webhooks or sockets, raises
no notifications and calls no models. It may bind a database only when it
has no network grant at all.

See [Observability destinations](abi.md#observability-destinations) for
the handlers and [Observability](../server/observability.md) for the
settings.

### `[ai]` (models)

`[ai]` says which model tasks a plugin serves and which it calls.

```toml
# A model plugin
entrypoints = ["ai"]

[ai]
serves = ["textEmbeddings"]
```

```toml
# Any plugin that wants vectors
[ai]
calls = ["textEmbeddings"]
```

```toml
# A plugin that transcribes clips
[ai]
calls = ["speechToText"]
```

- `serves`: the tasks of the models the plugin serves on its
  [`ai` entrypoint](abi.md#model-plugins). Required, and not empty, with
  that entrypoint; every other plugin must leave it out. A model plugin
  may not use the id `library`, which names task aliases.
- `calls`: the tasks the plugin runs through
  [`env.AI`](abi.md#calling-models). Listing one asks the operator for the
  grant `ai:<task>` and gives the plugin the `AI` binding, so no other
  binding may be named `AI`.

The tasks are `textEmbeddings` (a vector for each text) and
`speechToText` (the words said in a stretch of audio). No task may repeat
in a list.

### `command` (native)

`command` may be absolute, or relative to the manifest folder. An absolute
`command` is granted read access on its own, so a manifest may point at a
binary installed elsewhere.

`command` names the file exactly as it is on disk; the host adds no
suffix. On Windows that includes `.exe`. `cargo stage-plugins` and
`cargo install-platform` write the name of the file they staged, so a
staged manifest names `./bookclerk-plugin-database-sqlite.exe` on Windows
and `./bookclerk-plugin-database-sqlite` elsewhere.

### `[workerd]`

For `runtime = "workerd"`, the host finds `bookclerk-workerd` beside
itself. That launcher needs the pinned Cloudflare `workerd` binary
(`cargo ensure-workerd`, or the platform package), and loads `[workerd]`
and `modules/` into a real isolate.

`compatibility_date` must be a real calendar date, `YYYY-MM-DD`. workerd
turns that date into runtime behavior:

- Each compatibility flag whose default-on date is on or before it is
  enabled.
- The binary refuses to start when the date is newer than the
  `supported-compatibility-date` baked into that build.

Wrangler doesn't pass a newer date through: it warns, and starts at the
newest date the installed runtime supports. Bookclerk does the same with
this release's pin (`2026-12-17`): `check` and load warn, then the isolate
runs at the pin. An equal or older date is passed through unchanged.

`compatibility_flags` takes only the pair a Python plugin needs,
`python_workers` and `disable_python_external_sdk`. Any other flag fails
`check` and load (see
[Compatibility flags](compatibility.md#compatibility-flags)). For what else
a plugin may use on this `workerd`, see
[Workers compatibility](compatibility.md).

CI bumps the pin on a **7-day publish cooldown** (see
[Packaging → Cloudflare workerd pin](../contributing/packaging.md#cloudflare-workerd-pin)).
The isolate runs at that applied date.

> [!NOTE]
> Host surfaces such as events and jobs don't yet choose behavior from the
> date. When they do, a behavior change ships with an enable date in a
> Bookclerk release, and a plugin gets the behavior of the date this
> release actually applied: not a second calendar, and not the raw author
> date when it is past the pin.

### Bindings

- `[[kv_namespaces]]` is a durable KV binding on the host library (see
  [KV namespaces](abi.md#kv-namespaces)). `[[databases]]` doesn't replace
  it.
- `[[buckets]]` is object storage in a folder of a storage destination
  the operator chooses on the consent form (see
  [Buckets](abi.md#buckets)). Each row names only its `binding`.
- `[[metrics.datasets]]` lets the plugin write its own metrics with
  `env.<BINDING>.writeDataPoint` (see
  [Metrics datasets](abi.md#metrics-datasets)). Each row names its
  `binding`, its `dataset` (the metric name prefix, `[a-z][a-z0-9_]*`),
  the attribute names of its `blobs`, and its `[[metrics.datasets.doubles]]`
  with a `name`, an `aggregation` (`sum`, `histogram`, `last_value` or
  `max`) and an optional `unit`. At most 8 rows, each with at most 20
  blobs and 20 doubles.
- `[queues]` is typed. `[[queues.producers]]` rows are `env` send
  bindings, and `[[queues.consumers]]` rows are `queue(batch)` triggers,
  both on the host outbox (see [Queues](abi.md#queues)).
- Queues aren't a substitute for `[[events.consumers]]` or
  `[[events.producers]]`, which are the bindings of the host's own
  `core.events` queue.

- `[sockets]` asks for host-brokered WebSockets (`env.SOCKETS`, or the
  name in `binding`). It needs `[capabilities.network] mode =
  "outbound"`, and every URL must still pass the network grant (see
  [Pushed sockets](abi.md#pushed-sockets-sockets)).
- `[[webhooks]]` asks the host to take requests from outside services
  for each instance and keep them until the plugin pulls them
  (`env.WEBHOOKS`; see [Inbound webhooks](abi.md#inbound-webhooks-webhooks)).
- `[bindings.activity.*]` and `[bindings.patrons]` ask to look up and change
  what patrons do (`env.ACTIVITY` and `env.PATRONS`), and
  `[bindings.library.*]` and `[bindings.discover.*]` to look up books and
  ask for downloads (`env.LIBRARY` and `env.DISCOVER`; see
  [below](#bindings-calls-into-the-library)).

### `[bindings]` (calls into the library)

A row here gives the plugin one part of
[`env.ACTIVITY`](abi.md#what-patrons-do-envactivity),
[`env.PATRONS`](abi.md#patrons-and-their-outside-accounts-envpatrons),
[`env.LIBRARY`](abi.md#what-the-library-has-envlibrary) or
[`env.DISCOVER`](abi.md#stores-and-recommendations-envdiscover). Each
row asks the operator for the
[scope](capabilities.md#scopes-what-a-plugin-learns-and-sends) of the same
name, once per access:

```toml
[bindings.activity.wishlist]
access = ["read", "write"]
required = true
reason = "Answers /wish and /wishlist in your chat."
identity = { reason = "Shows each person only their own wishes." }

[bindings.patrons]
access = ["write"]
reason = "Links chat accounts to patrons who confirm it."

[bindings.library.books]
access = ["read"]
reason = "Answers /book in your chat."
```

| Key | On | Meaning |
| --- | --- | --- |
| `access` | Every row | `read` to look things up, `write` to change them, or both. |
| `reason` | Every row | One line for the consent screen, at most 300 characters. |
| `required` | Every row | `true` when the plugin can't run without the row. Needs a `reason`. |
| `identity` | `activity.*`, `library.holdings` | Also ask whose entry each one is: `{ required, reason }`. Only with `read`. |

- The parts of `activity` are `wishlist`, `follows`, `progress`, `ratings`
  and `reviews`. `patrons` has no parts, and no `identity`: it always names
  someone.
- The parts of `library` are `books`, `downloads`, `holdings`,
  `fingerprints` and `listings`, and those
  of `discover` are `search` and `shelves`. All of them only take `read`,
  except `library.downloads`, whose `write` asks for downloads.
- A row and an [event](#events-events-a-plugin-receives-and-sends) of the
  same area share one scope, so the operator sees one line for both.
- `bookclerk-plugin check` looks for the calls in your sources. It warns
  about a call no row covers and about a row nothing uses. It can miss a call
  made in an unusual way, so the rows are what counts.
- While a row is there, no other binding can have its name: `ACTIVITY`,
  `PATRONS`, `LIBRARY` or `DISCOVER`.

### `[link_codes]` (codes people type elsewhere)

A plugin that serves people outside the library can have the web app make
[link codes](abi.md#link-codes-link_codes) for it:

```toml
[[queues.consumers]]
queue = "link-codes"

[bindings.patrons]
access = ["write"]
reason = "Links chat accounts to patrons who type a code."

[link_codes]
queue = "link-codes"

[link_codes.patron]
name = "Example Chat"
hint = "In Example Chat, type /link and the code."

[link_codes.library]
name = "a chat server"
hint = "On the server, type /pair and the code."
```

| Key | Meaning |
| --- | --- |
| `queue` | Where the host announces each code. One of the plugin's own `[[queues.consumers]]`. |
| `patron` | Take codes that link a patron's account. |
| `library` | Take codes that connect a shared place to the library. |
| `name` | What is connected, at most 40 characters. The web app writes "Link" before a patron's and "Connect" before the library's. |
| `hint` | Where to type the code: one line of at most 200 characters. |

At least one of `patron` and `library` is there, and `[bindings.patrons]`
has `write`. The web app offers a code only while the plugin runs and both
its queue and `patrons:write` were approved.

### `[events]` (events a plugin receives and sends)

`[[events.consumers]]` rows are the events the plugin's `event(batch)`
handler receives, and `[[events.producers]]` rows are the ones it sends with
`env.EVENTS.publish`. Each row asks the operator for a
[scope](capabilities.md#scopes-what-a-plugin-learns-and-sends); you declare
the event, and the host works out the scope.

```toml
[[events.consumers]]
type = "book_acquired"
required = true
reason = "Tells your player to look for the new book."

[[events.consumers]]
type = "progress_finished"
reason = "Moves finished books to your archive shelf."
identity = { reason = "Picks the shelf of the patron who finished it." }

[[events.consumers]]
type = "price_dropped"                       # another plugin's event
from = ["platform:bookclerk/source-chirp"]   # only from this plugin

[[events.producers]]
type = "shelf_moved"
reason = "Lets other plugins follow your shelves."
```

| Key | On | Meaning |
| --- | --- | --- |
| `type` | Both | The event. A consumer may name a [host event](abi.md#host-events) or a plugin's; a producer only its own. |
| `reason` | Both | One line for the consent screen, at most 300 characters. Say what the operator gets from it. |
| `required` | Both | `true` when the plugin can't run without it. Needs a `reason`. Default `false`: the operator may turn it down. |
| `identity` | Consumers | Also ask who each event is about: `{ required, reason }`. Leave it out unless you use it. See [Who an event is about](abi.md#who-an-event-is-about). |
| `from` | Consumers | Plugin keys whose events you want, at most 16. Only for a plugin's event. Without it, events come from any plugin that sends this type. |

- `identity` isn't accepted for an event that names nobody, such as
  `edition_updated`.
- `bookclerk-plugin check` warns when everything the plugin asks for is
  required, since that leaves the operator no choice.
- The delivery keys (`schema_versions`, `filter`, `max_retries`,
  `message_retention_period` and more) are described in
  [Event consumers](abi.md#event-consumers).

### `[[webhooks]]` (inbound webhooks)

Each row is one webhook URL per plugin instance. A service such as a
storage provider's event notifications calls it; the host checks and
stores the request, and the plugin reads it through `env.WEBHOOKS`, or
with `respond = true` the plugin answers it (see
[Answering a webhook](abi.md#answering-a-webhook)).

```toml
[[webhooks]]
name = "b2-events"                    # [a-z0-9][a-z0-9-]*, at most 32 chars
max_body_bytes = 65536                # default 64 KiB, at most 1 MiB
rate_per_minute = 60                  # default 60, at most 600
retention_secs = 86400                # default 1 day, 60 s to 7 days
headers = ["x-bz-event-notification-timestamp"]  # kept besides content-type
[webhooks.signature]
scheme = "hmac-sha256"                # or "none"
header = "x-bz-event-notification-signature"
prefix = "v1="                        # stripped before decoding, optional
encoding = "hex"                      # or "base64"; default hex
secret_setting = "webhook_secret"     # a type = "secret" [[settings]] key

[[webhooks]]
name = "commands"
respond = true                        # the plugin answers; nothing is stored
response_timeout_ms = 2500            # default 2500, 100 to 10000
[webhooks.signature]
scheme = "ed25519"
header = "x-signature"                # prefix and encoding as above
public_key_setting = "sender_public_key"  # a type = "string" [[settings]] key
timestamp_header = "x-timestamp"      # signed ahead of the body, optional
timestamp_tolerance_secs = 300        # default 300, 1 to 3600
```

- A plugin declares at most 8 rows, with unique names.
- `signature` is required, so an unsigned webhook is a choice:
  `signature = { scheme = "none" }`. An `hmac-sha256` rule names the
  header carrying the signature and the secret setting holding the key;
  until the operator sets that secret, the route answers 503.
- An `ed25519` rule names the setting holding the sender's public key, 32
  bytes as hex or base64. The key isn't a secret, so the setting is a
  `string`. With a `timestamp_header`, the signature covers that header's
  text followed by the body, and the header holds Unix seconds within
  `timestamp_tolerance_secs` of the host's clock.
- `respond = true` needs a signature scheme other than `none`, since each
  accepted request may start the plugin. `response_timeout_ms` only
  applies with it, and `retention_secs` only without it.
- `headers` lists up to 16 lowercase header names the stored request
  keeps; `content-type` is always kept. Credential and hop-by-hop headers
  (`authorization`, `cookie`, `host`, `transfer-encoding` and the like)
  can't be kept.
- Each row adds a `webhook:<name>` binding token to the consent request. A
  row with `respond = true` also adds `webhook_respond:<name>`.

### `[triggers]`

`[triggers]` declares handlers on the default export that the host calls
itself:

```toml
[triggers]
jobs = ["copy"]                                # job(controller) command types
crons = ["*/30 * * * *", "0 3 * * MON-FRI"]    # scheduled(controller), UTC
```

- `crons` holds at most 8 unique five-field cron schedules, read in UTC.
  `plugin check` checks their shape, and the host parses them fully at
  install; a schedule that can never fire (such as `0 0 30 2 *`) is
  rejected. The grammar and the delivery rules are in
  [Scheduled triggers](abi.md#scheduled-triggers).
- A plugin with `crons` cannot also declare the `storefront`, `storage` or
  `databaseAdapter` entrypoint, because schedules fire only on integration
  deployments. Put the schedule in a separate integration plugin.
- Each schedule is part of the consent request, as a `cron:<schedule>`
  token.
- `jobs` beside a `storefront`, `storage` or `databaseAdapter` entrypoint
  don't make the plugin an integration: the plugin stays in that
  entrypoint's handler family, and its jobs run on that session. The
  host's one job type today, `stream_copy`, runs this way on a storage
  plugin's destination. Every SDK serves it the same way (Rust
  `StreamCopyHandler`, TypeScript `streamCopy(job)`, Python
  `stream_copy(job)`): stage under a commit token derived from the
  idempotency key, step id and destination, commit, and abort the stage on
  any failure or cancellation. A plugin without one of those entrypoints that
  declares `jobs` is an integration.

## Description

An optional top-level `description` says what the plugin is for. Settings
shows it under the plugin's name, so a reader who has never heard of the
plugin can tell whether they want it:

```toml
description = "Downloads cover art and audio samples from stores and catalogs."
```

It is one line of plain text, at most 300 characters, with no line breaks
or other control characters. A blank one is refused; leave the key out
instead. Say what the plugin does for the person running the library, not
how it works.

## Logo

An optional top-level `logo` sets the Settings favicon. It is either:

- an `https://` or `http://` URL. The host downloads an `https://` logo
  through its cover service and serves a 128 px copy (see
  [Other images](../server/integrations.md#other-images)); the browser
  never loads it directly, and an `http://` logo isn't shown. A remote
  logo must be a JPEG, PNG or WebP image: an SVG or GIF can't be
  converted, and Settings shows a fallback icon instead. The URL must
  name its host as typed, right after `https://` or `http://`:
  `https:///logo.png`, `https:/logo.png` and `https:logo.png` are refused
  as missing a host, although a browser would read `logo.png` as the
  host; or
- a relative image path under the plugin install root, which the host
  serves at `GET /api/plugins/{kind}/{id}/logo`.

Raster logos (`png`, `webp`, `jpeg`, …) are served unchanged. Embedded
`.svg` logos are kept, but the daemon always runs them through Cloudflare
[`svg-hush`](https://crates.io/crates/svg-hush) before serving them, and
adds:

- a restrictive `Content-Security-Policy`:
  `default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'; script-src 'none'; object-src 'none'; sandbox`
  (`img-src` allows sanitized embedded rasters; scripts stay blocked);
- `X-Content-Type-Options: nosniff`.

A filter failure returns an error, never the raw SVG.

> [!NOTE]
> Don't add `capabilities.network.domains` to a native plugin just for an
> icon. Domains are **workerd-only** allowlists.

The logo is separate from the describe metadata **`BrandDto.icon_url`**.
That field is the live portal and Accounts brand the guest returns after
spawn, with optional brand colors `bg`, `fg` and `accent` plus `icon_url`.
The `plugin.toml` `logo` is install metadata, so Settings can show an icon
**without** spawning.

When a source or integration is loaded, Settings prefers the live brand
`icon_url` over the `plugin.toml` `logo`. Keep them aligned when you ship
both.

## Duplicate ids

For plugins discovered from host-local plugin folders:

- Two plugins that claim the same `id` for the same `kind` are a **hard
  startup error** (the CLI or daemon exits).
- The same id across different kinds (such as a source and an integration
  both named `echo`) is allowed there.
- An external id that clashes with a first-party plugin of the same kind
  is also rejected.

Installed versions are stricter. The id is the version's alias, and a
version may not take an alias that another plugin's active version already
answers to, whatever its kind (see
[Installing plugins](../server/plugins.md#installing-plugins)).

## `[[settings]]`

Operator settings are declared in the manifest. The host renders
Settings, checks writes, and seeds defaults from this list. It hard-codes
nothing per plugin.

```toml
[[settings]]
key = "bitrate"              # ^[a-z][a-z0-9_]{0,63}$, unique within the plugin
label = "Bitrate"
type = "enum"                # string | bool | integer | enum | secret | account | table
values = [{ id = "high", label = "High" }, { id = "normal", label = "Normal" }]
default = "high"
required = false
description = "Audible download quality."

[[settings]]
key = "api_key"
label = "API key"
type = "secret"              # sealed in the database, delivered in SECRETS; no default
```

- Non-secret entries need `[vars]`, which is how `CONFIG` reaches the
  guest. `secret` entries need `[secrets]`. A plugin that declares no
  non-secret settings needs no `[vars]` binding, and spawns with an empty
  `CONFIG`.
- The guest sees the schema defaults, with the instance document on top,
  as `env.CONFIG`, and sealed values as `env.SECRETS`.
- A `secret` value is text of at most 16 KiB, so a small key file fits in
  base64. Any other string is at most 1 KiB.
- `required = true` makes a spawn fail with an `error` observation when
  neither the document nor a default supplies the key.
- `generated = true` on a top-level `secret` setting has the library make
  the value: 32 random bytes as 43 base64url characters, sealed the first
  time the plugin starts and the same on every computer from then on. Use
  it for a key only the plugin needs, such as a signing key. Nobody is
  asked for it, Settings leaves it out, and it can't be `required` or a
  table column. `bookclerk plugins config unset <plugin> <key>` forgets it,
  and the next start makes a new one.
- An `account` entry holds the id of one of the plugin's own connected
  accounts, or nothing. Settings offers the plugin's active accounts that
  an operator, owner or administrator connected; a member's own account is
  never offered, and a call fails rather than run as one. A plugin declares at most one, with no default; it names the
  lookup account of a [`[metadata]`](#metadata-lookup-accounts) table.
- `network = "fetch"` or `"tcp"` on a top-level `string` setting says its
  value names a server the plugin connects to. The value's destination
  appears on the consent form and is granted only once approved; see
  [Network settings](capabilities.md#network-settings). `default_port`
  (1-65535, only with `network`) is the port when the value names none.

### Table settings

A `table` setting holds a list of rows, such as one row per mapped
library. Its `[[settings.columns]]` declare the fields of each row. A
column is a `string`, `bool`, `integer` or `enum` entry with its own
`label`, `values`, `default`, `required` and `description`.

```toml
[[settings]]
key = "mappings"
label = "Library mappings"
type = "table"
default = [{ library = "main", prefix = "" }]

[[settings.columns]]
key = "library"
label = "Library"
type = "string"
required = true              # every row needs a value, from the row or the default

[[settings.columns]]
key = "prefix"
label = "Storage key prefix"
type = "string"

[[settings.columns]]
key = "watch"
type = "bool"
default = true               # a row that leaves the column out gets this value
```

- A table declares 1 to 16 columns and holds at most 64 rows.
- Rows are stored and delivered as objects keyed by column, so
  `env.CONFIG.mappings` is an array such as
  `[{ "library": "main", "prefix": "", "watch": true }]`. The TypeScript
  SDK types it from the columns.
- Adding a column keeps existing rows valid: a row that leaves a column
  out gets the column's default. A new column that is `required` needs a
  default for the same reason.
- When a newer version removes a column, its values are dropped from
  every row at enrollment, and the rest of each row is kept.

`describe().configOptions` is derived from this list. The SDK fills it
in, and a guest that returns its own non-empty list must return the same
keys, labels and values, or the spawn is refused.

### Versions pin the schema

The schema is pinned in the database at enrollment (`plugin_schemas`),
together with the manifest's semver `version`, its entrypoint families and
its `[[account_permissions]]`, so any host can check writes and ask an
account's owner, also for a plugin that runs elsewhere.

- `version` is required. A manifest without one isn't enrolled, and the
  author CLI's `check`
  ([author tools](../contributing/packaging.md#plugin-author-tools-check--fmt--sync-embed--package--smoke))
  rejects it.
- A newer version pins the schema again, by compare-and-swap, so two hosts
  upgrading at once can't leave the older version on top.
- Every enrollment pass then reconciles the plugin's instance documents
  against the pinned schema. It drops values for keys the schema no
  longer declares, and values that no longer fit their declared type.
- A host whose installed package is older than the pin doesn't enroll or
  spawn that plugin. It records an `error` observation naming the pinned
  version and the host that pinned it.

## Next steps

- [Capabilities and consent](capabilities.md): the `[capabilities]`
  section in detail.
- [Entrypoints, events and the ABI](abi.md): what each entrypoint and
  trigger implements.
- [Managing plugins](../server/plugins.md#enabling-and-settings-database):
  how operators set these settings.
