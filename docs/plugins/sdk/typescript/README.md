# TypeScript plugin SDK

This page shows how to write a Bookclerk plugin in TypeScript with
`@bookclerk/plugin-sdk` (`api_version = 3`). A TypeScript plugin runs in
a workerd isolate; `bookclerk-workerd` injects the SDK into the isolate
under its package name, so your module imports it like any dependency.

| Import | What it holds |
| --- | --- |
| `@bookclerk/plugin-sdk/workerd` | `BookclerkEntrypoint` and the named `*Entrypoint` bases (they extend `WorkerEntrypoint`) |
| `@bookclerk/plugin-sdk` | The ABI types, codecs and the same author classes |
| `@bookclerk/plugin-sdk/sparse-workerd` | Run a workerd plugin without a built host (`smoke`) |

## Install

Depend on the package from npm, a `file:` path or a workspace. Never
import a relative path to the embed; the module name is what the host
injects.

```json
{
  "dependencies": {
    "@bookclerk/plugin-sdk": "file:../../packages/plugin-sdk"
  }
}
```

## Author model

A plugin is a Workers-shaped module. The **default export** extends
`BookclerkEntrypoint` and implements the triggers `plugin.toml` declares;
every **named entrypoint** in `entrypoints = [...]` is an exported class
with the matching name (`storefront` → `Storefront`, `cli` → `Cli`, …)
extending its base:

| `plugin.toml` | Export | Base class |
| --- | --- | --- |
| `[[events.consumers]]` | `default` | `BookclerkEntrypoint.event(batch)` |
| `[triggers] jobs = [...]` | `default` | `BookclerkEntrypoint.job(job)` |
| `[triggers] crons = [...]` | `default` | `BookclerkEntrypoint.scheduled(controller)` |
| `[[databases]]` | `default` | `BookclerkEntrypoint.databaseMigrations(binding)` |
| `entrypoints = ["storefront"]` | `Storefront` | `StorefrontEntrypoint` |
| `entrypoints = ["storage"]` | `Storage` | `StorageEntrypoint` |
| `entrypoints = ["remoteLibrary"]` | `RemoteLibrary` | `RemoteLibraryEntrypoint` |
| `entrypoints = ["databaseAdapter"]` | `DatabaseAdapter` | `DatabaseAdapterEntrypoint` |
| `entrypoints = ["cli"]` | `Cli` | `CliEntrypoint` |
| `entrypoints = ["oidc"]` | `Oidc` | `OidcEntrypoint` |
| `entrypoints = ["metadata"]` | `Metadata` | `MetadataEntrypoint` |
| `entrypoints = ["mediaDownload"]` | `MediaDownload` | `MediaDownloadEntrypoint` |
| `entrypoints = ["metadataFiles"]` | `MetadataFiles` | `MetadataFilesEntrypoint` |
| `entrypoints = ["notifier"]` | `Notifier` | `NotifierEntrypoint` |
| `entrypoints = ["ingress"]` | `Ingress` | `IngressEntrypoint` |
| `entrypoints = ["provisioning"]` | `Provisioning` | `ProvisioningEntrypoint` |
| `entrypoints = ["observabilityDestination"]` | `ObservabilityDestination` | `ObservabilityDestinationEntrypoint` |
| `entrypoints = ["ai"]` | `Ai` | `AiEntrypoint` |

```ts
import {
  BookclerkEntrypoint,
  CliEntrypoint,
  cliArgs,
  jsonPayload,
  type CliInvokeParams,
  type EventBatch,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "./bookclerk-configuration.js";

export class Cli extends CliEntrypoint<Env> {
  async describe() {
    return { commands: [{ name: "ping", about: "Probe", args: [] }] };
  }
  async invoke(params: CliInvokeParams) {
    const { message = "hi" } = cliArgs(params);
    return { exitCode: 0, stdout: `pong: ${message}\n`, stderr: "", payload: jsonPayload({ pong: message }) };
  }
}

export default class MyPlugin extends BookclerkEntrypoint<Env> {
  async event(batch: EventBatch) {
    for (const msg of batch.messages) {
      if (msg.type !== "book_acquired") {
        msg.reject(`unexpected ${msg.type}`);
        continue;
      }
      await this.env.EVENTS.publish({ eventType: "echo_seen", payload: msg.body });
      msg.ack();
    }
  }
}
```

