# Python plugin SDK

This page shows how to write a Bookclerk plugin in Python with
`bookclerk-plugin-sdk` (`api_version = 3`). A Python plugin is a Python
Worker in a workerd isolate; `bookclerk-workerd` injects
`bookclerk_plugin_sdk.workerd` and the modules it uses (including
`bookclerk_plugin_sdk.db_value` for database bindings) into the isolate, so
you import them rather than vendor a path.

| Import | What it holds |
| --- | --- |
| `bookclerk_plugin_sdk.workerd` | `BookclerkEntrypoint`, `CliEntrypoint` and the `js` bridge |
| `python -m bookclerk_plugin_sdk` | The author CLI |

## Install

```bash
pip install bookclerk-plugin-sdk          # from PyPI
pip install -e packages/plugin-sdk-python # from this repository
```

Declare Python Workers in `plugin.toml`:

```toml
api_version = 3
runtime = "workerd"
[workerd]
compatibility_flags = ["python_workers", "disable_python_external_sdk"]
main_module = "plugin.py"
```

## Author model

The module-level `Default` class extends `BookclerkEntrypoint` and
implements the triggers `plugin.toml` declares: `event(batch)` for
`[[events.consumers]]`, `job(job)` for `[triggers] jobs`,
`scheduled(controller)` for `[triggers] crons` and
`database_migrations(binding)` for `[[databases]]`. Every named
entrypoint in `entrypoints = [...]` is a module-level class with the
matching name extending its base: `Storefront(StorefrontEntrypoint)`,
`Storage(StorageEntrypoint)`, `RemoteLibrary(RemoteLibraryEntrypoint)`,
`DatabaseAdapter(DatabaseAdapterEntrypoint)`, `Cli(CliEntrypoint)`,
`Oidc(OidcEntrypoint)`, `Metadata(MetadataEntrypoint)`,
`MediaDownload(MediaDownloadEntrypoint)`, `MetadataFiles(MetadataFilesEntrypoint)`,
`Notifier(NotifierEntrypoint)`, `Ingress(IngressEntrypoint)`,
`Provisioning(ProvisioningEntrypoint)`,
`ObservabilityDestination(ObservabilityDestinationEntrypoint)` and `Ai(AiEntrypoint)`. The Python SDK serves `direct`
[`[ingress]`](../../manifest.md#ingress-public-address) plugins only; the
`ORIGIN` binding a relay plugin hands requests to is in the TypeScript SDK.

```python
from bookclerk_plugin_sdk.workerd import (
    BookclerkEntrypoint,
    CliEntrypoint,
    EventBatch,
    cli_args,
    json_payload,
)

class Cli(CliEntrypoint):
    async def describe(self):
        return {"commands": [{"name": "ping", "about": "Probe", "args": []}]}

    async def invoke(self, params):
        message = cli_args(params).get("message", "hi")
        return {
            "exitCode": 0,
            "stdout": f"pong: {message}\n",
            "stderr": "",
            "payload": json_payload({"pong": message}),
        }

class Default(BookclerkEntrypoint):
    async def event(self, batch: EventBatch):
        for msg in batch.messages:
            if msg.type != "book_acquired":
                msg.reject(f"unexpected {msg.type}")
                continue
            print(f"saw {msg.json().get('editionId', '')} via {self.env.CONFIG}")
            msg.ack()
```

Identity (`apiVersion`, `id`, capabilities) comes from `plugin.toml`; an
optional `describe()` on `Default` only refines `displayName` and similar
fields.

A database adapter runs each host batch through `execute_adapter_batch`
or `execute_adapter_batch_streamed` (in `bookclerk_plugin_sdk.db_value`),
which stores the guest's replay receipt before `COMMIT`. For a streamed
reply it answers a read-only batch within one scalar inline, streams a
larger one while the host reads it, and commits
any other batch first, rolling back when the frames do not fit the
adapter's advertised streamed budget (`execute_stream_limits(caps)`).
Frames past one scalar travel as a stream (see
[Isolate adapter batches](../../sql-contract/v1.md#isolate-adapter-batches-and-replay-receipts)).

## Triggers

Each `EventMessage` records one outcome, `ack()`, `retry(retry_at=...,
delay_seconds=..., reason=...)`, `reject(reason)`, `dead_letter(reason)`
or `suspend(checkpoint=..., wake_at=...)`, and the first call wins.
Untouched messages ack on return and retry on raise. A `job(job)` handler
returns to complete, raises to reject, or calls `job.suspend(...)` or
`job.retry_later(...)`.

## The `env` bindings

Granted bindings arrive on `self.env` per invocation: `CONFIG`,
`SECRETS`, `EVENTS`, and one entry per `[[databases]]`
binding. `EVENTS` follows the generated `EventPublisher` protocol:
`await env.EVENTS.publish(event)` and `await env.EVENTS.read(request)` take
the ABI request dicts and return the reply unions, `{"ok": ...}` or
`{"err": {"code", "message", "details"}}`, instead of raising.
`env.EVENTS.granted(scope)` returns whether the operator approved a
[scope](../../abi.md#asking-what-was-approved-enveventsgranted), without a
call to the host. A binding's `await limits()` returns the `DbCapabilities` its
session negotiated; a request or result over one of them raises a
`PluginError` whose `code` is `limit_exceeded` and whose `limit` names
the cap. On a host that predates `limits()` the call raises
`unsupported`. `all()` reads through the session's streamed budget when
it advertises one, `prepare(sql).iterate()` yields rows one at a time
from the same read, `db.chunk(statements)` splits a long list into
batches that each fit one request, and `db.write_chunks(...)` commits those
batches resumably; see
[Working within database limits](../../database-limits.md). A
storefront's `scan` can hand its paging to `scan_page(params, fetch)`
(`from bookclerk_plugin_sdk.scan_page import scan_page`, which also works
inside a workerd isolate), which slices the store's own pages into replies
the host accepts; see [Paged scans](../../abi.md#paged-scans). The same
module's `ScanDelta` sends only what changed for a store with no "changed
since" query: declare a `SCAN_STATE` database, return
`scan_delta_migrations()` from `databaseMigrations`, open
`await ScanDelta.open(env.SCAN_STATE, params)` and pass each store page
through `delta.page(...)` inside `scan_page`; its tokens match the Rust crate
and the TypeScript SDK. `bookclerk_plugin_sdk.storefront` (injected into
isolates too) holds the record helpers (`credits_from_display`,
`split_display_names`, `decode_html_entities`, `identifier`,
`normalize_identifier`, `series_entries`, `sample_url`,
`normalize_language`, `language_rank`, `abridgement_from_flag`, and
`entity_page_window`, which slices a whole series or author list into the
page a `listSeries` / `listContributor` call asked for).
`bookclerk_plugin_sdk.html_tree` (injected too) is the TypeScript SDK's HTML
reader ported line by line: `parse_html(text)` gives a tree of
`HtmlElement`s and never raises, `select` / `select_first` take the same
selector subset, and `parse_selector` raises `ValueError` outside it. A storage
plugin can build its entrypoint from `ObjectStoreDestination` over a small
backend, follow bucket notifications with `QueueFeed` and
`webhook_queue(env.WEBHOOKS, name)` (all from
`bookclerk_plugin_sdk.object_store`, injected into workerd isolates too), and
answer the `stream_copy` job with `stream_copy(job)` from
`bookclerk_plugin_sdk.workerd`; see
[Translating keys](../../abi.md#translating-keys). Generate a typed `Env` protocol from `plugin.toml`:

```bash
python -m bookclerk_plugin_sdk types .   # writes bookclerk_configuration.py
```

## Pushed sockets

A plugin that declares `[sockets]` (see
[Pushed sockets](../../abi.md#pushed-sockets-sockets)) gets
`self.env.SOCKETS`, a `SocketsBinding` shaped like Durable Objects'
hibernatable WebSockets. The host holds the connection, so the plugin may
sleep between messages, and each message reaches the default entrypoint:

```python
class Default(BookclerkEntrypoint):
    async def scheduled(self, controller):
        if await self.env.SOCKETS.get_web_sockets():
            return
        await self.env.SOCKETS.connect(
            "wss://abs.example.com/socket.io/?EIO=4&transport=websocket",
            headers={"Authorization": f"Bearer {self.env.SECRETS['token']}"},
            auto_responses=[("2", "3")],  # answered without waking the plugin
            attachment={"library": "main"},
        )

    async def web_socket_message(self, ws, message):
        library = ws.deserialize_attachment()["library"]
        ...

    async def web_socket_close(self, ws, code, reason, was_clean):
        ...
```

Text arrives as `str` and binary as `bytes`. `await ws.send(...)`,
`await ws.close(code, reason)` and `await ws.serialize_attachment(value)`
act on the host's socket; the attachment is JSON of at most 2 KiB, kept
for the socket's life.

For a server that expects its client to send heartbeats, describe one and
the host sends it while the plugin sleeps:

```python
async def web_socket_message(self, ws, message):
    event = json.loads(message)
    await ws.set_heartbeat(
        SocketHeartbeat(
            message=json.dumps({"type": "ping", "seen": event["seq"]}),
            interval_ms=30_000,
            acks=[{"type": "pong"}],  # none in time: closed with 1006
        )
    )
```

Calling it again with the same interval replaces the message and keeps the
timer, and `set_heartbeat(None)` stops it. See
[Pushed sockets](../../abi.md#pushed-sockets-sockets) for the matching rules
and limits.

A remote library whose message announced a new user returns
`{"poll_events": True}` from `web_socket_message`, and the host calls
`poll_events` right away instead of at its next scheduled poll.

## What patrons do

A plugin with [`[bindings]`](../../manifest.md#bindings-calls-into-the-library) rows
gets `self.env.ACTIVITY` and `self.env.PATRONS`. A part an Administrator
refused is `None`:

```python
async def wish(self, chat_user_id: str, asin: str) -> str:
    patron_id = await self.env.PATRONS.linked(chat_user_id)
    if patron_id is None:
        return "Link your library account first."
    outcome = await self.env.ACTIVITY.wishlist.add(patron_id, {"asin": asin})
    return "Added to your wishlist." if outcome == "saved" else "It is there already."
```

See [What patrons do](../../abi.md#what-patrons-do-envactivity) for the
methods, how books are named and what each outcome means, and
[Patrons and their outside accounts](../../abi.md#patrons-and-their-outside-accounts-envpatrons)
for linking.

## What the library and the stores have

The same table of [`[bindings]`](../../manifest.md#bindings-calls-into-the-library)
rows gives `self.env.LIBRARY` and `self.env.DISCOVER`:

```python
async def find(self, patron_id: str, words: str) -> list[str]:
    page = await self.env.LIBRARY.books.search(words, for_patron=patron_id)
    if not page["books"]:
        page = await self.env.DISCOVER.search(words, for_patron=patron_id)
    return [book["title"] for book in page["books"]]
```

`self.env.DISCOVER.matches` says how well a book from anywhere goes with a
patron, for an answer only they see:

```python
async def suits(self, patron_id: str, book: dict) -> str:
    [match] = await self.env.DISCOVER.matches(patron_id, [book])
    return f"{match['percent']}% match" if match["known"] else "I don't know your taste yet"
```

`self.env.LIBRARY.fingerprints` lists what the stored audio sounds like and
reads it in pieces:

```python
async def print_bytes(self, digest: str) -> bytes:
    out = b""
    while True:
        part = await self.env.LIBRARY.fingerprints.get(digest, offset=len(out))
        out += part["bytes"]
        if len(out) >= part["size"] or not part["bytes"]:
            return out
```

`self.env.LIBRARY.listings.list()` walks what each store says about each
edition its accounts hold.

See [What the library has](../../abi.md#what-the-library-has-envlibrary) and
[Stores and recommendations](../../abi.md#stores-and-recommendations-envdiscover).

## Inbound webhooks

A plugin that declares `[[webhooks]]` (see
[Inbound webhooks](../../abi.md#inbound-webhooks-webhooks)) gets
`self.env.WEBHOOKS`, a `WebhooksBinding`:

```python
class Default(BookclerkEntrypoint):
    async def scheduled(self, controller) -> None:
        page = await self.env.WEBHOOKS.pull("events", batch_size=50)
        if page.missed:
            await self.relist()  # requests expired unread: resynchronize
        for message in page.messages:
            await self.handle(json.loads(message.body))
        await self.env.WEBHOOKS.ack("events", acks=[m.lease_id for m in page.messages])

    async def webhook_delivered(self, name: str, waiting: int) -> None:
        """Optional: called on a running plugin as soon as a request is stored."""
```

`await self.env.WEBHOOKS.url("events")` returns the URL to hand the
outside service, or `None` when the library has no public `https`
address or webhooks are off. Each `WebhookMessage` has `lease_id`,
`timestamp` (a UTC `datetime`), `attempts`, `headers` and `body` (`bytes`).

A row with `respond = true` asks the plugin for the answer instead (see
[Answering a webhook](../../abi.md#answering-a-webhook)). The host starts a
sleeping plugin for it, and only after checking the signature:

```python
async def webhook_request(self, request: IncomingWebhookRequest) -> WebhookAnswer:
    command = json.loads(request.body)
    return WebhookAnswer(body={"type": "accepted", "id": command["id"]})
```

`request` has `name`, `timestamp`, `deadline`, `headers` and `body`. A
`WebhookAnswer` body may be a `dict` or `list` (sent as JSON), `str`, or
`bytes` with a `content_type`.

## Network grant

`self.env.NETWORK` is the grant in effect, as a dict (see
[Network grant](../../abi.md#network-grant-envnetwork)). A setting whose
destination still awaits approval shows `"state": "pending"`:

```python
rows = self.env.NETWORK["settings"]
row = next((r for r in rows if r["key"] == "server_url"), None)
if row and row["state"] == "pending":
    raise RuntimeError(f"Approve {row['destination']} on the plugin's consent form")
```

A refused fetch answers `403` with an `x-bookclerk-error:
network_not_granted` header; report it rather than retrying.

## TCP sockets

`bookclerk_plugin_sdk.tcp.connect()` opens a socket to a host the `tcp`
grant names, and its `start_tls()` works under Bookclerk: the launcher
starts TLS and checks the certificate (see
[STARTTLS through the relay](../../../internals/workerd-bridge.md#starttls-through-the-relay)).
Reads and writes are plaintext bytes.

```python
from bookclerk_plugin_sdk.tcp import connect

sock = await connect(("smtp.example.com", 587), secure_transport="starttls")
# ... read the greeting, send EHLO and STARTTLS, read "220" ...
sock = await sock.start_tls()  # raises ConnectionError when the certificate doesn't verify
```

`secure_transport="on"` starts in TLS. After an upgrade, `read()` returns
`None` only when the server ends TLS with `close_notify`; a connection that
is cut instead raises `ConnectionError`, because the reply may be truncated.
`close_write()` half-closes, and `start_tls()` refuses while another task's
`read()` is still waiting for the server.

In tests, `TestConnect` from `bookclerk_plugin_sdk.testkit` is a scripted
server behind a fake relay that speaks the same frames: pass `fake.dial` as
`connect(..., dial=fake.dial)` or call `fake.connect(...)`. `allows` refuses
a grant, `tls_failure` fails a handshake, the server's `close()` ends TLS
cleanly and `cut()` drops the connection, and `fake.dials` lists what the
plugin opened. The TypeScript testkit's `createTestConnect` behaves the same
way.

## Testing database code

`create_test_database()` from `bookclerk_plugin_sdk.testkit` gives a
pytest suite the same binding a host grants, served by the
`bookclerk-db-testkit` executable under one capability profile with the
plugin's `database_migrations` applied. `bookclerk-plugin test .` runs the
suite once per profile (`first-party` and `minimum`):

```python
from bookclerk_plugin_sdk.testkit import create_test_database

async with await create_test_database(migrations=MIGRATIONS) as db:  # profile from `bookclerk-plugin test`
    await db.binding.prepare("INSERT INTO notes (body) VALUES (?)").bind(body).run()
```

The `echo_workerd_python` example (`examples/plugins-echo-workerd-python/`)
is a worked plugin: a `notes` table it writes with `chunk()`, lists with
`iterate()` or key-paged reads, sizes with `limits()`, and tests under
every profile. A plugin's own `pyproject.toml` is what makes
`bookclerk-plugin test` run pytest. See
[Testing against the limits](../../database-limits.md#testing-against-the-limits).

`bookclerk_plugin_sdk.testkit` also has in-memory `KV` and `WEBHOOKS`
bindings that apply the host's limits and error codes:
`TestKv(max_value_bytes=..., max_keys=...)` and `TestWebhooks()`, whose
`deliver(name, body)` stands in for an outside service and whose `acked`,
`retried` and `mark_missed` let a test check how a plugin settles its
leases. `fail_next(op, error)` makes one KV call fail.

`create_test_buckets()` reads the `[[buckets]]` rows of a `plugin.toml` and
returns an in-memory `TestBucket` for each, by binding name:

```python
from pathlib import Path
from bookclerk_plugin_sdk.testkit import create_test_buckets

buckets = create_test_buckets(Path("plugin.toml").read_text())
env = {**buckets}  # env["FILES"] for `binding = "FILES"`
assert buckets["FILES"].snapshot() == {}  # key to bytes, what the plugin stored
```

A `TestBucket` takes the same calls as a granted `Bucket` and gives the
answers in [Testing with buckets](../../abi.md#testing-with-buckets).
`fail_next(op, error)` makes one call fail.

## Author tools

```bash
python -m bookclerk_plugin_sdk check .
python -m bookclerk_plugin_sdk types .
python -m bookclerk_plugin_sdk fmt plugin.toml
python -m bookclerk_plugin_sdk fmt --check plugin.toml
python -m bookclerk_plugin_sdk package --out dist .
python -m bookclerk_plugin_sdk smoke .   # download the pinned workerd, then describe + health
```

`check` validates `plugin.toml` with the host's rules, in the host's order
and with its messages, so a manifest that fails gets the error the host
would give first. It also checks that a workerd `main_module` exists. A
native `command` is checked only when a `.require-binary` file sits in the
plugin folder, so passing `check` does not prove a native binary is there. `fmt` writes `plugin.toml`
exactly as the Rust `bookclerk-plugin fmt` does: every table the manifest
declares, in the host's field order, with the defaults the host fills in.
Every string is a double-quoted basic string, escaped the same way in
every SDK, and a date-time keeps all nine digits of its fraction, as the
host writes it. Comments are not kept. Like the host, `check` and `fmt`
refuse a float in a field that takes an integer (`schema_versions =
[1.0]`); only `[vars]`, an event filter and a setting's `default` hold
floats.

`smoke` does not need a built `bookclerk-workerd`. It downloads the
pinned Cloudflare `workerd` into `~/.cache/bookclerk/workerd` (override
with `BOOKCLERK_WORKERD_CACHE` or `BOOKCLERK_WORKERD_BIN`).

## Next steps

- [plugin.toml](../../manifest.md): declare the entrypoints and
  triggers the classes above implement.
- [Entrypoints, events and the ABI](../../abi.md): every method and
  event in detail.
- [`examples/plugins-echo-workerd-python`](../../../../examples/plugins-echo-workerd-python/):
  a complete Python plugin.

## Reference

The sections below are generated from the SDK's source: one page per
module, and what the package itself exports.
