# bookclerk-workerd bridge transport

Maintainer reference for the private wire between the `bookclerk-workerd`
launcher and the isolate it hosts. Authors never see any of this: they write
`BookclerkEntrypoint` / `*Entrypoint` classes against
`@bookclerk/plugin-sdk/workerd` (or the Python mirror) and the trusted
adapter isolate maps the wire onto them. See [`plugins.md`](../plugins/README.md) for
the author model and the [Workers RPC ADR](../adr/plugin-workers-rpc-workerd.md)
for the decision record.

```mermaid
flowchart TB
  Host["host"] -- "stdio Cap'n Proto<br/>(plugin.capnp)" --> Jail["bookclerk-jail"]
  Jail --> Launcher["bookclerk-workerd"]
  Launcher -- "loopback HTTP,<br/>Bearer BRIDGE_TOKEN" --> Bridge["bridge.js"]
  Bridge -- "Workers RPC" --> Adapter["adapter isolate"]
  Adapter -- "Workers RPC" --> Author["author classes"]
  Adapter -- "GRANTED service binding:<br/>granted channel" --> Launcher
```

For `runtime = "native"` the host also starts a **sibling** `bookclerk-jail`
around the backend. The launcher does not spawn, resolve, or exec that
binary (`BOOKCLERK_NATIVE_BACKEND` is gone). The host creates the links
and inherits them into both children. Unix RPC is one socketpair. Windows
RPC is two unidirectional pipes (synchronous guest ends, overlapped
gateway ends) so a blocking stdin read cannot lock stdout.

