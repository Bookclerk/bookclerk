# Entrypoints, events and the ABI

This page is the reference for the Workers RPC surface a plugin
implements and the bindings it receives: entrypoint classes, events, KV
namespaces, queues, and the methods of each capability.

## ABI (api_version = 3, object-capability Workers RPC)

Public types are **classes and streams**, not transport verbs. Chunking,
`handleId`, `readChunk`, `writeChunk`, `finalize` and `abort` aren't ABI
methods. Abort is a stream cancel, or `RpcTarget` disposal.

```ts
// Default export: triggers declared in plugin.toml.
class BookclerkEntrypoint<Env> extends WorkerEntrypoint<Env> {
  describe?(): Promise<PluginDescribe>;                 // optional refinement
  event?(batch: EventBatch): Promise<void>;             // [[events.consumers]]
  queue?(batch: QueueBatch): Promise<void>;             // [[queues.consumers]]
  job?(job: JobController): Promise<JobCompletion | void>; // [triggers] jobs
  scheduled?(controller: ScheduledFire): Promise<void>; // [triggers] crons
  databaseMigrations?(binding: string): Promise<PluginMigration[]>; // [[databases]]
  shutdown?(): Promise<void>;
}

// Named entrypoints: one exported class per `entrypoints = [...]` item.
export class Storefront extends StorefrontEntrypoint<Env> { /* login, scan, fetchTitle, … */ }
export class Storage extends StorageEntrypoint<Env> { /* head, list, get, put, copy */ }
export class RemoteLibrary extends RemoteLibraryEntrypoint<Env> { /* health, diagnose, start, stop */ }
export class DatabaseAdapter extends DatabaseAdapterEntrypoint<Env> { /* openSession */ }
export class Cli extends CliEntrypoint<Env> { /* describe, invoke */ }
export class Oidc extends OidcEntrypoint<Env> { /* clients, authenticateUser */ }
export class Metadata extends MetadataEntrypoint<Env> { /* health, lookup, search, chapters */ }
export class MediaDownload extends MediaDownloadEntrypoint<Env> { /* health, downloadMedia */ }

export default class MyPlugin extends BookclerkEntrypoint<Env> { /* … */ }
```

### On the wire

On the wire this is
`PluginWorker { describe; open(invocation, bindings) -> Entrypoints; shutdown; databaseMigrations }`.

- The trusted adapter isolate resolves each `Entrypoints` capability to
  the matching exported class, through its `PLUGIN_<ENTRYPOINT>` service
  binding.
- Before every call it merges `Bindings` (`config`, `secrets`, `events`,
  `databases`, `storage`) onto the author's `env`.
- Authors never subclass bare `WorkerEntrypoint`. The adapter-private
  `GRANTED`, `BRIDGE_TOKEN` and `PLUGIN_DESCRIBE` live only on the
  wrapper (`AdapterEnv`).

Between the launcher and the adapter isolate, every ABI method call is one
`POST /invoke`. Its body is the `<Interface>.<method>$Params` struct as
Cap'n Proto bytes, and its reply is the `$Results` struct. The launcher
reuses the host's typed Cap'n clients over an HTTP hook, and the isolate
decodes with the generated `generated-wire.ts` codecs.

- Only the control handshake (`describe`, `open`, `shutdown`) is JSON.
- Object bodies stream over dedicated routes.
- `JobController` capabilities travel as grant-token descriptors the
  isolate redeems on `GRANTED`.

Maintainer reference: [workerd bridge](../internals/workerd-bridge.md).

### Events and jobs

`event(batch)` mirrors Workers `queue(batch)`. Each `EventMessage` records
one outcome, and the first call wins:

- `ack()`;
- `retry({ retryAt | delaySeconds, reason })`;
- `reject(reason)`;
- `deadLetter(reason)`;
- `suspend({ checkpoint, wakeAt, wakeOnEventType, wakeOnFilter })`.

Untouched messages ack when the handler returns, and retry when it
throws.

`job(job)` mirrors Workers `scheduled(controller)`:

- Returning completes the job, optionally with `{ message, bytesCopied }`.
- Throwing rejects it. `unavailable` and `deadline_exceeded` are
  retryable, and `cancelled` cancels it.
- `job.suspend({ checkpoint, wakeAt })` and
  `job.retryLater({ retryAt, reason })` record the other terminal
  outcomes.
- `job.signal` is a **locally created** `AbortSignal`, projected from the
  transport cancellation capability, because an AbortSignal doesn't
  serialize as a Workers RPC value.

`JobInvocation` is a versioned durable **command envelope**. The envelope
schema version and the payload schema version are separate.

- Idempotency keys are scoped to `(account, plugin, commandType)` until a
  terminal fenced outcome is committed. They aren't reusable across
  accounts.
- `deadlineUnixMs` is a hint to the guest. The host fence and lease are
  authoritative, and must not be outlived.
- A suspension is durable only after Bookclerk atomically commits the
  fenced outcome.

`JobController` grants `input`, `output` and `progress()` for one durable
invocation. Media flows through those streams. Progress, checkpoints,
completion, retry class and cancellation stay job state, not chunk
messages.

### Workerd is the front door

Workerd is the **control-plane** front door (invocation, policy, binding,
lifecycle, outcome) for **every** plugin.

- The host always spawns `bookclerk-workerd` through `bookclerk-jail`.
- For `runtime = "native"` it also spawns the backend as a sibling jail,
  and hands both children the inherited RPC and proxy links. The launcher
  never sees `BOOKCLERK_NATIVE_BACKEND` and never starts the guest itself.
- Isolate, native jail and a future container are backends the host
  selects from `runtime`.

For a native guest, the launcher speaks typed Cap'n Proto over the
inherited RPC link. It forwards every `Entrypoints` family (event
consumer, job runner, storefront, storage, database adapter, remote
library, CLI, OIDC) without entering JavaScript. The adapter isolate only
decides `describe` (merged against `PLUGIN_DESCRIBE`) and the `open`
policy (`POST /open` → `openInvocation`), and receives `shutdown`.

> [!IMPORTANT]
> Direct host-to-native Cap'n Proto isn't a product path. It exists only
> as `SpawnTransport::DirectNativeDiagnostic`, for tests and diagnostics.
> A missing `bookclerk-workerd` or `workerd` is a hard spawn error in
> every isolation mode. The OS jail is still required, and Windows
> `Isolation::Off` still needs `bookclerk-jail` beside the host.

### Native sockets

Native plugins must be rebuilt against this SDK.

- Production transport is the mux `fd:` or `handle:` link, and
  `PluginSocket::into_stream`.
- `into_split` and `into_unix_stream` are for Unix pathname sockets only.
  They return an unsupported-transport error on a mux link, and don't
  open a TCP socket.
- The host gives each guest a fresh challenge
  (`BOOKCLERK_SESSION_CHALLENGE`) and reads those bytes before it serves
  the proxy. An unrelated child, or another session's guest, can't
  complete that challenge. The numeric descriptor isn't the session.
- On macOS, socket and pipe creation holds a process-wide lock from
  allocation through `FD_CLOEXEC` and through in-process
  `Command::spawn`, because macOS has no `SOCK_CLOEXEC`. The SDK sets
  `FD_CLOEXEC` again when it adopts an inherited descriptor.

### Limits and negotiation

- List pagination is **opaque and bounded**. A missing or stale cursor
  returns `invalid_cursor`, never a silent restart at page one.
  Concurrent mutation is weakly consistent. Local backends don't promise a
  lexicographic walk over an unsorted folder without an index.
- Scalar RPC values are capped at **256 KiB** (`payload_too_large` if
  exceeded). List pages are clamped.
- A SQL request or result over a negotiated `DbCapabilities` cap fails
  with `limit_exceeded`. `PluginError.details` (a JSON object, empty when
  an error carries none) holds `{ "limit", "cap", "used" }`, and the
  message reads `limit exceeded: <cap> is <n>; used <m>`; the SDKs expose
  both as `err.limit`. `GuestDatabase.limits` returns the caps of the
  session so a guest can stay under them; on a host that predates the
  method it fails with `unsupported`.
