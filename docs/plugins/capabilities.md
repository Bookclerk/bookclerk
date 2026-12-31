# Capabilities and consent

This page explains what a plugin can declare it needs (network,
databases, host bindings) and how the operator approves it before the
plugin is enabled or spawned.

## Declaring what a plugin needs

A manifest declares network access and host bindings under
**`[capabilities]`**. It can't widen the file system allowlist.

A **workerd** plugin gets hostname-filtered `fetch()` plus a separate TCP
`connect()`:

```toml
runtime = "workerd"
# …

[capabilities.network]
mode = "outbound"
domains = ["api.example.com", "www.example.com"]   # isolate fetch allowlist
tcp = [{ host = "db.example.com", ports = [5432] }]  # TCP and tls:// streams; fetch does not imply TCP
# allow_undeclared_public_redirects = true           # operator-visible; never grants private ranges
address_cidrs = ["10.0.60.100/32"]                   # optional; default is public Internet only
```

A **native** plugin's sibling jail denies ambient `AF_INET`, and SDK
sockets share the same policy:

```toml
runtime = "native"
command = "./my-plugin"

[capabilities.network]
mode = "outbound"
tcp = [{ host = "api.example.com", ports = [443] }]
# domains are workerd-only — omit them on native plugins.
```

| Network `mode` | Native-behind-workerd | Workerd |
| --- | --- | --- |
| `deny` | Sibling guest jail `NetPolicy::Deny`; no socket proxy grants | OS jail `LocalIpc` (no IP socket); no host egress link; isolate `globalOutbound` → blocked |
| `outbound` | Sibling guest jail still `Deny`; TCP via `bookclerk_plugin_sdk::connect` → multiplexed CONNECT on the inherited `fd:`/`handle:` link | Isolate `globalOutbound` → egress worker; `fetch()` and `connect()` share one `EgressPolicy`; the launcher relays each as a tunnel the host checks and dials |