Identity (`apiVersion`, `id`, capabilities) comes from `plugin.toml`; an
optional `describe()` on the default export only refines `displayName`
and similar fields.

A database adapter runs each host batch through `executeAdapterBatch` or
`executeAdapterBatchStreamed`, which stores the guest's replay receipt
before `COMMIT`. For a streamed reply it answers a read-only batch within
one scalar inline, streams a larger one while the host reads it, and
commits any other batch first, rolling back when
the frames do not fit the adapter's advertised streamed budget
(`executeStreamLimits(caps)`). Frames past one scalar travel as a stream
(see
[Isolate adapter batches](../../sql-contract/v1.md#isolate-adapter-batches-and-replay-receipts)).

## Triggers

- `event(batch)` mirrors Workers `queue(batch)`. Each `EventMessage`
  records exactly one outcome, `ack()`, `retry({ retryAt | delaySeconds,
  reason })`, `reject(reason)`, `deadLetter(reason)` or `suspend({
  checkpoint, wakeAt, wakeOnEventType, wakeOnFilter })`, and the first
  call wins. Untouched messages ack when the handler returns and retry
  when it throws.
- `job(job)` mirrors Workers `scheduled(controller)`. Return (optionally
  `{ message, bytesCopied }`) to complete, throw to reject
  (`unavailable` and `deadline_exceeded` errors are retryable,
  `cancelled` is cancelled), or call `job.suspend({ checkpoint, wakeAt
  })` or `job.retryLater({ retryAt, reason })`. `job.input`,
  `job.output`, `job.progress()` and `job.signal` expose the granted
  streams and host cancellation.

## The `env` bindings

The host grants bindings per invocation on `this.env`: `CONFIG` (`[vars]`
plus operator settings), `SECRETS` (`[secrets]`), `EVENTS`
(`[[events.producers]]` and `[[events.consumers]]`; its `granted(scope)`
says [what the operator approved](../../abi.md#asking-what-was-approved-enveventsgranted)),
and one `DatabaseBinding` per `[[databases]]` entry under its `binding` name.
A binding's `limits()` returns the `DbCapabilities` its session negotiated
(`maxRequestBytes`, `maxStatements`, `maxResultBytes`, `maxResultRows`,
…); a request or result over one of them rejects with a `PluginError`
whose `code` is `limit_exceeded` and whose `limit` names the cap. On a
host that predates `limits()` the call rejects with `unsupported`.
`all()` reads through the session's streamed budget when it advertises
one, `prepare(sql).iterate()` yields rows one at a time from the same
read, `db.chunk(statements)` splits a long list into batches that each
fit one request, and `db.writeChunks(...)` commits those batches
resumably; see
[Working within database limits](../../database-limits.md).
A storefront's `scan` can hand its paging to `scanPage(params, fetch)`,
which slices the store's own pages into replies the host accepts; see
[Paged scans](../../abi.md#paged-scans). A store with no "changed since"
query can still send only what changed: declare a `SCAN_STATE` database,
return `scanDeltaMigrations()` from `databaseMigrations`, open
`ScanDelta.open(env.SCAN_STATE, params)` and pass each store page through
`delta.page(...)` inside `scanPage`. Its tokens match the Rust
`bookclerk-scan-delta` crate and the Python SDK, so a plugin keeps them when
it changes language. The record helpers (`creditsFromDisplay`,
`splitDisplayNames`, `decodeHtmlEntities`, `identifier`,
`normalizeIdentifier`, `seriesEntries`, `sampleUrl`, `normalizeLanguage`,
`languageRank`, `abridgementFromFlag`) build listings the way the
first-party storefronts do; `seriesEntries(name, position, storeSeriesId)`
also carries the store's series id, and `entityPageWindow(total, page,
limit)` slices a whole series or author list into the page a
`listSeries` / `listContributor` call asked for.
A storefront that scrapes HTML reads the page with `parseHtml(text)`, which
gives a tree of `HtmlElement`s (`attr`, `classes`, `text`, `elements`,
`ancestors`) and never throws, and finds things in it with
`select(selector)` / `selectFirst(selector)`. Selectors cover tags, `*`,
`.class`, `#id`, `[attr]`, `[attr=v]`, `[attr*=v]`, `[attr^=v]`,
`[attr$=v]` and `[attr~=v]`, the descendant and `>` combinators and comma
lists; `parseSelector` parses one once for reuse and throws a `SyntaxError`
outside that subset. The Python SDK's `html_tree` and the Rust SDK's `html`
module are the same reader, checked against the same vectors.
A storage plugin can build its entrypoint from `ObjectStoreDestination`
over a small backend, follow bucket notifications with `QueueFeed` and
`webhookQueue(env.WEBHOOKS, name)`, and answer the `stream_copy` job with
`streamCopy(job)`; see
[Translating keys](../../abi.md#translating-keys).
A relay [`[ingress]`](../../manifest.md#ingress-public-address) plugin also
gets `ORIGIN` while it is the active ingress; `ORIGIN.fetch(request, {
clientAddress })` hands one request to the library, and
`ORIGIN.connect(request, { clientAddress, attachment })` opens a
WebSocket to it for an upgrade (see
[Public addresses](../../abi.md#public-addresses-ingress)).
Generate the `Env` type from `plugin.toml`:

```bash
npx bookclerk-plugin types .            # writes bookclerk-configuration.d.ts
npx bookclerk-plugin types . --out src/env.d.ts
```

## Pushed sockets

A plugin that declares `[sockets]` (see
[Pushed sockets](../../abi.md#pushed-sockets-sockets)) gets
`this.env.SOCKETS`, shaped like Durable Objects' hibernatable WebSockets.
The host holds the connection, so the plugin may sleep between messages,
and each message reaches the default entrypoint's `webSocketMessage`:

```ts
export default class Plugin extends BookclerkEntrypoint<Env> {
  async scheduled() {
    if ((await this.env.SOCKETS.getWebSockets()).length > 0) return;
    await this.env.SOCKETS.connect("wss://abs.example.com/socket.io/?EIO=4&transport=websocket", {
      headers: { Authorization: `Bearer ${this.env.SECRETS.token}` },
      autoResponses: [{ request: "2", response: "3" }], // answered without waking the plugin
      attachment: { library: "main" },
    });
  }

  async webSocketMessage(ws: HostWebSocket, message: string | ArrayBuffer) {
    const { library } = ws.deserializeAttachment() as { library: string };
    // …
  }

  async webSocketClose(ws: HostWebSocket, code: number, reason: string, wasClean: boolean) {}
}
```

Text arrives as a `string` and binary as an `ArrayBuffer`. `ws.send`,
`ws.close` and `ws.serializeAttachment` act on the host's socket; the
attachment is JSON of at most 2 KiB, kept for the socket's life, so the
handler doesn't depend on memory a restart would lose. Without a
`webSocketMessage` handler the host is told the plugin has none; without
`webSocketClose`, closes are ignored.

`SOCKETS.getWebSocket(id)` makes a handle for a socket whose id the plugin
kept (in another socket's attachment, say) without asking the host. It
can `send` and `close`; it carries no URL, subprotocol or attachment, and
sending on a socket that has closed fails with `not_found`.

For a protocol with no WebSocket transport, `connect("tls://host:port",
{ protocols: ["alpn-id"] })` opens a raw TLS byte stream on a `tcp`
network grant. Send `Uint8Array`s; reads arrive in order as `ArrayBuffer`
chunks of up to 64 KiB with no boundaries of their own, so the plugin
frames the bytes itself. The server ending the stream closes it with code
1000. For a service that signs its endpoint with its own CA, pass its root
certificate as `trustAnchors` (DER bytes or a PEM block). For an endpoint
dialed at one name that answers for another, pass `serverName`: it is sent
as SNI and checked against the certificate, and it needs a `tcp` grant for
the same port too. See [Pushed sockets](../../abi.md#pushed-sockets-sockets).

For a server that expects its client to send heartbeats, describe one and
the host sends it while the plugin sleeps:

```ts
async webSocketMessage(ws: HostWebSocket, message: SocketMessageData) {
  const event = JSON.parse(String(message));
  await ws.setHeartbeat({
    message: JSON.stringify({ type: "ping", seen: event.seq }),
    intervalMs: 30_000,
    acks: [{ json: { type: "pong" } }], // none in time: closed with 1006
  });
}
```

Calling it again with the same interval replaces the message and keeps the
timer, and `setHeartbeat(null)` stops it. See
[Pushed sockets](../../abi.md#pushed-sockets-sockets) for the matching rules
and limits.

A remote library whose message announced a new user returns
`{ pollEvents: true }` from `webSocketMessage`, and the host calls
`pollEvents` right away instead of at its next scheduled poll.

`pollEvents(params)` gets `{ ackFollows: true }` from a host that calls
`ackEvents({ externalUserIds })` once it has handled the users a poll
returned. Keep returning a user until it is acknowledged, so a reply lost
on the way to the host does not lose the user. A host older than
`ackEvents` passes no params; treat each returned user as delivered then.

## What patrons do

A plugin with [`[bindings]`](../../manifest.md#bindings-calls-into-the-library) rows
gets `this.env.ACTIVITY` and `this.env.PATRONS`. Both are optional in the
generated `Env`, since an Administrator can refuse them:

```ts
async wish(chatUserId: string, asin: string): Promise<string> {
  const patronId = await this.env.PATRONS?.linked(chatUserId);
  if (!patronId) return "Link your library account first.";
  const wishlist = this.env.ACTIVITY?.wishlist;
  if (!wishlist) return "This library doesn't let me add wishes.";
  const outcome = await wishlist.add({ patronId, book: { asin } });
  return outcome === "saved" ? "Added to your wishlist." : "It is on your wishlist already.";
}
```

See [What patrons do](../../abi.md#what-patrons-do-envactivity) for the
methods, how books are named and what each outcome means, and
[Patrons and their outside accounts](../../abi.md#patrons-and-their-outside-accounts-envpatrons)
for linking.

## What the library and the stores have

The same table of [`[bindings]`](../../manifest.md#bindings-calls-into-the-library)
rows gives `this.env.LIBRARY` and `this.env.DISCOVER`:

```ts
async find(patronId: string, words: string): Promise<string[]> {
  const search = { query: words, forPatron: patronId };
  const mine = await this.env.LIBRARY?.books?.search(search);
  if (mine?.books.length) return mine.books.map((book) => book.title);
  const stores = await this.env.DISCOVER?.search?.(search);
  return stores?.books.map((book) => book.title) ?? [];
}
```

`this.env.DISCOVER.matches` says how well a book from anywhere goes with a
patron, for an answer only they see:

```ts
async suits(patronId: string, book: MatchBook): Promise<string> {
  const [match] = await this.env.DISCOVER!.matches!({ patronId, books: [book] });
  return match?.known ? `${match.percent}% match` : "I don't know your taste yet";
}
```

`this.env.LIBRARY.fingerprints` lists what the stored audio sounds like and
reads it in pieces:

```ts
async print(digest: string): Promise<Uint8Array> {
  const parts: Uint8Array[] = [];
  let offset = 0;
  for (;;) {
    const { bytes, size } = await this.env.LIBRARY!.fingerprints!.get({ digest, offset });
    parts.push(bytes);
    offset += bytes.length;
    if (offset >= size || bytes.length === 0) break;
  }
  return new Uint8Array(await new Blob(parts as BlobPart[]).arrayBuffer());
}
```

`this.env.LIBRARY.listings.list()` walks what each store says about each
edition its accounts hold.

See [What the library has](../../abi.md#what-the-library-has-envlibrary) and
[Stores and recommendations](../../abi.md#stores-and-recommendations-envdiscover).

## Inbound webhooks

A plugin that declares `[[webhooks]]` (see
[Inbound webhooks](../../abi.md#inbound-webhooks-webhooks)) gets
`this.env.WEBHOOKS`, read like a pulled Workers Queue. Hand `url(name)` to
the outside service, then pull what it sent:

```ts
export default class Plugin extends BookclerkEntrypoint<Env> {
  async scheduled() {
    const { messages, missed } = await this.env.WEBHOOKS.pull("events", { batchSize: 50 });
    if (missed) await this.relist(); // requests expired unread: resynchronize
    for (const message of messages) {
      await this.handle(JSON.parse(new TextDecoder().decode(message.body)));
    }
    await this.env.WEBHOOKS.ack("events", { acks: messages.map((m) => m.leaseId) });
  }

  // Optional: called on a running plugin as soon as a request is stored.
  async webhookDelivered({ name, waiting }: WebhookDeliveredEvent) {}
}
```

`url` resolves to `null` when the library has no public `https` address or
webhooks are off. Each message has `leaseId`, `timestamp` (a `Date`),
`attempts`, `headers` (lowercase names) and `body` (`Uint8Array`); leases
not acknowledged in time come back on a later pull.

A row with `respond = true` asks the plugin for the answer instead (see
[Answering a webhook](../../abi.md#answering-a-webhook)). The host starts a
sleeping plugin for it, and only after checking the signature:

```ts
async webhookRequest(request: IncomingWebhookRequest): Promise<Response> {
  const command = JSON.parse(new TextDecoder().decode(request.body));
  return Response.json({ type: "accepted", id: command.id });
}
```

`request` has `name`, `timestamp`, `deadline` (both a `Date`), `headers`
and `body`. The response's status, body and `content-type` reach the
sender; its other headers don't.

## Network grant

`this.env.NETWORK` is the grant in effect (see
[Network grant](../../abi.md#network-grant-envnetwork)). A setting whose
destination still awaits approval shows `state: "pending"`, and a refused
`fetch()` answers `403` with an `x-bookclerk-error: network_not_granted`
header:

```ts
const row = this.env.NETWORK?.settings.find((s) => s.key === "server_url");
if (row?.state === "pending") {
  throw new Error(`Approve ${row.destination} on the plugin's consent form`);
}
const res = await fetch(`${this.env.CONFIG.server_url}/api/libraries`);
if (res.headers.get("x-bookclerk-error") === "network_not_granted") {
  // The grant does not cover it: report it, don't retry.
}
```

## TCP sockets

`connect()` from `@bookclerk/plugin-sdk/workerd` opens a socket to a host
the `tcp` grant names (or an approved setting destination, such as the
email notifier's `server`), with Workers' `connect()` signature. It is a
raw stream for a protocol the plugin speaks itself during one call, such
as SMTP; for a long-lived WebSocket or TLS feed that stays open while the
plugin sleeps, use the `SOCKETS` binding above instead (see
[Workerd egress matching](../../capabilities.md#workerd-egress-matching)). Use it instead
of `cloudflare:sockets`: its `startTls()` works under Bookclerk, where the
pinned workerd's doesn't (the launcher starts TLS and checks the
certificate; see
[STARTTLS through the relay](../../../internals/workerd-bridge.md#starttls-through-the-relay)).

```ts
import { connect } from "@bookclerk/plugin-sdk/workerd";

const plain = connect({ hostname: "smtp.example.com", port: 587 }, { secureTransport: "starttls" });
// ... read the greeting, send EHLO and STARTTLS, read "220" ...
const secure = plain.startTls(); // the plain socket is spent
await secure.opened; // rejects when the certificate doesn't verify
```

`secureTransport: "on"` starts in TLS. A refused grant rejects `opened`
with `network_not_granted`. After an upgrade, the readable ends cleanly only
when the server ends TLS with `close_notify`; a connection that is cut
instead errors the read, because the reply may be truncated.

In tests, `createTestConnect` from `@bookclerk/plugin-sdk/testkit` stands in
for `connect()`: a scripted server behind a fake relay that speaks the same
frames, with `allows` to refuse a grant and `tlsFailure` to fail a
handshake. The server's `close()` ends TLS cleanly and `cut()` drops the
connection instead. `connect.dials` lists what the plugin opened.

## Testing database code

`createTestDatabase()` from `@bookclerk/plugin-sdk/testkit` gives a
Node test suite the same binding a host grants, served by the
`bookclerk-db-testkit` executable under one capability profile with the
plugin's `databaseMigrations` applied. `bookclerk-plugin test .` runs the
suite once per profile (`first-party` and `minimum`), so code that
passes on the shipped adapters is also proven against the smallest
advertisement a host accepts:

```ts
import { createTestDatabase } from "@bookclerk/plugin-sdk/testkit";

const db = await createTestDatabase({ migrations: MIGRATIONS }); // profile from `bookclerk-plugin test`
try {
  await addNotes(db.binding, ["hello"]);
} finally {
  await db.close();
}
```

The `echo_workerd_ts` example (`examples/plugins-echo-workerd-ts/`) is a
worked plugin: a `notes` table it writes with `chunk()`, lists with
`iterate()` or key-paged reads, sizes with `limits()`, and tests under
every profile. See
[Testing against the limits](../../database-limits.md#testing-against-the-limits).

The testkit also has in-memory `KV` and `WEBHOOKS` bindings that apply the
host's limits and error codes: `createTestKv({ maxValueBytes, maxKeys })`
and `createTestWebhooks()`, whose `deliver(name, body)` stands in for an
outside service and whose `acked`, `retried` and `markMissed` let a test
check how a plugin settles its leases. `failNext(op, error)` makes one KV
call fail.

`createTestBuckets()` reads the `[[buckets]]` rows of a `plugin.toml` and
returns an in-memory bucket for each, by binding name:

```ts
import { readFileSync } from "node:fs";
import { createTestBuckets } from "@bookclerk/plugin-sdk/testkit";

const buckets = createTestBuckets(readFileSync("plugin.toml", "utf8"));
const env = { ...buckets }; // env.FILES for `binding = "FILES"`
// Run the plugin with `env`, then check what it stored.
assert.ok(buckets.FILES.snapshot().has("logs/a.parquet"));
```

Each one takes the same calls as a granted bucket and gives the answers in
[Testing with buckets](../../abi.md#testing-with-buckets).
`failNext(op, error)` makes one call fail.

## Author tools

```bash
npx bookclerk-plugin check .
npx bookclerk-plugin types [dir] [--out <file>]
npx bookclerk-plugin fmt plugin.toml
npx bookclerk-plugin fmt --check plugin.toml
npx bookclerk-plugin package --out dist/plugins .
npx bookclerk-plugin smoke .   # download the pinned workerd, then describe + health
```

`check` enforces the v3 author model: the main module imports the SDK,
does not reference the removed `BookclerkPlugin` base, and exports one
class per named entrypoint. It also checks `plugin.toml` with the host's
rules, in the host's order and with its messages, so a manifest that fails
gets the error the host would give first. A native `command` is checked only
when a `.require-binary` file sits in the plugin folder, so passing `check`
does not prove a native binary is there (`package` refuses a missing one).

`fmt` writes `plugin.toml` exactly as the Rust `bookclerk-plugin fmt` does:
every table the manifest declares, in the host's field order, with the
defaults the host fills in. Every string is a double-quoted
basic string, escaped the same way in every SDK. Integers keep all 64
bits, `1.0` stays a float, and a date-time keeps all nine digits of its
fraction, as the host writes them. Comments are not kept. Like the host,
`check` and `fmt` refuse a float in a field that takes an integer
(`schema_versions = [1.0]`); only `[vars]`, an event filter and a
setting's `default` hold floats.

`smoke` does not need a built `bookclerk-workerd`. It downloads the
pinned Cloudflare `workerd` into `~/.cache/bookclerk/workerd` (override
with `BOOKCLERK_WORKERD_CACHE` or `BOOKCLERK_WORKERD_BIN`).

## Next steps

- [plugin.toml](../../manifest.md): declare the entrypoints and
  triggers the classes above implement.
- [Entrypoints, events and the ABI](../../abi.md): every method and
  event in detail.
- [Try the Echo example](../../README.md#try-the-echo-example): a
  complete TypeScript plugin under `examples/`.

## Reference

The sections below are generated from the SDK's source: one page per
module, and what the package root exports.