- A result larger than one inline reply is read as a stream.
  `GuestDatabase.executeStreamed` (and the adapter-side
  `AdapterDatabaseSession.executeStreamed`) answer the same atomic batch
  as `ExecuteStreamFrame`s under `maxStreamedResultBytes` /
  `maxStreamedResultRows`, which are at least the inline caps. Streaming
  is required in [contract v2](sql-contract/v2.md#required-guarantees), so
  the host refuses an adapter that advertises `0` for both; such an
  adapter answers `unsupported`.
  The SDKs read `all()` and `iterate()` through it when the session
  streams. See [streamed results](sql-contract/v1.md#streamed-results)
  and [Working within database limits](database-limits.md).
- Integrity metadata (etag, sha256) rides on `PutResult` and
  `ReadResult`.
- Optional facilities *within* the ABI are feature flags (`rpc.streams`,
  `rpc.scalarLimits`, `storage.copy`, and the storage
  [intent operations](#intent-operations)), not a substitute for
  `apiVersion`.

Spawn **negotiates**:

- `apiVersion == 3`;
- a matching verified, provenance-qualified identity, declared
  `entrypoints` and triggers;
- the required `rpc.streams` and `rpc.scalarLimits`.

It rejects zero or unsafe limits. There is no `kind` or `supportedRoles`
on the wire, and describe rejects unsupported versions.

### Transports

Every transport has the same observable contract.

- **workerd.** The isolate keeps `RpcTarget` stubs. `bookclerk-workerd`
  serves Bookclerk Cap'n Proto on stdio, and talks HTTP/JSRPC to the
  isolate with streamed bodies (`capnpConnectHost = "plugin"` on the rpc
  socket). Author methods travel as one `POST /invoke` Cap'n `$Params`
  body.
- **native, behind workerd.** The guest SDK's `serve` serves
  `schema/plugin.capnp` (`capnp-rpc`), with windowed byte streams on
  stdin/stdout (the inherited RPC link). `bookclerk-workerd` owns the
  other end, forwards every entrypoint family typed, and serves the host
  on its own stdio. CONNECT uses the inherited mux link.
  `ExecutorIdentity.runtime_backend = "native-behind-workerd"`.
- **native, direct (diagnostic).** The same guest wire, with the host
  connected to the guest's stdio and no launcher in between. This is
  `SpawnTransport::DirectNativeDiagnostic` only
  (`runtime_backend = "native-direct"`).

FD passing and `localPath` remain native-only optimizations behind the
stream adapter, never visible to authors.

First-party destinations (`local`, `s3`) and the remaining product guests
speak the object-capability ABI. The Echo examples are `api_version = 3`
guests that export `cli` (and optional event and job triggers), not a
`kind = "integration"`.

### Coming from Cloudflare Workers

This table matches each idea to its Bookclerk name. For what is supported,
clamped or refused, see [Workers compatibility](compatibility.md).

| Workers concept | Bookclerk v3 |
| --- | --- |
| `export default class extends WorkerEntrypoint` | `export default class extends BookclerkEntrypoint` (`event` / `queue` / `job` / `scheduled` triggers) |
| Named `export class` entrypoints | `entrypoints = ["storefront", …]` + matching `*Entrypoint` subclass |
| `env.DB` | `[[databases]]` → granted on `env` |
| `env.KV` | `[[kv_namespaces]]` → `get` / `getWithMetadata` / `put` / `delete` / `list` with `expiration`, `expirationTtl`, and `metadata` |
| `env.SECRETS` | `[secrets]` → granted on `env` |
| `[[queues.producers]]` / `[[queues.consumers]]` | `env.<BINDING>.send` / `sendBatch` and `queue(batch)` with per-message `ack` / `retry` |
| `[[events.consumers]]` | `event(batch)` with `ack` / `retry` / `reject` / `deadLetter` / `suspend`, and `env.EVENTS.read` to catch up on past events |
| `[[events.producers]]` | `env.EVENTS.publish` (host outbox; forced `source`) |
| `[triggers] crons` / `scheduled(controller)` | `[triggers] crons` and `scheduled(controller)`, five-field UTC schedules (see [Scheduled triggers](#scheduled-triggers)) |
| `[triggers] jobs` | `job(controller)` (durable command envelope) |
| `wrangler types` | `bookclerk-plugin types` → generated `Env` |
| Workers for Platforms / Dynamic Workers | **Not used**: local embedded workerd + OS jail only |

## Publishing events (`env.EVENTS`)

Plugins that declare `[[events.producers]]` publish domain events through
the `EVENTS` binding. It is a `Bindings.events` capability the host passes
to `PluginWorker.open(invocation, bindings)`.

There is no other guest-to-host notification path. The former
`HOST.notify` reverse channel and its `host_stub.js` and `NOTIFY` bindings
are gone.

```ts
const ok = await env.EVENTS.publish({
  eventType: "wishlist_synced",         // must be a granted [[events.producers]] type
  schemaVersion: 1,                     // defaults to 1
  deduplicationKey: `wishlist:${asin}`, // optional; see below
  payload: { asin, title },             // JSON, ≤ 64 KiB UTF-8 (MAX_EVENT_PAYLOAD_BYTES)
});
// ok: { eventId: string, duplicate: boolean }
```

The host `EventPublisher` writes straight into the library outbox
(`domain_events`), with these rules:

- **Forced provenance.** `source` is always the plugin's PluginKey, and
  `account_id` is the opening invocation's account, so a guest can't
  spoof another producer. `correlationId` and `causationId` default to the
  invocation's values when the guest leaves them empty.
- **Host-emitted types.** Some domain events belong to the host.
  `book_acquired` is one: a source plugin's acquire handler returns the
  book, then the host's acquire pipeline records it and publishes
  `book_acquired` in the same transaction as the edition's acquire state.
  The library writes the other host events the same way, after or with the
  change they report. [Host events](#host-events) lists them all. A plugin
  can consume them under `[[events.consumers]]`, but can't declare them
  under `[[events.producers]]` (`check` and load fail), and the host
  publisher refuses them even from an older grant.
- **Producer grant.** Publishing needs the manifest to declare
  `[[events.producers]]` *and* the operator to have approved
  [the scope](capabilities.md#scopes-what-a-plugin-learns-and-sends)
  `plugins.<event>:write`. Publishing a type outside that
  intersection fails with `forbidden`. With no consented producer and no
  consented consumer (see [Reading past events](#reading-past-events-enveventsread)),
  `env` has no `EVENTS`.
- **Payload cap.** `payload` is UTF-8 JSON of at most 64 KiB
  (`payload_too_large` otherwise). Non-JSON bytes are `invalid_params`,
  and an empty payload is stored as `{}`.
- **Deduplication.** `(account_id, source, event_type, deduplication_key)`
  is a permanent unique index on the outbox. A repeat publish returns the
  existing `eventId` with `duplicate = true`, instead of inserting a second
  row. An empty `deduplicationKey` gets a fresh UUID, so it always
  publishes.
- **Availability.** Outbox write failures surface as `unavailable`
  (retryable). The event is never half-written.

- **Who it is about.** Put everything that names a person or an account
  under a top-level `identity` key of the payload. The host removes that key
  for a subscriber that isn't approved to learn who an event is about.
- **Shared names.** Two plugins may publish the same event type. A
  subscriber tells them apart by `source`, or names the ones it wants with
  [`from`](manifest.md#events-events-a-plugin-receives-and-sends).

**Transports.** Native guests receive `Bindings.events` as a Cap'n Proto
capability. Under workerd:

1. The trusted adapter isolate mints a per-`open`, events-only grant token
   on the launcher's `GRANTED` channel.
2. It hands the author a settled transport for `EVENTS`, which reports a
   failure as a value so its code survives the hop to the author (see
   [Binding errors between the isolates](../internals/workerd-bridge.md#binding-errors-between-the-isolates)).
3. `publish()` POSTs the event to `/events/publish`. The launcher checks
   the grant again (unknown, expired or database-only grants are
   `forbidden`) and enforces the payload cap, before forwarding to the host
   publisher.

Author isolates never see `GRANTED` or the grant token.

## Asking what was approved (`env.EVENTS.granted`)

An operator can turn down an optional scope, so a plugin has to work
without it. The events then just don't arrive. `granted` tells the plugin
why, for a status message or to skip work that needs the answer:

```ts
if (!env.EVENTS?.granted("activity.progress.identity:read")) {
  // Count finished books, without saying whose they are.
}
```

- It takes a [scope](capabilities.md#scopes-what-a-plugin-learns-and-sends)
  and returns a boolean at once, with no call to the host.
- A scope that names a publisher (`plugins.<event>@<plugin key>:read`) is
  granted by the same scope for any publisher.
- `EVENTS` itself is missing when no event scope was approved, so check for
  it first. The host decides what the plugin gets either way: `granted` only
  reports it.
- Python has `env.EVENTS.granted(scope)`. The Rust SDK has
  `Bindings::granted(scope)`, which also works when `events` is `None`.

## Reading past events (`env.EVENTS.read`)

A plugin that sleeps, or that was down, can miss deliveries: they
[expire](#retention-of-undelivered-events) after the consumer's
`message_retention_period`. Instead of a growing backlog, the plugin pulls
what it missed from the outbox when it next runs, the way a Workers
consumer re-reads its source after a gap.

```ts
let after = await env.KV.get("events-cursor") ?? undefined;
for (;;) {
  const page = await env.EVENTS.read({ after, types: ["book_acquired"], limit: 100 });
  for (const event of page.events) {
    // event.deduplicationKey is the event id; dedupe on it.
  }
  if (page.cursor) await env.KV.put("events-cursor", page.cursor);
  if (!page.more) break;
  after = page.cursor;
}
```

The `EVENTS` binding exists when a consented `[[events.producers]]` **or**
`[[events.consumers]]` row exists. `read` needs a consumer; `publish` still
needs a producer.

- **What it returns.** Events, oldest first, that the plugin's consented
  `[[events.consumers]]` rows match by type, schema version and `filter`,
  exactly as delivery matches them. `types` narrows the read to some of
  those types; an empty list means all of them, and a type outside the
  consent is `forbidden`. Queue messages are never returned.
- **Who it is about.** A read leaves out the same fields as a delivery when
  the operator didn't approve
  [identity](#who-an-event-is-about).
- **Account scope.** An invocation opened for an account reads only that
  account's events. That says whose they are, so it reads only the
  consumers whose identity is approved, and is `forbidden` when there are
  none. An invocation the host opens for no account, such as an
  integration's, reads every account, as its deliveries do.
- **Where it starts.** Pass at most one of `after` (a cursor from an
  earlier page) and `since` (a `Date` or Unix milliseconds; `sinceUnixMs`
  is accepted as the same field). With neither,
  the read starts at the oldest event the host keeps. Reads never go back
  further than `[events].retention_days`; `truncated` is true when the
  start was older than that, so the plugin knows it may have lost events
  for good.
- **Paging.** `limit` defaults to, and may not exceed, `MAX_LIST_PAGE`.
  Keep the `cursor` and pass it back as `after` while `more` is true. The
  cursor is opaque, at most 512 bytes (`MAX_EVENT_CURSOR_BYTES`), and a
  cursor the host did not issue is `invalid_cursor`. A page can hold fewer
  events than `limit` with `more` set: each read scans a bounded number of
  outbox rows, and the cursor then marks how far it got.
- **The last 30 seconds wait.** A read returns only events stored at least
  30 seconds ago (`EVENT_STREAM_SETTLE_SECS`). The host stamps an event's
  time before its insert commits, so a slow publication can land behind a
  newer one; holding the newest events back keeps a cursor from moving
  past an event that has not appeared yet. Newer events still arrive
  through delivery, and the next read picks them up.
- **Gap notice.** `expiredEventIds` lists the events in the page whose
  delivery to this plugin expired unhandled.
- **Not a delivery.** A read changes no delivery state and is not
  acknowledged. `deliveryAttempt` is `0` and `deduplicationKey` is the
  event id, so a plugin that also receives deliveries dedupes the two on
  the event id.

**Transports.** Native guests call `EventPublisher.read` on the
`Bindings.events` capability. Under workerd, `read()` POSTs to
`/events/read` on the same grant as `publish()`; the launcher refuses a
body over 64 KiB or one that is not a JSON request object, then the host
checks consent and bounds.

## KV namespaces

`[[kv_namespaces]]` gives a plugin Workers `KVNamespace`-shaped storage,
which the host serves from the library database (`plugin_kv`). Every row
is scoped to the plugin's PluginKey and to the namespace the manifest row
names. So the values follow the instance: a sync cursor written on one
host is what the same instance reads after it moves to another.

```toml
[[kv_namespaces]]                # env.KV, namespace "kv"

[[kv_namespaces]]
binding = "CURSORS"              # env.CURSORS
namespace = "sync.cursors"       # [a-z0-9][a-z0-9._-]*; default: binding lowercased
max_value_bytes = 4096           # default 65536, at most 1 MiB
max_keys = 500                   # default 10000, at most 1000000
```

```ts
await env.CURSORS.put(`audible:${accountId}`, nextPageToken, {
  expirationTtl: 86_400,          // or `expiration` (seconds since epoch)
  metadata: { scannedAt: Date.now() },
});
const cursor = await env.CURSORS.get(`audible:${accountId}`); // string | null
const { value, metadata } = await env.CURSORS.getWithMetadata(key, "json");
const listing = await env.KV.list({ prefix: "audible:", limit: 100 }); // { keys, list_complete, cursor? }
await env.KV.delete(key);
```

The rules:

- **Scope.** The guest never chooses the plugin key or namespace; both
  come from the manifest row and the spawned identity. Two rows are
  separate stores unless they name the same `namespace`.
- **Consent.** Each row adds its own `kv:<BINDING>` token to the consent
  request. Without it, that `env.<BINDING>` does not appear.
- **Limits.** Keys are 1–512 UTF-8 bytes (`MAX_KV_KEY_BYTES`), metadata is
  JSON of at most 1 KiB (`MAX_KV_METADATA_BYTES`), and a value is at most
  the row's `max_value_bytes` (`payload_too_large` otherwise). A `put` of a
  new key into a namespace already holding `max_keys` live keys fails with
  `forbidden`. Rewriting an existing key never counts against the cap.
- **Expiry.** Expiry is lazy. An expired key reads as absent, doesn't
  count against `max_keys`, and is removed by the next write that needs
  the slot, or by the host's periodic prune.
- **Consistency.** Reads see the latest committed write (it is a library
  row, not an edge cache), so there is no Workers-style 60-second
  propagation window.
- **Transports.** Native guests receive `Bindings.kv` (`NamedKv`) as Cap'n
  Proto `KvNamespace` capabilities. Under workerd, the adapter isolate
  mints one kv-only grant token per binding, and the author's
  `env.<BINDING>` calls `POST /kv/get|put|delete|list` on the launcher's
  `GRANTED` channel. Python guests get the same surface as `KvNamespace`
  (`get`, `get_with_metadata`, `put`, `delete`, `list`).

## Buckets

`[[buckets]]` gives a plugin R2-bucket-shaped object storage in a folder
of one of the library's storage destinations. The plugin names the
binding; the operator chooses the destination and the folder on the
consent form, so a plugin never picks where its files go and never sees
anything outside that folder.

```toml
[[buckets]]
binding = "FILES"                # env.FILES; [A-Z][A-Z0-9_]*, at most 8 rows
```

```ts
await env.FILES.put("logs/2026-12-08/part-0001.parquet", stream, {
  contentType: "application/vnd.apache.parquet",
});
const meta = await env.FILES.head("logs/2026-12-08/part-0001.parquet"); // { key, size, ... } | null
const { meta: m, body } = await env.FILES.get(key, { range: { offset: 0, length: 4096 } });
const page = await env.FILES.list({ prefix: "logs/2026-12", limit: 100 }); // { objects, nextCursor? }
await env.FILES.delete(key);
```

The rules:

- **Consent.** Each row adds a `bucket:<BINDING>` token to the consent
  request. Approving it needs a destination and a folder (see
  [Buckets](capabilities.md#buckets)). A binding the operator did not map
  is not handed out, so no `env.<BINDING>` appears.
- **Keys.** A key is 1 to 1,024 UTF-8 bytes of segments joined by `/`,
  none empty, `.` or `..`, and none holding a backslash or a control
  character, so a leading or trailing `/` and `//` are refused too. A
  `list` prefix follows the same rules but may end part way through a
  segment. Anything else fails with `invalid_params` before the host
  touches storage.
- **Reserved names.** No segment of a key may end in
  `.bookclerk-meta.json`, in upper or lower case, with or without dots and
  spaces after it (Windows drops those). A local-disk destination
  keeps its own record of `<key>` in `<key>.bookclerk-meta.json`, and a
  plugin can neither open nor overwrite it. The name is reserved on every
  destination, and `list` leaves such objects out.
- **Scope.** The host joins each key to the operator's folder and calls
  the destination's storage backend itself, the one the library writes
  books with. A listed key outside the folder is left out. A destination
  that is not deployed on the node answers `unavailable`. Buckets come
  from the daemon's deployed destinations, so only sessions the daemon
  runs get them; a plugin's `cli` entrypoint, run by the `bookclerk`
  command in its own process, gets no bucket.
- **Operations.** `head`, `list`, `get` (optionally a byte range), `put`
  and `delete`. A `put` streams; it can't stage, carry a SHA-256 or be
  conditional (each answers `unsupported`), and `copy` is `unsupported`. A page holds at most
  `maxListPage` keys. The host fills a page past the names it leaves out,
  so a page is shorter than its limit only at the end or after a long run
  of them: list on while there is a `nextCursor`.
- **Transports.** Native guests receive `Bindings.buckets`
  (`NamedBucket`), each a Cap'n Proto `Destination` that serves the
  operations above (Rust: `Bindings::take_named_bucket`). Under workerd,
  the launcher mints one bucket-only grant token per binding: `head`,
  `list` and `delete` are `POST /bucket/<op>` with JSON bodies, `get` is
  `GET /bucket/get?key=…[&offset=…][&length=…]` streamed back, and `put`
  is `PUT /bucket/put?key=…` streamed in. Python guests get the same
  surface as `Bucket` (`head`, `list`, `get`, `put`, `delete`).

### Testing with buckets

Each SDK has an in-memory bucket for a plugin's own tests, and a helper
that makes one for every `[[buckets]]` row of a `plugin.toml`:

| SDK | One bucket | From a manifest |
| --- | --- | --- |
| TypeScript (`@bookclerk/plugin-sdk/testkit`) | `createTestBucket()` | `createTestBuckets(toml)` |
| Python (`bookclerk_plugin_sdk.testkit`) | `TestBucket()` | `create_test_buckets(toml)` |
| Rust (`bookclerk_plugin_sdk::testkit`) | `TestBucket::new()` | `test_buckets(toml)` |

The fakes and the host's own binding are tested against one list of cases,
so a plugin meets the same answers in both:

- a key or list prefix that breaks the rules above is `invalid_params`;
- a `put` that stages, carries a SHA-256 or is conditional is
  `unsupported`, where the SDK's `put` can ask for one at all;
- a byte range that is empty or ends past the object, and a body that is
  not its declared length, are `invalid_params`;
- `get` of a missing key is `not_found`, `head` of one is null, and
  `delete` of one succeeds;
- a list cursor is opaque, and is `invalid_cursor` once the last key of its
  page is deleted. A local-disk destination answers that too, so a plugin
  that deletes while it lists starts the listing over.

A failure of the destination itself, such as `unavailable`, never happens
on its own in a fake: queue one with `failNext` (`fail_next`).

> [!NOTE]
> A fake accepts both `a` and `a/b` as keys. A local-disk destination can't
> hold both, because `a` would be a file and a folder at once. It answers
> `unavailable` for a key that makes a longer path than its disk takes, such
> as one near 1,024 bytes on macOS.

## Metrics datasets

`[[metrics.datasets]]` lets a plugin write its own metrics, shaped like
Workers Analytics Engine's `writeDataPoint`. The host aggregates the
points into OTLP metrics and sends them to every observability
destination that takes metrics, beside the host's own, and a local
store keeps each point as written, so it can be queried by dataset name
(see [Custom metrics](../server/observability.md#custom-metrics)).

```toml
[[metrics.datasets]]
binding = "DOWNLOADS"            # env.DOWNLOADS; [A-Z][A-Z0-9_]*, at most 8 rows
dataset = "downloads"            # metric name prefix; [a-z][a-z0-9_]*, at most 63 chars
blobs = ["store", "format"]      # attribute names for blob1, blob2, ...

[[metrics.datasets.doubles]]
name = "bytes"                   # double1 -> metric downloads.bytes
aggregation = "sum"              # sum (default), histogram, last_value or max
unit = "By"                      # UCUM unit, optional

[[metrics.datasets.doubles]]
name = "seconds"                 # double2 -> metric downloads.seconds
aggregation = "histogram"
unit = "s"
```

```ts
env.DOWNLOADS.writeDataPoint({
  blobs: ["libro", "m4b"],       // attributes store=libro, format=m4b
  doubles: [52_428_800, 12.5],   // downloads.bytes += 52428800; downloads.seconds observes 12.5
  indexes: [accountId],          // sampling key; not a metric attribute, kept as index1 in stores
});
```

The rules:

- **Names.** Each declared double becomes the metric
  `<dataset>.<name>`; a double past the declared ones becomes
  `<dataset>.double<N>` and is summed, so a declared double may not be
  named `double<N>`. Each blob becomes the attribute its `blobs` entry
  names; blobs past the declared names are dropped, since the operator
  approved only those. The host also estimates the points written as
  `<dataset>.data_points` (each kept point counts for the points it
  stands for), so a double may not be named `data_points`. Every series
  carries `bookclerk.plugin` (the instance's plugin key), and the
  instrumentation scope is the plugin id.
- **Consent.** Each row adds a `metrics:<BINDING>` token to the consent
  request, and the consent form lists the attributes the plugin will
  label its metrics with. An update that changes a dataset's `blobs` asks
  for that grant again. A binding the operator did not approve is not
  handed out, so no `env.<BINDING>` appears.
- **Limits.** A point holds at most 20 blobs of at most 16 KiB together,
  20 doubles, each finite, and one index of at most 96 bytes
  (`MAX_DATA_POINT_*`). The host takes at most 250 points a call
  (`maxDataPointsPerInvocation`), and the SDKs count one invocation's
  points across all its dataset bindings against the same limit. A point
  past a limit fails with `invalid_params` when it is written.
- **Writes never block.** `writeDataPoint` returns at once. The SDK sends
  the points once the handler yields, and the invocation answers only
  after they are sent, so a handler never awaits a write. A failed send is logged and never
  fails the handler.
- **Sampling.** One session keeps the first 1,000 points of each minute
  (`DATA_POINTS_PER_MINUTE`). Past that, the host samples equitably by
  index: every index gets a fair share of the minute, and a busy index
  keeps one point in each run of a power-of-two interval. A kept point
  counts for the points it stands for, so sums and counts stay
  estimates of the whole. At four times the budget the rest of the
  minute is dropped.
- **Cardinality.** A dataset keeps at most 1,000 attribute sets
  (`MAX_DATASET_SERIES`); points with a new set past that go to one
  series marked `otel.metric.overflow=true`, as the OpenTelemetry SDKs
  do. Keep blobs to small sets of values (a store, a format), not ids.
- **Redaction.** Text blobs pass the host's log redaction, so a secret
  never leaves as an attribute; byte blobs become lowercase hex, or the
  redacted text when they read as text holding something redaction
  removes. A
  destination that redacts for upload also rewrites values that look
  like paths, addresses or ids.
- **Transports.** Native guests receive `Bindings.metricsDatasets`
  (`NamedMetricsDataset`), each a Cap'n Proto `MetricsDataset` with
  `writeDataPoints` (Rust: `Bindings::take_named_metrics_dataset`). Under
  workerd, the launcher mints one dataset-only grant token per binding,
  and the adapter sends `POST /metrics/write` with the JSON body
  `{"points": [{"blobs", "doubles", "indexes"}]}`, bytes as
  `{"b64": "..."}`, split into bodies of about 1 MiB. Python guests get
  the same surface as `MetricsDataset` (`write_data_point`).

## Queues

`[queues]` gives a plugin Workers-shaped queues on the host outbox.

- A `[[queues.producers]]` row is an `env` binding that sends to one
  queue.
- A `[[queues.consumers]]` row delivers that queue to the default export's
  `queue(batch)` trigger.
- Queue names are `[a-z0-9][a-z0-9._-]*`. The `core.` and `host.` prefixes
  are the host's (`core.events` is the domain-event bus that `[[events.*]]`
  rows bind to).
- Two plugins that name the same queue share it: one produces, the other
  consumes.

```toml
[[queues.producers]]
queue = "thumbnails"
binding = "THUMBNAILS"          # env.THUMBNAILS

[[queues.consumers]]
queue = "thumbnails"
max_batch_size = 10             # messages per queue(batch) call (≤ 100)
max_retries = 3                 # redeliveries before dead-letter
dead_letter_queue = "thumbnails-dlq"
retry_delay = 30                # seconds when retry() names no delay
message_retention_period = 3600 # seconds a due message may wait unleased (default 1 day)
```

```ts
// Producer: Workers `Queue`-shaped.
const { messageIds } = await env.THUMBNAILS.send({ bookId }, { delaySeconds: 5 });
await env.THUMBNAILS.sendBatch(
  [{ body: "plain", contentType: "text" }, { body: bytes, contentType: "bytes" }],
  { delaySeconds: 0 },
);

// Consumer: one ordered batch from one queue, one outcome per message.
export default class MyPlugin extends BookclerkEntrypoint<Env> {
  async queue(batch: QueueBatch) {
    for (const msg of batch.messages) {          // msg.id, msg.timestamp, msg.attempts, msg.source
      try {
        await handle(msg.json());                // or msg.text() / msg.body
        msg.ack();
      } catch {
        msg.retry({ delaySeconds: 60, reason: "downstream busy" });
      }
    }
  }
}
```

The rules mirror `event(batch)`:

- **Outcomes.** `ack()` marks the message delivered. `retry()` redelivers
  after `delaySeconds`, or after the consumer's `retry_delay` when none is
  given. Untouched messages ack when the handler returns, and retry when
  it throws. Delivery is at-least-once, so consume idempotently on
  `msg.id`.
- **Dead letters.** A message still retrying after `max_retries`
  redeliveries is parked as `dead_letter`. When the consumer names a
  `dead_letter_queue`, the host first copies the message there, so a
  second consumer (or an operator) can pick it up.
- **Retention.** A message that is never handed to the consumer expires
  after `message_retention_period` (see
  [Retention](#retention-of-undelivered-events)).
- **Bodies.** `contentType` is `json` (the default; the body is JSON
  text), `text` (UTF-8) or `bytes` (raw). Bodies are capped at 64 KiB
  (`MAX_EVENT_PAYLOAD_BYTES`), and a batch sends at most `MAX_LIST_PAGE`
  messages. Sends never coalesce: every `send` is a new message.
- **Forced provenance.** `source` is the sending plugin's PluginKey, and
  the account is the opening invocation's. The queue is fixed by the
  manifest row, never chosen per call.
- **Consent.** Each producer binding and each consumer queue is a grant
  token (`queue:<BINDING>`, `queue_consumer:<queue>`) in the consent
  request. A binding the operator hasn't granted is absent from `env`, and
  a queue the grant doesn't cover is never delivered. `describe()` can't
  widen either list beyond `plugin.toml`.
- **Transports.** Native guests receive producers on `Bindings.queues` as
  Cap'n Proto capabilities, and the batch on `QueueConsumer.queue`. Under
  workerd, the adapter isolate mints one queue-only grant token per
  binding and hands the author a settled transport for it. `send` and
  `sendBatch` POST to `/queues/send` on the launcher's `GRANTED` channel,
  where the grant and the caps are checked again before the host producer
  writes the outbox.

Operators see queues with `bookclerk queues list` (counters and live
consumers per queue) and `bookclerk queues inspect <name>` (recent
messages and deliveries), backed by `GET /api/queues` and
`GET /api/queues/{name}`. Delivery rows are the same `event_deliveries`
that the `bookclerk events` verbs act on (`retry`, `ack`, `cancel`).

## Scheduled triggers

`[triggers] crons` runs the default export's `scheduled(controller)` on a
schedule, as Workers Cron Triggers do.

```toml
[triggers]
crons = ["*/30 * * * *", "0 3 * * MON-FRI"]
```

```ts
export default class MyPlugin extends BookclerkEntrypoint<Env> {
  async scheduled(controller: ScheduledFire) {
    // controller.cron, controller.scheduledTime (UTC Unix ms),
    // controller.fireId, controller.attempt, controller.deadlineUnixMs
    await refresh(controller.scheduledTime, { signal: controller.signal });
  }
}
```

Python authors define `async def scheduled(self, controller)` and receive a
frozen `ScheduledController` (`cron`, `scheduled_time`, `fire_id`,
`attempt`, `deadline_unix_ms`). Native guests implement
`ScheduledHandler::scheduled` and return it from `open` as
`Entrypoints.scheduled_handler`.

- **Cancellation.** When the fire's job loses its fence or an operator
  cancels it, the host stops awaiting the fire and tells the handler:
  `controller.signal` aborts with a `cancelled` error in TypeScript,
  `controller.cancelled` turns `True` and `await controller.wait_cancelled()`
  returns in Python, and the `cancel` probe passed to
  `ScheduledHandler::scheduled` polls `true` in a native guest. Stop side
  effects then. A workerd plugin (TypeScript or Python) runs each fire on
  its own copies of its bindings (`EVENTS`, databases, queues, KV,
  sockets, webhooks, `NOTIFY`, `ORIGIN` and `AI`), and the launcher
  revokes them when the fire is cancelled or returns, so a call the
  handler makes after that is refused. A native guest holds its bindings
  for the whole session and must stop on its own.

- **Beside other calls.** A fire runs beside the plugin's other calls, so
  a fire that works for minutes does not hold up a lookup or an event.
  Expect both to be running at once.

- **Schedules.** Each entry has five fields (minute, hour, day of month,
  month, day of week) and is read in UTC. Fields take `*`, values, ranges,
  lists and `/step`; months and weekdays also take `JAN`–`DEC` and
  `SUN`–`SAT`, and `7` is Sunday. When both day fields are restricted, a
  day matching either one fires, as in Vixie cron. `L`, `W`, `#`, `@daily`
  style macros and seconds are rejected, and so are schedules that never
  fire or can go nine years without firing (such as `0 0 29 2 */7`,
  February 29 on a Sunday). A manifest declares at most 8 schedules of at most 128 bytes each
  (`MAX_CRON_BYTES`).
- **One fire per instance.** Each fire runs once per deployed plugin
  instance, library-wide. Every daemon checks its schedules every 15
  seconds, and a compare-and-swap on the shared `plugin_cron_cursors` row
  lets exactly one node claim a fire. The claim admits a durable
  `plugin_scheduled` job in the same batch, and the job queue routes it to
  a node that runs the instance (see
  [Job kinds](../internals/jobs.md#job-kinds)).
- **Missed fires coalesce.** A library that was down through several fire
  times runs one late fire for the newest of them, with that time as
  `scheduledTime`. The same goes for an instance that was undeployed and
  is deployed again. A schedule seen for the first time (a new instance,
  or a schedule a new version adds) waits for its next fire.
- **Overlap.** A fire that comes due while the previous fire of the same
  schedule is still queued or running is skipped, and the daemon logs a
  warning.
- **Retries.** Returning completes the fire. Throwing retries the same
  fire (same `scheduledTime` and `fireId`) with backoff, up to 3
  attempts, so handlers should be idempotent on `fireId`.
- **Consent.** Each schedule is a grant token (`cron:<schedule>`, with the
  schedule's whitespace normalized). A schedule the grant doesn't cover
  never fires, and `describe()` can't add schedules beyond `plugin.toml`.

> [!NOTE]
> Fires run only on library nodes. An owned branch node (one that runs work
> for a single member) doesn't claim `plugin_scheduled` jobs.

## Pushed sockets (`[sockets]`)

Some services push changes over a WebSocket instead of being polled
(Audiobookshelf's Socket.io channel, for example). Holding that socket
open would keep the plugin running forever, so the host holds it instead,
as Durable Objects' hibernatable WebSockets do: the plugin opens a socket
through its binding, the host keeps the connection while the plugin
sleeps, and each real message wakes the plugin's socket handler.

```toml
[sockets]                 # env.SOCKETS; `binding = "PUSH"` renames it

[capabilities.network]
mode = "outbound"
tcp = ["abs.example.com:443"]
```

> [!NOTE]
> The host hands out the `Sockets` binding to deployed integrations (the
> family Audiobookshelf belongs to) and to the active ingress (the
> Cloudflare relay holds its connections this way) whose grant has the
> `sockets` token. Storefront and storage deployments don't get it yet. Until a plugin uses
> it, it keeps its polling fallback.

Each SDK shapes the binding like Durable Objects' hibernatable WebSockets:
`env.SOCKETS.connect(url, options)` and `getWebSockets()` in TypeScript
(`get_web_sockets()` in Python), with messages on the default
entrypoint's `webSocketMessage(ws, message)` and closes on
`webSocketClose(ws, code, reason, wasClean)` (`web_socket_message` and
`web_socket_close` in Python). Rust plugins use the binding directly or
through `bookclerk_plugin_sdk::sockets::HostWebSocket`. SDK attachments
are UTF-8 JSON, so any SDK reads what another stored. See the
[TypeScript](sdk/typescript/README.md#pushed-sockets),
[Python](sdk/python/README.md#pushed-sockets) and
[Rust](sdk/rust/README.md#pushed-sockets) guides.

- **Binding.** `Sockets.connect` takes a `ws://` or `wss://` URL, the
  subprotocols to offer, extra request headers, up to 4 automatic replies
  and an attachment, and returns the socket's id. `send`, `close`,
  `setAttachment`, `setHeartbeat` and `list` act on the plugin's own sockets only. An
  instance holds at most 8 sockets it dialed (`maxSocketsPerInstance`),
  and apart from those at most 256 sockets to the library that
  `Origin.connect` opened (`maxOriginSocketsPerInstance`).
- **TLS streams.** A `tls://host:port` URL opens a raw TLS byte stream
  instead of a WebSocket, for a protocol that has no WebSocket transport
  (an ngrok or Cloudflare Tunnel agent's connection, for example). The
  port is required and nothing may follow it. The subprotocols are the
  ALPN ids to offer (1 to 255 visible ASCII bytes each), and the socket's
  `protocol` is the one the server chose. A stream takes no headers and
  no heartbeats, and carries binary frames only: each frame the plugin
  sends is written as is, and each read (up to 64 KiB) arrives as one
  binary message, so the plugin does its own framing. The server ending
  the stream is a clean close with code 1000. A service that signs its
  endpoint with its own CA (ngrok's and Cloudflare Tunnel's agent
  endpoints do) can be reached by sending up to 4 trust anchors, DER
  root certificates of at most 8 KiB each: the server's chain must then
  end in one of them, and Mozilla's roots don't count for that socket.
  Only a `tls://` socket takes trust anchors. An endpoint dialed at one
  name that answers for another (a Cloudflare Tunnel edge is dialed at
  `region1.v2.argotunnel.com` and serves `h2.cftunnel.com`) takes a
  `serverName`: the DNS name sent as SNI and checked against the
  server's certificate instead of the URL's host. It must be on a `tcp`
  grant for the URL's port as well, so naming another service can't
  route past the grant, and it may not be an IP address or hold an
  `xn--` label (at most 253 bytes). Only a `tls://` socket takes a
  server name. Closing a stream sends TLS
  `close_notify` and waits up to 5 seconds for the server to end its
  side; the close reports the plugin's code.
- **Handler.** A plugin that declares `[sockets]` may return a
  `SocketHandler` from `open`. The host calls `message` with each frame
  and the socket's attachment, and `closed` once when the socket ends,
  with the close code, the reason and whether the close was clean. A
  plugin that returns no handler gets no pushed messages.
- **Poll now.** `message` replies with `SocketMessageOk`. Setting
  `pollEvents` asks the host to call `pollEvents` right away, while the
  plugin is awake, instead of at the next scheduled poll. A remote
  library sets it when a message announces a new user, so the user gets
  a claim ticket within seconds. The host ignores it for a plugin whose
  host schedules no poll.
- **Automatic replies.** Each pair names a request frame and its reply. When an
  incoming frame equals a request exactly (same kind and bytes), the host
  sends the reply and doesn't wake the plugin, so a Socket.io ping `2`
  answered with `3` costs no start. Frames are 1 to 256 bytes.
- **Timed heartbeats.** Some servers expect the client to speak first at
  an interval, often one they name in their first message. `setHeartbeat`
  gives the host a frame of 1 to 256 bytes and an interval of 1 second to
  1 hour (`minSocketHeartbeatMs` to `maxSocketHeartbeatMs`), and the host
  sends it on that timer while the plugin sleeps. The first beat goes out
  at a random point of the first interval, so many sockets don't beat
  together. Calling it again replaces the frame, and keeps the timer when
  the interval is the same: a protocol that puts a sequence number in its
  heartbeat updates the frame each time it handles a message. An interval
  of zero stops it, and a `tls://` stream takes no heartbeat.
- **Heartbeat replies.** A heartbeat may name up to 4 frames that
  acknowledge a beat (`acks`) and up to 4 by which the server asks for one
  at once (`requests`). Each is an exact frame, or a JSON object: a text
  frame of at most 256 bytes matches when it is a JSON object holding
  every member given, each with an equal value, so `{"type":"pong"}`
  matches `{"type":"pong","at":1700000000}`. The host keeps matching
  frames from the plugin. With any `acks`, a beat that is still
  unacknowledged when the next one is due means the connection is dead:
  the host drops it without a close message, and `closed` reports 1006 so
  the plugin can connect again and resume.
- **Attachment.** Up to 2 KiB of plugin bytes stored with the socket and
  handed back with every message, as `serializeAttachment` is for
  Durable Objects. A plugin keeps what it needs to handle a message there
  (an account id, a library id), since it may have restarted in between.
- **Checks.** The host refuses, and the Rust SDK client checks before
  sending, a URL with credentials, a
  fragment, a percent-encoded, punycode (`xn--`) or non-canonical host
  (`127.1`, `0x7f.1`),
  or a bad port; header names the broker owns (`Host`, `Upgrade`,
  `Connection`, `Sec-WebSocket-*` and other hop-by-hop headers); control
  bytes in a header value; frames over 256 KiB
  (`maxSocketFrameBytes`); and close codes a peer may not send. Header
  values may be credentials, so errors never repeat them, and the host
  registers the credential of an `Authorization` header for log redaction.
- **Consent.** Declaring `[sockets]` adds the `sockets` binding token to
  the grant, and the target of every socket is checked against the
  network grant as any other connection is.
- **Broker.** One broker per plugin instance holds its sockets: the
  front door, `bookclerk-workerd`, started in broker mode inside the
  plugin's jail under its effective network grant. A WebSocket's host
  must be on the grant's `domains` (a WebSocket starts as an HTTP
  request) or have a `tcp` entry for its port; a `tls://` stream needs
  the `tcp` entry. The broker connects only to resolved addresses the
  grant allows, with no redirects. `wss://` and `tls://` are checked
  against Mozilla's root certificates, or a `tls://` socket's own trust
  anchors. The broker sends the
  host's `User-Agent` (see [User-Agent](capabilities.md#user-agent)) and
  gives up on a connection after 10 seconds, a handshake after 15, a
  frame write after 10 and a close after 5.
- **Lifetime.** The host starts the broker on the plugin's first
  `connect` and stops it once the last socket closed, so an instance
  with no socket runs nothing. The broker belongs to the deployment, not
  to the plugin process: a plugin that sleeps or restarts keeps its
  sockets, and a message for a sleeping plugin starts it. A message that
  arrives while the instance is still starting waits for it rather than
  being dropped. If the broker dies, each of its sockets is reported
  closed with 1006 and the attachment the host last saw. A change to the
  plugin's grant stops the broker the same way, like any other plugin
  process; the next `connect` starts a broker under the new grant.
  Redeploying the instance starts a fresh broker, and the old one's
  sockets close with it.
- **Delivery.** Messages for one socket reach the plugin in order, one
  at a time. Up to 32 may wait while the plugin starts; past that the
  broker stops reading the socket (heartbeats included) until the plugin
  catches up, but still sends what the plugin sends on it. A socket that
  ended still counts against the 8-socket limit until the plugin has
  taken its last message and its close. `closed` comes after a socket's
  last message, with code 1009 when the server sent a message over
  256 KiB, 1005 when its close frame had no code, 1006 when the
  connection dropped without one, and 1001 when the broker itself
  stopped.

## Inbound webhooks (`[[webhooks]]`)

Some services report changes by calling a URL (Backblaze B2's event
notifications, for example). A plugin can't listen for them itself: it
sleeps, has no address, and may run on any node. So the host takes the
request on the library's public address, checks it, stores it, and the
plugin reads it later through `env.WEBHOOKS`, like a pulled Workers Queue.
When the caller needs the plugin's own answer, a row can have the host
[wake the plugin for it](#answering-a-webhook) instead.
The manifest rows are in [`[[webhooks]]`](manifest.md#webhooks-inbound-webhooks).

```ts
const url = await env.WEBHOOKS.url("b2-events"); // null without a public address
const { messages, missed } = await env.WEBHOOKS.pull("b2-events", { batchSize: 50 });
// ...handle each message.body...
await env.WEBHOOKS.ack("b2-events", { acks: messages.map((m) => m.leaseId) });
```

- **URL.** `url(name)` mints the instance's token for that row once and
  returns `<public origin>/hooks/<token>/<name>`, where the token is 43
  characters of base64url (32 random bytes) and the library keeps only its
  SHA-256 and a sealed copy. It returns no URL unless
  `integrations.public_origin` is an `https` origin on a globally reachable
  host (a public DNS name or global IP address, not `localhost`, a private
  or link-local address, or a `.local`-style name), and
  `plugins.webhooks` is `auto`. A plugin without a URL keeps its fallback,
  such as a listing.
- **Route.** `POST /hooks/<token>/<name>` is outside operator auth; the
  token is the credential. The route answers 404 for an unknown token or
  name, 405 for another method, 429 over the row's `rate_per_minute` (a
  token bucket per instance and webhook), 413 for a body over
  `max_body_bytes`, 401 for a missing or wrong signature or a stale
  timestamp, 400 for a kept
  header that repeats or holds a control character, and 503 while
  webhooks are off, the signing secret or public key is unset, this node runs no guest
  for the instance, or the instance already holds 10,000 waiting requests.
  A stored request gets 204. The body of a refusal says no more than its
  status.
- **Signature.** An `hmac-sha256` row computes HMAC-SHA256 of the raw body
  under the secret setting it names and compares it in constant time with
  the signature header (after its prefix, decoded as hex or base64). The
  header must appear exactly once. An `ed25519` row checks an Ed25519
  signature under the public key in the setting it names (32 bytes as hex
  or base64). With a `timestamp_header`, the signed message is that
  header's text followed by the raw body, and the time, in decimal Unix
  seconds, must be within the row's tolerance of the host's clock.
- **Answered requests.** See [Answering a webhook](#answering-a-webhook)
  for rows with `respond = true`, which store nothing.
- **Stored request.** The host keeps the body as sent, `content-type` and
  the row's `headers` (lowercase), and when it arrived, for the row's
  `retention_secs`. Requests are stored in the library database in chunks
  that fit every database profile.
- **Pull.** `pull(name, { batchSize, visibilityTimeoutMs })` leases up to
  `batchSize` (1 to 100, default 10) waiting requests, oldest first, and
  hides them from other pulls for the visibility timeout (default one
  minute, at most 12 hours). A page also stops at 4 MiB of bodies. Each
  message carries `leaseId`, `timestamp`, `attempts`, `headers` and `body`
  (bytes). `missed` is true once after requests expired unread or were
  dropped at the cap, so the plugin resynchronizes another way.
- **Ack.** `ack(name, { acks, retries })` deletes acknowledged requests
  and offers retried ones to the next pull at once, up to 100 leases in
  each list; a lease can't be in both. A lease that ran out is offered
  again on its own.
- **Wake.** A plugin may also export `webhookHandler`; after a request is
  stored the host calls its `delivered(name, waiting)` on a running guest
  (`webhookDelivered` in TypeScript, `webhook_delivered` in Python) so it
  can pull at once. The host doesn't start a sleeping guest for it. A
  storage plugin's feed is read on the next destination sync pass, which
  a stored request brings forward.
- **Consent.** Each row adds its own `webhook:<name>` token to the consent
  request. The binding and the public route serve only the rows approved:
  a request for another is not found, even when a URL from an earlier
  grant still exists, and `env.WEBHOOKS` fails with `not_found` for its
  name. A plugin with none of its webhooks approved does not start.

### Answering a webhook

Some services expect the answer to their request to carry a result, or to
prove that the endpoint handles their requests, within a few seconds. A
row with `respond = true` is for those. The host checks the request as
above, starts the plugin if it sleeps, hands it the request and sends its
answer back. Nothing is stored.

```toml
[vars]

[[settings]]
key = "sender_public_key"
type = "string"

[[webhooks]]
name = "commands"
respond = true
[webhooks.signature]
scheme = "ed25519"
header = "x-signature"
timestamp_header = "x-timestamp"
public_key_setting = "sender_public_key"
```

```ts
async webhookRequest(request: IncomingWebhookRequest): Promise<Response> {
  const command = JSON.parse(new TextDecoder().decode(request.body));
  if (command.type === "check") return Response.json({ type: "ready" });
  await this.env.WORK.send(command); // longer work goes to a queue
  return Response.json({ type: "accepted" });
}
```

- **Request.** `WebhookHandler.respond` gets the row's `name`, the kept
  `headers`, the raw `body`, when the request arrived and the `deadline`
  by which the host stops waiting. It is only called after the signature
  passed, so a request with a bad one never starts a plugin. The host
  knows nothing about what the body means: a sender's handshake or test
  request reaches the plugin like any other.
- **Answer.** A status of 200 to 299 or 400 to 599, a body of at most
  256 KiB (`maxWebhookResponseBytes`), and a content type of JSON, plain
  text or XML. The host sets every other header, including `no-store`,
  `nosniff` and a policy that lets a browser run nothing from it.
- **Time.** `response_timeout_ms` (2.5 seconds by default, at most 10)
  covers starting the plugin and its handler. Past it the sender gets 504.
  A plugin that is still starting then keeps starting, so the sender's
  next try finds it awake.
- **Failure.** A handler that fails, isn't there, or gives an answer
  outside these rules gets the sender a bare 503, and the reason goes to
  the log.
- **Repeats.** The host doesn't remember these requests. A sender that
  retries reaches the plugin again. So does anyone replaying a captured
  request: within the tolerance for a rule with a `timestamp_header`, at
  any time for one without. A plugin whose work must happen once keeps the
  sender's request id in `KV` or its database.

> [!NOTE]
> The route takes requests on a node that runs the instance. In a library
> with several nodes, point `integrations.public_origin` at one that runs
> the plugin; elsewhere the route answers 503 and the sender retries.

## Network grant (`env.NETWORK`)

Every `open` carries `Bindings.network`, the network grant in effect, so a
plugin can tell an unapproved destination from an unreachable one and
say so. It is feedback only: the host enforces the grant whatever the
plugin does with it.

| Field | Meaning |
| --- | --- |
| `outbound` | False when the network is denied |
| `domains` | Fetch entries in effect (`host`, `*.host`, `host:port`, `*`), including approved setting destinations |
| `tcp` | Raw TCP destinations as `host:port`, one per port |
| `settings` | One row per [network setting](capabilities.md#network-settings): `key`, `network` (`fetch` or `tcp`), `destination`, `state` (`approved`, `pending`, `unset` or `invalid`) and `error` |

TypeScript and Python read it as `env.NETWORK`; Rust reads
`Bindings::network`. No declared binding may be named `NETWORK`.

A connection the grant does not cover fails with `network_not_granted`.
`details.destination` names the `host:port`, and `details.setting` names
the network setting whose destination awaits approval, when one does:

- a refused `fetch()` answers `403` with an `x-bookclerk-error:
  network_not_granted` header and a JSON body
  `{"error": {"code", "message", "details"}}`;
- a refused `connect()` or native socket fails with that code (the native
  socket proxy answers `403` with the same body);
- a refused pushed socket (`env.SOCKETS.connect`) rejects with the typed
  error.

Tell the operator to approve the destination on the plugin's consent
form; don't retry until the grant changes.

## Host values (`env.HOST_ENV` and `env.HOST_FILES`)

A plugin that declares [values from the host](capabilities.md#values-from-the-host)
receives the approved ones on every `open`, as two read-only maps of
strings:

| Binding | Wire field | Keys | Values |
| --- | --- | --- | --- |
| `HOST_ENV` | `Bindings.hostEnv` | The `[capabilities.host_env]` names | The value of `BOOKCLERK_PLUGIN_<ID>__<NAME>` on the host |
| `HOST_FILES` | `Bindings.hostFiles` | The path as the manifest writes it, even when the operator points it elsewhere (a folder's files as `<folder>/<file>`) | The file's UTF-8 contents |

```ts
const profile = this.env.HOST_ENV?.AWS_PROFILE ?? "default";
const credentials = this.env.HOST_FILES?.["~/.aws/credentials"];
```

- A name whose variable is unset, a file that is missing, unreadable or
  not UTF-8, and anything the operator did not approve is absent. A
  binding with nothing in it is absent too.
- Both come from the host alone; the guest can't change them. Each
  `open` carries the values as the host read them then, so a later
  invocation never sees a value the operator has since revoked.
- Limits (schema constants): `maxHostEnvValueBytes` (8 KiB per value),
  `maxHostFileBytes` (16 KiB per file), `maxHostFilesTotalBytes` (32 KiB
  in all) and `maxHostFileEntries` (64). Entries past them are left out.

TypeScript and Python read them as `env.HOST_ENV` and `env.HOST_FILES`;
Rust reads `Bindings::host_env` and `Bindings::host_files`. No declared
binding may be named `HOST_ENV` or `HOST_FILES`.

## Entrypoint methods

The methods each capability entrypoint answers, by capability.

### Common

| Method | Purpose |
| --- | --- |
| `describe` | Identity, version, capabilities, brand (`metadataJson`) |
| `shutdown` | Graceful teardown |
| `health` | Connectivity and config check |
| `diagnose` | Human-readable CLI probe lines |
| `cliDescribe` | Declared CLI command schema (`CliSchema`) |
| `cliInvoke` | Run a declared command (`CliInvokeParams` → `CliInvokeResult`) |
| `oidcClients` | Bookclerk-as-IdP relying-party templates (`OidcClientTemplate[]`; empty when unused) |

Role contexts carry the instance's effective settings (schema defaults
under the document) as JSON: the same object the guest sees as
`env.CONFIG`.

The optional `metadataJson` field `cli` may embed the same schema as
`cliDescribe`. Prefer advertising capability `cli` and implementing both
methods.

You may also mirror the schema in `plugin.toml` under `[cli]`, so
`bookclerk plugins <id> --help` works without spawning the plugin. At
invoke time, `describe` and `cliDescribe` remain authoritative.

### Plugin CLI

Host commands that apply to every plugin stay on Bookclerk verbs
(`plugins list|info|diagnose|approve|enable|disable`, `integrations …`,
`auth …`). Plugin-specific commands are declared and invoked as:

```sh
bookclerk plugins <plugin-id> <command> [args…]
```

An example schema (JSON, `metadataJson` `cli`, or `cliDescribe`):

```json
{
  "commands": [
    {
      "name": "ping",
      "about": "Probe echo plugin",
      "args": [
        {
          "name": "message",
          "long": "message",
          "kind": "string",
          "required": false,
          "default": "hi"
        }
      ]
    }
  ]
}
```

`cliInvoke` params: `{ "command": "ping", "args": { "message": "hi" } }`.
Result: `{ "exitCode": 0, "stdout": "…", "stderr": "…", "json": … }`.

### Integration and remote-library capabilities

The handler family is derived from the declared entrypoints and triggers.
There is no `kind = "integration"`.

- Remote-library guests export `remoteLibrary` (and often `oidc` and
  `cli`).
- Event-driven guests declare `[[events.consumers]]`, and implement
  `event(batch)` on the default `BookclerkEntrypoint`.

| Surface | Notes |
| --- | --- |
| `event(batch)` | A typed `DomainEvent` batch (see below) |
| `remoteLibrary.health` / `diagnose` | Liveness and human-readable probe lines |
| `remoteLibrary.start` / `stop` | Background watchers |
| `remoteLibrary.scanLibrary` | `{ force: bool }` |
| `remoteLibrary.syncListening` | Listening progress snapshots; the host upserts them tagged with the plugin id |
| `remoteLibrary.listeningSessions` | `{ cursor }` → `{ items, cursor, more }`: the listening sessions the server kept, new or changed since `cursor` (empty for the beginning), at most `maxListPage` a page. Each item has `sessionId`, `externalUserId`, `asin` or `isbn`, `startedAtUnixMs`, `endedAtUnixMs` and `listenedSeconds` (pauses left out). The host keeps the returned cursor and sends it back, and asks again at once while `more` is true. The same `sessionId` sent again replaces what was stored, so a plugin may repeat a session. The host goes back to an empty cursor when somebody is linked and once a week. Optional: the default answers `unsupported` |
| `remoteLibrary.pollEvents` | `{ ackFollows: bool }` → observed external users. The host polls after `start`, and kicks off **core** workflows (such as claim tickets). The plugin stays unaware of the portal and tickets. The host sends `ackFollows: true`; older hosts send no params, which read as `false` |
| `remoteLibrary.ackEvents` | `{ externalUserIds }`: the users a `pollEvents` reply carried that the host accepted (their claim tickets minted). A user the host could not accept is left out and comes back on the next poll. A plugin polled with `ackFollows: true` keeps returning a user until it is acknowledged, so a reply lost on the way is answered again. Each user may arrive more than once; the default does nothing |
| `oidc.authenticateUser` | `{ username, password }` → external user (when `oidc` is exported) |
| `cli` | Declared under `[cli]` / `entrypoints = ["cli"]` |

`event(batch)` receives a typed
[`DomainEvent`](../../packages/plugin-sdk/src/plugin.ts) batch: `eventId`,
`eventType`, `schemaVersion`, correlation and causation, `source`,
`deduplicationKey`, `deliveryAttempt`, and a bounded payload.

- Each `EventMessage` records `ack`, `retry`, `reject`, `deadLetter` or
  `suspend`.
- A `suspend` parks a checkpoint. The next delivery copies
  `checkpointJson`, `checkpointSchemaVersion`, `invocationSequence` and
  `resumePending`.
- `wakeOnEventType` and `wakeOnFilterJson` ask the host to wake on a
  matching later event (empty means timestamp-only).
- Host delivery is at-least-once, so guests must be idempotent on
  `deduplicationKey`.

### Event consumers

Declare durable consumers in `plugin.toml`. Leave them out to receive
**no** outbox deliveries (fail closed):

```toml
[[events.consumers]]
type = "book_acquired"
schema_versions = [1]
supports_suspend = false
reason = "Tells your player to look for the new book."   # shown on the consent screen
# required = true              # the plugin can't run without it; needs a reason
# identity = { reason = "…" }  # also ask who each event is about
# resource_class = "network"   # default; the only accepted value today
# filter = { source = "audible" }
# max_retries = 5
# message_retention_period = 86400   # seconds; 60..=1209600, default 1 day
```

- Any `[[events.consumers]]` row needs an `event(batch)` handler on the
  default export.
- `reason`, `required`, `identity` and `from` shape what the operator is
  asked (see
  [`[events]`](manifest.md#events-events-a-plugin-receives-and-sends)). An
  operator may turn down an event that isn't required.
- The optional `resource_class` (default `"network"`, currently the only
  accepted value) is copied onto `event_deliveries`. A typo or `cpu` is
  rejected when the manifest is checked, and skipped (fail closed) at
  dispatch.
- The optional `filter` is a host-owned JSON object. The dispatcher
  matches **payload object key equality** only (no plugin-provided code
  or CEL).
- The optional `message_retention_period` is how long, in seconds, a
  delivery may wait without being handed to the plugin before the host
  expires it (see [Retention](#retention-of-undelivered-events)).
- Echo and Audiobookshelf may leave both out (defaults).

### Who an event is about

A delivery names the patron, the store account or the holder only when the
row has `identity` *and* the operator approved it. Otherwise the plugin gets
the event without:

- the envelope's `accountId`, `correlationId` and `causationId`, which are
  empty;
- the payload keys in this table, which are gone rather than `null`;
- the account id inside `reason` and `detail`, which reads `[account]`.

| Events | Keys that need identity |
| --- | --- |
| `book_queued`, `book_download_started`, `book_acquired`, `book_acquire_failed`, `book_acquire_reset` | `accountId` |
| `holding_added`, `holding_removed`, `holding_access_ended`, `holding_access_restored` | `holder`, `holdingId` |
| `wishlist_added`, `wishlist_updated`, `wishlist_removed` | `identityId`, `userId` |
| `follow_added`, `follow_updated`, `follow_removed` | `subjectKey` |
| `progress_started`, `progress_updated`, `progress_finished`, `reading_status_changed`, `rating_saved`, `rating_removed`, `review_saved`, `review_removed` | `userId` |
| `progress_synced` | `identityIds` |
| An event of a plugin | `identity` |
| `edition_linked`, `edition_updated`, `ingest_batch_finished` | None |

### How events are delivered

**The subscriber catalog.**

- Each host heartbeats into `event_subscriber_nodes` the plugin instances
  its deployments run (`present` or `placed` on that node) and the
  integrations currently loaded. An instance's row is keyed by
  `(node_id, plugin instance id)`, so two instances of one plugin each get
  their own copy of an event. A plugin without an instance is keyed by its
  canonical PluginKey, not the display alias.
- The deployment decides whether an instance subscribes, not its process.
  An instance that is deployed but not running (still starting, or failing
  to spawn) keeps its enabled row, so matching events get a delivery for it
  at publish time; the delivery waits as `pending` until the instance runs.
  Subscriptions are the consented `[[events.consumers]]` and
  `[[queues.consumers]]` rows of what the deployment would run: the active
  installed version and its grant, or the discovered manifest for a
  plugin with no library install.
- Installation, deployment, configuration and grant changes refresh subscriber
  membership. Deployment reconciliation also checks for changes when a node
  misses a wakeup. A separate 20-second heartbeat renews the verified rows.
- Delivery wakes and backlog batches dispatch or claim work.
- To measure idle catalog writes with trace logging, sum `catalog_upserts`
  and `catalog_heartbeat_writes` by `node_id` over the sampling interval.
  The delivery worker emits `empty_claims` and `claimed_deliveries` per
  completed claim, so the same sample measures empty claims per leased delivery.
- The catalog key is the node id from `node-identity.json`. Nodes don't
  delete catalog rows they lack.

#### Retention of undelivered events

A delivery does not wait forever. Like a Cloudflare Queues message, it has
a retention period, so an instance that is deployed but not running stops
piling up work.

- The period is the consumer's `message_retention_period` (60 seconds to
  14 days), or one day when the consumer names none. It never exceeds
  `[events].retention_days`.
- A delivery expires when it has been due for longer than that period and
  was never handed to the plugin. Its state becomes `expired`, not
  `dead_letter`. A delivery that was leased, retried, suspended or is
  resuming does not expire; `max_retries` and dead letters govern it.
- Expiry is best effort. The hourly `maintenance.events` duty expires
  deliveries, scanning about 10 000 rows a run and resuming where it
  stopped, so a delivery can outlive its period by an hour or more and can
  still be leased until the sweep reaches it. Retention bounds a backlog;
  it is not a delivery deadline, and the lease path does not check it.
- A subscriber with no live catalog row (for example, while every node
  that runs it is down) waits the full `[events].retention_days`, since
  its declared period cannot be read.
- Expired rows stay until `[events].retention_days` passes, as the record
  of which events an instance missed. A plugin catches up after a gap with
  [`env.EVENTS.read`](#reading-past-events-enveventsread), which names
  those events in `expiredEventIds`.
- Deliveries for the host's own consumers (`host:` and node queues) never
  expire.
- A plugin is live when any heartbeating node (60 s TTL) has it enabled.
  Matching subscriptions are the union of those enabled rows.

**Dispatch.**

- The dispatcher `INSERT OR IGNORE`s deliveries for pending events, one
  atomic operation per `(event_id, plugin_id)`, with receipt
  `dispatch-{event_id}-{plugin_id}`.
- It **also** late-joins already-`dispatched` events through a
  missing-pair anti-join (receipt `reconcile-{event_id}-{plugin_id}`). An
  unchanged live catalog with no missing pairs does a bounded empty
  `SELECT` and zero dispatch writes.
- This node's catalog heartbeat runs **before** that reconcile, so a
  catch-up page can't starve the 60 s TTL.
- Each tick dispatches at most 32 pending outbox rows.
- A dispatch error clears the empty-reconcile skip cache. A bounded
  reconcile still runs at least every 60 s as a backstop.

**Suspend and wake.**

- After its dispatch step, each tick always runs a claimed wake slice (a
  UUID fence token, not the node id), even when undispatched rows remain.
- Accepting a wake clears `wake_event_type`, `wake_filter_json` and
  `wake_grants_json`, so a retry isn't woken again.
- A `suspended` result is accepted only when a subscription matches that
  exact `(type, schema_version)` and sets `supports_suspend = true`.
  Otherwise it is stored as a permanent reject.
- A non-empty `wakeOnEventType` must also match a declared subscription
  type.
- The host derives wake grants from those subscriptions: `schemaVersions`,
  plus the intersection of `sub.filter` and `wakeOnFilterJson`. An empty
  requested filter keeps the subscription filter, and can't broaden it.
  Waiting on an event doesn't grant a new binding.
- Publish commits `wake_pending` and returns. The dispatcher claims
  bounded wake slices, so producer latency doesn't track the number of
  sleepers.
- The wake page size follows the negotiated `maxBinds` (at least 999), so
  `IN (…)` and the fenced sleeper UPDATE stay under the bind cap. The
  UPDATE includes `EXISTS (wake_pending ∧ lease owner)`.

#### Host events

Only the host publishes these events. Each one states a single fact, and
its name says which: a consumer that wants failed downloads subscribes to
`book_acquire_failed` and never filters on a status field. The reasons are
in the [event names ADR](../adr/host-event-names.md). Fields in a payload
that can be unknown are `null` rather than left out.

##### Acquire events

These follow the acquire state of an edition. Each is written in the same
transaction as the state.

| Event | Published when |
| --- | --- |
| `book_queued` | A book waits for its download. |
| `book_download_started` | Its download began. |
| `book_acquired` | Its files are in the library: downloaded from a store, uploaded, imported from storage, or taken from another library. |
| `book_acquire_failed` | The last attempt failed. `reason` says why, with secrets redacted, in at most 1,024 bytes. |
| `book_acquire_reset` | The book is back to not acquired, for example because its files are gone. |

The payload names the book by its edition (`editionId`), `source`, `asin`,
`isbn` and `accountId`. `book_acquired` adds the written `pathKeys`, never
media bytes. The edition is also the event's correlation and ordering key,
and the envelope's `source` is the plugin key of the book's storefront. No
acquire event names the holding, the copy of an account, patron or branch
that acquired the edition.

A write that only repeats an acquire already announced publishes nothing.
A book acquired again after it was queued, reset or failed publishes a new
`book_acquired`. The host decides this inside the write, in the order
writers take the edition's lock, so two concurrent writes of the same
acquire publish one event. Delivery is still at least once, so a consumer
must tolerate seeing an event again.

A write is recorded only while its holding still holds the edition: one
read before a revoke or rescan removed the holding changes nothing and
publishes no event.

##### Upload and intake events

When an [upload](../server/uploads.md) or a storage intake batch reaches a
final state, the host writes `ingest_batch_finished` in the same
transaction: `batchId`; `state`, one of `done`, `failed` or `cancelled`;
`source`, `upload` or `intake`; `intakeInstance`, the storage instance an
intake batch read, else `null`; and `detail`, why it failed, else `null`.
The envelope's `source` is `core.import`. Each file's outcome stays with
the batch: read `GET /api/uploads/{id}`. Every book the batch stored also
publishes `book_acquired`.

##### Edition events

Recording a store listing publishes these in the same batch as its rows:

- `edition_linked` (`editionId`, `listingId`) when a listing is first
  stored or now sells another edition (an Administrator's pin publishes it
  too, with `edition_updated` for the edition the listing left; each pin
  publishes again, even back to an edition the listing sold before);
- `edition_updated` (`editionId`) when the listing filled a missing
  subtitle, publication date or duration on its edition, and once a
  listing's credits and series (written in batches after the link) are
  stored for a work, expression or edition that had none, while some
  listing of any edition of that edition's work is held (a catalog answer
  that fills credits on a held work announces them too, even through an
  edition nobody holds);
- `edition_updated` when a held work's description, subjects or categories
  change. The event names one held `editionId`. Its `fields` array names
  the first changed field in that order, for example `["description"]`.
  One event refreshes the whole work.
- `edition_updated` (`editionId`, `fields: ["language"]`) when enrichment
  supplies a missing language for an edition's recording or text and the
  library holds a listing of the work.
- `edition_updated` (`editionId`, `fields: ["chapters"]`) when the
  chapters an edition plays change: a new chapter claim from an acquire,
  or an Administrator's edit or pin (see
  [Chapters](../server/playback.md#chapters));
- `edition_updated` (`editionId`, `fields: ["transcript"]`) when the words of
  an edition's [transcript](../server/media.md#words-of-a-transcript) are
  stored, or removed because the transcript is gone. The words themselves
  are in no event.

##### Holding events

| Event | Published when |
| --- | --- |
| `holding_added` | An account, a patron or a branch library holds a listing it did not hold before, or holds it again after it was removed. |
| `holding_removed` | A holder no longer holds the listing: a scan no longer lists it (see [Paged scans](#paged-scans)), the account was revoked or remapped to another id, or a branch no longer shares the title. |
| `holding_access_ended` | A scan reports that the store ended the holder's access to a listing it still holds, such as a membership title leaving the catalog. |
| `holding_access_restored` | The store gave that access back. |

The payload has `listingId`, `holder` and `holdingId` (the two access
events leave `holdingId` out), and names the book by ids a plugin can look
up: `editionId`, `marketplace`, `productId` (the store's own id), `asin`
and `isbn`. A branch's holder is `node:<node id>`. The envelope's
`account_id` is the account for an account holder and empty otherwise, and
its `source` is the plugin key of the listing's store.

Each daemon's search index consumes these with `book_acquired` to keep its
node-local index current (see
[Search index](../internals/jobs.md#search-index)).

##### Wishlist and follow events

The library publishes these, and the reading events below, after the write
they describe. They are best effort: a failed publish is logged and the
write stands.

- `wishlist_added` when someone wishes for a book, or wishes again for one
  they had removed;
- `wishlist_updated` when an open wish changes: it names another recording
  or work, or the stores that sell it and their prices were looked up;
- `wishlist_removed` when a wish is withdrawn, is folded into another wish
  for the same book, or is deleted with its user.

Their payload is `requestId`, `identityId` (the portal identity that
wished), `userId` (that identity's patron, null when it has none), `origin`,
`originPlugin`, `workId`, `previousWorkId`, `editionId`, `title`, `authors`,
`asin` and `isbn`. A removed wish still names its book. `previousWorkId` is
set on a `wishlist_updated` whose wish now stands for another work, or took
over a wish for one.

`origin` and `originPlugin` say who made the change, as on the
[reading events](#reading-events): `store` is a patron's want-to-read list
there. Wishes have one more origin, `host`: Bookclerk made the wish from a
follow, looked it up in the stores, or removed it with its user. `plugin`
is a plugin that wished for the patron through
[`env.ACTIVITY`](#what-patrons-do-envactivity).

- `follow_added`, `follow_updated` and `follow_removed` when someone
  follows a series or a person, changes how they follow it, or
  stops.

Their payload is `subjectKey` (`operator`, `user:{id}` or `portal:{id}`),
`entityKind` (`series` or `person`), `entityId`, `name`,
`origin` and `originPlugin`.

##### Reading events

What a patron does with a book, whether they listen to it or read it.

| Event | Published when | Fields of its own |
| --- | --- | --- |
| `progress_started` | A play session opens. | The progress fields below. |
| `progress_updated` | A session closes, progress is set outright, or a finished book is marked unfinished. | The progress fields below. |
| `progress_finished` | A patron reaches the end of an edition or marks the work finished. | The progress fields below. |
| `reading_status_changed` | A book moves to another reading shelf or off its shelf, or the days it was started or finished change. | `status` (`want_to_read`, `reading`, `read` or `did_not_finish`), `startedOn`, `finishedOn` |
| `rating_saved` | A rating is given or changed. | `overall`, `performance`, `story`, in stars from 0.5 to 5 |
| `rating_removed` | Every rating of the book is cleared. | None |
| `review_saved` | A review is written or edited. | None: a review's words are never in an event. |
| `review_removed` | A review is deleted. | None |

Every reading event has `userId`, `workId`, `origin` and `originPlugin`.
`origin` says who made the change:

- `patron`: the patron, in Bookclerk or in a player app signed in to it;
- `store`: a [store sync](../server/stores.md#store-sync) read it from the
  patron's store account, and `originPlugin` is that store's plugin key;
- `library`: a library the patron is linked to sent it;
- `plugin`: a plugin made it for the patron through
  [`env.ACTIVITY`](#what-patrons-do-envactivity), and `originPlugin` is that
  plugin's key;
- `import`: an import of another program's library, or the command line.

A plugin that also writes reading state reads `origin` and `originPlugin`
to leave its own changes alone.

The progress fields are `editionId`, `mediaKind` (`audio`, `ebook` or
`print`), `sessionId`, `fraction` (0 to 1), `positionMs` and `durationMs`.
`fraction` means the same for every kind of book, while `positionMs` and
`durationMs` are for audio. A mark on the work as a whole names no
edition, session or place. The position reports of a session that goes on
publish nothing.

`progress_synced` (`provider`, `identityIds`) reports a listening sync from
another server that changed a stored row's owner, matched book or work,
authors, start, quarter or finish. The envelope's `source` is the
integration that synced, and `identityIds` names the portal identities
whose rows changed. A sync that changes none of these publishes nothing.

Two host consumers read these events: Discover refreshes shelves (see
[Discovery design](../internals/discovery.md#taste-events)), and store
sync sends a patron's own changes to their stores (see
[Store sync](../server/stores.md#store-sync)).

**Leasing.**

An event is a fact that fans out: every subscribed instance gets its own
delivery, and subscribers never compete for one. A delivery is *leased*,
which only picks the node that runs that subscriber's copy. A job is a
command with one handler, and is *claimed* (see
[Durable job queue](../internals/jobs.md)).

- The producer's `ordering_key` is stored on the envelope, and copied
  verbatim onto each delivery.
- Each VPS leases only deliveries for instances loaded on that process,
  **and** only events its node-local catalog matches (type, schema
  version, filter).
- The host evaluates catalog JSON filters, then compare-and-sets a
  concrete delivery id inside a generic atomic plan.
- `[events.concurrency]` (default 1) is the number of local delivery
  workers **and** the library-wide maximum of `running` deliveries per
  `(plugin_id, resource_class)` (`network` today). It is enforced at
  lease time with a named transaction lock per plugin and class, so two
  VPSes can't over-admit under `READ COMMITTED`.
- FIFO per ordering key stays. Unrelated keys are only blocked by that
  cap.

**Running.**

- The delivery worker heartbeats the lease during `event(batch)`
  (`lease/3`).
- A fence loss or an operator `cancel_requested` cancels the in-flight RPC
  (including workerd and native).
- An expired-lease reclaim restores `resume_pending` when
  `checkpoint_json` is set.

See [Jobs](../internals/jobs.md).

### Storefront capabilities

Export `storefront` (there is no `kind = "source"`). The typed Cap'n
methods on [`ContentSource`](../../packages/plugin-sdk/src/plugin.ts) and
`StorefrontEntrypoint` are:

| Method | Notes |
| --- | --- |
| `login` | Password storefronts. Params include `pluginDataDir`, marketplace, label, email and password. Result: `{ account, credentials? }`. The host seals the credentials (`provider = plugin id`) and upserts the account row |
| `loginStart` / `loginRequest` / `loginComplete` | Browser sign-in (Audible). Start gets the host's `signIn` offer and returns `{ sessionId, url }`; the host forwards each browser request under the offered path to `loginRequest`; complete returns the login result (see [Browser sign-in](#browser-sign-in)) |
| `scan` | Returns one page of one account's library (see [Paged scans](#paged-scans)). Params carry `pluginDataDir`, `accountId`, filters, that account's host-injected `credential` (`{ accountId, credentials, refreshKeptElsewhere }`, the credentials as opaque JSON bytes; **no** library database path), `cursor` and `syncToken`. The reply is a `ScanPage` of `books[]` records (see [Book records](#book-records)); the host stores them with `source` forced to the plugin id |
| `searchCatalog` | `{ query, region, limit, page, sort, field }` → `CatalogHit[]` (see [Book records](#book-records)). A `limit` of `0` means the storefront's default page of 20 hits; an empty query returns `[]` |
| `catalogDetail` | `{ productId, isbn? }` → `{ found, hit }`: the full record for one product (description, narrators, runtime, genres). The host calls it only on a store that declares `detailByProductId` (for its own product ids) or `detailByIsbn` (which also answers a bare ISBN, sent in both fields) |
| `fetchTitle` | The host injects `credentials` from `encrypted_secrets` (and `refreshKeptElsewhere`; see [Refreshed credentials](#refreshed-credentials)). The plugin returns a `PlainFetch` of **plain** files (DRM guests decrypt before returning) as streamed bodies, never paths (see [Streamed fetches](#streamed-fetches)): `mediaKind`, the carrier it fetched, which must be in its declared [`fetches`](#declaring-media); `files`, at most `maxFetchedFiles` (512), each `{ key, role, body, startOffset, size?, validator?, contentType?, title?, durationMs? }` with `key` a stable name of 1 to 64 bytes of `[a-z0-9-]` that no other file repeats and that is not a Windows device name (`con`, `prn`, `aux`, `nul`, `com0`-`com9`, `lpt0`-`lpt9`) and `role` `part` (ordered pieces), `whole` (the edition in one file, such as an M4B), `cover`, `catalogRecord` (the store's own record of the title as JSON, sent when `fetch.saveMetadataJson` asks, stored as `<name>.metadata.json`) `annotations` (the account's clips and bookmarks as JSON, sent when `fetch.downloadClipsBookmarks` asks, stored as `<name>.clips.json`), `companionPdf` (the PDF that comes with the title, sent when `fetch.downloadPdf` asks; see [Companion PDFs](#companion-pdfs)) or `archive` (a ZIP or tar of parts as the store hands it out: the host expands it in the confined media worker under the fetch's byte budget, and its audio entries, in entry-name order and titled by file name, become `part`s in its place, except that an archive that is the reply's only audio and holds a single M4B gives that M4B as the `whole` file, keeping its chapters; other entries are dropped, and so is a video with no audio track (a trailer named `.mkv` or `.webm`), and an archive with no audio, or with an audio entry the worker refused (corrupt, too large, unwritable), fails the fetch; operating-system bookkeeping files such as `__MACOSX/` are ignored); a bad or repeated key refuses the whole reply; `chapters`; `chapterKind`, what those markers are (`chapters` for the book's own chapters, `tracks` for track or file markers, `unknown` when the store does not say), which decides how the host ranks them against other chapter sources; and `leadInCutMs` and `tailCutMs`, the milliseconds of the store's own timeline the plugin cut from the start and end of the audio it returns (a brand intro and outro), 0 when it cut nothing: the host records them with each copy it stores and shifts listening positions by them in [store sync](../server/stores.md#store-sync), and ignores either one over ten minutes. A reply lists `part`s (and `archive`s) or one `whole` file, never both, and at most one `cover`, `catalogRecord`, `annotations` and `companionPdf` file; the reply to `fetch.recordsOnly` lists only a `catalogRecord` and an `annotations` file (see **Store records alone** under [Catalog search capabilities](#catalog-search-capabilities)). `pdfUrl` is retired: the host ignores it and never requests an address a plugin names. `fetch.retainAaxFile` is retired: hosts always send `false`. The host acquires audio editions only today. When the store throttles the account, fail with `rate_limited` (and `details.retryAfterMs` when the store said how long): the host pauses automatic downloads on that account (see [`[acquire]`](manifest.md#acquire-download-pace)). A native Rust storefront whose store reports throttling only in words can test the refusal text with `bookclerk_storefront::is_throttle_reason` |
| `purchaseHint` | Purchase link and, when `withPrice` is set, the live price of one title. `null` when the store does not sell it. `lookup` says how the host names the title (see [Price lookups](#price-lookups)) |
| `purchaseHints` | The same for several titles in one call (`{ queries }`, one answer per query in order). The default in every SDK asks `purchaseHint` for each query, four at a time, those with a product id first, and stops starting lookups after 4 s, marking the rest `incomplete` (see [Price lookups](#price-lookups)), so the host's batch gets what the store managed; a store whose catalog prices many products per request (Audible's `products?asins=` takes fifty, Chirp's GraphQL takes aliased ids) overrides it to make one request, so a page of Discover cards costs one call per store |
| `qualityOffers` | `{ accountId, credentials?, sourceConfig, titleIds, fetch, refreshKeptElsewhere }` → `{ offers, refreshedCredentials? }`: which stream the account would download for each title today, without downloading (see [Quality offers](#quality-offers)). The host calls it only on a store that declares `catalog.qualityOffers` |
| `listSeries` | `{ storeSeriesId, name?, region, page, limit }` → `EntityListing`: one page of the books of a series, by the id your hits carry as `SeriesEntry.storeSeriesId` (see [Series and people listings](#series-and-people-listings)). The host calls it only on a store that declares `catalog.seriesListing` |
| `listContributor` | `{ storeContributorId, name?, role, region, page, limit }` → `EntityListing`: one page of a person's books, by the id your hits carry as `Credit.storeContributorId`. The host calls it only on a store that declares `catalog.contributorListing` |
| `listFeeds` | `()` → `FeedList`: the ranked lists the store publishes with its current settings, such as a bestseller list or its deals (see [Feeds](#feeds)). The host calls it only on a store that declares `catalog.feeds` |
| `readFeed` | `{ feedId, region, cursor, limit }` → `FeedPage`: one page of a feed in rank order. The host calls it only on a store that declares `catalog.feeds` |
| `readPersonalState` | `{ accountId, credential, productIds, syncToken, cursor, fields }` → `{ entries, nextCursor, syncToken, refreshedCredentials? }`: the account holder's own listening position, finished flag, ratings, review, reading status and reading dates per title (see [Personal state](#personal-state)). The host calls it only on a store that declares `catalog.personalReads` |
| `writePersonalState` | `{ accountId, credential, changes }` → `{ outcomes, refreshedCredentials? }`: save the account holder's changes on the store, one outcome per change. The host calls it only for fields the store declares in `catalog.personalWrites` |
| `listWantedTitles` | `{ accountId, credential, cursor }` → `{ titles, nextCursor, refreshedCredentials? }`: one page of the titles the account holder wants to read, which the host keeps in step with that patron's wishlist (see [Wanted titles](#wanted-titles)). The host calls it only on a store that declares `catalog.wantedTitles` |
| `refreshCredentials` | `{ accountId, credentials, sourceConfig, refreshWithinMs }` → `{ refreshedCredentials?, validUntilUnixMs? }`: renew the sign-in now when its access token expires within `refreshWithinMs` (`0` only an expired one; the largest value always), and say when the token now held expires. The host calls it ahead of expiry, before it uses an account it signs in itself, one call at a time per account (see [Refreshed credentials](#refreshed-credentials)). It must not license or download. The default in every SDK fails with `unsupported`; fail with `unauthorized` when the store refuses the sign-in |

#### Browser sign-in

A storefront that signs in through the browser declares
`bindings.oauth = true` and implements `loginStart`, `loginRequest` and
`loginComplete`. It never binds a listener: the host serves the sign-in on
the library's own origin, so it works wherever the person's browser
reaches the library (a domain name, a local address, a branch, the hosted
demo).

1. The host calls `loginStart` with `LoginParams.signIn`: `path`, a prefix
   such as `/api/portal/sign-in/<token>` (no trailing slash, the token 128
   random bits), and `origin`, the library's public origin when the
   operator pinned one (empty otherwise). An empty `path` means the host
   cannot serve a browser sign-in (the CLI); fail with `unsupported`.
   Before the person sees any of the plugin's pages, the host shows one of
   its own that names the plugin and says never to enter a Bookclerk
   password there; its button leads to `url`.
2. The guest answers `{ sessionId, url }`. `url` is a path under `path`
   to serve its own pages there (Audible proxies Amazon's sign-in this
   way), or the provider's own `https://` page when the provider redirects
   back to `origin` + `path` + something. The provider must return with a
   redirect: the host refuses a form another site posts. The host refuses
   any other URL.
3. The host forwards every browser request under `path` to
   `loginRequest({ sessionId, method, target, headers, body })` and serves
   the answer `{ status, headers, body, finished, form }`, in the manner of a
   Workers `fetch` handler. Set `finished` on the answer that ends the
   browser's part: the host then drops its body and shows the library's own
   last page, which leads the person back to where they started. The request never carries the library's cookies,
   `authorization`, `host` or forwarding fields, and is at most
   `maxSignInRequestBodyBytes` (1 MiB). Of the answer the host keeps only
   `content-type` and `location` (under `path`, or `https://`), at most
   `maxSignInResponseBodyBytes` (8 MiB), and serves it in a sandbox with an
   opaque origin, no referrer, no caching and no
   `Cross-Origin-Embedder-Policy` (so the store's own scripts and images
   load); it passes on no cookies, and logs show the path without its token.
   Only the person who started the sign-in is shown its pages. A form's
   answer page may reach the browser through a second request the guest
   does not see, so each `loginRequest` still arrives once.
   To ask for the store's user name and password yourself, answer with one
   [`form`](#sign-in-forms) instead of a page (`form` is an empty list
   otherwise).
4. The host calls `loginComplete({ sessionId })` at once; the guest
   resolves it when the browser flow has given it what it needs (an
   authorization code, say) and returns the account and credentials to
   seal. The host links the account and, unless `scanEnabled` is `false`,
   queues a [scan of it](../server/stores.md#the-first-scan). The path stops answering a minute after the login's time limit.

##### Sign-in forms

Password managers refuse to fill a sandboxed page, so a plugin that takes
the store's user name and password describes the form and the library
writes the page, outside the sandbox. `SignInResponse.form` holds at most
one `SignInForm`:

| Field | Meaning |
| --- | --- |
| `action` | Where the form posts (URL-encoded): a path under `signIn.path`. It arrives as a `loginRequest` |
| `note`, `error` | What the form asks for, and what went wrong, in the store's own words when it said so |
| `fields` | 1 to 16 fields, each `{ name, label, kind, value, options }`. `kind` is `username`, `password`, `choice` (with 1 to 64 `options`) or `hidden` |
| `submitLabel` | The label of the button that sends the form |
| `otherLabel` | A second button for another way to sign in. It sends the form unchecked, with `other=1` and without the `username` and `password` fields |

Every text is plain text of at most 1,024 bytes, and the library escapes
it. A `password` field may not carry a value, so ask again rather than
hand a password back. A form that breaks a rule is refused with `502`. The
library adds a line that asks for the store's account and not the
Bookclerk password, and refuses a password that is one of its own before
your `loginRequest` sees it. A `307` or `308` answer to the form is served
as `303`.

Calls run concurrently: `loginRequest` arrives while `loginComplete` is
still waiting. The default in every SDK fails `loginRequest` with
`unsupported`. `LoginParams.callbackBind`, `callbackIpc` and
`callbackPublicBase` are unused and always empty.

#### Price lookups

`searchCatalog`, `catalogDetail`, `purchaseHint` and `purchaseHints`
answer pages people are looking at, so the host does not hold them behind
other calls: up to three price calls and four searches or details run at
once in a plugin, also while a scan or a `fetchTitle` runs, and the rest
wait their turn. Keep no state
in a module variable that one of these calls would change under another. A
call whose page stopped waiting is cancelled.

Each `purchaseHint` query carries `lookup`, which says how to find the
title:

| `lookup` | The store should |
| --- | --- |
| `product` | Answer for its own `productId` alone |
| `isbn` | Answer for that exact `isbn`, or `null`. Never a title match. Sent only to a store that declares `catalog.priceByIsbn` |
| `asin` | Answer for that exact `asin`, or `null`, as for `isbn`. Sent only to a store that declares `catalog.priceByAsin` |
| `title` | Search by `title` and `authors` and return every priced listing the search matched |
| `unspecified` | Use any field, strongest first (older hosts) |

A title search answers with records rather than a single pick: return
`{ hint, records }` (TypeScript `PurchaseHintAnswer`; a dict of the same
shape in Python; `PurchaseHintResult.records` in Rust) where each record
is `{ record, hint }`, the listing's full `CatalogHit` and its prices.
`hint` stays the store's own pick for hosts that ignore records. The host
places each record in its library model by identifiers, credits and kinds,
and keeps only the recording the card is about, so a store never has to
tell a narration from a dramatisation of the same title. A bare hint is
still accepted and carries no records.

An answer without a hint says the store does not sell the title, and the
host keeps that for ten minutes. When the store could not finish looking,
because its time ran out or one request failed, set `incomplete` on that
answer: `{ hint: null, records: [], incomplete: true }` in TypeScript, the
same dict in Python, `untried_result()` in Rust. An incomplete answer may
carry the hint and records found so far. The page shows those, and the host
asks this store about the title again a few seconds later, without asking
the stores that did answer.

A `CatalogHit` and a `PurchaseHint` state what a listing costs:

| Field | Meaning |
| --- | --- |
| `priceCents`, `priceLabel`, `currency` | What the store asks, in the currency's own minor units: 499 is $4.99 in USD, and 600 is ¥600 in JPY, which has no smaller unit. A free listing has the label `FREE` |
| `listPriceCents`, `listPriceLabel` (hint only) | What someone without a membership pays, when the store tells it apart. On a hit that is `priceCents` |
| `memberPriceCents`, `memberPriceLabel` | What a member pays, when the store tells it apart |
| `regularPriceCents`, `regularPriceLabel` | The usual price while a sale open to everyone lowers it. Leave it out for a member discount |
| `saleEndsAt` | When that sale ends, as an RFC 3339 time, when the store says |
| `creditPrice` | Whole credits the store takes for it instead of money |
| `creditSale` | `accepted` or `refused` when the store says whether it takes credits for it |

Every field may be left out. The host drops a regular price that is not
above the price, a sale's end without a sale, and a credit price outside 1
to 1,000. It keeps what remains, with the
[price history](../adr/store-prices.md).

In Rust, a storefront returns records by overriding `purchase_hint_result`.
The default `purchase_hint_result` wraps `purchase_hint` and returns no
records. The default `purchase_hints_results` asks `purchase_hint_result`
for each query with the same four at a time and 4 s as `purchaseHints`; a
store with a bulk price endpoint overrides it too.

The host asks each store the strongest way it declared: by the store's
own product when the card names one, then by exact ISBN, then by exact
ASIN, then by title (see
[Discovery](../internals/discovery.md#store-links-and-pricing) for how
it evaluates the answers).

When the store answers **429**, return a `PluginError` with code
`rate_limited` and, when the store sent `Retry-After`, `details.retryAfterMs`
(`PluginError::rate_limited(message, retry_after)` in Rust; the TS and Python
SDKs take the same shape). The host then leaves that store's price lookups
alone for the time it said, else for a minute that doubles on each repeat
up to fifteen minutes, and shows the cards without a price meanwhile. Any
other failure of a price lookup is soft: the card has no price from that
store, and asks it again a few times. Fail `searchCatalog` the same way when
the store does not answer. The search page then names the store, while an
empty list says that nothing there matches.

> [!IMPORTANT]
> Plugins must not open `library.db` or read `master.key`. Don't put
> encrypted content keys on the wire: decrypt in the guest when needed.

#### Paged scans

The host scans one account at a time and asks for its library a page at a
time, so a large library never has to fit in one reply and a stopped scan
picks up where it left off.

1. The first call has an empty `cursor`. Each later call passes back the
   `nextCursor` of the page before. A page with an empty `nextCursor` is the
   last one.
2. An empty `syncToken` asks for a **full pass**: every title the account
   holds. A non-empty one is a token the plugin returned at the end of an
   earlier pass, and asks only for what changed since then (a **delta
   pass**).
3. On the last page, set `syncToken` to the token for the next pass (empty
   when the store has no change feed) and `complete` to true when the pass
   listed every title the account holds. A delta pass is not complete.
4. List titles the store reports gone in a delta pass as product ids in
   `removed`. `storePages` counts the store requests behind the page, for
   progress and diagnostics.

A page holds at most `MAX_SCAN_PAGE_BOOKS` (500) books and as many removed
ids; `cursor` and `syncToken` are at most `MAX_SCAN_CURSOR_BYTES` (4096)
bytes. Both are opaque to the host and never shown to anyone. The host
refuses a page that breaks a limit, returns a cursor it already returned
in the same pass, carries a book for another account or a blank product id,
and fails the scan.

The host keeps where each account stands in the `account_scan_state`
table:

- It saves `nextCursor` after writing each page. A scan that stops resumes
  from that cursor, with the token the pass started with, if the cursor is
  less than 24 hours old.
- It stores the last page's `syncToken` and sends it on the next pass, but
  asks for a full pass again when no complete pass has finished in seven
  days.
- A plugin that no longer accepts a cursor or token rejects the call with
  `invalid_cursor`. The host forgets both and restarts once as a full pass.
  If the first page of a resumed pass fails for another reason, the host
  forgets the cursor and restarts that pass once from the beginning. If the
  first page of a delta pass fails for another reason, the host restarts
  once as a full pass and keeps the stored token until that pass replaces
  it.
- A pass stops with an error after 10,000 pages.

A store with no change feed returns full passes with an empty `syncToken`;
a page number makes a fine cursor. A plugin that needs more state than one
token can keep it in its own [KV namespace](#kv-namespaces) or, for one
row per title, its own database (`[[databases]]`, sized with the helpers in
[Database limits](database-limits.md)). The first-party Libro.fm, Chirp and
GraphicAudio plugins do the latter through `ScanDelta` (the
`bookclerk-scan-delta` crate in Rust; `ScanDelta` in the TypeScript and
Python SDKs, with the same tokens): they keep a fingerprint of each title the last pass listed in a
`SCAN_STATE` database, and a delta pass sends only new or changed titles
plus the product ids that disappeared. Without the database they return
full passes.

The host keeps the account's holdings in step with the pass:

- It removes the account's holding of each `removed` product id.
- Each page marks the account's holdings of the products it listed with
  the pass's id, kept with the cursor so a resumed pass marks the same id.
- When a full pass (no page was sent a token) ends `complete`, the host
  removes the account's holdings that no page of the pass listed.

Each removal publishes `holding_removed`. So a plugin must set `complete`
only when the pass really listed every title: a complete full pass that
lists none removes every holding of the account. The flat library rows
and acquired files stay.

Each SDK has a helper that does the paging for you: `scanPage` in
TypeScript, `scan_page` in Python and in the Rust SDK. You give it a
function that fetches one page of the store's own listing, by the store's
own cursor, and it returns the reply for the call:

```ts
import { scanPage, type ScanPage, type ScanParams } from "@bookclerk/plugin-sdk/workerd";

scan(params: ScanParams): Promise<ScanPage> {
  return scanPage(params, async (storeCursor) => {
    const page = Number(storeCursor || "1");
    const listing = await this.library(params.accountId, page);
    return {
      books: listing.items.map(toScanBook),
      next: listing.hasMore ? String(page + 1) : "",
      complete: true,
    };
  });
}
```

1. The function gets an empty store cursor for the first store page, then
   each `next` it returned. An empty `next` marks the last store page.
2. A store page may hold any number of titles and removed ids. The helper
   returns them 500 at a time, fetching that store page again for each
   slice, so the plugin keeps no state between calls.
3. Set `syncToken` and `complete` on the last store page. The helper sends
   them only with the pass's last reply.
4. The helper rejects a cursor it did not write, or a slice past the end
   of a store page that shrank mid-pass, with `invalid_cursor`, so the host
   restarts the pass. A store cursor longer than about 4 KB fails with
   `internal`.

The three SDKs write the same cursors, so a plugin can move between them
without breaking a pass in progress.

#### Quality offers

The daily [upgrade check](../server/output.md#upgrading-to-better-files)
asks a store which file an account would download for titles it already
holds. A storefront takes part by setting `catalog.qualityOffers` in
`describe()` and answering `qualityOffers`:

1. The host sends up to `maxListPage` of the account's product ids in
   `titleIds`, with its credentials, the instance's `sourceConfig` and the
   `fetch` options an acquire would use.
2. Answer one `TitleQualityOffer` per id, in the same order. Set `found`
   and fill `offer` with the stream's `codec`, `aacProfile` (AAC only;
   `unknown` otherwise), and, when known, `bitrateKbps`, `sampleRateHz`
   and `channels`. Leave `found` false for a title you can't answer, and
   offer only streams a `fetchTitle` with the same options would deliver.
3. When the store throttles the account, fail with `rate_limited`; the
   host leaves the account alone until the next day.

The host checks the reply before comparing anything: no more answers than
titles sent, a channel count up to 32, a sample rate up to 768 kHz, a
bitrate up to 800,000 kbps, and an AAC profile only on AAC. A reply that
breaks one is refused whole. `refreshedCredentials` follows
[Refreshed credentials](#refreshed-credentials). The default in every SDK
fails with `unsupported`; Audible is the first-party store that answers it.

#### Refreshed credentials

A store may renew an account's tokens while the plugin uses them, such as
an access token that expired in the middle of a scan. The plugin hands the
renewed credentials back so the next call does not have to renew them
again:

1. Set `refreshedCredentials` on the `ScanPage`, `PlainFetch` or
   `QualityOffersResult` reply to
   the account's whole credentials, in the same JSON form the host sent
   them. Leave it empty when nothing changed.
2. The value must be one JSON object of at most
   `MAX_REFRESHED_CREDENTIAL_BYTES` (64 KiB), and no top-level key may
   start with `$serde_json::private::` (the JSON library reserves those
   names). The host refuses a scan page that breaks either rule and fails
   the scan.
3. The host keeps the renewed credentials before it writes the page's
   titles, and sends them on the pass's later pages. A `PlainFetch` reply
   that breaks the rules keeps its title; the credentials are logged and
   dropped.

The host stores them only while the account still has the credentials it
sent the plugin. If someone signed the account in again in the meantime,
that sign-in wins and the renewed credentials are dropped. On a member's
computer that runs a job for a library it joined, the renewed credentials
go back to that library under the job's lease instead, and are never
stored on the member's computer.

The host registers the renewed values for log redaction as it receives
them. A plugin should still never log them. In credentials that are a JSON
object, every string under a name that says it is a secret, such as `token`,
`password` or `api_key`, is registered. Under any other name a string is
registered unless it is plainly words, an e-mail address or a link, and never
under a name that describes the account or the store, such as `email`,
`username`, `region`, `url` or `expires_at`. Name a secret as one. A setting
the manifest declares secret is registered whole, whatever it holds.

Implement **`refreshCredentials`** when the store's sign-in expires, and
above all when each renewal replaces the refresh token: two calls that
renew with the same old token would sign the account out. The host calls it
before a scan of the account, between a scan's pages, and before each
download, quality check and personal-state or wanted-titles call, when the
token expires within 30 minutes. Only one refresh of an account runs at a
time across every server that shares the library. Later calls get its
result, so they have nothing to renew, and a scan or a download never holds
up another one's refresh.

1. Renew the token when it expires within `refreshWithinMs`, and hand the
   renewed credentials back in `refreshedCredentials` (the same rules as
   above).
2. Set `validUntilUnixMs` to the expiry of the token now held when the
   store says it, so the host knows when to ask again. Without it the host
   asks again after 15 minutes.
3. Answer quickly. The call that needs the sign-in waits at most two and a
   half minutes, then goes ahead with the stored one. The host still stores
   an answer that comes later, and drops the call after three minutes with
   `deadline_exceeded`.
4. Expect it while another call, such as a scan page or a download, is
   still running: it does not wait for its turn.

A plugin that leaves the default (`unsupported`) is not asked again before
calls while it runs. A branch that keeps the account still asks every 15
minutes. The plugin may still renew the sign-in inside a call and hand it
back as above, but nothing then stops two calls from renewing at the same
moment.

A single-keeper storefront (see
[`credentials`](manifest.md#credentials-storefronts)) has two differences:

1. **`refreshKeptElsewhere`.** `scan` (on its `credential`), `fetchTitle`
   and `qualityOffers` carry this flag when another install keeps the
   account's sign-in, as a branch does for a library. Use the access token
   as it is and never refresh it at the store. When it has expired, fail
   with `unauthorized` and `details.reason = "refresh_kept_elsewhere"`
   (`PluginError::refresh_kept_elsewhere` in Rust); the host then asks the
   keeper to refresh it, and the call fails with a sign-in error.
2. **`refreshCredentials`.** Only the keeper calls it, on a schedule of its
   own as well as before its calls.

#### Account permissions

A storefront that has to send something about an account to an outside
service, one the store itself doesn't run, needs the account owner's
permission first. The host runs the question, so no plugin has to:

1. Declare the permission in the manifest's
   [`[[account_permissions]]`](manifest.md#account_permissions-outside-services),
   in words the owner will understand.
2. On `fetchTitle`, look for the permission and the service in
   `accountPermissions`. Each entry pairs a declared key with the service
   the owner allowed. Use the service only when both match what you are
   about to do.
3. When it is not there, send nothing and fail with `forbidden` and these
   `details`:

   | Field | Value |
   | --- | --- |
   | `reason` | `account_permission_needed` |
   | `permission` | The declared key |
   | `service` | The service's name, such as `Cover Archive`, or its host and port |

   The SDKs build the error: `PluginError::account_permission_needed` in
   Rust (`AccountPermission::is_granted` does the check of step 2),
   `PluginError.accountPermissionNeeded` in TypeScript and
   `PluginError.account_permission_needed` in Python.
4. The host asks the owner on the **Accounts** page. Once they allow it, the
   next download carries the grant.

The service name is shown to the owner and stored. It is at most 260
characters of ASCII letters, digits, spaces and `.-_:[]`, so a URL, which
may hold a key, never fits. An answer covers one service: name another one
and the owner is asked again. An error that names an undeclared permission,
or a service that breaks these rules, is an ordinary failure.

`fetchTitle` is the only call that carries permissions, and a fetch with
`recordsOnly` carries none.

#### Catalog search capabilities

Discover's catalog search merges every storefront's `searchCatalog` hits
into one list. It never names a store; a storefront takes part in ranking
and enrichment by declaring it:

- **Rank hints.** Set `rankHint` on each `searchCatalog` hit to the
  store's own 1-based rank for the requested sort, counted across pages
  (page 2 of 20-hit pages starts at 21), or to a store-wide popularity rank
  when the store has one. The relevance and popularity sorts order the
  merged list by the best rank any store gave a work, then put unranked
  works after ranked ones. Leave it `0` when the store's order means
  nothing. The Rust storefront crate's `CatalogSearchOpts::stamp_rank_hints`
  fills it from the page and limit.
- **ISBN detail lookup.** Set `catalog.detailByIsbn` in `describe()` when
  `catalogDetail` resolves any audiobook ISBN to a full record. After
  ranking a page, the host asks those stores, in `sortKey` order, to fill
  description, narrators, runtime and genres on lean rows from any store.
  A row is looked up by its ISBN, or, when the store also declares
  `detailByProductId` and listed the work itself, by its own product id.
  The first record found fills the gaps and
  adds that store's edition. The lookups share a short time budget, so a
  slow store can't hold up a search.
- **Product detail lookup.** Set `catalog.detailByProductId` in
  `describe()` when `catalogDetail` resolves the product ids your own
  search, expand and deals hits carry to a full record. The host then asks
  your store to fill the lean rows it listed (as above, but by your product
  id only), and a book's page asks it for the editions it listed before
  any ISBN store, for details and for a `sampleUrl` (asked when the
  page opens, so it knows whether to offer **Sample**). A store that
  leaves it off is never woken for a detail lookup.

- **Series and people listings.** Set `catalog.seriesListing` in
  `describe()` when `listSeries` lists a series by the `storeSeriesId`
  your hits carry, and `catalog.contributorListing` when
  `listContributor` lists a person by the `storeContributorId` they carry
  (see [Series and people listings](#series-and-people-listings)). A
  store that leaves them off is never asked.

- **Related lists.** Set `catalog.relatedListing` in `describe()` when
  `expandCandidates`, given a seed that names only your product id (no
  title, authors or series), answers that product's own related list and
  nothing else, in your order. The host's catalog fill then asks once a
  month for the related list of each of your listings that a library
  holds or wishes for, keeps it, and answers Discover's seeds from it
  without calling you (see
  [Catalog fill](../internals/discovery.md#catalog-fill)). A store whose
  expand answer mixes in searches by title or author leaves it off.

- **Feeds.** Set `catalog.feeds` in `describe()` when `listFeeds` and
  `readFeed` publish ranked lists (see [Feeds](#feeds)). A store that
  leaves it off is never asked.

- **Author ids from metadata providers.** A metadata provider may set
  `Credit.storeContributorId` on its records' credits to its own id for
  the person. The host attaches it to the person of that name the
  matched work credits, under the provider's plugin key (see
  [Metadata gap-fill](../internals/discovery.md#metadata-gap-fill-open-library-compliance)).

- **Price lookup by identifier.** Set `catalog.priceByIsbn` and
  `catalog.priceByAsin` in `describe()` when `purchaseHint` prices an exact
  ISBN or ASIN (see [Price lookups](#price-lookups)). The host never sends
  an identifier lookup a store has not declared.

- **Store records alone.** Set `catalog.storeRecords` in `describe()`
  when `fetchTitle` answers `fetch.recordsOnly`: hand back only the
  `catalogRecord` file (when `fetch.saveMetadataJson` asks) and the
  `annotations` file (when `fetch.downloadClipsBookmarks` asks), and
  download no audio, cover or PDF. List no files when the store has
  neither. `mediaKind`, the chapters and the cuts are ignored, and any
  other file refuses the reply. When one record arrived and the other
  failed, log the failure and hand back the one you have. Fail the call
  when none arrived because the store didn't answer, and with
  `rate_limited` whenever it asked to slow down. The host asks this after it took the audio from a copy, such as
  another library's or another destination's. It never sends
  `recordsOnly` to a store that leaves the flag off, and downloads the
  title again when a destination needs its records.

- **Open titles.** Set `catalog.openTitles` in `describe()` when every
  title your catalog lists is free to take with no sign-in, as public
  domain recordings are (see [Open stores](#open-stores)). The host
  honours it only beside `portalAuthMode = none` and
  `catalog.detailByProductId`.

All default to off. The first-party storefronts declare them as follows:
Audible ranks its hits, prices exact ASINs, lists series (by series
ASIN) and authors (by author ASIN) and hands back its records alone, Libro.fm answers ISBN and product
detail lookups and prices exact ISBNs, GraphicAudio answers product detail
lookups and lists series (by the path of the series page), and Chirp lists
series (by slug) and publishes its top and free deals as two `deals`
feeds. All four answer title searches
with records and declare related lists. LibriVox is an open store: it ranks
its hits, answers product detail lookups, publishes its newest recordings
as a feed and declares open titles.

#### Open stores

An open store gives every title away and has no accounts: LibriVox's
public domain recordings are the first-party example. It declares
`portalAuthMode = none`, `catalog.detailByProductId` and
`catalog.openTitles`, and implements `searchCatalog`, `catalogDetail`,
`purchaseHint` (a price of zero with the label `Free`) and `fetchTitle`.

- Accounts never offers it, and no scan asks it for anything: `login`,
  `listAccounts` and `scan` can refuse as `unsupported`.
- A book's page shows **Add to library** for an edition it lists.
  `POST /api/store-books/take` reads the title again with `catalogDetail`,
  records it as held for free and queues its download. An answer whose
  product id is not the one asked for adds nothing.
- `fetchTitle` is called as for any store, with an account id the host made
  up for that patron and no credentials. Don't expect either to mean
  anything to your store.
- Fail with `rate_limited` when the source asks you to slow down. The host
  then waits as it does for any store.

#### Series and people listings

A series page or a person's page lists every book the stores sell, not
only the ones the library already knows. The host gets them from the
stores that can list a series or a person by their own id:

1. Your hits carry the ids: `SeriesEntry.storeSeriesId` on each series
   entry and `Credit.storeContributorId` on each credit, where the store
   has them. The host keys series and people by these ids (see
   [Series and contributor identity](../adr/entity-identity.md)).
2. You declare `catalog.seriesListing` and `catalog.contributorListing`
   for the kinds you can list, and answer `listSeries` and
   `listContributor`. `name` is the host's name for the entity, a hint for
   a store that can only search by name (Audible lists an author by
   searching their name and keeping the books that credit their ASIN);
   `role` says which credit is being filled.
3. The reply is an `EntityListing`: `found` (false, with no books, for an
   id the store does not know), `profile` (`{ name?, description?,
   imageUrl?, url? }`: the series blurb or biography, an image and the
   store's page), `hits` (the page's books as `CatalogHit`s, in the store's
   order, each with its own series entries and credits), `nextPage` (the
   page to ask for next, or absent on the last) and `total` (how many
   books the store lists, when it says).
4. `page` is 1-based (`0` reads as `1`) and `limit` is a page size (`0`
   means your default). A store that answers a whole list at once slices
   it with the SDKs' `entityPageWindow` / `entity_page_window` helper.

The host refuses the whole reply when it carries more books than it asked
for or than `MAX_ENTITY_PAGE` (100), carries books for an id it says is
unknown, names a `nextPage` that does not move past the page asked for, or
has a profile field over its bound (name 512 bytes, description 64 KiB,
URLs 2,048 bytes and `https://` only). Each book is then checked like any
catalog hit. Fail with `rate_limited` when the store throttles; the host's
catalog fill then pauses that store until its next run (see
[Catalog fill](../internals/discovery.md#catalog-fill)). The SDK defaults
fail with `unsupported`.

#### Feeds

A feed is a named, ranked list of books: a bestseller list, a store's
deals, an editors' list. A storefront publishes feeds by declaring
`catalog.feeds` and answering two methods:

1. `listFeeds` returns `{ feeds }`, each a `FeedDescriptor`: `feedId` (1
   to 64 bytes of lowercase letters, digits, `-`, `_` and `.`, unique in
   the reply), `title`, optional `subtitle`, `kind` (`bestseller`,
   `deals`, `editorial` or `award`), the `regions` and `languages` it
   covers (empty means any), `refreshEveryHours` (how often the list
   changes; absent means daily; the host reads the list again after that
   long, at least daily and at most every 30 days), `attribution` (`{ label, url? }`, shown
   with the list, the URL `https://` with a host name (no IP address, so its last label
   is not a number), an optional port up to 65535 and no user info; for now the host
   stores the URL but does not link it yet, and a feed shelf shows the
   label, not the subtitle) and `mediaKinds` (the carriers its entries
   name, such as `print` for a newspaper list). Answer only
   the feeds the current settings turn on.
2. `readFeed` takes `{ feedId, region, cursor, limit }` and returns a
   `FeedPage`: `listDate` (`YYYY-MM-DD`, the list's own date, when it has
   one), `entries` and `nextCursor` (absent on the last page). `cursor`
   is empty for the first page and otherwise the `nextCursor` you handed
   back; `limit` is a page size (`0` means your default). Fail with
   `not_found` for a feed you do not publish.

Each entry is `{ rank, previousRank?, weeksOnList?, hit }`. `rank` is
1-based and ties share a rank; `hit` is a `CatalogHit` with whatever
identifiers the list carries (ISBN, ASIN, Open Library ids) and its
`mediaKind` (a print list's entries are `print`). Leave `rankHint` at 0:
the feed's own rank is the order. The shelf places an entry by its store
edition (your storefront and `productId`). An audio entry from a
storefront that sells is recorded as a catalog listing like any search
hit, so the catalog resolver joins it to a work by its identifiers or,
with none that match, by a unique title and author match. A print or
ebook entry with an ISBN, and any entry with an ISBN from a catalog-only
storefront (an audiobook chart included, since nothing on it can be
bought), is a work recommendation: the host records it, asks the metadata providers'
[`editions`](#metadata-providers) which work the ISBN's edition belongs
to and which audio editions that work has, and asks the storefronts that
look ISBNs up (`detailByIsbn`) about those audio editions. Entries reach
audiobooks by identifiers only, never by title. A storefront that sells
nothing and only publishes lists declares `portalAuthMode` `none` (see
the `bestsellers` plugin).

The host refuses the whole reply when a list names more than
`MAX_FEEDS` (32) feeds, repeats a `feedId`, or has a descriptor field
over its bound (title 256 bytes, other text 512 bytes, URLs 2,048 bytes,
at most 64 region or language codes of 16 bytes each), and a page when it
carries more entries than it asked for or than `MAX_FEED_PAGE` (200),
has a rank of 0 or a rank lower than the one before it, a `listDate`
that is not a real calendar date, or a `nextCursor` over 512 bytes or equal to the
cursor it was sent. Each hit is then checked like any catalog hit. Fail
with `rate_limited` when the source throttles. The SDK defaults fail
with `unsupported`.

A storefront can publish feeds and nothing else: a **catalog-only**
storefront (one with no sign-in whose books can be taken is an
[open store](#open-stores) instead). It answers `portalAuthMode = none` in `describe()`, so the
Accounts page does not offer it and the sign-in routes refuse it (it never
holds an account to scan or fetch from). Discover still names it among its
stores, with its brand, and a patron can hide it in Preferences
(`GET /api/portal/sources?include_catalog_only=true`). It implements `health`,
`listFeeds` and `readFeed`;
the SDK defaults answer `unsupported` for the rest. `listDeals` is
superseded by a `deals` feed.

Discover reads feeds during its daily store fetch (see
[store feed shelves](../internals/discovery.md#store-feed-shelves)): it
asks `listFeeds` at most once a day per store and region, keeps the feeds
whose `regions` are empty or name the library's region, and reads each
one from its first page, up to 100 entries over at most five pages, again
once its `refreshEveryHours` have passed. A page that fails fails the
whole read; the last answer stays. A
store that declares `catalog.feeds` is not asked `listDeals`. Each feed
becomes its own shelf in rank order. Discover shows audiobooks: audio
entries a store sells reach the shelf as they are, and work
recommendations reach it through the audio editions their lookups find
(see the [storefront feeds ADR](../adr/storefront-feeds.md)).

#### Personal state

A storefront can keep a patron's own state in step with their store
account: listening position, finished mark, ratings (overall,
performance, story), review, reading status (want to read, reading,
read, did not finish) and the days they started and finished the title.
Declare what the store reads in `catalog.personalReads` and what it
saves in `catalog.personalWrites`, each a `PersonalFields` of six flags
(`position`, `finished`, `ratings`, `review`, `readingStatus`,
`readingDates`). A store that declares no field is never asked. The host
only syncs an account linked to exactly one patron, and the patron can
turn it off per account (see the [ADR](../adr/store-personal-state.md)).

Two more catalog fields shape the exchange:

- `personalMatch` says how titles are named. `products` (the default)
  uses the product ids the account's scan listed. `identifiers` is for a
  store that holds no products for the account, such as a reading
  tracker: the host sends the patron's own titles in the library, each a
  `PersonalTitleRef` of `{ productId, identifiers, storeRef }`. The
  `productId` is the host's key for the title (answer with it), the
  identifiers are up to `maxPersonalTitleIdentifiers` (16) of its ISBNs,
  ASINs and catalog ids, best first, and `storeRef` is the store's own
  reference from an earlier entry, empty until the store first matched
  the title. Answer each title the store finds with its `storeRef` (at
  most `maxPersonalStoreRefBytes`, 256): the host keeps it and sends no
  change for a title the store has never matched.
- `ratingScale` says what the store rates on: `wholeStars`, `halfStars`,
  `points` (with `steps`, 2 to 100) or `thumbs` (with `steps`, 2 or 3).
  A whole-star store that also rates the performance and the story apart
  (Audible) sets `dimensions` and uses `ratingOverall`,
  `ratingPerformance` and `ratingStory`. Every other store, a whole-star
  one without `dimensions` included, sends and receives `ratingSteps` (1
  to the scale's top step, 0 unrated) and keeps the other two ratings
  here; the host ignores `dimensions` on any scale but whole stars. The host converts between its half stars and the store's steps (see
  decision 9 of the [ADR](../adr/store-personal-state.md)).

1. `readPersonalState` takes `{ accountId, credential, productIds,
   syncToken, cursor, fields }`. The host sends up to
   `maxPersonalStateBatch` (50) product ids as the account's scan listed
   them; an empty list asks for every title whose state changed since
   `syncToken` (a delta read). Return `{ entries, nextCursor, syncToken }`:
   one `PersonalStateEntry` per title with state. Each entry carries `positionMs` and `runtimeMs`, `finished`
   (`unknown`, `unfinished` or `finished`), `ratingOverall`,
   `ratingPerformance` and `ratingStory` (1 to 5, 0 unrated) or
   `ratingSteps`, `reviewTitle` and `reviewText` (plain text),
   `readingStatus` (`unknown`, `none`, `wantToRead`, `reading`, `read`
   or `didNotFinish`), `startedOn` and `finishedOn` (`YYYY-MM-DD`), and
   for each group the
   unix millisecond time it last changed when the store says (0 when it
   does not). Report a position only with the runtime of the recording
   it belongs to: the host ignores a position without one, and one whose
   runtime differs from the library's by more than 1%. A `positionMs` of
   0 with a change time says the patron restarted the book; without a
   change time the host reads it as no position, and may then send
   Bookclerk's when the runtime your scan listed matches the library's.
   So return an entry, even an otherwise empty one, for each title you
   were asked about that the store has no position for, and leave out a
   title you could not look up: the host sends no first position to a
   title without an entry. When the store has a position you can't place,
   send its change time (1 when unknown) and no `runtimeMs`, and the host
   leaves the position alone. In the same way, three
   ratings of 0 with no `ratingsChangedAtUnixMs` read as not reported, so
   the host keeps its own: send the change time when the store says the
   patron cleared a rating. The host follows at most 20 pages of one read
   and fails the sync run when the store still has a `nextCursor`; a
   failed read keeps the previous `syncToken`, whatever the pages sent.
2. `writePersonalState` takes `{ accountId, credential, changes }`, at
   most 50 changes, one per product. Each change is `{ fields, entry }`:
   save only the fields named, from `entry`. A rating of 0 clears that
   rating and an empty review clears the review. A `positionMs` of 0 with
   a change time is a restart: the patron chose to start the book over. Answer one
   `PersonalWriteOutcome` per change: `applied`, `refused` (the store
   will not take it; the patron keeps the value in Bookclerk and the host
   does not resend it until it changes) or `failed` (it may pass, such as
   a server error; the host retries later), with a `code` and a short
   `message` that never repeats the review text or a credential. A change
   you leave out counts as `unknown` and is retried. When you refuse a
   change of several fields, the host sends them again one at a time to
   learn which one it was, so saving a field twice must be harmless.

   When the store throttles or refuses the sign-in after it answered some
   changes, stop there and return their outcomes with `stopCode` (the
   error code a failed call would carry, usually
   `rate_limited` or `unauthorized`), `stopMessage` and, for
   `rate_limited`, `stopRetryAfterMs`. The host keeps the outcomes, waits
   and sends the other changes again after `rate_limited`, and ends the
   run on any other code. When nothing was answered yet, fail the call
   instead.

The host refuses the whole reply when it has more than 50 entries or
outcomes, names a product id it did not ask for (any id is allowed on a
delta read) or repeats one, has a product id that is empty, over 256
bytes or holds a control character, a position or runtime over 1,000
hours, a rating over 5, `ratingSteps` over 100, a start or finish day
that is not a real `YYYY-MM-DD` date, a `storeRef` over 256 bytes or
holding a control character, a review title over 256 bytes or holding a
control character, a review text over 8 KiB or holding a control
character other than a line break or tab, an outcome code or message
over 1,024 bytes, a `stopMessage` or `stopRetryAfterMs` without a
`stopCode`, a `nextCursor` or `syncToken` over 512 bytes, a
`nextCursor` equal to the cursor it sent, or refreshed credentials over
their cap. Both methods may return `refreshedCredentials` like `scan`
(see [Refreshed credentials](#refreshed-credentials)). Fail with
`unauthorized` when the store refuses the sign-in and `rate_limited`
when it throttles. Each call must answer within 60 seconds; the host
then gives up with `deadline_exceeded`, because the account's other
store calls wait behind it. The SDK defaults fail with `unsupported`.

The host decides what to read and send with a three-way merge against
the value both sides last agreed on, so a store needs no merge logic of
its own. It syncs after each scan of the account and shortly after the
patron edits or listens to a book (see
[Store sync](../server/stores.md#store-sync)).

#### Wanted titles

A store that keeps a want-to-read list for the account holder sets
`catalog.wantedTitles` and answers `listWantedTitles`. After each sync of
the whole account the host reads the list and brings the linked patron's
wishlist in step with it (for an account that has never synced, also
before its first scan): new titles the library does not hold are wished
for, and a wish whose title left the list is cancelled (see
[Want-to-read books on the wishlist](../server/stores.md#want-to-read-books-on-the-wishlist)).
The patron's own wishes go the other way when the store also has
`readingStatus` in both `personalReads` and `personalWrites`: the host
reads each title's status and writes `wantToRead`, or `none` to take one
off the list. It asks for these titles in `titles`, by their identifiers,
also on a store with `personalMatch = "products"` (such as Audible),
because a wished title is not in the account's library; `productIds` then
holds the host's own keys. On such a store the reading status says only
whether a title is on the list, and the host never reads it as a shelf.
Report
`readingStatusChangedAtUnixMs`, which decides when both sides changed.
Reading the list works without any `personalReads` or `personalWrites` field, under the
same rules: one linked patron, and the account's sync switched on.

`listWantedTitles` takes `{ accountId, credential, cursor }` (an empty
`cursor` asks for the first page) and returns `{ titles, nextCursor }`.
Each `WantedTitle` has:

- `storeRef`: the store's own id for the title, the same on every read.
  The host remembers which wish it stands for. It must be the `storeRef`
  that `readPersonalState` answers for the same title.
- `title`, `authors` (names, first author first) and an optional `https`
  `coverUrl`, on
  [a host the plugin may name](capabilities.md#covers-and-samples-on-other-hosts).
- `identifiers`: those of the work and of its audiobook editions, best
  first. A wish names the first ISBN and the first ASIN.
- `otherIdentifiers`: those of its print and ebook editions, which the
  host uses only to find the title in the library.

All pages together are the whole list: a title on no page reads as no
longer wanted. So fail the call when part of the list could not be read,
rather than leave titles out. Only a title your store itself no longer
describes may be missing: before the host cancels a wish it asks a store
that answers `readingStatus` which shelf the title is on, and takes any
other store at its list's word. The host follows at most 200 pages.

The host refuses a whole page that has more than 50 titles or repeats a
`storeRef`, or has a `storeRef` that is blank, over 256 bytes or holds a
control character, a `title` that is blank, over 2,048 bytes or holds a
control character, more than 16 authors or a name that is blank, over 256
bytes or holds a control character, more than 16 identifiers in either
list or an invalid one, a `coverUrl` that is not an `https` address within 2,048
bytes that names its host (no IP address) and no user, a `nextCursor` over
512 bytes or equal to the cursor it sent, or refreshed credentials over their cap. The time limit and error codes
are those of [Personal state](#personal-state), and the SDK defaults fail
with `unsupported`.

#### Declaring media

Storefronts and metadata providers must declare the media they work with,
in `plugin.toml` and in `describe()`. There is no default:

```toml
[media]
works = ["book", "podcast"]   # work kinds the plugin reports
lists = ["audio"]             # carriers it reports in scans, search and records
fetches = ["audio"]           # carriers fetchTitle can deliver (storefronts only)
```

`describe()` returns the same lists as `media: { workKinds, lists,
fetches }`. The host refuses to spawn a storefront or metadata provider
whose `works` or `lists` is empty or names `unspecified`, whose `fetches`
names a carrier `lists` does not, or whose `describe()` disagrees with
`plugin.toml`. Every other plugin leaves `[media]` out. Because the
declaration is in the manifest, the host can tell what a sleeping plugin
sells without starting it.

The SDKs fill `media` from the manifest. A TypeScript or Python plugin gets
it with the rest of the manifest projection, and a Rust plugin sets
`media: manifest_media(include_str!("../plugin.toml"))?` beside
`manifest_capabilities`.

The host then checks each record against it: a scan page with a record
whose kinds are unspecified or outside the declaration is refused whole,
and such catalog hits and metadata records are dropped. The first-party
plugins declare:

| Plugin | `works` | `lists` | `fetches` |
| --- | --- | --- | --- |
| Audible | `book`, `podcast` | `audio` | `audio` |
| Libro.fm, Chirp, GraphicAudio | `book` | `audio` | `audio` |
| OpenLibrary (metadata) | `book` | `print` | none |
| Audnexus (metadata) | `book` | `audio` | none |
| Hardcover (metadata) | `book` | `print`, `ebook`, `audio` | none |

#### Book records

`scan` returns `ScanBook` records, and the catalog methods (`searchCatalog`,
`catalogDetail`, `expandCandidates`, `listDeals`, and the entries of
`readFeed`) return `CatalogHit`
records. Both describe a title in structured fields, following the
[library data model](../adr/library-data-model.md):

| Field | Meaning |
| --- | --- |
| `workKind` | `book` or `podcast`. A podcast record that sets `parentProductId` is an episode of that show; one without it is the show |
| `expressionKind` | `text`, `narration`, `dramatisation`, `graphic` (comics, graphic novels) or `originalAudio` (podcast episodes, lectures and other audio that reads no text). A full-cast production is a `dramatisation`. A translation is not a kind: set `language` and credit the translator |
| `mediaKind` | `audio`, `ebook` (any downloadable document: EPUB, PDF, CBZ) or `print`. Whether the host acquires an edition depends on the storefront's [`fetches`](#declaring-media) and on what the host supports, not on this field alone |
| `identifiers` | `{ scheme, value, marketplace? }` entries. `scheme` is `isbn` (ISBN-10 or ISBN-13), `asin` (set `marketplace`), `openLibraryEdition`, `openLibraryWork`, `hardcoverBook`, `hardcoverEdition`, `catalogEdition` or `catalogWork` (ids of the [global catalog](../adr/global-catalog.md#catalog-ids)), or `sourceEdition` or `sourceWork` for [any other source's ids](#source-ids). The host trims each value, upper-cases ASINs and catalog ids, and turns a valid ISBN-10 into its ISBN-13 |
| `credits` | `{ name, role, level, storeContributorId? }` entries in billing order, one person or body per entry. Set `storeContributorId` to the store's own id for the person (an Audible author ASIN) when the store gives one: the host keys the person by it and lists their books by it (see [Series and people listings](#series-and-people-listings)). `role` is `author` (the default), `narrator`, `translator`, `editor`, `illustrator`, `publisher`, `host`, `cast` or `adaptor`. Set `level` to `roleDefault` unless the credit sits somewhere unusual: by default authors and adaptors credit the work, narrators, translators, hosts and cast the expression, and editors, illustrators and publishers the edition |
| `seriesEntries` | `{ name, position?, storeSeriesId? }` entries, one per series the work belongs to. `position` is the label as the store prints it (`1`, `2.5`, `1-3`). Set `storeSeriesId` to the store's own id for the series (an Audible series ASIN, a Chirp series slug) when it has one; the SDKs' `seriesEntries` helper takes it as its third argument. The host removes a trailing edition marker and the word "Series" from `name` (`King and Maxwell (abridged)` and `King & Maxwell Series` are stored as `King and Maxwell` and `King & Maxwell`), and matches series with `&` read as `and`, so send the name as the store prints it |
| `parentProductId` | The show's product id, on a podcast episode. Only podcasts keep it |
| `language`, `abridgement` | Content language, and `unknown` (the default), `unabridged` or `abridged` |
| `genres` | `{ path }` labels, each `path` a list of `{ name, sourceId? }` pieces, broadest first. Send a store's category ladder whole (`Science Fiction & Fantasy` > `Fantasy` > `Epic`) and a flat tag as a one-piece path; set `sourceId` to the store's own id for the node, or to a Thema or BISAC code a feed carried. Split a combined string into labels when that is all the store gives, but never map or rename a genre: the host matches every label to the library's genres (see [Genre vocabulary](../adr/genre-vocabulary.md)). The host keeps at most 64 labels of 8 pieces each and drops a piece longer than 256 bytes |
| `explicitness` | Whether the store marks the edition as explicit (adult) content: `unknown` (the default), `clean` or `explicit`. The host keeps it on the store listing, so a patron scope can hide explicit books |
| `description` | The store's synopsis of the title (its publisher summary), as the store gives it; it may hold simple HTML. On a `ScanBook` the host keeps it on the store listing and fills the work's description with it when the work has none, so owned books are described before any metadata provider runs. `CatalogHit` carries the same text in its own `description` field |
| `entitlement` | `ScanBook` only: on what terms the account holds the title. `unspecified` (the default, recorded as a purchase), `purchase`, `membership` (included with a store membership while it lasts, such as Audible Plus), `loan` or `free` |
| `access` | `ScanBook` only: whether the account can download or play the title now. `unspecified` (the default, treated as available), `available` or `ended`. Report `ended` for a title the store keeps in the account's library but no longer lets it play, such as a membership title that left the catalog: the host keeps the holding, so the book stays in the library and its taste, but never queues a download of it and shows no Acquire button for it |
| `coverUrl` | The absolute `https` URL of the store's cover image, at least 500 pixels wide when the store offers sizes, in every answer: search rows and feeds too, not only details, since Discover shows a book from any of them as large as 500 pixels. The host keeps it, downloads the image through a media downloader only when a page is about to show it, and serves it from its own origin (see [How covers are served](../server/integrations.md#how-covers-are-served)). On a `ScanBook` it is what gives a scanned title its cover before anything is downloaded; send the same URL on every scan while the cover is the same, since a changed one is stored again. The host ignores a URL that is not absolute `https` or not on [a host the plugin may name](capabilities.md#covers-and-samples-on-other-hosts) |
| `sampleUrl` | `CatalogHit` only: the absolute `https` URL of the store's public audio sample of this edition, when it publishes one. The host downloads it through a media downloader (`media = audio`) and cuts it into a book sample; a client never sees the URL (see [Book samples](../adr/book-samples.md)). It must be on [a host the plugin may name](capabilities.md#covers-and-samples-on-other-hosts) |

Every record names all three kinds. Each kind enum starts with
`unspecified`, which is what a record that forgets the field sends, and
the host refuses such a record rather than guessing. An audiobook is
`book` + `narration` + `audio`, a podcast episode `podcast` +
`originalAudio` + `audio`, and a digital comic `book` + `graphic` +
`ebook`.

`ScanBook` also carries `publishedAt` and `purchasedAt` (RFC 3339).

Fill these from the store's own data. When a store returns a list of
names, send one credit per name; split a display string such as
`"Jane Doe, John Roe"` only when that is all the store gives.

> [!NOTE]
> The host resolves each record into a listing of its work, expression and
> edition. A record that is not a valid listing is stored from its flat
> fields instead: names join by role, the first ISBN and ASIN fill the
> identifiers, and the first series entry fills the series. An episode
> with no `storeSeriesId` is filed under the show named by
> `parentProductId`. Ebook and print scan records are not stored yet, and
> records with an unspecified kind are never stored.

#### Source ids

An id that only one source gives out, such as a LibriVox number, goes in
`identifiers` as `sourceEdition` (it names an edition) or `sourceWork` (it
names a work). The value is `label:value`, for example `librivox:47`:

- The label names the source and is declared in `plugin.toml` under
  [`[source_ids]`](manifest.md#source_ids-a-sources-own-ids). The host
  drops and logs an id whose label is not declared for its level.
- The value is trimmed and compared exactly, upper and lower case
  included. It is at most 128 bytes with no control characters, and is
  kept in Unicode's composed form (NFC).
- `librivox`, `gutenberg`, `goodreads` and `librarything` values are 1 to
  12 digits without a leading zero.

Both schemes identify as firmly as an ISBN: two records with the same label
and value are the same edition, or editions of the same work, whichever
plugins reported them. A work's `sourceWork` ids are kept when a metadata provider
fills the work in, as its Open Library and catalog ids are. Send only a public catalogue's ids, never one that
belongs to an account or an order.

### Streamed fetches

A `fetchTitle` reply returns each file the way a Worker returns a
`Response`: metadata plus a body. `body` is a lazy `ByteSource`; the guest
starts the transfer only on the host's first `pull`. The host drains the
files one at a time, in list order, each to the end, into a work folder only
it names, bounded by the cache budget, and keeps per-key partials when a
drain fails.

On the next attempt the host sends `resume`, one `{ key, offset, validator? }`
per file it holds part of. The guest answers each file with `startOffset`
equal to that offset when it can continue there, or `0` to start the file
over (a DRM guest that cannot resume mid-stream always answers `0`). Any
other offset is refused. `validator` (an ETag, a Last-Modified value or a
guest token, at most 256 bytes) is echoed back; a guest whose current
validator differs starts over, and without one the host resumes only when
`size` matches the earlier attempt's. A body that ends short of a known
`size` is a retryable failure. A body that fails to open with the guest's
own error keeps its code and details on the host, so throw `rate_limited`
from the body function when the store throttles the download and the host
pauses the account, just as when `fetchTitle` itself fails that way. A Rust
guest's body keeps its error mid-stream too. In a workerd isolate, a body
that fails after it has sent bytes has already been answered `200`, so the
SDK records its error by stream id and the host asks for it with
`GET /fetch/stream/failure?id=` when its read fails: a TypeScript body that
throws `rate_limited` mid-download pauses the account as well. What arrived
is kept either way and the next attempt resumes there. A failure with no
recorded error (a dropped connection, or a Python body, whose bytes,
`Response` or `ReadableStream` carry no typed error) reaches the host as
`unavailable`.

Each SDK builds the body for you:

- TypeScript: `body` is bytes, or a function returning a `Response` (a
  `200`, or a `206` starting at the file's `startOffset`), a
  `ReadableStream` or bytes. The function runs on the host's first read,
  inside the request that reads the file; an already-made `Response` is
  refused, because workerd does not let one request read I/O another
  opened. `resumableBody(params, key, url)` makes a lazy ranged `fetch`
  that continues where the host left off. A `416` whose `Content-Range`
  is `bytes */<startOffset>` means the host already holds the whole file
  and reads as an empty body. The `bytes` unit matches in any letter
  case. A `206` must carry exactly the bytes its `Content-Range` names,
  and a store that answers with another `ETag` or `Last-Modified` than
  the file's `validator` fails, since it serves another version of the
  file.
- Python: the same shapes from `bookclerk_plugin_sdk.fetch_stream`
  (`resumable_body`), with JavaScript `Response` or `ReadableStream`
  values from `js.fetch` returned by the function.
- Rust: `FetchBody::lazy` around an `AsyncRead`, or `FetchScratch::file`
  for a finished file in the guest's scratch folder (see the
  [Rust SDK](sdk/rust/README.md#returning-fetched-files)).

The guest keeps a reply's bodies until the host reads them. A reply the
host has not started reading is dropped after an hour, or sooner when the
isolate needs room for newer replies. Once the host opens one file, the
rest of that reply wait however long that file takes, until the host opens
each one or lets it go: a host that drops a file unopened (its drain
failed, was cancelled or ended early) releases it at once, and a body that
fails to open drops the rest of its reply, since the drain ends there.

#### Companion PDFs

The plugin downloads a title's PDF itself, so the request is made under
its own [network grant](manifest.md) and with its own knowledge of the
store. When `fetch.downloadPdf` is set, return the PDF as one file with
the role `companionPdf`, last in the list. The host keeps it only when its
first 1,024 bytes hold a PDF's `%PDF-` marker, and stores it for the
destinations that keep companion PDFs.

The PDF never costs the book. When its body fails, takes longer than ten
minutes, is too large for the cache budget or is not a PDF, or when
fetching, expanding or packaging the audio needs its room in the cache,
the host keeps the other files, records the PDF as failed and asks for it
again with the next acquire. A `rate_limited`
error from its body still pauses the account. When the PDF cannot be
fetched, give the file a body that throws the reason rather than leave
the file out: a reply without one says the title has no PDF.

Start the download when the host opens the body, not before you return the
reply. The host opens it after it has the audio. While `fetchTitle` still
runs, everything in the plugin's own temporary folder counts toward the
cache budget, so a PDF saved there first can end the whole fetch.

The test kits drain a reply like the host and can cut one file mid-way to
exercise a resume: `drainTestFetch` (TypeScript), `drain_fetch` (Python)
and `bookclerk_plugin_sdk::fetch::drain_fetch` (Rust).

### Metadata providers

Export `metadata` to answer bibliographic lookups from a public catalog
(OpenLibrary, Audnexus and similar). A metadata provider only describes
what the catalog says; the host decides which library title a record
belongs to, and never lets a record name an existing row.

The typed methods on `MetadataProvider` and `MetadataEntrypoint` are:

| Method | Notes |
| --- | --- |
| `health` | Liveness and readiness |
| `lookup` | `{ identifiers, marketplace?, limit? }` → `MetadataRecord[]`. Look up the editions the identifiers name. Ignore schemes you don't serve, and return `[]` when nothing matches |
| `search` | `{ title, author?, language?, marketplace?, limit? }` → `MetadataRecord[]`, most relevant first |
| `chapters` | `{ identifiers, marketplace? }` → `MetadataChapters`: `found`, chapters in pre-order with `startMs`, `lengthMs?` and `depth` (0 for top level), `brandIntroMs?`, `brandOutroMs?`, `runtimeMs?`, and `accurate` when the offsets are exact |
| `editions` | `{ identifiers, mediaKinds }` → `MetadataEditions`: for each identifier you place, one group `{ identifier, workIdentifiers, editions, otherIdentifiers }`, naming the work its edition belongs to (an Open Library or catalog work id), the work's other editions of the asked media kinds (empty asks for any) and the identifiers of its other editions. Leave out identifiers you do not know |
| `passages` | `{ identifiers, languages }` → `MetadataPassages`: free-licensed text about the one work the identifiers name, such as its plot summary, best first. Each passage is `{ kind, language, text, sourceUrl, revision, licence, title }`. Answer `[]` when you know no passage |
| `person` | `{ name, roles, ids, workIdentifiers, languages }` → `MetadataPerson`: `{ biographies, pictures }` of one author or narrator, best first. Answer two empty lists when you don't know the person |

A `MetadataRecord` carries the same [book record](#book-records) fields as
a `CatalogHit` (kinds, identifiers, credits, series, language,
abridgement; not `explicitness`, which comes from stores and files), plus `description`, `coverUrl`, `url`, `publisher`,
`lengthMinutes`, `publishedAt`, `genres` and an optional rating. It has
no store product id or price, because nothing is sold.

The host refuses an `editions` reply that has more groups than it asked
identifiers, a group for an identifier it did not ask or for one asked
twice, an invalid identifier (1 to 193 bytes once trimmed, no control
characters), more than `MAX_METADATA_GROUP_EDITIONS` (64) editions or
`MAX_METADATA_GROUP_IDENTIFIERS` (512) identifiers in a group, an
edition with no identifiers or of a media kind it did not ask for, or an
edition whose `ratingOverall` is not a finite number (NaN or an
infinity). It asks
at most `MAX_METADATA_EDITION_IDS` (50) identifiers per call. There is no
manifest flag for the method: the host calls it and reads `unsupported`
as no answer. The host's `edition_lookup` job calls it for the ISBNs of
store feed entries (see
[Store feed shelves](../internals/discovery.md#store-feed-shelves)).

`passages` answers text the host embeds and keeps with its credit. The identifiers
are one work's: its editions' ISBNs, ASINs and Open Library edition ids
and its Open Library work id, at most `MAX_PASSAGE_IDS` (64), never
empty. `languages` lists the library's language tags, most preferred
first, at most `MAX_PASSAGE_LANGUAGES` (8); empty means any. Find the
text by identifier, never by title. The host refuses a reply with more
than `MAX_PASSAGES` (8) passages, or a passage that:

- has kind `unspecified` (today the one kind is `plot`);
- has a language that is not a tag of 2 to 35 letters, digits and `-`
  starting with a letter, or whose primary subtag was not asked when
  languages were asked;
- has blank text, text over `MAX_PASSAGE_BYTES` (64 KiB), or control
  characters other than tab and line breaks;
- has a `sourceUrl` that is not `https://` with a host, or with white
  space, or over `MAX_PASSAGE_FIELD_BYTES` (2,048 bytes);
- has a blank `revision`, or one with control characters or over 2,048
  bytes. The revision names the version of the page the text was read
  from; another value tells the host the text changed;
- has a `licence` that is not an SPDX-style identifier (1 to 64 letters,
  digits, `.`, `+` and `-`), such as `CC-BY-SA-4.0`;
- has a `title` with control characters or over 2,048 bytes.

The host's `passage_lookup` job calls it for each work and keeps the
passage it embeds with its title, address, revision and licence (see
[Plot summaries](../internals/discovery.md#plot-summaries)). As with
`editions`, there is no manifest flag: `unsupported` is no answer.

`person` answers a biography and a picture the host shows on the
person's page with their credit. `name` is how the library writes the
name, and `roles` says whether they are credited as `author`, `narrator`
or both. `ids` holds up to `MAX_PERSON_IDS` (16) ids of theirs, each
`{ source, value, marketplace? }`, where `source` is the plugin key of
the store that gave it (`audible`) or a catalog (`openlibrary`).
`workIdentifiers` names up to `MAX_PERSON_WORK_IDS` (32) of their books,
and `languages` works as for `passages`. Find the person by an id or
through a book. A name alone is not enough: when two people could be
meant, answer nobody. The host refuses a reply with more than
`MAX_PERSON_ENTRIES` (8) biographies or pictures, or an entry that breaks
a rule:

- a biography is `{ language, text, sourceName, sourceUrl?, revision?,
  licence? }`: plain text of at most `MAX_BIOGRAPHY_BYTES` (32 KiB) in a
  language that was asked, with the same language, control character and
  licence rules as a passage;
- a picture is `{ imageUrl, sourceName, sourceUrl?, credit?, licence? }`:
  an `https://` address the host downloads through the media downloader,
  on [a host the plugin may name](capabilities.md#covers-and-samples-on-other-hosts).
  The host leaves out a picture on any other.
  `credit` names who made it, and `licence` is a short name such as
  `CC BY 2.0`, not an SPDX identifier;
- `sourceName` and a picture's `licence` are at most
  `MAX_PERSON_LABEL_BYTES` (128), other fields at most
  `MAX_PERSON_FIELD_BYTES` (2,048), none with control characters.

Fill in every credit the source's licence asks to be shown. The host's
`person_lookup` job calls the method (see
[Biographies and pictures](../internals/discovery.md#biographies-and-pictures)),
and `unsupported` is no answer.

A provider that serves only some methods leaves the others to the base
class, which answers typed `unsupported`. Declare the catalog hosts you
call under `[capabilities.network]`. The guest has no other network
access, and the host never fetches on its behalf.

```ts
export class Metadata extends MetadataEntrypoint<Env> {
  async lookup(params: MetadataLookupParams): Promise<MetadataRecord[]> {
    const isbn = params.identifiers.find((id) => id.scheme === "isbn");
    // Identifier values come from library data: check them before they
    // reach a URL.
    if (!isbn || !/^[0-9X-]{10,17}$/i.test(isbn.value)) return [];
    const res = await fetch(`https://openlibrary.org/isbn/${encodeURIComponent(isbn.value)}.json`);
    if (!res.ok) return [];
    const edition = (await res.json()) as { title: string };
    return [
      {
        title: edition.title,
        abridgement: "unknown",
        workKind: "book",
        expressionKind: "text",
        mediaKind: "print",
        identifiers: [isbn],
        credits: [],
        seriesEntries: [],
      },
    ];
  }
}
```

For a complete provider, see the first-party `openlibrary` and `audnexus`
plugins under `crates/bookclerk-plugins/optional/` (`metadata-openlibrary`
and `metadata-audnexus`).

The host asks every deployed provider in turn: for Audible ASIN matching
and missing details after scans and uploads, Discover title details, the
acquire chapter overlay, and `bookclerk discover enrich-metadata`. Lookups and searches collect records
from every provider; `chapters` stops at the first layout with `found`
set. A provider that fails is logged and skipped
([integrations](../server/integrations.md#open-library-audnexus-and-hardcover)).

#### Lookup accounts

Some catalogs answer only signed-in requests, and count them against the
account that makes them (Hardcover is one). Such a provider runs its
lookups as one account it links itself:

1. Export `storefront` too, and link the account through it as any store
   account is linked ([browser sign-in](#browser-sign-in) included). Its
   `scan` can answer an empty, complete pass, and `loginComplete` should
   set `scanEnabled: false`.
2. Declare one `type = "account"` setting and a
   [`[metadata]`](manifest.md#metadata-lookup-accounts) table with
   `account = "lookup"`. An administrator picks the account in that
   setting: one an operator, owner or administrator connected, never a
   member's own (the host refuses calls as one).
3. Read `params.credential` on `lookup`, `search`, `chapters` and
   `editions`. It is an `AccountCredential` (`accountId`, `credentials`,
   `refreshKeptElsewhere`), the same the host sends on `scan`. With no
   account picked, `accountId` is empty and `credentials` has no bytes:
   fail with `unauthorized`. `passages` and `person` carry no credential.

The host keeps the lookup account signed in, so a provider never renews
it on a metadata call. `refreshKeptElsewhere` is always true on these
calls: use the access token as it is. Before each call, when the stored
sign-in expires within 30 minutes, the host calls the plugin's
`refreshCredentials` and stores the answer, under the same per-account
lease as every other [refresh](#refreshed-credentials), so two refreshes
never race on a rotating refresh token. The refresh finishes and stores its answer even
when the call stops waiting for it. A call that fails with
`unauthorized` makes the host check the account again before the next
call.

When the `[metadata]` table declares `units_per_day`, the host charges
each call its `call_units` cost (default 1) against the account's share
for the UTC day before calling the plugin, in one guarded database write
per call. A call past the share fails with `rate_limited` and the wait
until the next UTC midnight; the plugin is not called. The counts live in
the `account_usage` table, keep only the current day, and go away with
the account.

### Media downloaders

Export `mediaDownload` to download public media for the host: cover
images, and storefronts' audio samples. The host never fetches such a URL
itself: it hands the URLs to a media downloader, then checks each body's
real type, decodes it with limits and re-encodes it before it stores or
serves anything.

The typed methods on `MediaDownloader` and `MediaDownloadEntrypoint` are:

| Method | Notes |
| --- | --- |
| `health` | Liveness and readiness |
| `downloadMedia` | `({ urls, maxBytes, conditions, media, rangeStart, rangeLength }, sink)` → `DownloadResult[]`. Fetch each URL and put its body into `sink` under the key `String(i)`, where `i` is the URL's index. Answer one `DownloadResult` per URL, in request order: `{ url, stored, notModified, contentType?, error?, etag?, lastModified?, cacheControl?, expires?, date?, age?, status?, completeLength? }` |

- `urls` holds 1 to `MAX_DOWNLOAD_URLS` (32) absolute `https` URLs, and
  `maxBytes` is at most `MAX_IMAGE_BYTES` (10 MiB) for images and
  `MAX_AUDIO_BYTES` (32 MiB) for audio.
- `media` is `image` (covers, the default) or `audio` (a storefront's
  public sample, for [book samples](../adr/book-samples.md)). Send
  `Accept: image/*` or `audio/*` to match, and answer a body whose
  `Content-Type` is plainly not that kind with `stored: false` and an
  error. The host still checks the real type of every body itself.
- `conditions` holds the validators the host already has, by index, and
  may be shorter than `urls`. Send `conditions[i].ifNoneMatch` as
  `If-None-Match` and `conditions[i].ifModifiedSince` as
  `If-Modified-Since` when they are set. Each value is at most
  `MAX_DOWNLOAD_HEADER_BYTES` (1024) bytes.
- `rangeLength` over 0 asks for that many bytes of each body from
  `rangeStart` on, and comes without `conditions`. Send
  `Range: bytes=<rangeStart>-<rangeStart + rangeLength - 1>`. Store the body
  only for a `206` whose `Content-Range` names exactly those bytes, with
  `completeLength` set to the complete length it states. For any other
  answer, a `200` included, store nothing and answer `stored: false` with an
  error: the host then waits for the whole body it is already downloading.
- When the server answers `304 Not Modified`, put nothing into the sink
  and answer `stored: false, notModified: true`: the host's copy is still
  current.
- Copy the server's `ETag`, `Last-Modified`, `Cache-Control`, `Expires`,
  `Date` and `Age` into the answer verbatim, for a `200` or a `304`. Leave
  out a value longer than `MAX_DOWNLOAD_HEADER_BYTES`; the host refuses an
  answer that carries one, or one that is both `stored` and
  `notModified`. The values are advisory: the host parses them again with
  its own limits.
- `sink` is a host-served `Destination` that accepts only `put`, only for
  the keys `0` to `urls.length - 1`, each once. A body over `maxBytes`
  fails that `put` with `payload_too_large`; every other method is
  `unsupported`.
- Answer a failed URL with `stored: false` and an `error` such as
  `HTTP 404`. Throw only when the whole request is malformed.
- When the failure is the server's own answer, also set `status` to that
  HTTP status (for example `404`). The host treats a `404` or `410` as an
  image that does not exist, and answers its own clients `404` instead of
  a gateway failure; any other status, or none, is a failed download.
  Leave `status` out for a timeout, a refused host or a body over the
  cap.
- The host checks the answer: one entry per URL, the URLs as asked, and a
  body for every `stored: true`. A `stored` answer with no body becomes an
  error.
- Calls arrive side by side: the host asks for the end of a sample while
  its front is still arriving, and for covers meanwhile. It runs at most 4
  `image` calls at once on one guest, since it holds their bodies in
  memory.

Bodies go to the sink rather than into the reply, because a reply is
capped well below one image (see the
[workerd bridge](../internals/workerd-bridge.md#post-invoke)).

```ts
export class MediaDownload extends MediaDownloadEntrypoint<Env> {
  async downloadMedia(params: MediaDownloadParams, sink: Destination): Promise<DownloadResult[]> {
    const out: DownloadResult[] = [];
    for (const [i, url] of params.urls.entries()) {
      const res = await fetch(url);
      if (!res.ok || res.body === null) {
        out.push({ url, stored: false, notModified: false, error: `HTTP ${res.status}` });
        continue;
      }
      await sink.put(String(i), res.body);
      out.push({ url, stored: true, notModified: false });
    }
    return out;
  }
}
```

The first-party `media_download` plugin
(`crates/bookclerk-plugins/platform/media-download`) is the complete
downloader. It holds the `*`
[any public website](capabilities.md#network-rules) grant, because cover
art and samples live on every store's and catalog's own CDN.

### Metadata file dialects

Export `metadataFiles` to read, and optionally write, the metadata files
that sit next to a book's audio: a `metadata.json` from another library
manager, an OPF, an NFO, a `desc.txt`. Sidecar parsing lives in plugins,
never in the host: the host finds the files, hands the bytes to the
plugin that declared the dialect, and checks what comes back.

Each dialect is a row under [`[metadata_files]`](manifest.md#metadata_files-metadata-file-dialects)
in `plugin.toml`. The row names the files it claims, the fields the
format carries and whether the plugin also writes it.

The typed methods on `MetadataFiles` and `MetadataFilesEntrypoint` are:

| Method | Notes |
| --- | --- |
| `health` | Liveness and readiness |
| `parse` | `({ dialect, fileName, bytes })` → `MetadataFileRecord`. Read one file and say what it states about its edition |
| `render` | `({ dialect, record, fields, existing, audioFiles })` → the new file's bytes (`Uint8Array`, or a string written as UTF-8). Set each field in `fields` to the record's value and keep the rest of `existing` as it was |

A `MetadataFileRecord` lists in `present` every field the file states,
including a field it states as empty. A field the file does not mention
stays out of `present`: absent means unknown, not cleared. `creditRoles`
does the same for credits: it names each role the file states, so a file
that lists only narrators says nothing about authors. `explicitness`
(`unknown`, `clean` or `explicit`) says whether the file marks the edition
as explicit content, as Audiobookshelf's `metadata.json` does with
`explicit`.

The host checks both directions:

- `dialect` is one the plugin declared, `fileName` is a plain file name
  (no path) of at most 255 bytes, and `bytes` is at most
  `MAX_METADATA_FILE_BYTES` (256 KiB). A larger file is skipped rather
  than sent. The cap keeps the whole call inside one bridge request (see
  the [workerd bridge](../internals/workerd-bridge.md#post-invoke)).
- A parsed record lists each field at most once, carries a value only for
  a field in `present`, and states only fields and credit roles the
  dialect declares. Labels are non-blank single lines of at most
  `MAX_METADATA_FILE_TEXT_BYTES` (1024) bytes; `description` is at most
  `MAX_METADATA_FILE_DESCRIPTION_BYTES` (64 KiB); each list holds at most
  `MAX_METADATA_FILE_LIST_ENTRIES` (256) entries and `chapters` at most
  `MAX_METADATA_FILE_CHAPTERS` (2000), in start order with no depth jump
  of more than one. `publishedAt` is `YYYY`, `YYYY-MM` or `YYYY-MM-DD`.
- `render` is sent only to a dialect with `writes = true`, only for fields
  the dialect carries, and the answer is at most
  `MAX_METADATA_FILE_BYTES`. `existing` is empty when the host creates the
  file. `audioFiles` lists the edition's audio files in playback order,
  each a plain file name with its running time in milliseconds (0 when
  unknown, never past 2^53 - 1), at most `MAX_METADATA_AUDIO_FILES`
  (4096) of them; it is empty when the host does not know them. Chapter
  starts in `record` count from the start of the first file, so a format
  that names its audio, such as a CUE sheet, can place each chapter in
  its file. An empty answer means the dialect has nothing left to write; the
  host decides whether to remove the file.
- Throw `invalid_params` from `parse` for a file the dialect cannot read.
  The host records the file as unreadable and moves on. Any reply that
  breaks a rule above is refused as `internal`.

```ts
export class MetadataFiles extends MetadataFilesEntrypoint<Env> {
  async parse(params: MetadataFileParseParams): Promise<MetadataFileRecord> {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(params.bytes).trim();
    if (text === "") {
      return { present: ["description"] };
    }
    return { present: ["description"], description: text };
  }

  async render(params: MetadataFileRenderParams): Promise<string> {
    return params.record.description ?? "";
  }
}
```

The first-party `metadata_files` plugin
(`crates/bookclerk-plugins/platform/metadata-files`) reads and writes OPF
package documents, Kodi `album.nfo` files and CUE sheets, and reads Libation's catalog record without writing it. A format that belongs to one tool
lives in that tool's plugin. The plugin's README lists what each record
maps to.

The host does not call the entrypoint yet beyond health probes. Finding
the files, matching them to editions and writing changes back come with
the metadata file sync work.

### Notifiers

Export `notifier` to deliver notifications to one outside service: a
chat webhook, a mail relay, a paging service. The host decides what to
send and to whom (see the [notifications ADR](../adr/notifications.md));
a notifier only sends one message, which the host has already rendered,
to one destination. `[notifier]` in
[`plugin.toml`](manifest.md#notifier-notifiers) declares the destination
kinds, formats and personal address fields.

The typed methods on `Notifier` and `NotifierEntrypoint` are:

| Method | Notes |
| --- | --- |
| `health` | Liveness and readiness: can the service be reached with the current settings |
| `send` | `({ message, destination, recipients })` → `{ providerId?, messageId?, place?, state?, recipients? }`. Send one message and say how far it got; see [What a send answers](#what-a-send-answers) |
| `validateDestination` | `({ addressJson })` → `{ addressJson, label? }`. Check and normalise a personal address a patron entered; `label` is a short hint that is never a secret (`a***@example.com`). The default accepts the address as given |
| `checkDeliverability` | `({ message })` → `{ checks, advice }`. Run the plugin's own deliverability checks on a sample (the host's `test` notification) and merge what they find. Only called when the manifest sets `deliverability_check`; the default answers `unsupported`. The host waits up to `DELIVERABILITY_CHECK_DEADLINE_MS` (two minutes) |

A `NotificationMessage` carries `notificationId` (the same on every
destination's copy; where the service takes an idempotency key, build it
from `notificationId` and the destination's `destinationId`, so two
addresses on one service account both receive it and a retry to the same
destination reuses the same key), `notificationType`, `severity`, `title`, a plain `text` body,
optional `markdown` and `html` bodies, an optional `link` into the
library, labelled `fields`, an optional `groupKey` for threading, and an
alert action and key for services that open and close incidents. When
`sensitive` is set the body carries a secret, such as an account-mail
link: never log it. `libraryOrigin` is the library's home page, built from
its public origin like `link`, for footers; it is absent when no public
origin is set. `unsubscribeUrl` is the one-click unsubscribe link (RFC
8058) of a patron notification sent to the patron's own address, also
built from the public origin: a `POST` of `List-Unsubscribe=One-Click` to
it turns that type off at that address, and a `GET` shows a confirmation
page. It is absent for channels, account mail and when no public origin
is set. An email notifier puts it in `List-Unsubscribe` with
`List-Unsubscribe-Post: List-Unsubscribe=One-Click` and links it from the
footer; other notifiers may show it as a link. The destination is `channel` (its target lives in
the instance's settings, and `addressJson` is empty) or `personal` (its
`addressJson` is a JSON object of the declared address fields, which may
hold secrets and is never logged).

`theme`, beside `message` and `destination`, says how the library wants its
messages to look: colors, font stacks, a corner radius and an optional PNG
logo, all checked by the host. `checkDeliverability` gets it too. Use it when
you lay messages out yourself, as inline styles, and send the logo inside the
message. It is the same for every recipient. A `theme` with an empty
`revision` means the host has none for you; use your own look. A notifier
that sends plain text ignores it. See [Themes](themes.md).

#### What a send answers

`send` returns once the service took the message:

- `providerId` is the service's id for it, and `messageId` the id the
  plugin itself gave it (an email's `Message-ID`).
  [Delivery reports](#delivery-reports) name a message by either. Derive
  `messageId` from `message.notificationId` and the destination's
  `destinationId`: a repeat of the same message then has the same id. Account
  mail with a link gets a new link, and so new ids, on each attempt. The host keeps the ids of every
  attempt, so a report may name any of them.
- `place` is where it landed, as `service:kind:id` (`discord:channel:1234`),
  when the service says. The library keeps it so another plugin that posts
  there can tell what is already there. Never put a secret or the address in
  it.
- `state` says how far it got, `accepted` when left out. Answer `delivered`
  only when the recipient's own service confirmed it (a chat API that
  posted the message; never an SMTP server's `250`). Answer `ambiguous`
  when the connection was lost after the whole message was handed over, so
  that the host, not the plugin, decides whether a second copy is worth
  it.
- `recipients` is for a channel that sends to several addresses: one row
  each, with a stable `recipient` key that is not the address, a masked
  `label`, a `state` and an optional machine `code` (`550 5.1.1`). Rows may
  also be `deferred` (tried again) or `rejected` (not). `state` is then
  ignored. The next attempt's `recipients` parameter lists the keys to
  send to; it is empty when everyone is due.

A row with a bad key, a repeated recipient or one past
`MAX_NOTIFY_RECIPIENTS` is dropped. An answer left with none of the rows it
had counts as `ambiguous` for the whole message.

How `send` fails decides what happens next:

- `rate_limited` is retried, after `details.retryAfterMs` when the
  service said how long (capped at one hour), otherwise on the job's
  backoff;
- `unavailable`, `deadline_exceeded` (the call ran out of time) and
  `cancelled` (the host stopped it, for example on shutdown) are retried on
  the job's backoff;
- any other error fails this destination for this message.

The host checks both directions:

- A message has a printable `notificationId` of at most 128 bytes, a
  type id, a non-blank one-line title of at most
  `MAX_NOTIFICATION_TITLE_BYTES` (256), `text` and `markdown` of at most
  `MAX_NOTIFICATION_TEXT_BYTES` (16 KiB), `html` of at most
  `MAX_NOTIFICATION_HTML_BYTES` (64 KiB), at most `MAX_NOTIFICATION_FIELDS`
  (25) fields with values of at most `MAX_NOTIFICATION_FIELD_BYTES` (1 KiB),
  and an alert key exactly when the alert action is not `none`. A link
  is `https`, or `http` only to a loopback host, with no credentials.
- An address document is one JSON object of at most 16 keys, each
  `[a-z][a-z0-9_]{0,63}` and given once, with one-line string values; the
  whole text is at most `MAX_NOTIFIER_ADDRESS_BYTES` (4 KiB). A
  `validateDestination` answer that breaks these rules, or an empty
  address, is refused as `internal`.
- A deliverability report has at most `MAX_DELIVERABILITY_CHECKS` (8)
  checks, each with a `service`, an `outcome` (`passed`, `warning`,
  `failed` or `skipped`), a one-line `summary` and an optional
  `reportUrl`, and at most `MAX_DELIVERABILITY_ADVICE` (32) pieces of
  advice, each with an `outcome`, a `title`, a `detail` and the `sources`
  that raised it. A longer list refuses the report. Every text is cut to
  one line at its cap (256 bytes for names and titles, 1 KiB otherwise), a
  report link is dropped unless it is a credential-free `https` URL,
  `skipped` advice is shown as `warning`, and at most 8 sources are kept.
- A provider id or place that is empty, longer than 1 KiB or not one line is
  dropped; the message still counts as accepted. An error's text is cut
  to one line of 512 bytes for the delivery log.

```ts
export class Notifier extends NotifierEntrypoint<Env> {
  async send({ message }: NotifySendParams): Promise<NotifySendResult> {
    const res = await fetch(this.env.CONFIG.webhook_url, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ text: `${message.title}\n${message.text}` }),
    });
    if (res.status === 429) {
      const seconds = Number(res.headers.get("retry-after") ?? "0");
      throw new PluginError("rate_limited", "service is busy", {
        retryAfterMs: seconds * 1000,
      });
    }
    if (res.status >= 500) throw new PluginError("unavailable", `HTTP ${res.status}`);
    if (!res.ok) throw new PluginError("invalid_params", `HTTP ${res.status}`);
    return {};
  }
}
```

The host gives `send` 30 seconds and `validateDestination` 6 seconds;
a call that runs longer is dropped and answers `unavailable`, so a send
is retried. Keep your own time limit under it: a notifier that has handed
the message over and is still waiting for the answer should return
`ambiguous` before the host drops the call, or the message may go out twice.

The host calls `send` from one `notify_send` job per delivery and
records the answer in the delivery log; see
[Notifications](../server/notifications.md) for retries and pausing.

For a complete notifier, see the first-party `webhook` plugin under
`crates/bookclerk-plugins/optional/notifier-webhook`.

### Delivery reports

Some services say later what became of a message, usually by webhook. A
notifier passes that on with `env.NOTIFY.report`. It needs:

- `delivery_reports` under [`[notifier]`](manifest.md#notifier-notifiers),
  naming the kinds it can report: `delivered`, `delayed`, `bounced` (for
  good) and `complaint` (marked as spam). Declaring any gives it the
  `NOTIFY` binding.
- A way to hear from the service, such as a [webhook](#inbound-webhooks-webhooks)
  row with `respond = true`: the host checks the signature, wakes the
  plugin, and the plugin's status tells the service whether to try again.

```ts
async webhookRequest(request: IncomingWebhookRequest): Promise<Response> {
  const events = readEvents(request.body); // the service's own format
  if (!events) return new Response(null, { status: 400 });
  const { unmatched } = await this.env.NOTIFY.report(
    events.map((event) => ({
      eventId: event.id,
      kind: event.type === "hard_bounce" ? "bounced" : "delivered",
      message: event.messageId,
      code: event.status,
      occurredAtMs: event.time,
    })),
  );
  // It may name a message whose `send` is still being recorded.
  return new Response(null, { status: unmatched.length > 0 ? 503 : 204 });
}
```

- `eventId` is the service's id for the report. The host applies each id
  once per instance, so a repeated or replayed request does nothing.
- `message` is the `providerId` or `messageId` the send answered.
- `recipient` names one row of a message to several, by its key. Without it
  the report is about everyone the named attempt was handed over for: those
  who got no answer are settled by it. Recipients the service put off, or
  that only another attempt was for, are still tried again, and the log
  shows the report with the recipients it is about. When attempts share an
  id, it counts only for recipients of all of them, and is `ignored` when
  there are none, so prefer a report that names its recipient.
- `code` is a short machine code. Never pass the service's text on: it can
  hold addresses.
- `occurredAtMs` is stored as now when it is missing or in the future.

`report` takes 1 to `MAX_NOTIFY_REPORTS` reports and answers `recorded`,
`ignored` (repeats, or older news than the log has) and `unmatched`, the
`eventId`s that name no message this instance sent. It never finds another
instance's message. Reports may come in any order: `complaint` outranks
`bounced`, which outranks `delivered`, which outranks `delayed`. A
malformed report refuses the whole call with `invalid_params`, and an
undeclared kind with `forbidden`; more than 60 calls a minute are
`rate_limited`.

The host decides what follows from a report, such as pausing a patron's
address (see [Notifications](../server/notifications.md#retries-pausing-and-the-delivery-log)).
Without reports the log says `accepted` and no page claims more. Python
authors call `env.NOTIFY.report([...])` with the same keys.

### Raising notifications

A plugin that declares [`[[notifications.types]]`](manifest.md#notificationstypes-notifications-a-plugin-raises)
gets an `env.NOTIFY` binding whose `raise` takes the types an
Administrator approved (`notify:<type>` on the consent request); with none
approved there is no binding. The host routes
each raise by the administrators' rules and each patron's preferences;
the plugin never learns where it went.

```ts
await env.NOTIFY.raise({
  notificationType: "sync_failed",
  fields: { Account: account.name },
  linkPath: `/accounts/${account.id}`,
  alertAction: "trigger",
  alertKey: `sync:${account.id}`,
});
```

- `notificationType` is a declared type id, without the plugin prefix
  the host adds.
- `fields` are `{ name, value }` rows or a plain object, with the caps of
  a message's fields.
- `patronId` is required for a `patron` type: the patron's library
  user id in decimal (`"42"`, with no sign or leading zero), for a patron
  who holds the store account the invocation runs for.
- `linkPath` is a path inside the library (`/books/42`): it starts with
  one `/` and has no space or backslash. The host adds its public origin.
- `groupKey`, `alertAction` and `alertKey` follow the message rules.

`raise` answers the host's `notificationId`, or `invalid_params` for an
undeclared or unapproved type or a malformed raise, `forbidden` for a patron
outside the scope, and `rate_limited` past the raise budget.
Python authors call `env.NOTIFY.raise_(...)` with snake-case keywords.
Native guests receive the binding as `Bindings.notify`.
The binding is handed to the instance's entrypoint calls (not to
stream copies). A plugin may raise at most 30 notifications a minute on
each computer that runs it, over all its sessions.

### What patrons do (`env.ACTIVITY`)

A plugin with [`[bindings.activity.*]`](manifest.md#bindings-calls-into-the-library)
rows can look up what patrons did with books and change it for one of them.
It is for a plugin that learns of a change by itself, such as a chat bot. A
store keeps using [`personalState`](#personal-state), which the host calls
when it syncs.

```ts
const outcome = await env.ACTIVITY?.wishlist?.add({
  patronId,
  book: { asin: "B0WISHED01" },
  title: "The Tide Clock",
});
// "saved", "unchanged" or "outdated"
```

| Part | Look up (`:read`) | Change (`:write`) |
| --- | --- | --- |
| `wishlist` | `list` | `add`, `remove` |
| `follows` | `list` | `add`, `remove` |
| `progress` | `list`, `listStatuses` | `setPosition`, `setFinished`, `setStatus` |
| `ratings` | `list` | `save`, `remove` |
| `reviews` | `list`, without the text | `save`, `remove` |

**What is there.** `ACTIVITY` is missing when no part was approved, and a
part is missing when neither access to it was. A call to the other access
answers `forbidden`. Reading an area is also approved by an event row of that
area, since it is the same scope.

**Books.** `book` names one book in exactly one way: `workId` or `editionId`
as events carry them, `asin`, `isbn`, or a store's `productId` with the
store's `pluginKey` (left out for your own plugin). There is no lookup by
title. A book the library doesn't know, or this patron may not see, is
`not_found`. The exception is `wishlist.add`: the host looks the book up in
the stores, and shows your `title` and `authors` until one answers.

**Patrons.** `patronId` is the patron's id in decimal, as events and
[`env.PATRONS`](#patrons-and-their-outside-accounts-envpatrons) give it. A
disabled patron is `forbidden`. You decide who a call is for, so never take
the id from something a stranger can type.

**Outcomes.** Every change is safe to repeat.

- `saved`: the library stored it and published its
  [event](#wishlist-and-follow-events), whose `origin` is `plugin` and
  `originPlugin` your key. Skip your own if you listen to them.
- `unchanged`: the library held that value already. Nothing is published.
- `outdated`: you sent a `changedAtUnixMs` older than what the library holds,
  which stays. Leave the time out for a change made now.

A saved change is like the patron's own: it goes to their stores and linked
libraries. A review is the exception: it is never posted to a store, even
when it replaces one the patron chose to post.

**Lookups.** `list` takes `patronId`, `workId` (not for `follows`), `cursor`
and `limit` (at most 200, the default) and answers `{ entries, cursor }`.
Entries carry `patronId` only when the row's `identity` was approved, and
without it a `patronId` filter is `forbidden`. They are
ordered by what they are about, which says nothing about whose they are.

**Limits.** 120 calls a minute for the plugin on each computer that runs it,
over all its sessions, lookups and changes together, then `rate_limited`.

Python has the same parts with snake-case names
(`env.ACTIVITY.progress.set_position(...)`). Native guests receive the
`Activity` capability as `Bindings.activity`, with `list` and `change`.

### Patrons and their outside accounts (`env.PATRONS`)

A plugin that serves people elsewhere knows their account there, not which
patron they are. With `patrons:write` the host links the two, and the patron
confirms it:

```ts
const patronId = await env.PATRONS.linked(chatUser.id);
if (!patronId) {
  const { url } = await env.PATRONS.linkUrl({
    externalId: chatUser.id,          // the account's own id, never its name
    label: `@${chatUser.name}`,       // what the patron knows it by
  });
  await reply(chatUser, `Link your library account: ${url}`); // to them alone
}
```

1. `linkUrl` answers an address that works once, for 15 minutes. A newer one
   for the same account replaces it.
2. The person opens it and signs in to the library. The page names your
   plugin and the `label`, and says what linking means.
3. They confirm, and `linked(externalId)` answers their patron id from then
   on. An account linked to someone else before moves to them.

> [!WARNING]
> Send the address only to the account it is for, in a private message.
> Whoever opens it links *their* patron account to that outside account.

- `linkUrl` is `unavailable` while the library has no public address.
- `unlink(externalId)` ends a link. The patron can too, under **Settings →
  Devices and apps → Connected services**, so ask `linked` each time rather than keep
  the answer.
- Links belong to your plugin: you see and end only your own.
- `list({ cursor, limit })` answers the active patrons as `{ patronId, name
  }`. It needs `patrons:read`.
- `label` is at most 128 bytes, without control, invisible or
  text-direction characters.
- 60 calls a minute for the plugin on each computer, over all its sessions,
  then `rate_limited`.

#### Link codes (`[link_codes]`)

With a [`[link_codes]`](manifest.md#link_codes-codes-people-type-elsewhere)
table, the person starts in the web app instead. They get a code such as
`7K3M-9QXT` and type it where you serve them. It needs no public address.

```ts
// Someone typed "/link 7K3M-9QXT".
try {
  const patronId = await env.PATRONS.redeemCode({
    kind: "patron",
    code: typed,
    externalId: chatUser.id,
    label: `@${chatUser.name}`,
  });
  await reply(chatUser, "Your library account is linked.");
} catch (error) {
  if (error instanceof PluginError && error.code === "not_found") {
    await reply(chatUser, "That code doesn't work. Get a new one.");
  } else throw error;
}
```

- A code works once, for ten minutes, and only for your plugin. One that was
  used, replaced, expired or mistyped is `not_found`.
- Pass what the person typed as it is: letter case, spaces and hyphens don't
  matter.
- `kind: "patron"` links the account to whoever made the code and answers
  their patron id. `externalId` and `label` are those of `linkUrl`.
- `kind: "library"` takes a code an Administrator made and answers nothing.
  Leave out `externalId` and `label`. Keep what you connected yourself. A
  code of one kind is `not_found` as the other.
- A call counts toward the same 60 a minute.

**Before anyone types it**, each code is announced on the queue you named, as
JSON. Only your plugin gets it, even if another one consumes a queue of the
same name:

```ts
interface LinkCodeMade {
  kind: "patron" | "library";
  codeHash: string;         // SHA-256 of the 8 characters, unpadded base64url
  expiresAtUnixMs: number;
}
```

The message's `source` is empty, because the host sent it. Another plugin that
may send to a queue of that name shows its own key there.

A plugin that hears the code itself can acknowledge the message and do
nothing. Use the hash when a service of yours hears the codes of many
libraries: it hashes what was typed, finds the library that announced it, and
your plugin there calls `redeemCode` with `codeHash` in place of `code`.
Hash the capital characters without the hyphen, with `O` as `0`, and `I` and
`L` as `1`.

> [!WARNING]
> Whoever types a code first uses it. Take one in private, and never repeat
> it in a place others read. Don't log it either: Bookclerk can't always
> recognize a code in your log lines.

In Python it is `redeem_code("patron", code=..., external_id=...,
label=...)`; in Rust, `Patrons::redeem_code` with `RedeemCodeParams`.

#### When you don't need links

Using links is up to you. A plugin that can tell its patrons apart in
another way can call `env.ACTIVITY` with their ids directly.

### What the library has (`env.LIBRARY`)

A plugin with
[`[bindings.library.*]`](manifest.md#bindings-calls-into-the-library) rows
can look books up, see how far downloads are, and ask for one:

```ts
const page = await env.LIBRARY?.books?.search({ query: "tide clock", forPatron: patronId });
const book = page?.books[0];
if (book) {
  await env.LIBRARY?.downloads?.request({ book: { workId: book.workId }, forPatron: patronId });
}
```

| Part | Look up (`:read`) | Change (`:write`) |
| --- | --- | --- |
| `books` | `search`, `get`, `names` | |
| `downloads` | `list` | `request` |
| `holdings` | `list` | |
| `fingerprints` | `list`, `get` | |
| `listings` | `list` | |

As with [`env.ACTIVITY`](#what-patrons-do-envactivity), a part is missing
when no access to it was approved, books are named by one id, and an event
row of the same area approves its lookups too.

**Books.** `books.search` finds books by words, the best first; without a
`query` it walks every book the library has, by title. `books.get` answers
one with its description as plain text, its editions, its series and people,
and whether the library has it (`held`): it also knows books it does not
have, such as one a patron wishes for. An episode answers its podcast.
With `forPatron`, a held book can carry a `libraryUrl` for that patron.
It opens the normal sign-in-protected book page. The daemon omits the link
without authentication, a configured public HTTPS origin and public DNS
answers. Never share the link in an announcement.
An edition has a `coverUrl` when its store gave a public `https` address for
its cover; the image itself stays with the store. `books.names` lists the
`series`, `author` or `narrator` names of the library's books, whose `id` a
[follow](#what-patrons-do-envactivity) takes: as a `series` for a series, and
as a `person` for an author or a narrator, since following someone covers all
they do. Two people or two series can share a name.

**One patron's view.** With `forPatron`, a lookup answers only what that
patron may see, and a book they may not see is `not_found`. A person or
series hidden from them by name is in no answer's names, even when a book of
theirs is, so a page of names can be short or empty and still have a next
one. Without it, a lookup answers the whole library. Always pass it when the answer goes to a patron.

**Downloads.** `downloads.list` answers editions as `queued`, `downloading`,
`acquired` or `failed`, narrowed by `state` and `workId`. `downloads.request`
queues a download of a book that a store account of the library holds:

- `queued`: it waits its turn, at the account's usual pace. `downloads.list`
  shows it once that turn comes; until then the edition keeps the state of
  the attempt before, or is not listed.
- `unchanged`: the library has it, or was asked before.
- `forbidden`: no account can download it, or the patron in `forPatron` may
  not ask for books. A plugin can't buy anything.

**Holdings.** `holdings.list` answers which editions store accounts,
branches and patrons have, and whether each can still be downloaded. Entries
carry `patronId` only when the row's `identity` was approved, and without it
a `patronId` filter is `forbidden`.

**Fingerprints.** `fingerprints.list` walks the stored copies whose every
audio file has a current [fingerprint](../server/media.md#audio-fingerprints).
A copy names its edition with the edition's own identifiers, the `store` it
was downloaded from (absent for an upload), and its `files` in playing
order. `storeIdentifiers` are those of the identifiers that are the
product id of the edition at the copy's own `store`, and are empty for a
copy without a `store` or from a store that numbers its products with ids
of its own; the others may be another store's or come from a lookup by the
title.
Each file has an `algorithm`, a `digest`, a number of `hashes` and a
`durationMs`. It names no account, patron or path. A page can hold fewer
copies than asked for while `cursor` says more follow.
`fingerprints.get({ digest, offset })` reads one fingerprint's bytes, at
most 128 KiB (`MAX_FINGERPRINT_READ_BYTES`) at a time, with the `size` of
the whole: a byte with the algorithm's number, then every 32-bit hash,
big-endian. Together they hash to `digest`. One the library no longer
stores is `not_found`.

**Listings.** `listings.list` walks what each store says about each edition
of the books its accounts here hold, as the store wrote it: `title`,
`subtitle`, `authors`, `narrators`, `series`, `publisher`, `publishedAt`,
`lengthMinutes`, `language`, `abridgement` and `mediaKind`. An edition two
stores sell has a listing of each. `sourcePackage` is the published package
the store's plugin comes from, and is absent for a plugin installed from a
folder or a registry of your own. No account or patron is named.

A book that only a patron or their own branch reported for an account is left
out until a scan by the library itself finds it, and an identifier only they
gave is left out here and in `fingerprints.list`: a plugin may pass these on
as the library's word.

`identifiers` are only those the store itself gives. The library keeps one
set of identifiers for an edition, whoever found them, so one that may come
from another store or from a lookup by title is left out:

- The store's own product id stays, as an ASIN, an ISBN or a
  [source id](#source-ids).
- The edition's ISBNs stay too, unless another store sells the edition as
  well.
- A store whose product ids are not among the edition's identifiers keeps
  the ISBN only when the edition has exactly one.

**Limits.** Pages hold at most 200 entries (the default), and a plugin can
make 120 calls a minute on each computer, over all its sessions, then
`rate_limited`. Finding books by words, asking
for downloads and everything in `env.DISCOVER` need the running library, and
answer `unavailable` when it is not there yet.

Python has the same parts with snake-case names
(`env.LIBRARY.books.search("tide clock", for_patron=...)`). Native guests
receive the `Library` capability as `Bindings.library`, with `search`,
`get`, `names`, `downloads`, `request_download`, `holdings`, `fingerprints`,
`fingerprint` and `listings`.

### Stores and recommendations (`env.DISCOVER`)

A plugin with
[`[bindings.discover.*]`](manifest.md#bindings-calls-into-the-library) rows
can search the connected stores, read what Discover recommends and ask how
well a book from anywhere goes with a patron:

```ts
const found = await env.DISCOVER?.search?.({ query: "tide clock", forPatron: patronId });
const shelves = await env.DISCOVER?.shelves?.list(patronId);
const [match] = (await env.DISCOVER?.matches?.({ patronId, books: [{ isbn, title }] })) ?? [];
```

- `search({ query, forPatron, cursor, limit })` asks the stores. `query` is
  at least 2 bytes. With `forPatron`, books that patron may not see are left
  out, so a page can be short, or empty, while `cursor` says more follow.
- `shelves.list(patronId)` answers the patron's shelves as `{ shelfId, title,
  books }`, without those they hide. It is empty while the library has not
  worked them out yet.
- `shelves.get({ patronId, shelfId, cursor, limit })` answers the books on
  one. A shelf can be gone after the next ranking, which is `not_found`.
- A book carries `asin`, `isbn`, and its `listings` as `{ pluginKey,
  productId }`. Each of these can name the book in
  `env.ACTIVITY.wishlist.add`. A plugin that also has `library.books:read`
  gets `workId` when the library knows the book.
- `matches({ patronId, books, withOffers, radarLimit })` says how each of up to 48 books
  goes with the patron's taste, in the order asked. A book needs a `title`;
  its `authors`, `series`, `genres` and `description` make the match better,
  and together the books' text takes at most 32 KiB. The answer is
  `{ known, percent, held, offers, sampleUrl?, libraryUrl?, discoverUrl?, radar }`
  for each book.
  - `percent` is the match the web app shows, 0 to 100. `known` is `false`
    while the patron has no taste of their own yet, or the library could not
    read the book's text in time. Asking again later may know it.
  - For one book, the optional `radarLimit` requests 1 to 6 axes comparing the
    patron's taste with that book. Each `radar` entry has a display `name`
    and two strengths on a scale from 0 to 1000, `share` for the patron and
    `bookShare` for the book. The list is empty without a request, a known
    score or `library.books:read` approval. Older hosts can omit it.
    Keep both the score and the comparison private to that patron.
  - `held` says whether the library has the book where that patron may see
    it. It is told by ASIN and ISBN alone, so `false` can also mean another
    edition is here.
  - A visible holding can include a private `libraryUrl` under the same
    rules as `books.get`. The plugin needs `library.books:read` for that link.
    A holding suppresses purchase offers.
  - When `held` is false and the plugin asks for `withOffers`, the host can
    return a private `discoverUrl` for the matching store edition. It opens
    the library’s Discover book page at `/books/{store}/{product}`. The
    same public address, sign-in and `library.books:read` requirements as
    for `libraryUrl` apply. Show either link only to the asking patron.
  - With `withOffers` (at most 5 books, up to about 5 seconds), `offers`
    gives the lowest available price for a patron allowed to see prices.
    Supplying `format` on the book requests up to six prices for that
    specific edition. Send only its own ASIN or ISBN. The audiobook
    stores answer `audio` when the store product matches. They supply no
    quotes for `ebook` or `print`.
  - A quote has `pluginKey`, `priceCents` in currency minor units,
    `currency` and an optional `url`. The optional `audience` distinguishes
    a `member` price at an active linked account in the store region from
    a `public` price. `observedAt` dates the quote when known. `credits`
    requires explicit confirmation for this account and edition. General
    store terms alone leave it absent. A slow store can miss the deadline.
    `sampleUrl` points to a store's public audio sample.
- Only `matches` answers prices and links, and no answer says why a book was
  recommended.
- Pages hold at most 48 books. A plugin can make 20 calls a minute on each
  computer, over all its sessions, since a search asks every store.

Python has the same methods with snake-case names. Native guests receive the
`Discover` capability as `Bindings.discover`.

### Public addresses (`ingress`)

Export `ingress` to give the library a public `https` address, so patrons
and branches can reach it from outside the home network. The
[`[ingress]`](manifest.md#ingress-public-address) table says how: a
`relay` plugin carries requests from a provider such as a tunnel service,
and a `direct` plugin keeps an address that points at the daemon current.
The host runs at most one ingress instance at a time.

The typed methods on `Ingress` and `IngressEntrypoint` are:

| Method | Notes |
| --- | --- |
| `start` | `()` → `{ origin }`. Bring the address up and answer once it serves. `origin` is `https://` and a lowercase host name of at least two labels, with no port, path, query, user info or trailing dot or slash, at most `MAX_INGRESS_ORIGIN_BYTES` (253) bytes after the scheme. The top label starts with a letter, so nothing a URL parser reads as an IP address passes |
| `health` | `()` → `{ serving, detail }`. Whether the address serves now; `detail` tells the operator why not |
| `stop` | Take the address down. The host stops relying on it once this returns |

A relay plugin hands each request its provider delivers to the library:

```ts
export class Ingress extends IngressEntrypoint<Env> {
  async start(): Promise<IngressStarted> {
    // Connect to the provider; for each request it delivers:
    //   const response = await this.env.ORIGIN.fetch(request, {
    //     clientAddress: providerReportedClientIp,
    //   });
    return { origin: "https://lib.example.net" };
  }
}
```

`env.ORIGIN.fetch(request, { clientAddress })` sends the path and query of
`request.url`, its method, headers and body, and resolves with the
library's `Response`. Both bodies stream. The host checks each request
before the library sees it and refuses it with `invalid_params` when:

- the method is not an HTTP token of at most 32 bytes;
- the target is not a path and query (it must start with one `/`, hold
  only visible ASCII and no `#`) or is longer than
  `MAX_ORIGIN_TARGET_BYTES` (8192);
- there are more than `MAX_ORIGIN_HEADERS` (128) header fields, their names
  and values add up to more than `MAX_ORIGIN_HEADER_BYTES` (64 KiB), a name
  is not a token, a value holds a control or non-ASCII byte, or a field
  describes the connection (`connection`, `keep-alive`, `te`, `trailer`,
  `transfer-encoding`, `upgrade` and the `proxy-*` fields);
- `clientAddress` is set and is not an IP address.

The TypeScript binding drops connection fields itself. `host`,
`forwarded`, `x-forwarded-*` and `x-real-ip` are dropped rather than
refused: the library answers on its own public origin, and the client
address comes only from `clientAddress`. Take it from the provider's own
connection metadata (such as `cf-connecting-ip` on a Cloudflare relay),
never from a header the client sent. Responses follow the same header
rules, so a library response never carries a connection field.

`env.ORIGIN.connect(request, { clientAddress, attachment })` opens a
WebSocket to the library for one upgrade the provider delivered. Pass
the `GET` as the client sent it: the host drops the handshake fields
(`sec-websocket-key`, `sec-websocket-version`, `sec-websocket-extensions`
and the connection fields), makes its own handshake, and passes the rest,
including `sec-websocket-protocol` and cookies, under the same rules as
`fetch`. It resolves with one of:

- `{ socket }`: the library accepted. The socket is one of the instance's
  `SOCKETS`: its messages reach `webSocketMessage` and its close reaches
  `webSocketClose`, `send`, `close` and `serializeAttachment` work on it,
  and it outlives the invocation. Keep in `attachment` what pairs it with
  the provider's side. `socket.protocol` is the subprotocol the library
  chose.
- `{ response }`: the library answered without upgrading (`401`, `404`,
  ...). Pass it to the client as it is; its body is at most
  `MAX_ORIGIN_REFUSAL_BODY_BYTES` (64 KiB).

`connect` needs `[sockets]` (`forbidden` without it) and fails with
`limit_exceeded` once the instance holds `MAX_ORIGIN_SOCKETS_PER_INSTANCE`
(256) of these sockets. Frames follow the socket rules: at most
`maxSocketFrameBytes` (256 KiB) each.

`env.ORIGIN` is present only on a `relay` plugin while it is the active
ingress, and only in the TypeScript SDK; the Python SDK serves `direct`
plugins.

The host runs an `ingress` instance only while it is the library's
active ingress (`bookclerk ingress activate`), an Owner exists and
operator auth is on. It calls `start` once the guest is healthy, `health`
every minute, and `stop` before it retires or replaces the instance.
Every `ORIGIN` request is the `tunnel` transport: the operator's own
paths and credentials are refused, and the operator's exposure choice
decides the rest (see [Public address](../server/ingress.md)).

### Guided setup (`provisioning`)

A plugin that declares [`[provisioning]`](manifest.md#provisioning-guided-setup)
exports `provisioning` with two methods:

- `provision(request) -> ProvisionReply`: `request.grant` holds the
  operator's token (`kind = apiToken`), used for this run only, and
  `request.inputsJson` the operator's choices. The reply is the settings
  to store (`settingsJson`, a JSON object), credentials (`secrets`, key
  and value pairs) and a few summary lines for the screen.
- `deprovision(request)`: removes what `provision` created. Without a
  grant the plugin uses its stored credentials; when they cannot do it,
  it refuses with `unauthorized` and the operator retries with a token.
  The default answers `unsupported`.

The host opens a short-lived guest for each run with
`Invocation.purpose = provision`. `CONFIG` holds the stored settings with
the inputs laid over them and `SECRETS` the stored secrets, so a second
run sees the first run's results and can rotate rather than duplicate.
Required settings may still be missing, and the host calls only
`provisioning`, so `open` should return that entrypoint alone for this
purpose. The run gets the instance's normal network grant; there is no
egress only for provisioning.

The host checks the reply before it stores anything, against the
manifest's `outputs`:

- settings are declared non-secret keys with string (single line, within
  the setting cap), number or boolean values, at most 16 KiB of JSON;
- credentials are declared secret keys, each once, non-empty, single
  line, trimmed and at most 1,024 bytes, at most 16 of them;
- the summary is at most 8 lines of 200 bytes;
- no credential, and not the grant token, appears in a setting or the
  summary.

The token is dropped unless the plugin returns it as a credential. The
host seals the credentials, then writes the inputs and settings as one
revision, which restarts a running instance with them. The reply is read
by `bookclerk-plugin-abi::provision`, a fuzzed boundary.

In TypeScript, extend `ProvisioningEntrypoint` and return `provisioned({
settings, secrets, summary })`; in Python, `ProvisioningEntrypoint` and
`provisioned(...)`; in Rust, implement `Provisioning` and return it from
`open` when `invocation.purpose` is `InvocationPurpose::Provision`.

### Model plugins

Export `ai` to serve models: the plugin loads them, the host and other
plugins call them by name (see the [model plugins ADR](../adr/ai-models.md)).
`[ai].serves` in [`plugin.toml`](manifest.md#ai-models) declares the tasks.
There are two tasks:

- **Text embeddings** (`textEmbeddings`): a model turns each text into a
  vector, and texts with similar meaning get nearby vectors.
- **Speech to text** (`speechToText`): a model writes down what is said
  in a stretch of audio (see the [transcripts ADR](../adr/transcripts.md)).

The typed methods on `AiModels` and `AiEntrypoint` are:

| Method | Notes |
| --- | --- |
| `health` | Liveness and readiness: can the models be loaded with the current settings |
| `models` | `()` → `{ models }`. The models served now. Must be cheap: load no model here |
| `run` | `({ model, input })` → `{ output }`. Run one model on one input; `model` is the plugin's own model id |

A listed model has a `modelId` (`[a-z0-9][a-z0-9._-]*`, at most 158
bytes), a `task`, a `revision`, the `languages` it has loaded and the
facts of its task:

- for text embeddings, `dimensions` (numbers per vector, 1 to
  `MAX_AI_EMBED_DIMENSIONS`, 4096) and `maxTokens`;
- for speech to text, `maxAudioMs` (the longest audio one run may carry,
  1 to 60,000 milliseconds) and `wordTimes` (whether a reply carries the
  time of each word).

Callers name it `@<plugin id>/<model id>`.

> [!IMPORTANT]
> Vectors are comparable only within one revision. Change `revision`
> whenever the weights, the tokenizer or the loaded language packs change.
> The host stores it beside every vector and never compares across
> revisions.

The input of a text-embedding run is `textEmbeddings.texts`: 1 to
`MAX_AI_EMBED_TEXTS` (64) texts of at most `MAX_AI_EMBED_TEXT_BYTES`
(16 KiB), each marked `document` (stored content) or `query` (a search
query matched against documents). The output is `textEmbeddings`:

- `dimensions` and `revision`, the same as the listing;
- `vectors`: one vector per text in input order, as little-endian 32-bit
  floats, concatenated (`packEmbeddingVectors` builds it);
- `fallbacks`: ascending indexes of the texts the tokenizer could not
  cover with the loaded languages, so the host can recompute them later.

The host treats the listing and every reply as untrusted. A listing over
`MAX_AI_MODELS` (64), with a repeated or malformed id, an unprintable
revision or a missing vector length is refused whole. A reply with the
wrong number of vectors, another length or revision, or a number that is
not finite fails the run as `unavailable`; the caller never sees a partial
result.

```ts
export class Ai extends AiEntrypoint<Env> {
  async models(): Promise<AiModelList> {
    return {
      models: [
        {
          modelId: "tiny",
          task: "textEmbeddings",
          revision: "sha256:0123abcd",
          dimensions: 384,
          maxTokens: 512,
          languages: ["en"],
        },
      ],
    };
  }

  async run({ model, input }: AiRunParams): Promise<AiRunResult> {
    if (model !== "tiny") throw new PluginError("not_found", `no model ${model}`);
    const vectors = input.textEmbeddings.texts.map(({ text }) => embed(text));
    return {
      output: {
        textEmbeddings: {
          dimensions: 384,
          vectors: packEmbeddingVectors(vectors),
          revision: "sha256:0123abcd",
          fallbacks: [],
        },
      },
    };
  }
}
```

> [!NOTE]
> Bookclerk's own features do not call models yet: Discover still ranks
> with word-hash vectors. The first-party model plugin and Discover on
> model vectors come next.

#### Speech-to-text models

The input of a speech-to-text run is `speechToText`:

- `audio`: one channel of signed 16-bit little-endian samples at
  `AI_SPEECH_SAMPLE_RATE_HZ` (16,000 a second). At least one sample, at
  most `MAX_AI_SPEECH_AUDIO_BYTES` (1,920,000, which is 60 seconds) and no
  longer than the model's `maxAudioMs`. `unpackSpeechSamples` reads it.
  The caller decodes and cuts the audio; a model never receives a file.
- `language`: a BCP 47 tag of the language spoken, when the caller knows
  it.
- `hints`: up to `MAX_AI_SPEECH_HINTS` (64) names and unusual words
  likely to be said, each one line of at most `MAX_AI_SPEECH_HINT_BYTES`
  (128). Use them as a prompt or to boost phrases, or ignore them.

The output is `speechToText`:

- `text`: what was said, as one line of at most `MAX_AI_SPEECH_TEXT_BYTES`
  (16 KiB) with no control character. Audio with no speech is an empty
  text, not an error.
- `revision`, the same as the listing.
- `words`: only from a model that lists `wordTimes`, each word of the
  text with `startMs` and `endMs` from the start of the audio. At most
  `MAX_AI_SPEECH_WORDS` (1024) words of at most `MAX_AI_SPEECH_WORD_BYTES`
  (128); a word ends no earlier than it starts and no later than the
  audio, and starts never go back.
- `language`, when the model says which language it wrote, and
  `confidence` from 1 (a guess) to 100 (certain), when it gives a figure.

The host refuses a listing whose speech model has no `maxAudioMs`. A
reply that breaks a rule above, or that carries vectors beside the text,
fails the run as `unavailable`.

```ts
async run({ model, input }: AiRunParams): Promise<AiRunResult> {
  if (model !== "ears") throw new PluginError("not_found", `no model ${model}`);
  const { audio, language, hints } = input.speechToText;
  const heard = transcribe(unpackSpeechSamples(audio), language, hints);
  return {
    output: {
      speechToText: { text: heard.text, words: heard.words, revision: "sha256:0123abcd" },
    },
  };
}
```

### Calling models

A plugin that lists tasks under [`[ai].calls`](manifest.md#ai-models) gets
an `env.AI` binding with one method, `run`, shaped like the `AI` binding
of Cloudflare Workers. The host routes the run to the deployed plugin
that serves the model.

```ts
const out = await env.AI.run("@library/text-embeddings", {
  text: ["A detective in Victorian London", "Dragons and a stolen ring"],
});
// out.shape = [2, 384]; out.data[0] is the first vector
```

- The model is `@<plugin id>/<model id>`, or a task alias for the model
  the library chose (`@library/text-embeddings`,
  `@library/speech-to-text`), so a caller need not know which plugin is
  installed. An alias takes only its own task's input.
- `text` is one text or a batch; `role` is `document` (the default) or
  `query`.
- The answer has `shape`, `data` (one `number[]` per text), the full
  `model` name that ran, its `revision`, and `fallbacks`. Store `model`
  and `revision` beside any vector you keep.

`run` fails with `invalid_params` for a malformed name or input,
`forbidden` for a task the plugin was not granted, `not_found` when no
plugin deployed on the node serves the model, `rate_limited` past the
budget, `deadline_exceeded` after 30 seconds, and `unavailable` when the
model plugin failed or answered wrongly. A plugin cannot call a model it
serves itself.

A speech-to-text run takes `audio` in place of `text`:

```ts
const heard = await env.AI.run("@library/speech-to-text", {
  audio: samples, // Int16Array at 16 kHz, one channel, at most 60 seconds
  language: "en",
  hints: ["Winston Smith", "Oceania"],
});
// heard.text = "Winston Smith walked home."; heard.words[0].startMs = 80
```

- `audio` is an `Int16Array` of samples, or a `Uint8Array` of their
  little-endian bytes. Audio longer than the model's `maxAudioMs` is
  refused with `invalid_params`, so cut long audio into stretches; about
  25 seconds at a pause works well.
- `language` and `hints` are optional, and a model may ignore them.
- The answer has `text`, `words` (empty when the model lists no word
  times), the full `model` name that ran and its `revision`, and
  `language` and `confidence` when the model states them.

A plugin instance may send 240 items a minute through `AI`: each text
counts as one, and so does each run of audio. That is enough to embed a
search query, a handful of new items or a short clip; work over a whole
library belongs to the host's jobs.

Python authors call `await env.AI.run(model, text=[...], role="query")`
or `await env.AI.run(model, audio=samples, language="en", hints=[...])`.
Native guests receive the binding as `Bindings.ai` and send `AiRunParams`.

### Observability destinations

Export `observabilityDestination` to send the library's logs, traces and
metrics to one observability platform, in the manner of a Cloudflare
Workers observability destination. The host taps its own signals after
redaction, samples, buffers and batches them per destination and signal,
and encodes each batch as one OTLP export request; the plugin only sends
it. `[observability]` in
[`plugin.toml`](manifest.md#observability-observability-destinations)
declares the signals, the encoding and the batch limits. The settings
that route signals to destinations are in
[Observability](../server/observability.md).

The typed methods on `ObservabilityDestination` and
`ObservabilityDestinationEntrypoint` are:

| Method | Notes |
| --- | --- |
| `health` | Liveness and readiness: are the settings complete and the platform reachable. Deploying the instance runs it, and a not-ok answer keeps the instance from serving |
| `logs` | `(batch)` → outcome. One OTLP `ExportLogsServiceRequest` |
| `traces` | `(batch)` → outcome. One OTLP `ExportTraceServiceRequest` |
| `metrics` | `(batch)` → outcome. One OTLP `ExportMetricsServiceRequest` |
| `query` | `(request)` → rows. Local stores only (`store = true`); see [Local stores](#local-stores) |
| `hotRows` | `(request)` → rows not yet written, or paged out. Local stores only; see [Local stores](#local-stores) |
| `dataPoints` | `(batch)` → outcome. Custom metric points as written, one OTLP `ExportLogsServiceRequest`. Local stores only; see [Local stores](#local-stores) |
| `tail` | `(batch)` → outcome. A JSON array of tail items, whatever the encoding. Tail consumers only; see [Tail batches](#tail-batches) |

A handler for a signal the manifest does not list is never called; the
defaults answer `unsupported`.

An `ObservabilityBatch` carries `signal`, `encoding` (`otlp-json`,
`otlp-protobuf` or `records`, as declared, and `records` for a `tail`
batch; see [Records batches](#records-batches)), `body` (the redacted request, at most
`MAX_OBSERVABILITY_BATCH_BYTES`, 480 KiB, so the call fits a workerd
guest's 512 KiB call limit, or the declared `max_batch_bytes`), `recordCount`, `attempt` (1 for the first send,
higher on a retry), `droppedRecords` (records of this signal the host
lost for this destination since its previous batch, when any),
`temporality` (of a metrics batch's sums and histograms) and
`firstTimeUnixNano` / `lastTimeUnixNano`.

The outcome is one of:

- `ok`: the platform took every record.
- `partial` `{ rejectedRecords, message? }`: the platform took the batch
  but refused some records. Never sent again.
- `retry` `{ retryAfterMs?, message? }`: the batch may succeed later
  (OTLP `408`, `429`, `502`, `503`, `504` or a network failure). The host
  waits `retryAfterMs`, capped at `MAX_OBSERVABILITY_RETRY_AFTER_MS`
  (five minutes), or its own backoff, and sends it again.
- `failed` `(message)`: refused for good.

A thrown `unavailable`, `rate_limited`, `deadline_exceeded` or
`cancelled` error counts as `retry` (with `details.retryAfterMs` when
given); any other error as `failed`. A message is cut to
`MAX_OBSERVABILITY_MESSAGE_BYTES` (1 KiB) and blanked of control
characters, and `rejectedRecords` is capped at `recordCount`. Each call
may run `OBSERVABILITY_CALL_DEADLINE_MS` (30 seconds); a longer one is
dropped and retried. A batch is sent at most five times, and not once
its records are older than 15 minutes.

The host owns retries, so a handler makes one request and reports what
happened. The SDK helpers turn an OTLP/HTTP answer into the outcome,
reading `Retry-After` (seconds or an HTTP date) and the partial-success
body in either encoding: `outcomeFromOtlpResponse` and
`outcomeFromNetworkError` in TypeScript (also `@bookclerk/plugin-sdk/otlp`),
`outcome_from_otlp_response` and `outcome_from_network_error` in Python,
and `otlp_outcome` in the Rust SDK. The three read an answer alike: a
rejected count is a varint, a string of ASCII digits or a whole
non-negative JSON number, capped at 2^53 - 1 (`MAX_REJECTED_RECORDS`). A
partial success counts its rejected records as dropped. Read the
response body inside the same `try` as the `fetch`, so a body that
breaks off is a network failure and is retried.

```ts
export class ObservabilityDestination extends ObservabilityDestinationEntrypoint<Env> {
  override async logs(batch: ObservabilityBatch): Promise<ObservabilityOutcome> {
    try {
      const res = await fetch(`${this.env.CONFIG.endpoint}/v1/logs`, {
        method: "POST",
        headers: { "content-type": OTLP_PROTOBUF_CONTENT_TYPE },
        body: new Uint8Array(batch.body),
        redirect: "manual",
      });
      return await outcomeFromOtlpResponse(res);
    } catch (err) {
      return outcomeFromNetworkError(err);
    }
  }
}
```

The host decodes each reply through one sans-IO function with its own
fuzz target (`observability_reply`), and the SDKs' reading of a
receiver's answer has one too (`otlp_response`). For a complete destination, see the
first-party `otlp` plugin under
`crates/bookclerk-plugins/optional/observability-otlp`.

#### Records batches

A destination for a platform that does not speak OTLP declares
`encoding = "records"`, which carries logs only (see
[`[observability]`](manifest.md#observability-observability-destinations)).
Its `logs` batches then hold one JSON document instead of an OTLP
request, sized as the same logs in OTLP JSON:

```json
{
  "resource": { "service.name": "bookclerkd", "host.name": "node-1" },
  "records": [
    {
      "timeUnixNano": "1700000000000000001",
      "observedTimeUnixNano": "1700000000000000001",
      "severityNumber": 9,
      "severityText": "INFO",
      "body": "scan finished",
      "attributes": { "bookclerk.plugin": "audible", "books": 12 },
      "traceId": "5b8efff798038103d269b633813fc60c",
      "spanId": "eee19b7ec3c1b174",
      "scope": "bookclerk::scan",
      "eventName": "scan.finished"
    }
  ]
}
```

Times are decimal strings of nanoseconds since the Unix epoch (`"0"`
when unknown). `body` and attribute values are strings, numbers,
booleans, `null`, arrays or objects; integers past 2^53 and doubles that
are not finite arrive as strings and bytes as hex. An attribute key the
log repeats keeps its last value. `traceId`, `spanId` and `eventName`
appear only when set.

Each SDK parses the document and formats records for four platforms,
with the same output in all three (a shared fixture checks it):

| Purpose | TypeScript | Python | Rust (`records`) |
| --- | --- | --- | --- |
| Parse a batch body | `parseRecords` | `parse_records` | `parse_records` |
| Body or value as text, syslog severity, level name, time | `bodyText`, `valueText`, `syslogSeverity`, `levelName`, `recordTime`, `epochSeconds` | `body_text`, `value_text`, `syslog_severity`, `level_name`, `record_time`, `epoch_seconds` | `body_text`, `value_text`, `syslog_severity`, `level_name`, `record_time`, `epoch_seconds` |
| Loki push API | `lokiPush`, `lokiLabelName` | `loki_push`, `loki_label_name` | `loki_push`, `loki_label_name` |
| Splunk HTTP Event Collector | `hecEvents`, `hecBody` | `hec_events`, `hec_body` | `hec_events`, `hec_body` |
| RFC 5424 syslog, octet-counted | `syslogLine`, `syslogFrame`, `syslogSdName`, `syslogTimestamp` | `syslog_line`, `syslog_frame`, `syslog_sd_name`, `syslog_timestamp` | `syslog_line`, `syslog_frame`, `syslog_sd_name`, `syslog_timestamp` |
| GELF 1.1 | `gelfMessage`, `gelfFieldName` | `gelf_message`, `gelf_field_name` | `gelf_message`, `gelf_field_name` |

The TypeScript helpers are also exported as `@bookclerk/plugin-sdk/records`.
The first-party `loki`, `splunk_hec`, `syslog` and `gelf` plugins under
`crates/bookclerk-plugins/optional/` use them.

#### Tail batches

A destination that lists `tail` in its `signals` is a tail consumer when
the settings' `tail_consumers` name it (see
[Tail consumers](../server/observability.md#tail-consumers)). Its `tail`
handler receives every finished unit of work, unsampled, with the log
lines and errors recorded while it ran, as Cloudflare's Tail Workers do.
A batch body is a JSON array of items, whatever the declared encoding:

```json
[
  {
    "scriptName": "bookclerkd",
    "event": { "kind": "request", "method": "GET", "route": "/api/works/{id}", "status": 500 },
    "eventTimestamp": 1700000000000,
    "wallTimeMs": 12,
    "outcome": "exception",
    "logs": [
      { "timestamp": 1700000000003, "level": "ERROR", "message": "lookup failed", "fields": { "error.type": "DbError" } }
    ],
    "exceptions": [{ "timestamp": 1700000000003, "name": "DbError", "message": "lookup failed" }],
    "traceId": "5b8efff798038103d269b633813fc60c",
    "spanId": "eee19b7ec3c1b174",
    "truncated": false
  }
]
```

- `scriptName` is `bookclerkd` for the host's work, or the plugin's key
  for a plugin call.
- `event.kind` is `request`, `job`, `event`, `scheduled` or `pluginCall`.
  Its other fields, set by kind: `method`, `route`, `status` (requests),
  `jobKind`, `eventType`, `service`, `plugin`, and `rpcMethod` (the
  plugin method a call ran).
- Times are milliseconds since the Unix epoch. `outcome` is `ok`,
  `exception`, `exceededDeadline` or `canceled`.
- `logs` holds at most `MAX_TAIL_ITEM_LOGS` (1,000) lines, at the
  destination's redaction level; `exceptions` holds the lines logged at
  `ERROR` and the error the work ended with. An item fits the declared
  `max_record_bytes`: when the item with its exceptions but no lines is
  already too large, the exceptions are left out; then lines are added
  oldest first while they fit, and `truncated` is set when any are cut.
  An item that does not fit even with no exceptions and no lines is
  dropped and counted.

Each SDK reads a body with the same checks (a shared fixture,
`tail-items.json`, keeps them alike): `parseTailItems` in TypeScript,
`parse_tail_items` in Python and `bookclerk_plugin_sdk::tail::parse_tail_items`
in Rust. They fill in missing `logs`, `exceptions`, `fields` and
`truncated`, ignore unknown fields, and refuse anything else.

#### Local stores

A destination with `store = true` in its
[`[observability]`](manifest.md#observability-observability-destinations)
table keeps what it receives and answers queries over it, like the
first-party `store` plugin. The host sends it every signal the settings
mark `persist`, and the web API and CLI hand it read-only queries
through `query`.

A store that lists `data_points` in its `signals` (only a store may)
also receives each [custom metric](#metrics-datasets)
point as the plugin wrote it, through `dataPoints`, when the settings
turn on `metrics.datasets` and mark metrics `persist`. The batch is an
OTLP `ExportLogsServiceRequest` with one log record per point:

- The record's event name is `bookclerk.data_point`
  (`OBSERVABILITY_DATA_POINT_EVENT`), its time the time of the write,
  and its scope the writing plugin's id.
- Its attributes are `bookclerk.plugin`, `bookclerk.dataset`, `index1`
  (when the point has an index), `blob1` to `blob20` (null blobs left
  out), `double1` to `double20` (as double values) and
  `_sample_interval` (the points this one stands for, as an integer).
- Blobs and the index are redacted like any other record; `reports`
  redaction reads each blob under the name its `blobs` entry declares.

Then the queries. Times in nanoseconds pass 2^53, so the TypeScript SDK
carries them as `bigint` (in a batch's `firstTimeUnixNano` and
`lastTimeUnixNano` too):

- An `ObservabilityQuery` carries `sql` (one `SELECT` over the `logs`,
  `spans`, `metrics` and `data_points` tables, at most
  `MAX_OBSERVABILITY_QUERY_SQL_BYTES`, 16 KiB), `startTimeUnixNano` and
  `endTimeUnixNano` (the range to read; an end of 0 has no limit) and
  `maxRows` (1 to `MAX_OBSERVABILITY_QUERY_ROWS`, 10,000). On a library
  with more than one node, it also carries `extraRows` (the other
  replicas' unwritten records, as `ObservabilityHotTable` entries of
  `table` and one Parquet file in `parquet`, at most
  `MAX_OBSERVABILITY_QUERY_EXTRA_TABLES`, 96) and `skipKeys` (file keys
  those rows already cover, at most `MAX_OBSERVABILITY_QUERY_SKIP_KEYS`,
  512): read the extra rows as if they were files in range, and skip
  those files. `pagedOutKeys` (at most
  `MAX_OBSERVABILITY_QUERY_PAGED_OUT_KEYS`, 512) names files other
  replicas wrote their rows to for this query: read them after
  everything else, and leave out an entry whose files would take the
  query past what it may read rather than refuse the query. A skip key `after:<writer>-<sequence>`
  (`OBSERVABILITY_HOT_ROWS_AFTER`) skips that writer's files with
  that sequence or a later one. Refuse extra rows you cannot read, or
  that would take the query past what it may hold, with
  `invalid_params` and a message starting `extraRows`
  (`OBSERVABILITY_EXTRA_ROWS_REFUSED`): the host then asks again without
  them and names the replicas that sent them partial. Read your own
  files first, so only the extra rows can be what passes that limit.
- The answer is `ObservabilityRows`: `columns` (1 to
  `MAX_OBSERVABILITY_QUERY_COLUMNS`, 256, names of 1 to 256 bytes with no
  control character), `rows` (one UTF-8 JSON array of arrays, one string,
  number, boolean or null per column, at most
  `MAX_OBSERVABILITY_QUERY_REPLY_BYTES`, 480 KiB), `truncated` (rows
  were left out) and `omittedKeys` (the `pagedOutKeys` entries you left
  out, spelled as asked; the host names the replicas that sent them
  partial).
- Refuse a query that does not parse, writes, or names an unknown table
  or column with `invalid_params`, and one your storage can't serve now
  with `unavailable`. The web API answers them as 400 and 503.

The host checks every answer before it shows it, with a fuzz target
(`observability_query_reply`): an answer with the wrong shape is refused,
rows past `maxRows` are dropped and marked truncated, and control
characters other than tab and newline in text become U+FFFD. A store is
never put to sleep, since it holds records in memory.

Before a query runs, the node that takes it asks each other node's
replica of the same store for what it holds in memory, through
`hotRows`:

- An `ObservabilityHotRequest` carries `tables` (the tables the query
  names), the same time range and `maxBytes` (at most
  `MAX_OBSERVABILITY_HOT_ROWS_BYTES`, 40 KiB, so the answer fits one
  message between nodes; less when many replicas are asked, since all
  their answers go to one query).
- Answer `rows` with an `ObservabilityHotRows`: one Parquet file per
  table in `tables` and, in `skipKeys`, the keys of files being written
  that hold the same rows, plus an `after:` key naming the first sequence
  you will write next, so rows you page out after answering are not read
  twice (at most `MAX_OBSERVABILITY_HOT_SKIP_KEYS`, 16, in all, each 1 to
  1,024 visible ASCII bytes, with no space, quote or backslash). The Parquet
  files and the keys together stay within `maxBytes`.
- When the rows don't fit, write them to your files first and answer
  `pagedOutFiles` with the files' `keys` (within the same limits as
  `skipKeys`; one `after:` key can name them all, and a file merged since
  is named by what named the files it covers). The asking replica
  reads them from the shared folder, or leaves them out when they are too
  much for its query. Answer `pagedOut` when you can't name the files:
  the asking replica then reads them like any other file.
  Answer `err` when neither works.

The asking node checks the answer before its store reads it, with a fuzz
target (`observability_hot_rows`). For a complete store, see `crates/bookclerk-plugins/optional/observability-store`.

### Storage entrypoints

Export `storage` (there is no `kind = "output"`). Guests implement
[`Destination`](../../packages/plugin-sdk/src/plugin.ts) and
`StorageEntrypoint`: `head`, `list` (paginated), streamed `get`, streamed
`put`, optional `copy`, and the optional
[intent operations](#intent-operations).

- The host never reassembles a large object into `Bytes`, and never writes
  the full object to guest scratch and then `put_file`. S3 guests feed the
  existing multipart sink as bytes arrive.
- Oversized scalar `put` and `get` fail closed.
- There is no public `handleId` / `readChunk` / `writeChunk` protocol.
  Destinations transfer media through `ByteSource` streams. Range,
  multipart and checkpoint work in issue #120 builds on this contract,
  without another public ABI redesign.

#### Intent operations

Beyond the required methods, a storage guest can take over operations the
host would otherwise build from `head`, `list`, `copy`, `get`, `put` and
`delete`. The host says what it wants and the guest chooses how. Each
operation is optional: the guest declares it by accepting its feature in
`rpcFeatures`, and the host runs its own fallback for every operation the
guest did not declare. The fallback gives the same result when nothing else
writes the same keys at the same time, but it may be slower (a copy and a
delete instead of a rename) and it is not atomic: a concurrent writer can
slip in between its steps. Where that matters, the guest declares the
operation, or `storage.conditionalWrite`, and enforces it natively. A
store with no conditional writes may declare `storage.checkedWrite`
instead.

| Feature | Method | What the guest does |
| --- | --- | --- |
| `storage.move` | `move(from, to, options)` | Moves one object. |
| `storage.conditionedMove` | `move` with `ifSourceMatch` | Enforces the source identity itself: moves only the listed object and fails with `conflict`, keeping the source, when it changed. Where it cannot rename atomically it may copy the listed bytes to the target and still answer `conflict` with the source kept, so a caller must expect a published target after a conflict. Without it a host that must bind a move to the listed object copies it and then calls `deleteIfMatch`. |
| `storage.moveMany` | `moveMany(request)` | Moves explicit pairs, or one page of every object under a prefix. |
| `storage.deleteIfMatch` | `deleteIfMatch(key, etag)` | Removes only the specified identity using a provider condition or immutable version ID. Return `conflict` and retain the source if deleting it could expose an older object under the same key. An already removed version may succeed. An empty identity is invalid. A guest whose remote service may not enforce the condition declares the feature and answers `unsupported`, for present and missing keys alike, on an instance where it does not; it never falls back to checking first and deleting unconditionally. The host asks with a key that does not exist before it relies on the feature. |
| `storage.deleteMany` | `deleteMany(keys)` | Removes up to `maxBatchKeys` (256) objects. |
| `storage.headMany` | `headMany(keys)` | Probes up to `maxBatchKeys` objects. |
| `storage.translateKeys` | `translateKeys(keys)` | Turns up to `maxBatchKeys` host keys into the keys it stores ([Translating keys](#translating-keys)). |
| `storage.conditionalWrite` | `put` with `ifMatch` / `ifNoneMatch` | Publishes only while the precondition holds, else fails with `conflict`. |
| `storage.checkedWrite` | `put` with `ifMatch` / `ifNoneMatch` | Writes, then checks the precondition held and withdraws its own write, failing with `conflict`, when it did not. A reader may see the withdrawn write briefly, so the host reports these writes as not atomic. Ignored beside `storage.conditionalWrite`. |
| `storage.changes` | `changes(request)` | Returns keys changed since a cursor. |

The rules every operation follows:

- **Replies say what was honoured.** `MoveResult.atomic` and
  `MoveManyPage.atomic` say whether the move was a rename no reader could
  observe half done. A `list` page sets `signaturesIncluded` when it filled
  in the signature fields `ListOptions.withSignatures` asked for, and
  `modifiedSinceApplied` when it left out objects older than
  `ListOptions.modifiedSinceMs`; a guest that ignores a hint returns the
  unfiltered page and leaves the flag false.
- **Long operations are paged and safe to repeat.** A prefix `moveMany`
  returns at most `maxBatchKeys` outcomes and a `nextCursor`, and repeating
  a page after a restart moves nothing twice. A `move` whose source is gone
  and whose target exists succeeds with `alreadyMoved`.
- **Batches answer per key.** `moveMany` with pairs and `deleteMany` return
  one outcome per key, in the order sent; an outcome with an error code is
  that key's failure, and the rest of the batch still counts. Deleting a
  missing object is a success. `headMany` returns one probe per key, empty
  for a missing object.
- **Options only grow.** `MoveOptions`, `ListOptions` and `WriteOptions`
  gain fields at new ordinals, and a zero value always means the old
  behaviour.
- **Preconditions are never dropped.** A request whose `ifMatch`,
  `ifSourceMatch` or cursor cannot be read is refused rather than run
  without it, and a granted destination (a `put` through a capability
  handed to another plugin) refuses `ifMatch` / `ifNoneMatch` because that
  channel cannot carry them yet.
- **Prefix moves need disjoint prefixes.** The source and target of a
  prefix `moveMany` may not contain each other, after `.` and empty path
  segments are dropped and `\` is read as `/`, because a nested object could overwrite one that
  has not moved yet.

The platform `local` destination declares every operation: moves are
renames, and on a local disk `noOverwrite`
and `ifNoneMatch` publish through a hard link that fails when the target
exists. `ifMatch`, and every condition on a network or FUSE mount, is
checked just before the rename and reported as not atomic (see
[Local filesystem](../server/output.md#local-filesystem)). On a local
disk, `storage.conditionedMove` and `storage.deleteIfMatch` claim the
listed file and its metadata under a private name in one rename each,
verify it there, and only then rename or unlink it. On a network or FUSE
mount, or a disk without exclusive rename, a move copies the file to the
target and then fails with `conflict`, keeping the source; a delete checks
the open file against its name right before the unlink, which narrows the
race with a replacement rather than closing it. Its `changes`
feed comes from a file-system watcher when the instance's `watch` setting
is on and the root is on a local disk; otherwise every page has `complete`
false (see [Watching the folder](../server/output.md#watching-the-folder)).

The optional `s3` destination declares `storage.translateKeys`,
`storage.conditionalWrite`, `storage.deleteIfMatch` and `storage.changes`
besides copies; moves, batch deletes and batch probes use the host's
fallbacks. It cannot see its bucket's settings when it is described, so it
declares them for every store.
Its `changes` feed drains the bucket's Amazon SQS notification queue when
the instance's `notification_queue_url` setting names one, and otherwise
every page has `complete` false (see
[Following changes in the bucket](../server/output.md#following-changes-in-the-bucket)).
Amazon S3 enforces conditions on uploads, multipart completions and
deletes, so they go to S3 with the request. On a custom endpoint the guest
finds out on first use, with one probe for writes and another for deletes
(see
[Moves and conditional writes](../server/output.md#moves-and-conditional-writes)).
A conditional `put` that the guest
had to check first, because the store ignores the
conditions, sets `conditionCheckedFirst` on its `PutResult`, and the host
then reports that write as not atomic. A `deleteIfMatch` on a store that
ignores its condition answers `unsupported` and removes nothing.

The host checks every reply against the request before acting on it: the
outcomes must name the keys it sent, in order, a prefix page may only name
keys under the prefix and must advance its cursor, and a `changes` page
stays within `maxChangesPage` (256) entries and a cursor of at most
`maxChangesCursorBytes` (4 KiB). A reply that breaks a rule fails the
operation with `internal`.

Listing entries and probes can carry a change **signature**: an opaque
backend-defined value (for example a local file's inode, size and times,
or an S3 ETag and version id) that stays the same while the object is
unchanged. The host uses it to skip re-reading files it already knows.
`modifiedAtMs` and `versionId` ride alongside it.

The host's `move` fallback with `ifSourceMatch` reads the listed identity,
verifies the target size, and calls `storage.deleteIfMatch` on the source.
A backend without conditioned deletion returns `unsupported` before the
copy. Without `ifSourceMatch`, the fallback probes the source again after
copying. It compares ETags when available, otherwise size and modification
time. A mismatch keeps the source and returns `conflict`. A rewrite
between that final probe and an unconditional delete can still be lost.
With `noOverwrite`,
the fallback writes the target with `ifNoneMatch` when the guest declares
`storage.conditionalWrite` or `storage.checkedWrite`, and otherwise checks
for the target just before the copy (so `atomic` is false).

`changes` is a hint, not a ledger. The first call, with an empty cursor,
returns the current position and no changes. A feed drained from a queue
treats a call's cursor as the receipt for the pages up to it: their
messages are deleted then, and pages handed out after it are offered again,
so a retried cursor gets those changes once more. Such a feed has one
reader, so the host calls it from one place: the destination's sync pass,
every five minutes, on the one node holding the destination's sync lease.
It records each page before it sends that page's cursor back, and probes
(`head`) a changed key whose entry carries no size or signature. A page with `complete` false
means the guest may have missed changes since the cursor (a watcher
restarted, a queue dropped messages), and the host backs it with a full
listing. A guest with no feed at all answers every call with `feedOff`
set and nothing else: the host records the destination's feed as off and
lists it only on its schedule, instead of treating each page as a gap. A
`removed` entry is always probed before the host believes it, because a
replacement may have been written under that key after the removal was
queued. A change kind added after an SDK was built reads as `changed`. A scheduled listing stays the backstop either way.

`liveWatch` says the running guest produces the feed itself, so stopping
it would lose changes (a watcher, as opposed to a durable queue). While
the latest page has both `complete` and `liveWatch` true, the host keeps
the guest awake instead of stopping it when idle. A page without them, a
`changes` error, or the guest exiting lets it sleep again. The host
honours `liveWatch` only from the first-party storage plugins it starts on
demand, which today means the `local` destination with `watch` on (see
[decision 13](../adr/event-delivery-model.md#decision)).

#### Translating keys

The host names every file with one **host key**: segments joined by `/`,
each non-empty, never `.` or `..`, with no `\` or control characters, at
most 1024 bytes. A destination that declares `storage.translateKeys`
receives host keys in `translateKeys(keys)` and returns, in the same order,
the key it will store each one under: a path its file system accepts, or an
object key its store can hold. The host then writes, checks for and records
that key, and never passes a translated key back through `translateKeys`.

A destination without the feature stores each host key as written, and the
host does not wake a sleeping guest to ask. The host checks every reply: it
has one key per host key, and each key is relative, at most
4 KiB, with no control characters and no empty,
`.` or `..` segment when split on `/` or `\`. A reply that breaks a rule
fails with `internal`, and the host stores host keys for that write.

Translation should be deterministic: the same host key must give the same
key on every call, because the host recomputes it to find files it wrote
earlier. The SDKs' `translateKeys` default returns the keys unchanged. The
`local` destination applies the host platform's file-name rules, and `s3`
the object-store rules and 1024-byte limit including its prefix (see
[Keys each destination stores](../server/output.md#keys-each-destination-stores)).

The TypeScript and Python SDKs carry the same object-store rules:
`translateForObjectStore` / `translate_for_object_store` give the same key
as the Rust storage helpers for every host key, checked against shared
vectors. Their `ObjectStoreDestination` serves the whole `storage`
entrypoint over a small object-store backend (head, list, ranged get, put,
copy, delete, and optional conditional writes): staged writes under a
commit token and idempotent commits (a stage is named after its key, or
after the key's SHA-256 when the key with the store's prefix would not fit
the 1024-byte limit; a prefix over about 900 bytes leaves no room to stage,
and such a write fails with `invalid_params`), the move fallback that copies, checks
and then removes an unchanged source, batch moves, deletes and probes, key
translation, and the `changes` page. `QueueFeed` turns a plugin's
`[[webhooks]]` row (or any leased queue) into a `changes` feed whose cursor
acknowledges a page's messages only once the host confirms it, keeping its
state in a `[[kv_namespaces]]` binding.

The optional `r2` destination is a TypeScript workerd guest on R2's S3
API, signing its own requests (SigV4) and built on the SDK's storage
helpers (`ObjectStoreDestination` over its own `ObjectStore`, and
`QueueFeed` over a Cloudflare Queue). It declares `storage.translateKeys`
(with the `s3` key rules), `storage.conditionalWrite`,
`storage.deleteIfMatch` and `storage.changes` besides copies: R2 enforces `If-Match` and
`If-None-Match` on uploads, multipart completions and copies, so
conditions go to R2 with the request, without the probe the `s3` guest
runs. R2 documents no condition on deletes, so `deleteIfMatch` runs the
`s3` guest's delete probe and answers `unsupported` unless R2 passes it.
Moves, batch deletes and batch probes use the host's fallbacks. Its
`changes` feed pulls the bucket's event notifications from a Cloudflare
Queue's HTTP pull consumer when the instance's `notification_queue_id`
setting names one, and otherwise every page has `complete` false (see
[Following changes in an R2 bucket](../server/output.md#following-changes-in-an-r2-bucket)).
The feed keeps its state in a `[[kv_namespaces]]` binding. Its S3 replies
are read by `src/s3-xml.ts`, the queue replies and event notifications by
`src/r2-events.ts`, and the guided setup's Cloudflare API replies by
`src/cloudflare-api.ts`, all fuzzed boundaries
([Storage guests](../contributing/fuzzing.md#storage-guests)).

The optional `b2` destination is a TypeScript workerd guest on Backblaze
B2's native API, built on the SDK's storage helpers (`ObjectStoreDestination`
over its own `ObjectStore`, and `QueueFeed` over its webhook row). It
declares `storage.translateKeys` (with the `s3` key rules),
`storage.checkedWrite`, `storage.deleteIfMatch` and `storage.changes` besides copies: B2 has no
conditional writes, so the guest writes, reads the name's versions and
withdraws its write when another got in first, and moves, batch deletes
and batch probes use the host's fallbacks. Its `changes` feed reads B2's
event notifications from its `[[webhooks]]` row `changes` once the
operator sets `webhook_signing_secret`, keeping the bucket's rules for
its prefix itself (see
[Following changes in a B2 bucket](../server/output.md#following-changes-in-a-b2-bucket));
without it, every page is incomplete and the host lists. The feed keeps
its state in a `[[kv_namespaces]]` binding. Its replies are read by
`src/b2-api.ts`, and the webhook bodies and rule replies by
`src/b2-events.ts`, both fuzzed boundaries
([Storage guests](../contributing/fuzzing.md#storage-guests)).

First-party S3 is the TypeScript workerd guest
`crates/bookclerk-plugins/optional/destination-s3` (`api_version = 3`),
built on the same bucket store as `r2`. Its bucket, region, endpoint,
prefix, naming overrides and credentials are `[[settings]]`; `endpoint` is
a `network = "fetch"` setting the operator approves. With no sealed keys it
reads AWS credentials from consented host values (`HOST_ENV`,
`HOST_FILES`) or the ECS and EC2 metadata endpoints its manifest grants.
With `notification_queue_url` set it serves `changes` from an Amazon SQS
queue, keeping the feed's state in a `[[kv_namespaces]]` binding. Its
notification, SQS and AWS config readers are fuzzed boundaries
([Storage guests](../contributing/fuzzing.md#storage-guests)). The host
gives it nothing a third-party storage guest would not get.

A second install that reuses `id = "s3"` is a separate PluginKey with its
own instances.

### Database adapter entrypoints

Export `databaseAdapter` (there is no `kind = "database"`). Guests are
**BookclerkSQL adapters**: they implement the SeaORM proxy boundary over
Workers RPC, plus a generic atomic-plan executor.

- Guests speak only canonical BookclerkSQL. Adapters lower it at execute
  (`bookclerk-db-exec`).
- Engine connect, migrate and proxy code lives in the guest
  (`bookclerk-plugin-database-sqlite`, and the optional postgres
  guest). The host doesn't link SQL engines.
- The host owns the schema, domain SQL, proofs and Bookclerk invariants
  (see [ADR: SQL database contract](../adr/sql-database-contract.md)).
  Guests must not import Bookclerk entities or embed application table
  names.
- The host opens the library through the external database loader (the
  guest is required; there is no in-process fallback). SQLite opens
  `library.db` at the jail-granted path (`BOOKCLERK_SQLITE_PATH` or
  `sqlitePath`) when the session opens.

> [!IMPORTANT]
> A backend that can't advertise `atomicBatch`, parameterized statements,
> and bind and statement limits at or above the host minimum is **not
> loaded** (fail closed). Non-SQL engines aren't supported.

An adapter proves it keeps this contract with the adapter conformance
suite in `bookclerk-db-testkit` (see
[A database adapter's own suite](database-limits.md#a-database-adapters-own-suite)),
which every first-party adapter passes.

| Method | Notes |
| --- | --- |
| `Database.openSession` | Opens the adapter session. The guest connects its engine from `DatabaseContext.config` (verified first-party guests receive host-injected connect params; SQLite: path grant; Postgres: host-injected credentials) |
| `Database.dropUnit` | Physically deletes one provisioned binding unit (`unitRef` is adapter-owned: a sqlite path, a postgres database). Missing units are success. Adapters that can't prove deletion fail closed |
| `AdapterDatabaseSession.capabilities` | A typed control-plane call after `openSession`. Advertises the SQL contract version, execution semantics, `schemaMigrations`, backup flags and all limits. Host policy requires `schemaMigrations`. Diagnostic engine identity isn't a capability. The host must not invent these from the plugin id |
| `AdapterDatabaseSession.bootstrap` | The diagnostic engine name only (`engine`). Not part of `DbCapabilities`, and never used to admit a guest or generate SQL. Any string is valid |
| `AdapterDatabaseSession.execute` | The one typed atomic operation (`AdapterExecuteRequest` → `ExecuteReply`). The request is already-desugared canonical Bookclerk SQL (`?` placeholders) plus 1:1 hash-bound proofs. Adapters lower at execute. Guests don't interpret Bookclerk operation names. `job(job)` does **not** receive the host library on `env`: plugins that need durable SQL declare `[[databases]]` bindings, and receive physically separate units on `env.<BINDING>` |
| `AdapterDatabaseSession.executeStreamed` | The same atomic batch as `execute`, answered as `ExecuteStreamFrame`s (`ExecuteStreamReply`: `inline` bytes, a `ByteSource`, or `err`) up to `maxStreamedResultBytes` / `maxStreamedResultRows` (see below the table) |
| `AdapterDatabaseSession.close` | Releases the session and its engine connection |
| `AdapterDatabaseSession.openReadView` | Opens a consistent, read-only image of the unit and answers an opaque `DbUnitHandle`. The snapshot is fixed before the handle is answered, and the adapter rolls the view back once it outlives its lifetime cap (15 minutes in the first-party adapters). Backup capture reads every table through it. Required with `consistentBackupRead`; others answer `unsupported` |
| `AdapterDatabaseSession.openStagedUnit` | Opens a fresh, empty unit beside the live one for a restore. `replacesInPlace` is true when committing keeps the live unit's identity. Required with `atomicUnitRestore`; others answer `unsupported` |
| `AdapterDatabaseSession.executeOnHandle` | Runs one typed atomic batch on a handle: a read view or a snapshot (`SELECT` only, each selecting `rows`), a staged unit, or a transaction (the batch's writes stay inside the transaction; only `commitTransaction` commits them) |
| `AdapterDatabaseSession.exportHandleIdentity` / `importHandleIdentity` | Identity high-water marks as a handle sees them, or applied to a staged unit |
| `AdapterDatabaseSession.assertHandleConstraints` | Fails with `conflict` unless every constraint of a staged unit holds |
| `AdapterDatabaseSession.commitStagedUnit` | Atomically makes a staged unit the live unit and closes the handle. On failure the live unit is unchanged. Answers the committed `unitRef` |
| `AdapterDatabaseSession.closeHandle` | Releases a read view or snapshot, rolls back an open transaction, or discards an uncommitted staged unit. Unknown ids are success |
| `AdapterDatabaseSession.subscribe` | Starts listening for post-commit hints on up to 16 channels and answers a `DbSubscription` once listening. Required with `nativeSubscriptions`; others answer `unsupported`. See [native subscriptions](sql-contract/v2.md#native-subscriptions) |
| `AdapterDatabaseSession.awaitNotifications` | Waits up to `waitMs` (at most 30,000) for hints on a subscription and answers `DbNotifications`: the channels other processes' commits published since the last answer, each once, and `resynced` when hints may have been lost |
| `AdapterDatabaseSession.unsubscribe` | Ends a subscription. Unknown ids are success |
| `AdapterDatabaseSession.openSnapshot` | Opens a read-only snapshot (`SnapshotOptions.lifetimeMillis`, `0` for the adapter's default) fixed before the handle is answered, for `executeOnHandle` reads. The adapter closes it when its lifetime ends. Adapters without handles answer `unsupported` (the TS and Python SDK default) |
| `AdapterDatabaseSession.beginTransaction` | Opens a read-write transaction handle (`TransactionOptions.lifetimeMillis`, `label`), serializable by default and pinned to one connection. Past its lifetime the adapter rolls it back and refuses its statements and commit. The SDK default answers `unsupported` |
| `AdapterDatabaseSession.commitTransaction` | Commits and closes a transaction handle. Answers `transaction_aborted` when the engine aborted it retryably (a serialization failure, a deadlock victim, SQLite busy) and `outcome_unknown` when the commit was sent and its answer was lost, or when the failure carries no ABI error code (a driver's own code, such as `ECONNRESET`, included). A handle the session no longer holds answers `not_found`, which never resolves an earlier `outcome_unknown`: the caller reconciles from its receipt. The SDK default answers `unsupported` |
| `AdapterDatabaseSession.rollbackTransaction` | Rolls back and closes a transaction handle. An id the session does not hold is success (the SDK default) |

Handle ids are scoped to the adapter session that issued them: an id from
another session, or one already closed, answers `not_found` with the same
message as an id that was never issued. Snapshots and transactions count
against handle limits the adapter advertises (`DbCapabilities`); read views
and staged units do not. The first-party adapters allow 8 per session and
32 across their sessions. When a session closes (`close`) or its host goes
away, the adapter rolls back every transaction it still holds, and a
closed session's handles answer `not_found`. Only the host holds an `AdapterDatabaseSession`; integration
plugins reach their bindings through `env.<BINDING>`, which has no handles.
Host code reaches transactions through
[named store transactions](database-limits.md#interactive-transactions);
a raw SeaORM `begin()` on an adapter-backed connection also opens a
transaction handle, capped at 10 seconds. The host turns a commit that fails without a typed answer (the guest exited,
the call was cut off) into `outcome_unknown`.

A read-only `executeStreamed` batch (every statement a row-returning
`SELECT`, with no guest receipt) sends its rows while it runs, in one read
transaction; any other batch commits before its first frame. An isolate
(workerd) adapter's frames past one scalar, or made by a function on the
host's read, travel as a `ByteSource` (the TypeScript and Python batch
runners do both). A Rust session server reads a streamed reply ahead and
answers `inline` when the whole reply fits one scalar (`maxScalarBytes`),
as those runners do, so a small read costs one call rather than a call
and a pull per frame; a larger reply stays a `ByteSource` with the bytes
read ahead in front. An adapter that
does not stream advertises `0` for both streamed caps and answers
`unsupported`, and since [contract v2](sql-contract/v2.md#activation) the
host refuses it at negotiation (see
[Streamed results](sql-contract/v1.md#streamed-results)).

Some methods are host-private: never visible to plugin authors, and only
in first-party guests built with the abi `host` feature.

- `AdapterDatabaseSession.execute` and `HostAdapterDatabaseSession.execute`
  carry the same `AdapterExecuteRequest` (canonical SQL, structured
  proofs, an optional receipt-persist hint, and on host requests the
  named transaction `locks` and `skipLockedStatements` described in
  [Locks and claims](sql-contract/v2.md#locks-and-claims)). The batch
  runners take the locks through the transaction's optional `lock`
  method and run claims through its optional `runSkipLocked`
  (`run_skip_locked` in Python). Without `lock` a request that names locks
  is refused with `unsupported`; an adapter whose engine has one writer
  implements it as a no-op.
The built-in ids are `sqlite` and `postgres` (matching
`[database].plugin`).

#### Calls arrive side by side

The host sends independent calls on one adapter session concurrently, so
an adapter must not assume one call ends before the next begins.

- `execute`, `executeStreamed`, the host-private envelope `execute`,
  `openReadView`, `openSnapshot`, `beginTransaction` and `executeOnHandle`
  may all be in flight at once, on the library session and on each binding
  session, and so may several transaction handles of one session.
- Each caller still sends its next call only after the last one answered,
  so the calls of one caller (and the batches on one handle) stay in
  order.
- The host admits each call before it queues it, so what waits for, or
  runs on, one guest is always bounded:
  - Up to 32 autocommit calls (`execute`, `executeStreamed`, the envelope
    `execute`) are in flight per guest, and up to 1,024 more wait. Their
    request bytes (64 MiB of SQL and parameters per guest) are counted
    from the moment a call starts waiting, and a call whose bytes don't
    fit is refused with `unavailable` rather than left to wait (one larger
    than a binding's whole share fails with `payload_too_large`). At most 16 streams are open
    at once: a streamed call takes a stream slot with its lane, gives the
    lane back once the adapter has opened its reply, and keeps the slot
    until its reader drops the stream, so open streams never keep other
    calls from the guest. One binding, the library included, may hold at most three
    quarters of the lanes, the waiting places, the request bytes and the
    streams, so no binding can take them all.
  - A stream's slot covers frames up to its 256 KiB window. A wider frame
    (one row with several large values, which is never split) is charged
    8 bytes of host memory for each of its own, as soon as its header
    arrives and before the rest is pulled, and 3 bytes once it is in, until
    the reader asks for the stream's next wide frame or the stream ends. A
    frame is charged at most 146 MiB. One binding's open
    streams may hold 256 MiB of such charges and a guest's 402 MiB. Past
    that a stream waits for others to end, for up to 30 seconds or its own
    deadline, then fails with `unavailable`.
  - `executeOnHandle` has 8 lanes, 256 waiting places and 16 MiB of
    request bytes of its own, and `openReadView` 4 lanes and 64 waiting
    places more (shared with `openSnapshot` and `beginTransaction`), so
    neither autocommit calls nor opens waiting on a view keep that view's
    reads from the guest.
  - `subscribe` and `awaitNotifications` have 4 lanes and 4 waiting places
    of their own, so a long wait for hints never holds up other calls.
  - `commitTransaction` and `rollbackTransaction` have 4 lanes and 64
    waiting places of their own, and handle upkeep (`closeHandle`,
    `commitStagedUnit`, `unsubscribe` and the like) uses reserved slots, so
    a guest whose lanes are full can still finish what it began. A snapshot
    or transaction that opens after its caller left is closed at once.
  - An autocommit call or handle batch whose deadline (`deadlineUnixMs`) passes, or that is cancelled, fenced
    or abandoned by its caller before it runs, fails without the guest
    seeing it. The wait for a lane counts against the deadline.
    `commitTransaction`, `rollbackTransaction` and handle upkeep end work
    already started, so they run even when their caller has left. A call past a full waiting room fails
    at once with `unavailable`.
  - Stopping the guest doesn't queue behind its calls: calls still waiting
    for a slot or queued are answered `unavailable` at once, and calls
    already running get a short while to answer.
- The adapter bounds its own work: run what the engine can run in
  parallel, queue the rest, and count the queue wait against the
  request's deadline. The first-party PostgreSQL guest runs up to half
  as many library batches at once as its pool has connections; the SQLite guest
  runs one write at a time and plain reads beside it.

### Isolated plugin database bindings

Plugins may declare Workers-style **named database bindings** in the
manifest:

```toml
[[databases]]
binding = "DB"

[[databases]]
binding = "CACHE"   # [A-Z][A-Z0-9_]*, unique, max 8
```

SQL bindings don't replace `[[kv_namespaces]]`. Named bindings are
**plugin-private state**, not a place to put host tables. The durable job
queue, library catalog and secrets stay in the host library database, and
`job(job)` never gets an `env` binding pointed at `library.db`.

The active adapter provisions bindings, physically separate from the
Bookclerk library and from every other plugin (close to a Cloudflare
Workers database binding):

- **SQLite:** one file per binding, under
  `$BOOKCLERK_FILES_DIR/plugin-databases/<plugin-key-fs-id>/<BINDING>.db`
  (the sqlite adapter jail grants that folder). The leaf is
  `PluginKey::fs_id()` (`pk-` plus 32 hex, 128 bits), not the display
  alias and not the canonical PluginKey (which isn't a valid Windows path
  component). The `plugin_databases` registry still stores the canonical
  PluginKey.
- **PostgreSQL:** one database per binding (`pb_` plus 32 hex of the
  `(plugin, binding)` digest; 35 ≤ 63 characters), created on first use
  (`CREATEDB` required). This is a separate database, not a schema on the
  library database, so plugin SQL can't see host tables. Every binding
  opens with the library's own role; there is no role per plugin, so
  operators should give Bookclerk
  [a role without superuser rights](../server/database.md#the-postgresql-role).
- **Third-party adapters:** advertise `DbCapabilities.pluginDatabases` and
  the backup flags they can actually provide (`consistentBackupRead`,
  `atomicUnitRestore`). The host opens plugin bindings through the active
  adapter session (`DatabaseAdapterConfig` + `provision`), and doesn't
  switch on sqlite or postgres crates. With an adapter that doesn't
  advertise support, a plugin with an approved binding doesn't start,
  rather than sharing a database.

**Consent.** Each binding appears as a `database:<NAME>` grant entry, and
needs operator approval before enable, like other capabilities.

**Registry.** Provisioned units are recorded in the host
`plugin_databases` registry. An existing row wins, so re-opens never
re-target a binding.

Operators inspect and remove them with
`bookclerk plugins db list` and
`bookclerk plugins db drop <plugin> [binding]`. The drop command calls the
adapter's `Database.dropUnit`, then removes the registry row, and fails
closed if a physical delete can't be proven.

#### Schema migrations inside a binding

Inside a binding the plugin **owns its schema**. It registers a complete,
ordered history at startup (`databaseMigrations(binding)`): opaque IDs the
plugin chooses, plus already-separated BookclerkSQL `schema` and `data`
operations. Bookclerk gives those IDs no version meaning; registration
order is the forward sequence.

Registration is a bounded startup scalar:

- at most `maxListPage` migrations;
- `maxPluginMigrationOps` operations per migration;
- `maxPluginMigrationTotalOps` operations across the registration;
- each SQL at most `maxScalarBytes`;
- aggregate id and SQL UTF-8 at most
  `maxPluginMigrationRegistrationBytes`.

The host then:

1. Proves the sequence with one evolving type environment.
2. Checks that the durable `bookclerk_plugin_migrations` history is an
   exact prefix of the registration.
3. Applies only the pending suffix, one atomic receipt per registered
   migration (slot lock, operations, journal append).

That receipt is one batch of the migration's operations plus three host
statements (two for the slot lock, one for the journal), so it is held to
the adapter's advertised `maxStatements`. A migration with more than
`maxStatements - 3` operations is refused with a typed `limit_exceeded`
before any of it runs, and the error names the migration to split. Keep
each migration within 97 operations (the host minimum of 100, less three)
and it applies on every adapter.

Ordinary binding `execute` is query and DML only. Durable `CREATE` and
`DROP` are admitted only while the host applies that registration.
`ALTER` and `CREATE TABLE AS` stay refused.

Mixed guest `CREATE` plus `INSERT` isn't a product path: register and
apply, then DML. A same-token DML replay must not insert twice.

#### Reserved names

Inside a binding, the host reserves exactly one identifier prefix,
`bookclerk_`. All of its bookkeeping carries it:
`bookclerk_schema_migrations`, `bookclerk_plugin_migrations`,
`bookclerk_receipts`, `bookclerk_slots`, the `bookclerk_sql_*` catalog,
and the `bookclerk_src` wrap alias.

- Engine catalogs (`sqlite_*`, `pg_*`, `information_schema`) and
  schema-qualified names are reserved too.
- `REFERENCES` targets use the same reserved-name rules as `CREATE` and
  `DROP`.
- Any other name, including a framework's own `schema_migrations`, is the
  plugin's.
- The binding's own `bookclerk_receipts` and `bookclerk_plugin_migrations`
  tables stay host-owned, so retry tokens replay inside the binding and
  plugins can't edit the journal.
- A retry token's `requestHash` may be the canonical hash of the request
  as the plugin sent it (what `canonicalExecuteRequestHash` /
  `canonical_execute_request_hash` compute) or of the form the host runs
  after it desugars the SQL. Both name the same request; the host stamps
  the desugared one.

#### The SQL a plugin may use

The guest grammar still applies: a single statement, no `ATTACH`,
`PRAGMA` or session verbs, and no schema-qualified names. It is Bookclerk
SQL v1, not a wider SQLite dialect:

- Functions are the portable helpers, and `hex` is denied.
- Column types are `INTEGER`, `REAL`, `TEXT`, `BLOB` and `BOOLEAN`.
- `INSERT OR IGNORE` is for unique or primary-key conflicts only, and is
  lowered to `ON CONFLICT DO NOTHING` on every backend, including SQLite. `SELECT` and `WITH` sources are wrapped as
  `SELECT * FROM (<source>) AS bookclerk_src WHERE true`.
- Helper arity and wire types are enforced, so callers needn't `CAST` for
  `round`, `sum`, `avg` or `count`.
- Canonical `LIKE` is case-sensitive (`GLOB` lowering on SQLite,
  `COLLATE "C"` on Postgres).

Schema metadata is durable in the adapter-private
`bookclerk_sql_catalog`, `bookclerk_sql_schema` and `bookclerk_sql_ddl`
tables (Postgres identity is in `bookclerk_identity`). All are
guest-denied.

- Opening a binding reloads types from that catalog.
- A matching no-op `CREATE TABLE IF NOT EXISTS` doesn't rewrite the
  catalog or identity. The first admitted CREATE must persist complete
  canonical DDL, and a binding missing that catalog fails closed (reset or
  recreate it).

See the [SQL contract v1](sql-contract/v1.md).

#### How bindings reach the guest

The host opens a plugin's approved databases when its guest starts, creates
them on first use and applies the pending migrations. Every later
`PluginWorker.open` then carries them, so a scan, an event, a schedule, a
webhook and a job all find the same `env.DB`. A guest that slept gets them
again when it wakes.

- An approved database that can't be opened stops the guest from starting.
  Running without it would look to the plugin as if it remembered nothing.
- A binding that isn't approved is absent from `env`, so check for it before
  use.
- A `stream_copy` job's statements also stop at the job's cancel and
  deadline. In every other call they stop when the guest does.
- Three starts carry no database, and one that can't be opened doesn't stop
  them: a branch running a scan or acquire for another library, the check of
  a plugin's settings before they are saved, and guided setup
  (`setup.provision` and `setup.deprovision`).

`PluginWorker.open` receives the bindings as the append-only
`Bindings.databases :List(NamedDatabase)` field.

- Rust guests call
  `DatabaseBinding::take_named_from_bindings(&mut bindings, "DB")`.
- For workerd guests, the launcher mints one database-only grant token per
  binding at `open`, and carries it in the bridge context
  (`databases: { DB: <token> }`). The trusted adapter isolate turns each
  token into a granted-channel transport over `POST /db/execute` (with
  `GET /db/limits` for `limits()`; the launcher also serves
  `POST /db/execute-streamed`, the streamed read the SDK helpers adopt
  next, see the [SQL contract](sql-contract/v1.md#streamed-results)), and
  installs the resulting
  `env.DB` on the author's `env` for every call of that `open` (events,
  storefront, jobs, …). It is a full `DatabaseBinding`: `prepare`, `bind`,
  `run`, `all`, `first`, `raw`, `batch` and `limits()`.

Authors never see the token.

## Next steps

- [plugin.toml](manifest.md): declare entrypoints, triggers and bindings.
- [Capabilities and consent](capabilities.md): what each binding needs
  approved.
- [Jobs](../internals/jobs.md): the durable queue behind jobs and event
  deliveries.