> [!NOTE]
> On macOS a native plugin can't use the system's certificate check, the
> keychain or a terminal. Use the SDK's TLS, or bundle root certificates. See
> [the macOS profile](../internals/guest-jail.md#the-macos-profile).

### Network rules

- `capabilities.network.domains` is the **fetch** allowlist (workerd
  only). An entry is `host` or `host:port` (`*.host` and `*.host:port`
  too). An entry without a port grants ports 80 and 443 only; name any
  other port explicitly, as in `abs.example.com:13378`. Raw TCP is
  `capabilities.network.tcp` (`host` + `ports`). A workerd plugin with
  `mode = "outbound"` declares at least one of the two, or a
  [network setting](#network-settings) that names its server; one that
  only holds a `tls://` stream needs just `tcp`.
- A bare `*` in `domains` grants **any public website**: every public
  hostname, but never an IP literal. Loopback names such as `localhost`
  and private, loopback, link-local and metadata addresses stay denied,
  including a public name that resolves to one. It is a fetch grant
  only; a TCP `host` can't be `*`. Consent screens show it as "Any public
  website". Use it only when the hosts can't be known in advance, as for
  cover art. For a server the operator chooses, such as Audiobookshelf,
  declare a [network setting](#network-settings) instead: its value
  becomes the grant, and a server on the operator's network then works
  without a CIDR. `*` never takes a port.
- The operator may add extra fetch hosts, TCP targets and CIDRs. The
  guest's `describe()` can't.
- The default address-space policy is the public Internet only. Loopback,
  RFC 1918, link-local, ULA and metadata addresses stay denied unless an
  explicit CIDR is granted.
- `allow_undeclared_public_redirects` lets fetch redirects leave the
  domain allowlist for **public** destinations only. It never implies
  those special ranges.

> [!TIP]
> When you need enforceable hostname allowlists for `fetch()`, ship a
> **workerd** plugin. Native plugins that need networking must use the SDK
> socket capability.

### User-Agent

Plugin requests say honestly what sent them. Every HTTP request a plugin
makes carries the host's `User-Agent`:

```text
bookclerk/<version> (+https://bookclerk.app)
```

The host sets it whether or not the plugin set an agent of its own, so a
plugin can't pass itself off as a browser. Some store APIs answer only
the store's own app, though. A plugin that follows such an app API
contract lists those hosts, with a reason, and keeps its own agent there:

```toml
[capabilities.network.own_user_agent]
hosts = ["*.libro.fm"]          # exact hosts or `*.` wildcards; never `*`
reason = "Libro.fm's sign-in, library and download API answers the HTTP client of the Libro.fm Android app."
```

- The table needs `mode = "outbound"`, 1 to 32 hosts and a one-line
  reason of at most 300 characters.
- The consent form shows the host's agent, each listed host and the
  reason. The operator can clear any host, and that host then gets the
  host's agent too. A cleared host counts as answered, so the plugin
  isn't marked as needing approval for it again. A host can't be cleared
  while an approved wildcard still covers it (`api.example.com` under
  `*.example.com`); clear both or neither.
- On a listed host, a request with no agent of its own still gets the
  host's agent.
- A newer version that lists more hosts waits for consent before it gets
  them. A grant approved before this permission existed keeps the hosts
  the plugin lists, because those plugins already sent their own agents
  everywhere.
- A remote library's request lists the same hosts. The operator approves
  them with the request or refuses some of them with
  `bookclerk libraries approve --deny-own-user-agent <HOST>` (or the
  **Deny** boxes in the library consents panel).

Where the rule is applied depends on the runtime:

| Runtime | Where the agent is set |
| --- | --- |
| Workerd | The host's egress worker sets it on every `fetch()` hop, redirects included. The plugin can't get around it. |
| Native | Native guests own their TLS, so the SDK HTTP client (`bookclerk_plugin_sdk::http`) sets it on every hop from `BOOKCLERK_USER_AGENT` and `BOOKCLERK_OWN_USER_AGENT_HOSTS`, which the host puts in the guest's environment. |

> [!NOTE]
> Raw TCP (`connect()`) carries no HTTP headers, so the rule doesn't
> reach a plugin that speaks HTTP over its own socket. The native rule
> lives in the guest's SDK, so it holds for plugins that use the SDK
> client, which every first-party plugin does. A native guest built
> with an older SDK, or one that brings its own HTTP client, sends
> whatever agent it sets.

The native path is tested end to end on Linux, macOS and Windows by
`cargo test -p bookclerk-plugin-e2e --test native_gateway --test native_gateway_isolation --test native_gateway_lifecycle --test native_gateway_authenticated_endpoint`.
It checks that:

- a granted loopback port round-trips through the proxy;
- an ungranted live port is refused with `403`;
- a direct socket from the sibling jail is blocked;
- both PIDs and the host session folder go away on drop;
- concurrent sessions can't read each other's gateway state.

See [CI → native-behind-workerd gateway smoke](../contributing/ci.md#native-behind-workerd-gateway-smoke).

### Network settings

A plugin that talks to a server the operator chooses (an Audiobookshelf
URL, an S3 endpoint, a database host) declares the setting that names it
with `network`, instead of asking for `*` or for a CIDR:

```toml
[[settings]]
key = "server_url"
label = "Server URL"
type = "string"
network = "fetch"            # or "tcp"
# default_port = 13378       # the port when the value names none
```

- A `fetch` value is an `http://` or `https://` URL; a bare `host[:port]`
  means `https://`. A `tcp` value is `host:port`, `[v6]:port`, a bare
  host with `default_port`, or a URL of any scheme. A value with a user
  name or password, a percent-encoded or wildcard host, a host name past
  DNS limits (253 bytes, labels of 1-63), or no usable port names no
  destination.
- Saving a value grants nothing. The host derives the one destination it
  names, and the [consent form](#approving-in-settings) lists it with the
  setting as its source. The plugin reaches it only once the operator
  approves it.
- The grant is exactly that host and port. A host name may resolve to a
  local-network address (RFC 1918, shared CGNAT space, IPv6 ULA) for that
  name only, so a LAN server works without a CIDR; another name that
  resolves to the same address gains nothing. An IP literal on the local
  network grants exactly that address. Loopback, link-local and metadata
  addresses still need an explicit CIDR.
- A changed value replaces the old destination: the new one waits for
  approval, and the old one stops working. Approving the form again drops
  destinations no instance names any more.
- Plain `http://` and raw TCP trust the network's DNS answer, so the form
  marks them as not encrypted. `https://` verifies the certificate.

The plugin sees what was granted in [`env.NETWORK`](abi.md#network-grant-envnetwork),
and a refused connection fails with the typed `network_not_granted`
error, which names the setting when its destination awaits approval.

### Workerd egress matching

Workerd egress is matched by the shared `EgressPolicy` and
`bridge/egress.js`:

- **Every hop.** The request URL's host and port must be on
  `capabilities.network.domains` (with `*.` prefix wildcards, or `*` for
  any public hostname; an entry without a port grants 80 and 443),
  including
  **redirect hops**, unless the operator granted undeclared public
  redirects. Matching uses **IDNA ToASCII** on both the request host and
  the allowlist patterns. Percent-encoded hosts and failed IDNA are
  **rejected** (fail closed). Unicode and Punycode forms of the same name
  match after normalization.
- **Address literals and special names.** A host that is an IP literal
  passes only when it is public or inside a granted CIDR, judged by range
  in every spelling (legacy `127.1`, hex and octal IPv4, bracketed and
  IPv4-mapped IPv6). `localhost` names need a grant covering `127.0.0.1`
  or `::1`, and `metadata.google.internal` one covering
  `169.254.169.254`; neither ever passes as an undeclared public redirect.
  A `connect()` host is first rewritten the way the URL parser rewrites a
  fetch host, and one with `%`, `@` or other URL syntax is refused, so
  the gate and the socket agree on which host it is. A label starting
  `xn--` must be valid Punycode for a non-ASCII label, checked by the
  bridge itself because URL parsers differ on it. The bridge and
  `EgressPolicy` are fuzzed against each other (`egress_bridge`).
- **Resolved addresses.** Permission is enforced against the resolved IP
  (public addresses plus explicit CIDRs): the host resolves each tunnel's
  host and checks every address before it dials. DNS rebinding from a
  public hostname to a private, loopback or metadata address is denied
  unless that CIDR is granted.
- **TLS.** HTTPS requests verify the server certificate against Mozilla's
  root list (`webpki-roots`), checked by the launcher's egress relay. The
  host's own trust store isn't consulted, so a guest sees the same roots on
  every platform.
- **TCP.** `connect()` reaches the egress worker's inbound CONNECT
  handler (`compatibilityFlags = ["experimental"]` plus
  `workerd serve --experimental`; workerd#6059). Fetch grants never imply
  TCP. Use the SDK's `connect()` (`@bookclerk/plugin-sdk/workerd`, or
  `bookclerk_plugin_sdk.tcp` in Python) rather than `cloudflare:sockets`
  directly: the pinned workerd can't start TLS on a relayed socket, so for
  `secureTransport: "starttls"` and `"on"` the SDK opens a framed tunnel
  and the launcher's egress relay starts TLS when the plugin calls
  `startTls()`. The relay checks the certificate for the dialed name
  against the same Mozilla roots as HTTPS, and a certificate that doesn't
  verify rejects `startTls()` with the reason. TLS targets must be a host
  name or IPv4 address, because the certificate is checked for a name: an
  IPv6 literal such as `[2001:db8::1]` is refused before dialing, while a
  host name that resolves only to IPv6 (AAAA) works as usual (see
  [The egress relay](../internals/workerd-bridge.md#the-egress-relay)).
  Call `startTls()` only after reading everything the server sent before
  its go-ahead: unread plaintext, or data the server sends before TLS is
  ready, fails the upgrade, since it could only be injected bytes. After
  the upgrade, reads end cleanly only when the server ends TLS with
  `close_notify`; a cut connection fails the read as possibly truncated. A
  spent plain socket's `close()` does nothing; close the secure one.
- **SDK `connect()` or `[sockets]`.** The SDK's `connect()` is a raw TCP
  stream inside the isolate, shaped like Workers `connect()`: the plugin
  speaks the protocol (SMTP, Postgres) and the relay only adds TLS. The
  `[sockets]` binding (see [Pushed sockets](#pushed-sockets)) is a
  host-brokered WebSocket or TLS stream that stays open while the plugin
  sleeps and pushes messages to it. Use `connect()` for request-and-reply
  protocols during one call, and `[sockets]` for long-lived feeds.
- **Redirect headers.** Cross-origin redirects drop `Authorization`
  (Fetch CORS non-wildcard request-header), plus `Cookie`, `Cookie2` and
  `Proxy-Authorization` as defense in depth.
- **Redirect methods.** Method and body follow Fetch HTTP-redirect fetch:
  301 and 302 convert **POST to GET** only; 303 converts non-GET/HEAD to
  GET; 307 and 308 keep the method and body. `AbortSignal` and other
  RequestInit metadata survive hops.
- **Manual redirects.** `fetch(url, { redirect: "manual" })` gets the 3xx
  back unfollowed, as on Cloudflare, so a plugin can vet each hop itself.
  The gate still checks the host of every request the plugin sends.
- **Python and outbound.** Workerd Python guests also need the Pyodide and
  CDN hosts (`cdn.jsdelivr.net`, `pypi.org`, `files.pythonhosted.org`) in
  the consent grant. Materializing uses the same set and doesn't widen
  beyond it.
  The Pyodide runtime itself needs no grant: the host ships a pinned copy
  beside `workerd` and the isolate loads it from disk (see
  [The Pyodide bundle](../contributing/packaging.md#the-pyodide-bundle)).

### Workerd limits

`[workerd].limits` takes optional `cpu_ms` and `subrequests`, **clamped by
the host**: the defaults are `30000` and `50` when unset or `0`, and the
hard caps are `120000` and `1000`.

- Local workerd **can't** Cap'n Proto-emit Cloudflare-style `cpuMs` and
  `subRequests`, so Bookclerk injects the clamped `subrequests` budget
  into `EGRESS_POLICY`.
- The egress bridge enforces it for each plugin `fetch()` and the
  redirects it follows, answering **429** when it is exceeded. The next
  `fetch()` starts at zero. Cloudflare counts every subrequest of an
  invocation together; Bookclerk
  [decided not to](compatibility.md#subrequests-count-per-fetch).
- `cpu_ms` is clamped and logged when the isolate starts, and nothing
  stops a plugin that goes over it. The operating system holds a plugin
  back instead: on Windows, and on Linux where the host may create a
  cgroup, its jail may use at most `[plugins.jail] cpu_rate_percent` of
  one CPU core, 80 by default. macOS has no such limit. See
  [Availability](../internals/guest-jail.md#availability).

### OAuth sign-in

`bindings.oauth = true` (with outbound network) is how storefronts
declare that they sign in through the browser. The **host** serves the
sign-in on the library's own origin and hands each browser request to the
guest's `loginRequest`; the guest binds no listener (see
[Browser sign-in](abi.md#browser-sign-in) and
[how the host contains it](../internals/guest-jail.md#browser-sign-in-oauth-and-similar)).
`oauth` adds no network right: the guest's jail is the same as without it.

### Pushed sockets

`[sockets]` (with outbound network) asks for the host-brokered WebSocket
binding described in [Pushed sockets](abi.md#pushed-sockets-sockets). It
grants no new reach: every socket URL must also pass the network rules
above (a `domains` entry for its host, or a `tcp` entry for its host and
port, plus the address-space rules), and the broker owns the handshake
headers, so a plugin can't use a socket to reach a host its grant doesn't
cover. A raw TLS stream (`tls://host:port`) needs a `tcp` entry for its
host and port; a `domains` entry doesn't cover it. The consent token is
`sockets`. It covers the one `[sockets]` binding, and names no hosts of its
own because the network grant already does.

### Inbound webhooks

`[[webhooks]]` asks the host to take requests from outside services on
the library's public address and keep them for the plugin (see
[Inbound webhooks](abi.md#inbound-webhooks-webhooks)). It grants no
network reach: the plugin only reads, or with `respond = true` answers,
requests the host already checked, for its own instance and rows. The
consent token is `webhook:<name>`, one for each row, so a version that adds
a public address has to ask for it. Each webhook with `respond = true` has a
second token, `webhook_respond:<name>`, because its answers speak for the
library to an outside service. Without it the host doesn't start the plugin
for that webhook.

### Values from the host

A plugin may ask to read two kinds of value from the computer it runs on.
It never gets an environment variable or a file handle: the host reads
the values itself and hands them over as read-only bindings.

```toml
[capabilities.host_env]
names = ["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_PROFILE"]
reason = "The AWS credential chain, when no keys are saved in Settings."

[capabilities.host_files]
paths = ["~/.aws"]
reason = "Shared AWS credentials and profiles."
```

- **`host_env`** lists 1 to 32 exact names (`[A-Z_][A-Z0-9_]*`, at most
  64 bytes, never starting with `BOOKCLERK_`). The host reads name `N`
  only from `BOOKCLERK_PLUGIN_<ID>__N`, where `<ID>` is the manifest `id`
  in upper case and two underscores follow it, so the operator sets each value explicitly for that
  plugin. `AWS_PROFILE` for the `s3` plugin comes from
  `BOOKCLERK_PLUGIN_S3__AWS_PROFILE`. Nothing outside that prefix reaches
  a plugin. The plugin reads the values as
  [`env.HOST_ENV`](abi.md#host-values-envhost_env-and-envhost_files), by
  the short name; a name whose variable is unset is absent.
- **`host_files`** lists 1 to 8 paths, written the same way on every
  operating system (at most 200 bytes; parts separated by `/`, none
  empty, `.` or `..`, and no backslash or colon in a part):

  | Form | Where it points |
  | --- | --- |
  | `~/<path>` | Under the home folder of the user the host runs as |
  | `xdg-config[/<path>]` | Per-user settings: `$XDG_CONFIG_HOME` on Linux, `~/Library/Application Support` on macOS, `%APPDATA%` on Windows |
  | `xdg-data[/<path>]` | Per-user data: `$XDG_DATA_HOME`, `~/Library/Application Support`, `%APPDATA%` |
  | `xdg-cache[/<path>]` | Per-user caches: `$XDG_CACHE_HOME`, `~/Library/Caches`, `%LOCALAPPDATA%` |
  | `xdg-documents`, `xdg-download`, `xdg-music` `[/<path>]` | The user's documents, downloads and music folders |
  | `/<path>` | An absolute path on Linux or macOS, such as a mounted drive (`/mnt/books/key`) |
  | `C:/<path>` (any drive letter) | An absolute path on Windows (`D:/Books/key`) |

  A path for another operating system is simply not read there. A file is
  read as itself. A folder contributes the regular UTF-8 files directly
  inside it, not its subfolders. The plugin reads the contents as
  [`env.HOST_FILES`](abi.md#host-values-envhost_env-and-envhost_files),
  keyed by the path as the manifest writes it (`~/.aws/credentials`).
- **Protected folders stay out of reach** on every operating system,
  whatever the operator approves:
  - system folders: on Linux and macOS `/bin`, `/sbin`, `/lib*`, `/usr`,
    `/boot`, `/etc`, `/root`, `/proc`, `/sys`, `/dev`, `/run`, `/var`,
    `/app`, `/efi`, `/System`, `/Library`, `/private` and `/cores`
    (except removable media under `/run/media` and the user data an
    immutable distribution keeps under `/var/home`, `/var/mnt` and
    `/var/media`); on Windows `Windows`, `Program Files`,
    `Program Files (x86)`, `ProgramData`, `System Volume Information`,
    `$Recycle.Bin` and `Recovery` on any drive;
  - other programs' keys in the home folder: `~/.ssh`, `~/.gnupg`,
    `~/.pki`, `~/.password-store`, `~/.local/share/keyrings` and
    `~/Library/Keychains`;
  - other programs' saved sign-ins there: `~/.kube`,
    `~/.docker/config.json`, `~/.netrc` (and `~/_netrc`),
    `~/.git-credentials`, `~/.config/git/credentials`, `~/.config/gh`,
    `~/.config/gcloud` (on Windows `~/AppData/Roaming/gcloud`) and
    `~/.azure`, but not `~/.aws`, which the S3 destination asks for;
  - browser profiles there: Firefox, Chrome, Chromium, Brave, Edge and
    Safari, where each operating system keeps them;
  - the same names under `xdg-config`, `xdg-data` and `xdg-cache`
    (`xdg-config/gh`, `xdg-data/keyrings`), wherever the user moved those
    folders;
  - Bookclerk's download scratch: `cache` in the files directory and the
    `output.in_progress` folder. Only host files are kept out of it: an
    output root may still hold it;
  - Bookclerk's own state in the files directory: `master.key`,
    `operator.token`, the database and its sidecars, `node-identity.json`,
    `config.toml`, `plugin-grants.json`, `plugin-databases`, `plugins`,
    `plugin-state`, the search index, `library-work`, `uploads`, `avatars`, `backups`,
    `stage-journal` and `logs`, and the configuration file, database,
    search index and log folder wherever the configuration actually keeps
    them.

  A manifest naming one is refused when it is checked or installed. The
  host checks again on every read, after following symlinks, so a link
  inside an approved folder that points at a protected one is skipped. It
  then opens the path it checked one folder at a time and follows no
  link, so a folder swapped between the check and the read is not read.
  The same list guards the local destination's output root, which also
  may not hold a protected folder (so it can't be `/`, a drive's root,
  the home folder or the files directory itself). It may be a folder in the
  files directory even where that is under a system folder, as the server
  package's `/var/lib/bookclerk` is, but not one of the state folders above.
- Both are **read-only**. There is no way for a manifest to ask for
  write access, and the host never writes these paths.
- Each table needs a one-line reason of at most 300 characters. The
  consent form shows every name with the variable it comes from, every
  path, and the reasons. The operator approves or clears each one. The
  consent tokens are `host_env:<NAME>` and `host_file:<path>`.
- The operator may **point a requested path elsewhere**: under each
  approved path the consent form has a "Read from" field for an absolute
  path on the host, and the desktop window adds "Choose file…" and
  "Choose folder…" buttons that open the system's own picker. The plugin
  still reads the value under the path its manifest wrote and never sees
  where it came from. A target inside a protected folder is refused when
  approved and skipped on every read. The field takes `/…` on Linux and
  macOS and `C:\…` or `C:/…` on Windows, with no `.` or `..` parts.
  Leaving the field empty reads the manifest's path.
- The host reads the values again each time it opens the plugin. A
  changed value (a rotated key in a granted file) reopens the plugin with
  the new one, and a revoked grant removes it.
- Values are registered for log redaction: every `HOST_ENV` value, and in
  a granted file the whole file, every `key = value` value, every other
  line that is not a section or a comment, and every JSON string, each
  when it is 16 characters or more.
- Limits: a value over 8 KiB, a file over 16 KiB, files past 32 KiB in
  total or past 64 entries are left out, and are never read. A folder
  with more than 1,024 entries is not read at all.

> [!NOTE]
> Values come from the computer that runs the plugin. A plugin deployed on
> several nodes reads each node's own variables and files, the way an
> instance role differs per machine.

### Covers and samples on other hosts

A storefront or metadata plugin names covers, pictures and audio samples
by address (`coverUrl`, `imageUrl`, `sampleUrl`). It doesn't fetch them:
the [media downloader](../server/integrations.md#cover-images-and-samples)
does, and that plugin may reach any public website. So the host holds each
address to the plugin that named it. Otherwise a plugin approved for one
store could send data to any host by putting it in an address.

An address is kept when it is a plain `https` URL (default port, a host
name rather than an IP address, no user name) and its host is one of:

- a host the plugin's own network grant reaches on port 443, through
  `domains` or `tcp`, including hosts the operator added;
- a host in `[capabilities.media_hosts]` that the operator approved.

```toml
[capabilities.media_hosts]
hosts = ["covers.openlibrary.org"]
reason = "Open Library serves its covers from this host."
```

- `hosts` lists 1 to 32 exact names or `*.` wildcards, never `*`. The
  plugin itself gains no reach to them.
- `reason` is one line of at most 300 characters. The consent form shows it
  with every host, and the operator approves or clears each one. The consent
  tokens are `media_host:<host>`.
- Any other address is dropped and the rest of the record is kept: the title
  has no cover from that plugin, or no sample. A person's picture is left out
  whole. The host logs a warning with the plugin and the refused hosts.
- A list added in an update waits for approval like any new request. Until
  then, new addresses on those hosts are dropped.
- The check covers the address the plugin names. The media downloader may
  still follow that host's own redirects to another public host.

### A graphics card

A native plugin that runs a model can ask to compute on the graphics card
of the node it runs on.

```toml
[capabilities.gpu]
reason = "Transcribes a book many times faster than the processor."
```

- `reason` is one line of at most 300 characters, shown on the consent
  form. The consent token is `gpu`, shown as "Compute on this computer's
  graphics card, which opens its driver to the plugin".
- Only a `runtime = "native"` plugin may ask; a `workerd` plugin with the
  table fails `plugin check`.
- The grant is optional by nature. A plugin gets no card on a node that has
  none and on a node whose operator [turned cards off](../server/plugins.md#graphics-cards).
  A plugin other than a verified first-party model plugin also gets none
  until the operator approves the token; a verified first-party model
  plugin needs no approval, and the node's switch holds for it all the
  same. A version installed from an archive file is not that package,
  whatever plugin it updates, and waits for approval. The plugin must work on the processor
  in each of those cases, and it finds out by trying: nothing in its
  environment promises a card.
- The plugin names no device. The host finds the card and opens only its
  driver's device files to the jail. Today that is NVIDIA's driver on
  Linux; other nodes give no card.
- With a card the guest's environment carries `XDG_CACHE_HOME` and
  `CUDA_CACHE_PATH` (`.cache` in its own data folder, for compiled
  shaders and kernels, which the host empties when the plugin is over its
  disk grant), `VK_LOADER_LAYERS_DISABLE=~implicit~` and, when
  the driver's Vulkan file is installed, `VK_DRIVER_FILES` naming it; the
  jail may read that one file wherever the driver put it. A
  plugin that uses Vulkan must still accept only a hardware adapter.
- CUDA needs one socket that only a guest with no socket folder of its own
  is given. A plugin that also has such a folder gets the devices without
  that socket, and can use Vulkan.

> [!WARNING]
> A plugin with this grant can call into the graphics driver, which is far
> more kernel code than a jailed plugin reaches otherwise. Approve it only
> for a plugin you would trust with that. What the jail opens is in
> [The guest jail](../internals/guest-jail.md#a-graphics-card-on-linux).

### Buckets

A [`[[buckets]]`](abi.md#buckets) row asks for object storage without
saying where. Its consent token is `bucket:<BINDING>`, shown as "Read and
write files in a folder of a storage destination". To approve it, the
operator picks:

- **a destination**: one of the library's storage destinations deployed
  on this node, such as the local folder or an S3 bucket;
- **a folder**: a path inside that destination, 1 to 511 bytes of parts
  separated by `/`, none empty, `.` or `..`, and no backslash or control
  character. A folder is required: a plugin never sees a whole
  destination, which also holds the library's books.

The plugin's keys are relative to that folder and can't leave it; the
host joins and checks every key before it calls the destination. Choose a
folder nothing else writes to. A destination that keeps files in a local
folder refuses a key whose path goes through a symlink or a Windows
junction inside its root, so a link planted there can't lead a plugin out
of its folder.

A storage plugin answers one storage call at a time, so it must never
wait on itself:

- an instance whose binding is mapped to itself does not get that binding;
- an approval whose mappings would lead from a storage plugin through
  others back to itself is refused with `409` and the error
  `bucket_cycle`, naming the destinations in the loop. Map one of them
  somewhere else.

A destination removed later answers
`unavailable` until the operator maps the binding again. The mapping is
part of the grant (`bucketTargets` in a `POST /api/plugins/{id}/consent`
grant, `{ "<BINDING>": { "destination", "prefix" } }`), so changing it
takes effect at once like any other grant change.

### Custom metrics

A [`[[metrics.datasets]]`](abi.md#metrics-datasets) row asks for the
grant `metrics:<BINDING>`, shown as "Send custom metrics to your
observability destinations", with the attributes the plugin labels them
with, for example "labelled by store, format". With it, the plugin's data
points become metrics in every observability destination that takes
metrics, the same ones that receive the host's own. The plugin can't
choose a destination or read anything back.

What it sends is what its blobs say, after the host's redaction. Read the
attribute names before approving: a plugin that labels its metrics with
titles or account ids sends those to the destinations too. Values in
blobs the manifest does not name are dropped, and an update that changes
the names asks for the grant again. An operator
who wants none of it can decline the grant, or turn custom metrics off for
the whole library with `metrics.datasets = false` (see
[Custom metrics](../server/observability.md#custom-metrics)).

### What a manifest can't ask for

> [!IMPORTANT]
> Unrestricted network access can't be expressed, and **the file system
> allowlist can't be widened from a manifest**. A manifest ships with the
> plugin it describes, so anything it can ask for, a hostile plugin can
> ask for too. Consent and review are the operator's controls.
> [Values from the host](#values-from-the-host) don't widen it either:
> the host reads them and the guest gets only their contents.

Guest file system access stays the install folder (read-only) plus the
host-managed `plugin-state/<PluginKey fs-id>/data` and
`plugin-state/<PluginKey fs-id>/tmp`.

Each of the two may hold as much as the disk grant allows (`diskMib`, 512
MiB by default). The host measures them before it starts a guest and
refuses to start one that is over. A plugin that keeps a cache on disk
should keep it in `$HOME/.cache` (`.cache` in the `data` folder): when
`data` is over the grant, the host first deletes that folder, and refuses
only if the rest is still over. So keep nothing there that the plugin
can't make again, and treat a file missing from it as a cache miss, since
another process of the same plugin may be starting.

Consent is keyed by `entrypoints`, the granted bindings (`[vars]`,
`[secrets]`, `[work_fs]`, `[oauth]`, `[sockets]`, `[[kv_namespaces]]`,
`[[databases]]`, `[[buckets]]`, `[[metrics.datasets]]`), every
[scope](#scopes-what-a-plugin-learns-and-sends) of its events and
`[bindings]`, every webhook
it receives (`webhook:<name>`) or answers (`webhook_respond:<name>`), every
`[[kv_namespaces]]` row (`kv:<BINDING>`), every notification type it raises
(`notify:<type>`), every `[triggers] crons` schedule (`cron:<schedule>`), every model task under
`[ai].calls` (`ai:<task>`), every host value (`host_env:<NAME>`,
`host_file:<path>`), and every media host (`media_host:<host>`). There is no separate method list.

### Scopes: what a plugin learns and sends

A plugin learns about the library through [events](abi.md#host-events). The
operator approves them as scopes, which group events into plain sentences.
The consent screen shows them under **What it learns and sends**.

A plugin can also look things up and change them, through
[`env.ACTIVITY`](abi.md#what-patrons-do-envactivity),
[`env.PATRONS`](abi.md#patrons-and-their-outside-accounts-envpatrons),
[`env.LIBRARY`](abi.md#what-the-library-has-envlibrary) and
[`env.DISCOVER`](abi.md#stores-and-recommendations-envdiscover). Its
[`[bindings]`](manifest.md#bindings-calls-into-the-library) rows ask for the same
scopes: `:read` covers an area's events and its lookups, `:write` its
changes. Neither includes the other.

| Scope | What the plugin learns | Events |
| --- | --- | --- |
| `library.books:read` | Which books are in the library, and when their details change | `edition_linked`, `edition_updated` |
| `library.downloads:read` | Which books are downloaded or uploaded, and when | `book_queued`, `book_download_started`, `book_acquired`, `book_acquire_failed`, `book_acquire_reset`, `ingest_batch_finished` |
| `library.holdings:read` | Which books are bought or shared, and when one is lost | `holding_added`, `holding_removed`, `holding_access_ended`, `holding_access_restored` |
| `library.fingerprints:read` | Which recordings the library has stored, by what they sound like, and the stores they came from | None: a lookup |
| `library.listings:read` | What the stores say about the books that store accounts here hold, without whose they are | None: a lookup |
| `activity.wishlist:read` | When the wishlist changes | `wishlist_added`, `wishlist_updated`, `wishlist_removed` |
| `activity.follows:read` | Which series and people are followed | `follow_added`, `follow_updated`, `follow_removed` |
| `activity.progress:read` | Which books are started, finished or shelved, and how far along they are | `progress_started`, `progress_updated`, `progress_finished`, `progress_synced`, `reading_status_changed` |
| `activity.ratings:read` | How books are rated | `rating_saved`, `rating_removed` |
| `activity.reviews:read` | Which books are reviewed, without the text | `review_saved`, `review_removed` |
| `patrons:read` | The names of all patrons | None: a lookup |
| `discover.search:read` | Books in the connected stores | None: a lookup |
| `discover.shelves:read` | What the library recommends to each patron | None: a lookup |
| `discover.matches:read` | How well any book goes with each patron's taste, whether they have it, and what it costs them | None: a lookup |
| `plugins.<event>:read` | An event other plugins send, from any plugin or, as `plugins.<event>@<plugin key>:read`, from one | That event |
| `plugins.<event>:write` | Nothing: the plugin sends this event, and other plugins can receive it | That event |

These let a plugin change something:

| Scope | What the plugin can do |
| --- | --- |
| `activity.wishlist:write` | Add and remove wishes for any patron |
| `activity.follows:write` | Follow and unfollow series and people for any patron |
| `activity.progress:write` | Change how far any patron is in a book, and which shelf it is on |
| `activity.ratings:write` | Rate books for any patron |
| `activity.reviews:write` | Write and remove reviews for any patron, which are never posted to a store |
| `library.downloads:write` | Ask for downloads of books that accounts here hold |
| `patrons:write` | Link patrons to their accounts elsewhere, once they confirm it or type a [link code](abi.md#link-codes-link_codes) they made |

> [!WARNING]
> "For any patron" means that the plugin decides who a change is for. Approve
> a `:write` scope only for a plugin you trust to know who is asking. It can
> do no more than that patron could, and each patron sees what plugins changed
> for them under **Settings → Devices and apps → Connected services**.

**Who it is about** is a scope of its own: `activity.wishlist.identity:read`
adds the patron to `activity.wishlist:read`. Every scope above but
`library.books`, `library.fingerprints`, `library.listings`, `patrons`,
`discover` and `:write` has one. Without it the host removes names
before the plugin gets the event or the entry it looked up (see
[Who an event is about](abi.md#who-an-event-is-about)). Turning down a scope
also turns down its identity.

> [!NOTE]
> In a small household, "a book was finished" can point to one person even
> without a name. That is why the consent screen marks every `activity` scope
> as sensitive. `discover.shelves` and `discover.matches` are marked too: they
> say what a patron likes.

**Required and optional.** A scope is optional unless the manifest says
otherwise:

- An optional scope can be turned down, and the plugin runs without it. The
  host remembers the answer and doesn't ask again on an upgrade.
- A required scope is ticked and locked, with the author's reason. The
  plugin can't be enabled without it. Turning one off later turns the plugin
  off, after a warning.
- When an upgrade adds a required scope, the version that is running stays
  until someone approves the new one.

A change takes effect at once, for events that are already waiting too. A
plugin that is running is restarted, so that nothing it holds from before
outlives the change.

An `.identity` scope covers the events whose rows asked for it, which are the
ones the consent screen lists. Another event of the same area still arrives
without names.

### Plugins that can message people

Notifications go through [notifier](abi.md#notifiers) plugins, so the
administrators' routing rules and each patron's preferences decide who
hears what. A plugin can still post to a chat service itself when its
network grant reaches one. So when a plugin that does not export
`notifier` asks for a known chat, push or mail service (Discord, Slack,
Telegram, PagerDuty, ntfy, a mail API, a browser push service), for any
public website (`*`), or for a TCP grant on an SMTP port (25, 465 or 587):

- `bookclerk-plugin check` warns about it;
- the consent summary adds "Can send messages outside Bookclerk", naming
  the hosts.

This is a flag for the operator, not a refusal: a storefront may have a
real reason to reach such a host. A plugin that wants to tell people
something should declare [notification types](manifest.md#notificationstypes-notifications-a-plugin-raises)
and raise them instead.

### Plugins that call models

A plugin that lists a task under [`[ai].calls`](manifest.md#ai-models)
asks for the grant `ai:<task>`, shown in the consent summary as a model
task. With it, the plugin may send its own inputs to any model of that
task that a plugin deployed on the same node serves, within a budget of
240 texts a minute and 30 seconds a run. It learns nothing about the model
plugin beyond the model's name and revision, and it never gains the model
plugin's network or file grants.

Remember what a model plugin can see: every text sent to it. The
first-party one runs with no network grant. Before approving a
third-party model plugin that asks for network access, treat it as a
service that receives your library's descriptions and your patrons'
search queries.

### Plugins that receive observability data

An [observability destination](abi.md#observability-destinations) asks
for one grant per signal it lists under
[`[observability].signals`](manifest.md#observability-observability-destinations):
`observability:logs`, `observability:traces`,
`observability:metrics`, `observability:tail` (every finished request,
job and plugin call with its log lines, for a
[tail consumer](abi.md#tail-batches)) and, for a local store only,
`observability:data_points` (plugins' custom metric points as written),
shown in the consent summary as observability signals. Without the grant
the host sends that signal nothing.

What it receives is the host's own logs, spans and metrics after
redaction (registered secrets and email addresses are always removed;
the destination's `reports` redaction also hides titles, paths and
account ids). Before approving a third-party destination, treat it as a
service that sees what your server is doing. The manifest rules keep a
destination to this one job, and a destination that binds a database
or a [bucket](#buckets) may have no network grant, so the plugin itself
can't send what it keeps anywhere. A bucket's files go wherever its
storage destination writes: map it to the local folder to keep them on
the machine, since an S3 or R2 destination sends them to that service.

## Consent before enable (and every spawn)

Third-party (and newly installed) plugins need an explicit permission
grant before **enable**, and again before **every external spawn**.
Privileged delivery also checks individual bindings: spawn `config`,
host-injected secrets, and the browser sign-in route (`oauth`).
`work_fs` says a native plugin keeps files in its own jail folders; the
host hands out no store for it, and a workerd plugin can't declare it.

### Approving in Settings

**Operator Settings** shows a branded consent dialog when enabling a
plugin that isn't covered yet. It changes the grant the plugin runs under
([where that is](#where-grants-are-stored)). The dialog starts from the manifest
baseline, and lets the operator **widen or narrow**:

- [scopes](#scopes-what-a-plugin-learns-and-sends) (only narrowed);
- domains, bindings and flags;
- the destinations network settings name ("Destinations from settings"),
  each with the setting it comes from and whether it may be on the local
  network;
- the network mode;
- the hosts that keep the plugin's own [User-Agent](#user-agent) (only
  narrowed: the operator approves or refuses the hosts the manifest
  lists and can't add others);
- workerd `cpuMs` and `subrequests`;
- the shared `diskMib` (capped by the host).

The daemon APIs behind it:

| Method | Path | Notes |
| --- | --- | --- |
| `GET` | `/api/plugins/{id}/consent` | Request surface, `covered`, optional `brand` / `limits`, and `setting_destinations` (one row per instance and network setting, with its `state`) |
| `POST` | `/api/plugins/{id}/consent` | `{ "approve": true, "grant"?: { … }, "setting_destinations"?: [{ "setting", "destination" }] }`; omit `grant` for the full request |

`covered` stays false while a setting destination is `pending`. A
destination left out of `setting_destinations` stays pending; one no
setting names any more is withdrawn.

A `grant` override's `bindings` may keep or drop the tokens the consent
request lists for manifest rows: `database:<NAME>`, `queue:<BINDING>`,
`queue_consumer:<queue>`, `cron:<schedule>`, `kv:<BINDING>`,
`webhook:<name>`, `webhook_respond:<name>`, `notify:<type>` and
`bucket:<BINDING>`. Each one must match a
token in the request exactly; one the manifest doesn't declare is
rejected. A dropped token isn't granted.

Its `scopes` list works the same way: the scopes to approve, out of the ones
the request asks for. Leaving out a required scope is refused with
`required_scope`, unless the body has `"turn_off": true`, which saves the
answer and turns the plugin off.

### Approving on the command line

`bookclerk plugins approve` approves what the plugin's current version
asks for, as accepting the consent dialog unchanged does, including every
destination the plugin's network settings name now, which it lists under
"Destinations from settings". `bookclerk plugins config set` says when a
value names a destination that needs approval.

```sh
bookclerk plugins approve echo          # interactive summary of network/bindings
bookclerk plugins approve echo --yes    # non-interactive
bookclerk plugins deploy echo
```

Turn down an optional [scope](#scopes-what-a-plugin-learns-and-sends) by
its name, once per scope:

```sh
bookclerk plugins approve echo --yes --refuse-scope library.downloads.identity:read
```

When the plugin already has a grant, a re-approval (for example to accept
an upgrade) keeps your earlier answers:

- destinations you denied stay denied, and the ones you added stay;
- network stays off if you turned it off for a version that asked for it;
- optional scopes you refused stay refused;
- your answer on undeclared public redirects and the own `User-Agent`
  hosts you refused stay as they were.

Everything new in this version is approved, and the structural
capabilities (entrypoints, events, jobs, bindings, flags) and budgets
are what the version declares. The command lists the destinations it
keeps. This applies to a host-local tree's grant and to an installed
version alike. A new installed version follows the version you approved
last. To approve the package's request as is instead, pass `--reset`:

```sh
bookclerk plugins approve echo --reset
```

### Platform guests

Platform guests (`sqlite`, `local`, `embedder`, `media_download`,
`metadata_files`) skip the consent screens and are enabled by default, **only when host-controlled provenance says they are
verified Bookclerk platform artifacts**. The manifest id being `sqlite` or
`local` isn't enough.

The host saves a covering grant on first spawn when their manifest stays
within the installer envelope:

- only the `config` and `work_fs` bindings, and
  [the graphics card](#a-graphics-card), which Bookclerk's own model
  plugins get without a question;
- no network, except for `media_download`, which may ask for
  [any public website](#network-rules) and nothing more: no TCP target,
  no address range and no `User-Agent` of its own.

Which plugin gets the network exception is fixed in the host's own table
of platform plugins, never read from a manifest. A third-party package
that reuses those ids gets no privilege. An operator can still narrow a
platform plugin's grant, and the host keeps what they removed removed.

### Where grants are stored

An installed plugin's grant is stored on its version row, so one approval
covers every node that runs that version. Approve it in **Settings**, with
`bookclerk plugins approve`, `plugins install --approve-capabilities`, or
`POST /api/config/plugins/{key}/versions/{version}/approve` (see
[Installing plugins](../server/plugins.md#installing-plugins)).

A host-local tree's grant is saved in
`$BOOKCLERK_FILES_DIR/plugin-grants.json`, keyed by provenance-qualified
PluginKey. Saving that file is how the operator approves those trees
(`bookclerk plugins approve` and `POST /api/plugins/{id}/consent` both do
it).

### A changed grant takes effect at once

`bookclerkd` watches `plugin-grants.json` (and saves from the same process
notify it immediately). It **proactively** fences any live session whose
saved `grant_revision` no longer matches. Fencing a session means:

- the vat is told to stop, on a signal apart from its work queue, so calls
  already queued never delay it;
- the jailed `bookclerk-workerd` child is killed;
- the native guest and the mediated TCP proxy drop;
- EVENTS and granted database channels go with the vat.

This does **not** wait for the next plugin RPC.

Malformed grant files keep the last-known-good authority and are retried
on later ticks. The watcher doesn't advance its fingerprint until a grant
file loads successfully.

### Revisions

| Revision | Digest of |
| --- | --- |
| `grant_revision` | **Saved** operator consent |
| `authority_revision` | **Effective** runtime authority: manifest ∩ grant ∩ host policy, plus host-controlled overlays (such as a configured PostgreSQL TCP URL) and clamped resource budgets |
| `configuration_revision` | The installed `plugin.toml` hash |

The watcher never compares one digest type against another. Host-config
overlay changes fence and restart through `configuration_revision` on the
executor identity.

### What the operator may change

Structural capabilities come from the manifest. The operator may
**narrow** them, but can't invent entrypoints, producers or host bindings.

Network destinations can be extended by the operator:

- Operators may add fetch hosts, TCP `host:ports` and CIDRs beyond the
  manifest.
- Operators **may deny** individual fetch hosts, TCP grants or CIDRs, so a
  later package upgrade of the same PluginKey doesn't quietly restore
  them.
- A package upgrade can't widen the network on its own either: see
  [Upgrades](#upgrades).

Host hard caps still apply:

- `WorkerdLimits` maximums;
- disk and memory at most 4096 MiB;
- a CPU rate up to `logical_cpus × 100` one-core percent;
- 62 extra processes, 64 PIDs in all;
- known bindings only.

Workerd plugins use isolate `cpuMs` instead of a per-plugin
`cpuRatePercent`. Jail CPU for workerd follows the host default or the
`[plugins.jail]` per-jail ceiling (default 80). Process headroom for
workerd is managed by the host (an overhead of 2 plus a default extra 2).

> [!WARNING]
> Bookclerk does **not** guarantee plugin behavior if overrides remove
> capabilities the guest needs.

### One egress policy for both runtimes

Domain allowlists and TCP grants are enforced for **both** workerd and
native-behind-workerd guests, through one canonical `EgressPolicy`:
workerd `EGRESS_POLICY` and `BOOKCLERK_WORKERD_GRANT_POLICY`, and the
native CONNECT mux on the inherited `fd:` or `handle:` link.

- Direct-native diagnostic transport is test-only, and still uses the OS
  jail mapping.
- Redirect hops stay on the fetch allowlist unless the operator grants
  undeclared public redirects. The address-space policy still applies.

### Upgrades

On an upgrade of the **same PluginKey**:

- operator-added network destinations and operator **denials** (fetch
  hosts, TCP grants and CIDRs) survive;
- new structural capabilities and new scopes stay pending until the operator
  consents, and an optional scope the operator refused stays refused;
- a version that needs a scope nobody approved isn't started, and the
  version already running stays;
- a **wider network** stays pending too: a fetch host the old grant didn't
  approve (including `*`, any public website), a new TCP host or port, a
  new CIDR, or undeclared public redirects. The plugin keeps running with
  the network the operator approved, and the new destinations are left out
  of its egress policy until the operator approves them. Narrowing needs
  no consent.

`grant_covers` is identity-only, so the previous approval stays usable
meanwhile. What is pending is shown the same way everywhere:

- `bookclerk plugins info <id>` (`pending_structural`) and
  `bookclerk plugins approve <id>`, which prints it before the full request
  and then approves it, keeping your earlier denials
  ([Approving on the command line](#approving-on-the-command-line));
- the consent dialog in **Settings**, which lists it under **New in this
  version** with the new destinations ticked (untick one to deny it);
- `GET /api/plugins/{id}/consent`, as `pending` (the same lines, plus the
  new fetch hosts, TCP grants, CIDRs and redirect flag), with `covered`
  false until it is empty.

A destination the operator leaves unticked is recorded as a denial, so it
is answered and no longer pending. Owner plugins on a library host follow
the same rule through [host consent](../server/branches.md#consent-rules).

A different provenance, even with the same manifest alias, doesn't
inherit grants.

> [!NOTE]
> **Deferred:** a content hash bound to the grant, so a different binary
> under the same id can't keep an old grant forever. The end goal, once
> install and upgrade exist: on upgrade, refresh the registered hash without asking again when
> capabilities didn't widen, and ask again only when the capability scope
> grows. Don't expect spawn-time hash checks in this release.

## Global confinement settings

These are in **Settings → Address and safety**, or `config.toml`:

| Key | Purpose |
| --- | --- |
| `plugins.isolation` | `required` / `best-effort` / `off` |
| `media.isolation` | The same tiers for the media worker |
| `plugins.jail.memory_mib` | Optional spec memory ceiling |
| `plugins.jail.cpu_rate_percent` | Per-jail CPU ceiling, as an integer percent of one core (default **80**; 100 = 1.00 core; the UI edits cores to two decimals; max = cores × 100; the OS shares if oversubscribed) |
| `plugins.jail.extra_processes` | Ceiling on extra processes and threads beyond the launcher overhead (default **2**; spec `active_processes` = overhead + extra) |

## Next steps

- [plugin.toml](manifest.md): where these sections go.
- [Managing plugins](../server/plugins.md): how operators install and
  approve plugins.
- [The guest jail](../internals/guest-jail.md): how the jail enforces
  this.