| Link | Gateway env | Guest |
| --- | --- | --- |
| RPC (Cap'n Proto) | Unix `BOOKCLERK_GATEWAY_GUEST_RPC=fd:3`. Windows `BOOKCLERK_GATEWAY_GUEST_RPC=handle:<read>` and `BOOKCLERK_GATEWAY_GUEST_RPC_WRITE=handle:<write>` | stdin + stdout |
| CONNECT mux | Production: served by the unsandboxed host (no gateway env). Unjailed conformance may set Unix `BOOKCLERK_GATEWAY_PROXY=fd:4` or Windows `BOOKCLERK_GATEWAY_PROXY=handle:<read>` plus `BOOKCLERK_GATEWAY_PROXY_WRITE=handle:<write>` | Unix `BOOKCLERK_SOCKET_PROXY=fd:3`. Windows `BOOKCLERK_SOCKET_PROXY=handle:<read>` and `BOOKCLERK_SOCKET_PROXY_WRITE=handle:<write>` |

With `BOOKCLERK_SOCKET_BROKER=1` the front door starts as the plugin's
socket broker instead: no isolate and no guest, just the plugin ABI's
`Sockets` served on stdio, with the host's `SocketHandler` on the same
connection, under the same effective egress policy (see
[Pushed sockets](../plugins/abi.md#pushed-sockets-sockets)). A manifest
without `[sockets]` refuses broker mode. The host starts it through the
ordinary spawn path, as the front door alone with no native sibling,
whatever the plugin's runtime, and only under a grant with the `sockets`
token (`bookclerk_plugin_host::SocketBroker`).

`BOOKCLERK_WORKERD_STATE_DIR` is the host-owned `session-<nonce>/` directory
(also the gateway `TMPDIR`). The guest `TMPDIR` is its own scratch, so it
cannot read gateway state. See [guest-jail.md](guest-jail.md) and
the [Workers RPC ADR](../adr/plugin-workers-rpc-workerd.md).

An isolate without a native sibling has no host session directory. Its
launcher creates a fresh `w<plugin hash><nonce>/` state directory under the
guest's own `TMPDIR` and removes it when it returns. The host stops a
session, for example when a plugin goes to sleep, by killing the launcher,
so that cleanup does not always run. Each launcher therefore holds an
exclusive lock on `.owner.lock` inside its directory for as long as it
lives, and before allocating a new one it removes this plugin's sibling
directories whose lock it can take, plus any older than two minutes that
never got a lock. Links are never followed.

Killing the launcher must also end its `workerd` child. On Linux and macOS
the jail's session cgroup or process group does that. On Windows the
launcher puts each `workerd.exe` in its own kill-on-close Job (nested in
the jail's Job when there is one) and never closes it, so the kernel ends
`workerd.exe` whenever the launcher process ends, including an unjailed
launcher killed with `TerminateProcess`. The launcher also clears
`HANDLE_FLAG_INHERIT` on its standard handles and on every inherited link
it adopts, the Windows counterpart of `FD_CLOEXEC`, so `workerd.exe` holds
none of the host's pipes and cannot keep them open after the launcher exits.

## The bridge socket

The bridge listens on a socket that only the launcher dials:

- **Unix:** the launcher binds a Unix socket (an abstract name on Linux, a
  short relative path in the session directory on macOS) and hands the
  listener to workerd with `--socket-fd=rpc=<fd>`. Neither process needs an
  IP socket, so the jail is `NetPolicy::LocalIpc` (see
  [the egress relay](#the-egress-relay)).
- **Windows:** workerd has no `--socket-fd`, so it binds `127.0.0.1:0`
  itself and reports the port with `--control-fd=1`, one JSON line on its
  stdout: `{"event":"listen","socket":"rpc","port":53117}`. Isolates write
  `console.*` output to the same stdout, so the generated config turns on
  structured logging, and `bookclerk_workerd::control::listen_port` accepts
  only an object with exactly the three control keys. The `workerd_control`
  fuzz target checks that no log line reads as a control message.

## The egress relay

workerd never opens an IP socket. Its generated config has no `network`
service: the egress worker's only way out is an `external` service with
`http = (style = proxy)` that points at the launcher's egress relay, a
Unix socket on Linux and macOS and a loopback port on Windows. workerd
sends each `fetch()` there as an absolute-form request
(`GET https://host/path`) and each `connect()` as `CONNECT host:port`.

The relay (`bookclerk_workerd::egress_relay`) turns every request into a
tunnel on the host link (`BOOKCLERK_WORKERD_EGRESS`, an inherited `fd:3` on
Unix and two `handle:` pipe halves on Windows). The unsandboxed host checks
the destination against the grant (`EgressPolicy::allows_isolate_tunnel`:
fetch hosts on any port, TCP grants on their ports, consented redirects),
resolves it, checks every address, and dials. For `fetch()` the relay then
rewrites the head to origin form, sets `host` and `connection: close`,
drops proxy and hop-by-hop headers, and adds TLS for `https` (Mozilla's
roots, the hosts' rustls provider). TLS and HTTP stay inside the jail; the
host only parses the `CONNECT` line, as it does for native guests.

On Linux both launcher sockets, the relay and the granted-capability one,
have abstract names. Those are random, but `/proc/net/unix` shows them to
every user on the machine, and an abstract socket has no permissions. So on
Linux and macOS the launcher asks the kernel which process dialed
(`bookclerk_workerd::workerd_peer`) and drops every connection that did not
come from the workerd it started, with a warning for the first one.

### STARTTLS through the relay

The pinned workerd can't upgrade a socket it relays through the egress
worker, so the SDKs' `connect()` asks the relay to do it. A socket opened
with `secureTransport: "starttls"` or `"on"` dials its host with the suffix
`.starttls.bookclerk.invalid` appended. The egress gate strips the suffix,
checks the real host against the `tcp` grant (an IPv6 literal is refused,
since TLS checks the certificate for a name; refusals name the real host),
and dials with the suffix kept; the relay strips it again and
opens the host tunnel to the real host, so the host checks and resolves
the same name as for a plain socket. A `CONNECT` whose host carries the
suffix with no name before it (empty, or ending in a dot) is refused as
a malformed request.

From then on every byte between the plugin and the relay is a frame: a
kind byte, a big-endian 16-bit payload length, then the payload
(`bookclerk_workerd::egress_starttls`).

| Kind | From | Payload | Meaning |
| --- | --- | --- | --- |
| 0 | either | 1 to 16,384 bytes | Plaintext for the other side |
| 1 | plugin | empty | Start TLS now |
| 1 | relay | empty | TLS is ready |
| 2 | relay | UTF-8, up to 512 bytes | The handshake failed, and why |
| 3 | relay | empty | The server ended TLS with `close_notify` |

On a start frame the relay runs a rustls client handshake over the host
tunnel with SNI set to the real host and Mozilla's roots, then answers
ready or failed. A tunnel upgrades at most once; a second start frame or a
malformed frame ends it, and so does workerd's side ending inside a frame.
When the session ends the relay sends TLS `close_notify`. When the server
ends it with `close_notify`, the relay sends the TLS-closed frame before
closing workerd's side; when the server just drops the connection, rustls
reports it as an error and no such frame is sent. After TLS ready, the SDKs
treat only the TLS-closed frame as the end of the stream: a tunnel that
ends without it fails the read, since an attacker who cuts the connection
could otherwise pass off a truncated reply as complete. The
`egress_starttls_frames` fuzz target checks the decoder against an
independent reading of the layout.

The two directions of a tunnel, plain or framed, run independently: each
reads one bounded chunk, writes it to the other side and only then reads
again. A peer that stops reading stalls only the direction writing to it,
so a plugin that is not reading can still send, and memory stays at one
buffer per direction. The start frame is a barrier: the plugin-to-server
direction stops at it (later frames wait in the decoder for the TLS
session), the server-to-plugin direction finishes the data frame it is
writing and stops, and only then does the handshake run. A workerd side
that does not take that last frame within 30 seconds fails the upgrade.
Ending the host tunnel, as revoking a grant does, ends both directions.

The SDKs keep the TLS boundary on their side too. Reads are pulled, so the
SDK reads the tunnel only when the plugin reads or an upgrade waits for
the relay's answer. Once the plugin asks for TLS, plaintext it has not
read, or a data frame that arrives before TLS ready, fails the upgrade and
closes the tunnel: a well-behaved server sends nothing between its
go-ahead and the handshake, so those bytes could only be injected. The
secure socket reads and writes only after TLS is ready. In Python, where
reads hold a lock on the tunnel, `start_tls()` refuses while a read is still
waiting for the server (the socket stays plain), because the server waits
for the handshake and neither could finish. The TypeScript and
Python test suites drive this state machine with random relay answers
against an oracle.

Server bytes that arrive together with the tunnel's `200` (a server that
speaks first, as SMTP does) reach the plugin on plain and framed tunnels
alike.

The host link carries no TCP half-close. When a plugin closes its socket's
writer and keeps reading (`allowHalfOpen`), the relay keeps the tunnel open
and relays the reply until the server ends it, so the server never sees the
half-close.

With the grant's network denied, the host passes no link and the egress
worker's `globalOutbound` is `blocked`.

The launcher forwards workerd's stdout and stderr to its own log line by
line. It keeps at most 16 KiB of each line and drops the rest, so isolate
output cannot make it buffer or log an unbounded line.

> [!NOTE]
> The launcher used to reserve a port on Windows, release it and pass it to
> workerd. Another process could take the port in between, and because
> workerd runs in a different AppContainer the bind then failed with
> `WSAEACCES` (10013) instead of "address in use" (issue #781). If workerd
> exits before it reports a port, the launcher fails at once with workerd's
> log rather than waiting out the readiness timeout.

The launcher is a `PluginWorker` toward the host. Every host call is turned
into exactly one HTTP request to the isolate; the isolate keeps no cross-request
state except database-adapter sessions (below). Three route families exist:

| Family | Routes | Encoding |
| --- | --- | --- |
| Control plane | `GET /health`, `POST /describe`, `POST /open`, `POST /shutdown` | JSON handshake (bridge JSON: camelCase projection of the typed structs, `Data` as base64) |
| Data plane | `POST /invoke` | Cap'n Proto bytes — one route for **every** entrypoint method and for `PluginWorker.databaseMigrations` |
| Streams | `GET /destination/get`, `PUT /destination/put`, `GET /source/open` | HTTP bodies (the object bytes never enter a Cap'n message) |

The control plane is a policy handshake, not a plugin method: `open` mints
grant tokens and asks the isolate which entrypoint families the covering
grant lets it export; the isolate does not retain the `Bindings`. That is
why `PluginWorker.open` / `describe` / `shutdown` stay JSON while everything
that *is* an ABI method call travels as Cap'n bytes on `/invoke`.

The launcher talks to the bridge with its own small HTTP/1.1 client on
`127.0.0.1:<port>` (`BridgeHttp`), for the `/health` check as for every other
route. It never reads proxy environment variables (`ALL_PROXY`,
`HTTPS_PROXY`, `HTTP_PROXY`), so `Bearer <BRIDGE_TOKEN>` cannot reach a proxy
the launcher inherited. Its other requests, such as the `workerd` download,
keep the usual proxy handling.

## `POST /invoke`

One ABI method call. Same framing as `/db/execute` on the granted channel:
an **unpacked, single-segment** Cap'n Proto message (`capnp::serialize::write_message`
in Rust; `encodeMessage` from the generated `generated-wire.ts` codecs in the
isolate; `_wire.py` in Python).

Request headers:

| Header | Value |
| --- | --- |
| `Authorization` | `Bearer <BRIDGE_TOKEN>` |
| `Content-Type` | `application/x-capnp` |
| `X-Bookclerk-Interface` | Cap'n interface name: `ContentSource`, `Destination`, `RemoteLibrary`, `EventConsumer`, `JobRunner`, `PluginCli`, `Oidc`, `MetadataProvider`, `MediaDownloader`, `MetadataFiles`, `Notifier`, `AiModels`, `Database`, `AdapterDatabaseSession`, `PluginWorker` |
| `X-Bookclerk-Method` | Method name as declared in `plugin.capnp` (`login`, `event`, `job`, `openSession`, `databaseMigrations`, …) |
| `X-Bookclerk-Context` | Bridge JSON `BridgeContext` (`invocation`, `config`, `secrets`, `eventsToken`, `notifyToken`, `aiToken`, `databases` = `{ <BINDING>: <grant token> }`; `jobId` on `JobRunner.job`) — present for every entrypoint call, absent for `PluginWorker.*`. The adapter isolate exchanges the tokens for the author's `EVENTS` / `NOTIFY` / `AI` / `env.<BINDING>` bindings; authors never see them |
| `X-Bookclerk-Caps` | JSON array of capability descriptors for the request message's capability table (only when the `$Params` struct carries interface-typed fields) |
| `X-Bookclerk-Target` | Isolate-side object id for calls on a capability the isolate returned earlier (`AdapterDatabaseSession.*`) |

Request body: the `<Interface>.<method>$Params` struct as the message root
(the `plugin.layout.json` struct named `"<Interface>.<method>$Params"`; the
generated codecs are `<Interface><Method>ParamsCodec`).

Response:

| Status | Meaning |
| --- | --- |
| `200` | Body is the `<Interface>.<method>$Results` struct (`Content-Type: application/x-capnp`). ABI failures ride **inside** the reply union (`result.err`), exactly as over Cap'n RPC. `X-Bookclerk-Caps` lists descriptors for capabilities the reply carries. |
| `400` | Malformed message, unknown interface/method, missing context, bad capability table. JSON `{ "error": { "code", "message" } }` |
| `401` | Bearer mismatch |
| `404` | Entrypoint not exported by this isolate (`{ "error": { "code": "unsupported", … } }`) |
| `500` | Adapter binding missing / isolate failure (JSON error) |

Non-200 replies are transport failures, never a plugin's own `err`. The
launcher's hook (`crates/bookclerk-workerd/src/invoke.rs`) raises them as Cap'n
RPC errors whose text is `<code>: <message>` (`404` / `unsupported` as
`Unimplemented`, everything else as `Failed`), so the typed clients surface
them exactly like a broken Cap'n connection: `PluginError::unavailable` with
the bridge's wire code and message in the text. Request and reply bodies are
capped at `MAX_INVOKE_BODY_BYTES` (2 × `maxScalarBytes`, the isolate codec's
traversal budget); the launcher always emits a single segment (it re-copies
the params when the heap builder spilled) and rejects multi-segment replies.

### Capability descriptors (`X-Bookclerk-Caps`)

Unpacked Cap'n messages have no capability table of their own, so interface
pointers are written as capability indexes and the table travels beside the
message as JSON. Entry `i` describes capability index `i`:

```jsonc
[
  { "kind": "source",       "token": "<grant>" },   // Source          → granted GET  /open
  { "kind": "destination",  "token": "<grant>" },   // Destination     → granted PUT  /put
  { "kind": "progress",     "token": "<grant>" },   // ProgressSink    → granted POST /progress
  { "kind": "cancellation", "token": "<grant>" },   // Cancellation    → granted GET  /cancel (long poll)
  { "kind": "eventPublisher", "token": "<grant>" }, // EventPublisher  → granted POST /events/publish
  { "kind": "guestDatabase", "token": "<grant>", "binding": "DB" }, // GuestDatabase → granted POST /db/execute
  { "kind": "adapterSession", "id": "<isolate object id>" },        // reply cap: AdapterDatabaseSession
  { "kind": "fetchStream", "id": "<isolate stream id>" }            // reply cap: ByteSource from GET /fetch/stream
]
```

Host-served kinds carry a **grant token** the isolate presents on the granted
channel; the launcher mints them per call and revokes them when the call
returns (`RevokeGrant`). Two kinds are isolate-served. The first is
`adapterSession`: `Database.openSession` replies with `AdapterSessionReply.ok` pointing at an
isolate object; later `AdapterDatabaseSession.*` calls name it in
`X-Bookclerk-Target`. `close` (or the owning `open` being dropped) releases it.

The second is `fetchStream`, a `ByteSource` the isolate
keeps until the host reads it: a storefront's fetched file
(`FetchedStream.body`), or an isolate database adapter's
`executeStreamed` frames when they pass one scalar or are made on the
host's read. The launcher opens `GET /fetch/stream?id=` on the first pull
and streams the body as the host pulls; dropping the `ByteSource` unread
sends `DELETE /fetch/stream?id=`, and dropping it mid-read closes the
connection, which cancels the body in the isolate. Frames of a batch that
already committed are pinned: neither registry drops them to make room, so
the host is never told a committed write failed.

`fetchStream` is the only stream capability on this transport, and only
in a reply: `Destination.get`,
`Destination.put`, and `Source.open` use the dedicated body routes, and
`JobController.input` / `output` and the `MediaDownloader.downloadMedia` `sink`
reach the launcher through the granted `GET /open` / `PUT /put` routes.

### Method table

| Interface | Methods on `/invoke` | Author class |
| --- | --- | --- |
| `PluginWorker` | `databaseMigrations` | default export `databaseMigrations(binding)` |
| `ContentSource` | all 13 | `Storefront extends StorefrontEntrypoint` |
| `Destination` | `head`, `list`, `copy`, `delete`, `commit`, `abortStage` (`get` / `put` are stream routes) | `Storage extends StorageEntrypoint` |
| `RemoteLibrary` | all 7 | `RemoteLibrary extends RemoteLibraryEntrypoint` |
| `EventConsumer` | `event` — **one call per batch** | default export `event(batch)` |
| `JobRunner` | `job` — `JobController` caps are grant tokens | default export `job(job)` |
| `PluginCli` | `describe`, `invoke` | `Cli extends CliEntrypoint` |
| `Oidc` | `clients`, `authenticateUser` | `Oidc extends OidcEntrypoint` |
| `MetadataProvider` | `health`, `lookup`, `search`, `chapters` | `Metadata extends MetadataEntrypoint` |
| `MediaDownloader` | `health`, `downloadMedia` — the `sink` is a `destination` grant token | `MediaDownload extends MediaDownloadEntrypoint` |
| `MetadataFiles` | `health`, `parse`, `render` | `MetadataFiles extends MetadataFilesEntrypoint` |
| `Notifier` | `health`, `send`, `validateDestination`, `checkDeliverability` | `Notifier extends NotifierEntrypoint` |
| `AiModels` | `health`, `models`, `run` | `Ai extends AiEntrypoint` |
| `Database` | `openSession` | `DatabaseAdapter extends DatabaseAdapterEntrypoint` |
| `AdapterDatabaseSession` | all 10 (`X-Bookclerk-Target`) | the `AdapterDatabaseSession` object `openSession` returned |

Native-behind-workerd guests never touch `/invoke`: the launcher forwards
their entrypoint families as typed Cap'n Proto over the inherited RPC link
(`Backend::Native`), and only the control plane reaches the isolate. CONNECT
authorization is unchanged (`socket_proxy::handle_client` on mux-accepted
streams).

## Granted channel (isolate → launcher)

`GRANTED` is a service binding on the adapter isolate; every request carries
`Authorization: Bearer <grant token>` and the launcher fails closed on
unknown, expired, or revoked tokens.

| Route | Grant flag | Purpose |
| --- | --- | --- |
| `GET /open?key=` | `allow_open` | `JobController.input.open` (streamed body) |
| `PUT /put?key=` | `allow_put` | `JobController.output.put` and the `downloadMedia` sink (streamed body; several puts on one grant may stream at once) |
| `POST /progress` | `allow_progress` | `JobController.progress.report` |
| `GET /cancel` | `cancel` present | Long poll: `200 {"cancelled":true}` once the host cancellation fires, `204` after the poll window so the isolate re-arms; the adapter turns it into `job.signal` |
| `POST /db/execute` | `allow_database` | Typed SQL on the granted `GuestDatabase` (Cap'n bytes). The launcher checks the guest grammar and the grant's SQL policy, desugars the statements as the host session does and stamps the canonical `requestHash` over that form, so the session's own check reproduces it (a retry token may carry that hash or the hash of the request as the guest sent it). A request past the grant's `maxRequestBytes` is `413` whose body is the canonical `limit_exceeded` message (`limit exceeded: maxRequestBytes is <cap>; used <n>`), which the SDKs parse back into `err.limit` |
| `POST /db/execute-streamed` | `allow_database` | `GuestDatabase.executeStreamed`: the same request bytes as `/db/execute`, answered as consecutive Cap'n `ExecuteStreamFrame`s in a chunked response, each frame sent once the launcher's relay has checked it (a stream that breaks ends with one `err` frame), so a read reaches the guest as the adapter produces it and a guest that stops reading slows the adapter. The pre-dispatch checks answer with HTTP statuses like `/db/execute` (an unknown, expired or database-less grant, a chunked request body, a request past `maxRequestBytes` as `413` with the canonical `limit_exceeded` message); once a decoded request is dispatched every outcome is a frame sequence: a SQL authorization failure, a session that does not stream (`unsupported`) or a session error is one `err` frame. A body that does not decode as an `ExecuteRequest` closes the exchange without a reply, as on `/db/execute`; the SDKs report it as a transport failure |
| `GET /db/limits` | `allow_database` | `GuestDatabase.limits`: the session's `DbCapabilities` as a Cap'n `DbCapabilitiesReply` (`401` when the grant has no database, `500` when the reply cannot be encoded) |
| `POST /events/publish` | `events` present | `env.EVENTS.publish` |
| `POST /notify/raise` | `notify` present (a notify-only token minted at `open` when a `[[notifications.types]]` row is granted) | `env.NOTIFY.raise`: a JSON `NotifyRaiseParams` of at most 128 KiB. The launcher applies the ABI raise checks, then the host's `NotificationRaiser` checks the type against the manifest and the patron against the account scope; it answers `{"notificationId": …}` or the typed `PluginError`. The `notify_raise` fuzz target covers the body |
| `POST /notify/report` | `notify` present (also minted for a notifier that declares `delivery_reports`) | `env.NOTIFY.report`: a JSON `NotifyReportParams` of at most 256 KiB. The launcher applies the ABI report checks, then the host's `NotificationRaiser` checks the kinds against the manifest and looks for the messages among the instance's own; it answers `{"recorded": …, "ignored": …, "unmatched": […]}` or the typed error |
| `POST /ai/run` | `ai` present (an ai-only token minted at `open` when `[ai].calls` is granted) | `env.AI.run`: a JSON `AiRunParams` of at most 2 MiB (`413` past it). The launcher applies the ABI run checks, then the host's `GrantedAi` checks the task grant, the budget and the deadline and hands the run to the node's model router; it answers the JSON `AiRunOk` (vectors as base64) or the typed error |
| `POST /sockets/<op>` | `sockets` present (a sockets-only token minted at `open` when `[sockets]` is granted) | `env.SOCKETS`: `connect`, `send`, `close`, `attachment`, `heartbeat` and `list`, each a JSON object of that operation's fields with frames and attachments in base64. The launcher applies the ABI socket checks before calling the host's `Sockets` (a refused call answers the typed `PluginError` with its status, another operation `404`, a body past one base64 frame plus 64 KiB `413`) and answers the `SocketInfo`, `{"sockets": [...]}` or `{}`. The parser is the `socket_route` fuzz target |
| `POST /origin/fetch` | `origin` present (an origin-only token minted at `open` for a plugin exporting `ingress` when the host grants `ORIGIN`) | `env.ORIGIN.fetch`: the body is a framed head (a 4-byte big-endian length, then the `OriginRequest` as JSON) followed by the request body, which streams on to the library. The launcher checks the head before the library sees it (a refused head, an oversized frame or a body that ends inside the head answers the typed `PluginError`) and answers `200` with a framed response head (status and header fields as JSON) followed by the response body, chunked; a response body that breaks off drops the connection so the isolate never sees a clean end. The frame and head checks are the `origin_request` fuzz target; the HTTP framing around them is `granted_http` |
| `POST /webhooks/<op>` | `webhooks` present (a webhooks-only token minted at `open` when `[[webhooks]]` is granted) | `env.WEBHOOKS`: `url`, `pull` and `ack`, each a JSON object of that operation's fields. The launcher applies the ABI webhook checks (names, batch size, visibility timeout, lease ids) before calling the host's `Webhooks` (a refused call answers the typed `PluginError` with its status, another operation `404`, a body past two full ack lists plus 1 KiB `413`) and answers `{"url": ...}`, the `WebhookPullPage` with bodies in base64, or `{}`. The parser is the `webhook_route` fuzz target |
| `POST /activity/<op>`, `POST /patrons/<op>` | Any of `activity`, `patrons`, `library` and `discover` present (one bindings-only token, minted at `open` when a scope of any of them is granted) | `env.ACTIVITY` (`list`, `change`) and `env.PATRONS` (`list`, `link`, `linked`, `unlink`), each a JSON object of the method's params, at most 64 KiB. The launcher applies the ABI activity checks (patron and book ids, text, stars, dates, labels) before calling the host's `Activity` or `Patrons`, which checks the approved scope of each call (a refused call answers the typed `PluginError` with its status, another operation `404`), and answers the method's result as JSON, `{"patronId": …}` for `linked` or `{}`. The parser is the `activity_route` fuzz target |
| `POST /library/<op>`, `POST /discover/<op>` | The same bindings-only token | `env.LIBRARY` (`search`, `get`, `names`, `downloads`, `request`, `holdings`) and `env.DISCOVER` (`search`, `shelves`, `shelf`, `matches`), each a JSON object of the method's params, at most 64 KiB. The launcher applies the ABI library checks (ids, words, cursors, limits) before calling the host's `Library` or `Discover`, which checks the approved scope of each call, and answers the method's result as JSON; refusals as for `/activity/<op>`. The parser is the `library_route` fuzz target |

A cron fire runs on its own grant tokens. For each fire the launcher
copies every binding grant of the `open` (`EVENTS`, each database, queue,
KV namespace and socket binding, `WEBHOOKS`, `NOTIFY`, `ACTIVITY`,
`PATRONS`, `LIBRARY`, `DISCOVER`, `ORIGIN`, `AI`)
under fresh tokens that share the same host bindings, and sends the fire's
`/invoke` with a context naming the copies. The copies are revoked when the
fire returns or the host drops the call, and as soon as the fire's
`/cancel` long poll learns that the host cancelled it (or the probe fails).
A handler that keeps running after that has no granted side effects left,
while the `open`'s own tokens stay valid for its other calls. A grant that
carries a source, a progress sink or a cancellation probe is never copied.

## Isolate embed

The adapter and author isolates import `@bookclerk/plugin-sdk/workerd`; the
launcher injects `packages/plugin-sdk/embed/bookclerk_plugin.min.js` under that
name, and a one-line module that re-exports it as `@bookclerk/plugin-sdk`. V8
keeps the source of every module an isolate loads, in each of a plugin
process's isolates, so the launcher uses the minified build and embeds it once
per isolate. That halves the private memory of a TypeScript plugin process.
Class and function names are kept, so error messages and logs read the same.
The readable `embed/bookclerk_plugin.js` is for plugin authors: the SDKs'
sparse workerd configs run it, with the same re-export.

Both embeds are **built**, not hand-written: `npm run build` in
`packages/plugin-sdk` bundles `dist/workerd.js` (author runtime, generated
codecs, typed SQL helpers) into one ES module with `scripts/build-embed.mjs`
(esbuild; only `cloudflare:workers` stays external). Only the readable one is
committed. CI rebuilds it and fails on drift; `scripts/gen-plugin-abi.py --check` and `scripts/sync-workerd-pin.py --check`
keep the Rust (`crates/bookclerk-plugin-sdk/embed/`) and Python
(`bookclerk_plugin_sdk/bridge/`) mirrors of it byte-identical.

The minified one is not committed, because any two changes to the SDK would
conflict in it. Its first line names the SHA-256 of the readable one it was
built from, and `crates/bookclerk-workerd/build.rs` embeds it only when that
matches. Without a current one it embeds the readable one, so a plain
`cargo build` or `cargo test` needs no Node.js. `cargo build-app --release` and
the `cargo package-*` commands make it first and stop when they can't, and the
container image makes it in its Node.js stage.

A Python isolate gets the Python SDK the same way: the launcher injects
`bookclerk_plugin_sdk/__init__.py` (a stub), `workerd.py` and every module
`workerd.py` reaches at run time (`_abi`, `_capnp`, `_wire`, `guest_sql`,
`limits`, `plugin_migration`, `db_value`), and skips a vendored copy of any of
them so it is not packaged twice. `_wire.py` (the generated codecs, about
260 KB) is only compiled when the isolate imports `db_value`, so a guest
without a database binding does not pay for it. The list lives in
`SDK_PY_MODULES` (`crates/bookclerk-workerd/src/config.rs`) and in both SDKs'
sparse workerd configs; tests in the launcher and the Python SDK walk the
SDK's imports and fail when one reaches a module the list leaves out.

## Database errors between the isolates

The author never holds a database grant: the adapter isolate hands it one
`GrantedDatabaseTransport` per `[[databases]]` binding, and the author calls
it over Workers RPC. An error thrown across that hop arrives as a plain error
without its `PluginError` code or `details`, so the transport's `*Bytes`
methods (`executeBytes`, `executeStreamedBytes`, `openStreamedBytes`,
`limitsBytes`) never throw for a channel failure. They encode it into the
reply instead, using the ABI's existing `err` arms:

| Method | Failure is reported as |
| --- | --- |
| `executeBytes` | `ExecuteResultReply.err` |
| `executeStreamedBytes`, `openStreamedBytes` | one `ExecuteStreamFrame.err` frame |
| `limitsBytes` | `DbCapabilitiesReply.err` |

The channel status maps as in the route table above: `404` / `405` are
`unsupported` (an older host), `413` is `limit_exceeded` with the parsed cap in
`details`, `401` is `unauthorized`, anything else (or a fetch that throws) is
`unavailable`. Both author SDKs read through these methods and decode the
reply locally, so `err.limit` survives a `413` and an `unsupported` streamed
read still falls back to the inline read. If the RPC call itself fails, the
Python SDK reports it as `unavailable`.

## Binding errors between the isolates

The other adapter-held bindings, `EVENTS`, `NOTIFY`, `AI`, each
`[[queues.producers]]` binding and each `[[kv_namespaces]]` binding, have no
Cap'n reply to carry a failure. Workers RPC keeps an error's own properties
(such as `code`) only under the enhanced error serialization of newer
compatibility dates, so an error thrown across the hop would reach an author
on an older `compatibility_date` as a plain `Error`.

The adapter therefore hands the author one `SettledTransport` per binding
instead of the binding itself. Its only method, `settle(method, args)`, runs
one allow-listed binding method in the adapter and answers with
`{ ok: value }` or `{ err: { code, message, details } }`; it never throws.
The author side rebuilds the binding around it: the TypeScript SDK throws a
`PluginError` carrying the code and `details`, the Python SDK raises one
(and `env.EVENTS` returns the ABI reply unions, as the generated
`EventPublisher` protocol says). The launcher's granted routes send
`details` as JSON text next to `code` and `message`, so a detail object the
host produced reaches the author unchanged.

The same rule holds in the other direction. The adapter never calls an
author dispatch method (`bookclerkEvent`, `bookclerkJob`, a named
entrypoint's `bookclerkInvoke`, and the rest) directly. It calls the author
entrypoint's `bookclerkSettle(method, args)`, which runs the allow-listed
dispatch method and answers with the same `{ ok }` / `{ err }` shape. The
adapter returns `ok` unchanged and throws `err` again as a `PluginError`,
so a store's `unauthorized`, a default `unsupported` answer, or a
`details.retryAfterMs` reaches the host whatever the plugin's compatibility
date. The Python SDK's entrypoint bases settle the same way, which also
keeps the code of a `PluginError` raised in Python, since Pyodide hands
JavaScript only the message of a Python exception.
