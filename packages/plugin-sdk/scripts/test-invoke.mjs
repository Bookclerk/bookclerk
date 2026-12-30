// Drives the adapter isolate's `POST /invoke` dispatch (`InvocationAdapter.invoke`)
// end-to-end against the built `dist/`: request bytes come from the generated
// `<Iface><Method>ParamsCodec`, replies are decoded with the matching
// `ResultsCodec`. `cloudflare:workers` is stubbed through a module hook and
// the author entrypoints are plain instances standing in for RPC stubs.
import assert from "node:assert/strict";
import { register } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const dist = join(root, "../dist");

const STUB = `
export class WorkerEntrypoint {
  constructor(ctx, env) { this.ctx = ctx; this.env = env; }
}
export class RpcTarget {}
`;
const hooks = `
export function resolve(specifier, context, next) {
  if (specifier === "cloudflare:workers") return { url: "stub:cloudflare-workers", shortCircuit: true };
  if (specifier === "cloudflare:sockets") return { url: "stub:cloudflare-sockets", shortCircuit: true };
  return next(specifier, context);
}
export function load(url, context, next) {
  if (url === "stub:cloudflare-workers") {
    return { format: "module", source: ${JSON.stringify(STUB)}, shortCircuit: true };
  }
  if (url === "stub:cloudflare-sockets") {
    const source = "export function connect() { throw new Error('no sockets in this test'); }";
    return { format: "module", source, shortCircuit: true };
  }
  return next(url, context);
}
`;
register(`data:text/javascript,${encodeURIComponent(hooks)}`, pathToFileURL(root + "/"));

const {
  AdapterDatabaseSession,
  BookclerkEntrypoint,
  CliEntrypoint,
  DatabaseAdapterEntrypoint,
  MetadataEntrypoint,
  MediaDownloadEntrypoint,
  MAX_BATCH_KEYS,
  MetadataFilesEntrypoint,
  AiEntrypoint,
  ProvisioningEntrypoint,
  provisioned,
  NotifierEntrypoint,
  ObservabilityDestinationEntrypoint,
  observabilityOutcome,
  packEmbeddingVectors,
  unpackEmbeddingVectors,
  packSpeechSamples,
  unpackSpeechSamples,
  PluginError,
  RemoteLibraryEntrypoint,
  StorageEntrypoint,
  StorefrontEntrypoint,
  dataMigrationOp,
  jsonPayload,
  schemaMigrationOp,
  toBridgeJson,
  wrapPluginFromBinding,
} = await import(join(dist, "plugin.js"));
const { InvokeError, dispatchInvoke } = await import(join(dist, "invoke.js"));
const { decodeExecuteRequest, encodeDbCapabilitiesReply, encodeExecuteResultReply } = await import(
  join(dist, "db-execute.js")
);
const { limitExceededMessage } = await import(join(dist, "errors.js"));
const W = await import(join(dist, "generated-wire.js"));

const enc = new TextEncoder();

// --- Author isolate stand-ins --------------------------------------------

const calls = {
  event: 0,
  queue: 0,
  queueSends: [],
  storefront: [],
  scheduled: [],
  sockets: [],
  webhooks: [],
};

class Plugin extends BookclerkEntrypoint {
  async webhookRequest(request) {
    calls.webhooks.push(request);
    const text = new TextDecoder().decode(request.body);
    if (text === "boom") throw new Error("handler failed");
    if (text === "plain") return "not a Response";
    if (text === "big") return new Response(new Uint8Array(262_145));
    return Response.json({ echo: text }, { status: 201, headers: { "x-dropped": "1" } });
  }

  async webSocketMessage(ws, message) {
    const seen = ws.deserializeAttachment();
    calls.sockets.push({ kind: "message", id: ws.id, message, seen });
    if (message === "subscribe") {
      // Woken by a message: open a second socket and remember progress.
      const opened = await this.env.SOCKETS.connect("wss://abs.example/socket.io/", {
        protocols: ["chat"],
        headers: { Authorization: "Bearer t" },
        autoResponses: [{ request: "2", response: "3" }],
        attachment: { room: "lib" },
      });
      calls.sockets.push({
        kind: "opened",
        id: opened.id,
        url: opened.url,
        protocol: opened.protocol,
        attachment: opened.deserializeAttachment(),
      });
      await ws.send(new Uint8Array([1, 2, 3]));
      await ws.serializeAttachment({ count: (seen?.count ?? 0) + 1 });
      calls.sockets.push({ kind: "after", attachment: ws.deserializeAttachment() });
      const open = await this.env.SOCKETS.getWebSockets();
      calls.sockets.push({ kind: "listed", ids: open.map((socket) => socket.id) });
      calls.sockets.push({
        kind: "tooBig",
        code: await ws.serializeAttachment("x".repeat(3000)).catch((err) => err.code),
      });
      calls.sockets.push({
        kind: "gone",
        code: await this.env.SOCKETS.getWebSockets()
          .then(() => "ok")
          .catch((err) => err.code),
      });
      await ws.close(4000, "done");
    }
    if (message === "boom") throw new Error("handler failed");
    if (message === "user_added") return { pollEvents: true };
  }

  async webSocketClose(ws, code, reason, wasClean) {
    calls.sockets.push({
      kind: "close",
      id: ws.id,
      code,
      reason,
      wasClean,
      seen: ws.deserializeAttachment(),
    });
  }

  async scheduled(controller) {
    calls.scheduled.push(controller);
    if (controller.cron === "0 0 * * *") throw new Error("nightly failed");
    if (controller.cron === "*/5 * * * *") {
      // Waits for the host to cancel the fire, then reports what it saw.
      await new Promise((resolve) => controller.signal.addEventListener("abort", resolve));
      throw controller.signal.reason;
    }
  }

  async queue(batch) {
    if (batch.queue === "db-probe") {
      calls.dbProbe = await probeGrantedDatabases(this.env);
      for (const msg of batch.messages) msg.ack();
      return;
    }
    calls.queue += 1;
    const sent = await this.env.NOTIFY.send({ seen: batch.queue }, { delaySeconds: 3 });
    calls.queueSends.push(sent);
    // `env.KV` round-trips through the adapter's kv grant.
    const kv = this.env.KV;
    calls.kvMissing = await kv.get("cursor");
    await kv.put("cursor", "page-7", { expirationTtl: 60, metadata: { page: 7 } });
    calls.kvText = await kv.get("cursor");
    calls.kvJson = await kv.getWithMetadata("cursor", "json").catch((err) => String(err));
    calls.kvBytes = new TextDecoder().decode(await kv.get("cursor", "arrayBuffer"));
    // `env.DB.limits()` on a host without the route is `unsupported`, not
    // `unavailable`: the author can tell "older host" from "try later".
    calls.dbLimits = await this.env.DB.limits().catch((err) => err);
    calls.kvList = await kv.list({ prefix: "cur" });
    await kv.delete("cursor");
    calls.kvAfterDelete = await kv.get("cursor");
    calls.kvTooBig = await kv.put("big", new Uint8Array(1_048_577)).catch((err) => err.code);
    // `env.FILES` round-trips through the adapter's bucket grant.
    const files = this.env.FILES;
    calls.bucketPut = await files.put("logs/a.json", new Blob(["hello bucket"]).stream(), {
      contentType: "application/json",
    });
    calls.bucketHead = await files.head("logs/a.json");
    calls.bucketMissing = await files.head("nope");
    const got = await files.get("logs/a.json", { range: { offset: 6 } });
    calls.bucketGet = { meta: got.meta, text: await new Response(got.body).text() };
    calls.bucketList = await files.list({ prefix: "logs/" });
    calls.bucketEscape = await files.head("../x").catch((err) => err.code);
    calls.bucketConditional = await files
      .put("logs/a.json", new Blob(["x"]).stream(), { ifNoneMatch: true })
      .catch((err) => err.code);
    await files.delete("logs/a.json");
    for (const msg of batch.messages) {
      if (msg.id === "msg-2") msg.retry({ delaySeconds: 7, reason: "again" });
      else msg.ack();
    }
  }
  async event(batch) {
    calls.event += 1;
    for (const msg of batch.messages) {
      if (msg.id === "evt-2") msg.retry({ reason: "again" });
      else msg.ack();
    }
  }
  async job(job) {
    await job.progress(50, "half");
    jobHooks.onProgressed?.();
    if (job.type === "cancel-me") {
      await new Promise((resolve) => job.signal.addEventListener("abort", resolve, { once: true }));
      throw new Error("stopped");
    }
    return { message: `ran ${job.type} for ${this.env.CONFIG.who}`, bytesCopied: 9 };
  }
  async databaseMigrations(binding) {
    return [
      {
        id: `${binding}-001`,
        operations: [
          schemaMigrationOp("CREATE TABLE seen (id TEXT)"),
          dataMigrationOp("INSERT INTO seen VALUES ('x')"),
        ],
      },
    ];
  }
}
const jobHooks = {};

class Storefront extends StorefrontEntrypoint {
  async searchCatalog(params) {
    calls.storefront.push(["searchCatalog", params.query]);
    return [
      {
        productId: "p1",
        title: `hit for ${params.query}`,
        credits: [{ name: "A", role: "author" }],
      },
      { productId: "p2", title: "second" },
    ];
  }
  async purchaseHint(params) {
    if (params.lookup === "title") {
      // A title search answers with every priced listing it matched.
      return {
        hint: { productId: "narrated", title: "Known" },
        records: [
          {
            record: { productId: "narrated", title: "Known", expressionKind: "narration" },
            hint: { productId: "narrated", priceLabel: "$10" },
          },
          {
            record: { productId: "cast", title: "Known", expressionKind: "dramatisation" },
            hint: { productId: "cast", priceLabel: "$20" },
          },
        ],
      };
    }
    return params.productId === "known" ? { productId: "known", title: "Known" } : null;
  }
  async catalogDetail(params) {
    return params.productId === "known" ? { productId: "known", title: "Known" } : null;
  }
  async revokeAccount(params) {
    calls.storefront.push([
      "revokeAccount",
      params.accountId,
      Array.from(params.credentials ?? []),
    ]);
    if (params.accountId === "bad") throw new Error("store refused sign-out");
  }
  async loginRequest(params) {
    calls.storefront.push(["loginRequest", params.sessionId, params.method, params.target]);
    return {
      status: 302,
      headers: [{ name: "location", value: `${params.target}next` }],
      body: new TextEncoder().encode(""),
      finished: params.method === "POST",
    };
  }
  async refreshCredentials(params) {
    calls.storefront.push(["refreshCredentials", params.accountId, params.refreshWithinMs]);
    return {
      refreshedCredentials: new TextEncoder().encode("fresh"),
      validUntilUnixMs: 1_700_000_000_000,
    };
  }
  async listFeeds() {
    calls.storefront.push(["listFeeds"]);
    if (calls.feedsMissing) {
      return {};
    }
    return {
      feeds: [
        {
          feedId: "fiction",
          title: "Fiction",
          kind: "bestseller",
          regions: ["us"],
          languages: ["en"],
          refreshEveryHours: 168,
          attribution: { label: "Data from Example Lists", url: "https://lists.example/f" },
          mediaKinds: ["print"],
        },
      ],
    };
  }
  async listEpisodes(params) {
    calls.storefront.push(["listEpisodes", params.showId, params.address, params.limit]);
    if (params.token === "same") return { unchanged: true, token: "same" };
    if (params.token === "missing") return {};
    return {
      show: { productId: "show", title: "The Example Hour", workKind: "podcast" },
      episodes: [
        {
          record: { productId: "e7", title: "Seven", parentProductId: "show" },
          kind: "bonus",
          season: 2,
          number: 7,
          durationMs: 61_000,
          url: "https://example.org/7",
        },
      ],
      nextCursor: "200",
      token: "t2",
      nextCheckMs: 3_600_000,
      personal: true,
    };
  }
  async listWantedTitles(params) {
    calls.storefront.push(["listWantedTitles", params.accountId, params.cursor]);
    if (params.cursor === "missing") return {};
    return {
      titles: [
        {
          storeRef: "428191",
          title: "Worth the Wait",
          authors: ["Jess Marlow"],
          identifiers: [{ scheme: "hardcoverBook", value: "428191" }],
          otherIdentifiers: [],
          coverUrl: "https://covers.example.com/1.jpg",
        },
      ],
      nextCursor: "72",
    };
  }
  async readPersonalState(params) {
    calls.storefront.push(["readPersonalState", params.accountId, params.productIds]);
    if (params.productIds.includes("missing")) {
      return {};
    }
    return {
      entries: [
        {
          productId: params.productIds[0],
          positionMs: 61000,
          positionChangedAtUnixMs: 1765000000000,
          runtimeMs: 36000000,
          finished: "unfinished",
          ratingOverall: 4,
          ratingPerformance: 5,
          ratingStory: 0,
          ratingsChangedAtUnixMs: 1765000000000,
          reviewText: "Lovely narration.",
        },
      ],
      nextCursor: "",
      syncToken: "t2",
    };
  }
  async writePersonalState(params) {
    calls.storefront.push([
      "writePersonalState",
      params.accountId,
      params.changes.map((c) => c.entry.productId),
    ]);
    return {
      outcomes: params.changes.map((c) => ({
        productId: c.entry.productId,
        status: c.fields.ratings ? "refused" : "applied",
      })),
    };
  }
  async readFeed(params) {
    calls.storefront.push(["readFeed", params.feedId, params.cursor]);
    if (params.feedId === "missing") {
      return {};
    }
    return {
      listDate: "2026-12-06",
      entries: [
        {
          rank: 1,
          weeksOnList: 4,
          hit: {
            productId: "9780000000001",
            title: "Book One",
            mediaKind: "print",
            identifiers: [{ scheme: "isbn", value: "9780000000001" }],
          },
        },
      ],
      nextCursor: "p2",
    };
  }
  async listSeries(params) {
    calls.storefront.push(["listSeries", params.storeSeriesId, params.page]);
    return {
      found: true,
      profile: { name: params.name, imageUrl: "https://img.example/s.jpg" },
      hits: [
        {
          productId: "B1",
          title: "Book One",
          credits: [{ name: "Ann", role: "author", storeContributorId: "A1" }],
          seriesEntries: [{ name: "Saga", position: "1", storeSeriesId: params.storeSeriesId }],
        },
      ],
      nextPage: 2,
      total: 7,
    };
  }
  async qualityOffers(params) {
    calls.storefront.push(["qualityOffers", params.accountId, params.titleIds]);
    return {
      offers: params.titleIds.map((id) =>
        id === "known"
          ? {
              found: true,
              offer: {
                codec: "aac",
                aacProfile: "xhe",
                bitrateKbps: 137,
                sampleRateHz: 44100,
                channels: 2,
              },
            }
          : { found: false },
      ),
    };
  }
  async diagnose() {
    return [
      `greeting=${this.env.CONFIG.greeting}`,
      `secret=${this.env.SECRETS.token}`,
      `inv=${this.invocation.id}`,
    ];
  }
  async listAccounts() {
    return [{ accountId: "a1", source: "echo", marketplace: "us", displayName: "A" }];
  }
}

class Storage extends StorageEntrypoint {
  async head(key) {
    return key === "present" ? { key, size: 3, contentType: "text/plain" } : null;
  }
  async list(options) {
    calls.list = options;
    return { objects: [{ key: "a/1", size: 3 }], nextCursor: "next" };
  }
  async copy(from, to) {
    return { bytesCopied: from.length + to.length };
  }
  async delete() {}
  async commit(key, commitToken) {
    return { key, bytesWritten: 7, etag: commitToken };
  }
  async abortStage() {
    throw PluginError.fromWire("not_found", "no such stage");
  }
  async move(from, to, options) {
    calls.move = { from, to, options };
    return { atomic: true, alreadyMoved: from === "gone" };
  }
  async moveMany(request) {
    calls.moveMany = request;
    if (request.target.kind === "prefix") {
      return { results: [{ key: "a/1" }], nextCursor: "page2" };
    }
    return {
      results: request.target.value.map((p) =>
        p.from === "taken"
          ? { key: p.from, error: { code: "conflict", message: "exists" } }
          : { key: p.from },
      ),
      atomic: true,
      objectsMoved: 1,
    };
  }
  async deleteIfMatch(key, etag) {
    calls.deleteIfMatch = { key, etag };
  }
  async deleteMany(keys) {
    return keys.map((key) =>
      key === "bad"
        ? { key, error: { code: "not_found", message: "nope" } }
        : key === "blank"
          ? { key, error: { code: "", message: "refused" } }
          : { key },
    );
  }
  async headMany(keys) {
    return keys.map((key) => (key === "present" ? { key, size: 3, versionId: "v1" } : null));
  }
  async translateKeys(keys) {
    return keys.map((key) => key.replaceAll(":", "_"));
  }
  async changes(request) {
    calls.changes = request;
    return {
      changes: [
        { key: "a/1", kind: "upserted", info: { key: "a/1", size: 3, etag: "e1" } },
        { key: "a/2", kind: "removed" },
      ],
      cursor: "c2",
      more: false,
      complete: true,
    };
  }
}

class Session extends AdapterDatabaseSession {
  async capabilities() {
    return {
      sqlContractVersion: 1,
      atomicBatch: true,
      returning: true,
      affectedRows: true,
      schemaMigrations: false,
      // Past one scalar: frames that large travel as a stream.
      maxStreamedResultBytes: 64 * 1024 * 1024,
      maxStreamedResultRows: 250_000,
    };
  }
  async executeStreamed(request) {
    calls.streamed = request;
    switch (request.operationId) {
      case "frames-small":
        return new Uint8Array([1, 2, 3, 4]);
      case "frames-big":
        return new Uint8Array(262_145).fill(7);
      case "frames-lazy":
      case "frames-dropped":
        return () => {
          calls.lazyOpened = request.operationId;
          return (async function* () {
            yield new Uint8Array([9, 8]);
            yield new Uint8Array([7]);
          })();
        };
      default:
        // A look-alike that is not a real Uint8Array.
        return { byteLength: 4, length: 4 };
    }
  }
  async listUserRelations() {
    return ["books", "authors"];
  }
  async dropUserRelations(names) {
    calls.dropped = names;
  }
  async subscribe(channels) {
    calls.subscribed = channels;
    return { id: "sub-1" };
  }
  async awaitNotifications(subscription, waitMs) {
    calls.awaited = { subscription, waitMs };
    return { channels: ["jobs"], resynced: false };
  }
  async beginTransaction(lifetimeMillis, label) {
    calls.begun = { lifetimeMillis, label };
    return { id: "txn-1", replacesInPlace: false };
  }
  async commitTransaction(handle) {
    calls.committed = handle;
    if (handle === "txn-untyped") {
      // A failure with no code (the driver threw a bare Error).
      throw new Error("socket closed");
    }
    if (handle === "txn-driver-code") {
      // A driver's own code is not an ABI answer: the COMMIT may have landed.
      const err = new Error("read ECONNRESET");
      err.code = "ECONNRESET";
      throw err;
    }
    if (handle === "txn-plugin-driver-code") {
      // A PluginError still serializes a driver code it was built from.
      throw PluginError.fromWire("ECONNRESET", "read ECONNRESET");
    }
    if (handle === "txn-empty-wire-code") {
      // Serialization picks `wireCode` before `code`: an empty one is no answer.
      throw Object.assign(new Error("reply lost"), { wireCode: "", code: "unavailable" });
    }
    if (handle === "txn-reply-lost") {
      return;
    }
    if (handle === "txn-skew") {
      const err = new Error("serialization failure");
      err.code = "transaction_aborted";
      throw err;
    }
    const err = new Error("commit sent; reply lost");
    err.code = "outcome_unknown";
    throw err;
  }
}

class DatabaseAdapter extends DatabaseAdapterEntrypoint {
  async openSession() {
    return new Session();
  }
}

class Cli extends CliEntrypoint {
  async describe() {
    return { commands: [{ name: "ping", summary: "Probe", args: [] }] };
  }
}

class Metadata extends MetadataEntrypoint {
  async lookup(params) {
    const isbn = params.identifiers.find((id) => id.scheme === "isbn");
    if (!isbn) return [];
    return [
      {
        title: "Dune",
        mediaKind: "print",
        identifiers: [
          { scheme: "isbn", value: isbn.value },
          { scheme: "openLibraryWork", value: "OL893415W" },
        ],
        credits: [{ name: "Frank Herbert", role: "author" }],
        seriesEntries: [{ name: "Dune", position: "1" }],
      },
    ];
  }
  async search(params) {
    // The wire envelope is not a valid return value.
    if (params.title === "wrapped") return { records: [] };
    return [{ title: `${params.title} by ${params.author ?? "anyone"}` }];
  }
  async chapters(params) {
    if (params.identifiers[0]?.value !== "B002V1OF70") return { found: false, chapters: [] };
    return {
      found: true,
      accurate: true,
      brandIntroMs: 2000,
      chapters: [
        { title: "Book One", startMs: 0, depth: 0 },
        { title: "Chapter 1", startMs: 2000, lengthMs: 60000, depth: 1 },
      ],
    };
  }
  async editions(params) {
    // The wire envelope's groups must be a list.
    if (params.identifiers[0]?.value === "wrapped") return { groups: null };
    return {
      groups: params.identifiers
        .filter((id) => id.value === "9780593135204")
        .map((id) => ({
          identifier: id,
          workIdentifiers: [{ scheme: "openLibraryWork", value: "OL21745884W" }],
          editions: [
            {
              title: "Project Hail Mary",
              mediaKind: "audio",
              identifiers: [{ scheme: "isbn", value: "9781713630296" }],
            },
          ],
          otherIdentifiers: [{ scheme: "isbn", value: "9780593395561" }],
        })),
    };
  }
  async passages(params) {
    // The wire envelope's passages must be a list.
    if (params.identifiers[0]?.value === "wrapped") return { passages: null };
    return {
      passages: [
        {
          kind: "plot",
          language: params.languages[0] ?? "en",
          text: "Ryland Grace wakes alone on a spaceship.",
          sourceUrl: "https://en.wikipedia.org/w/index.php?title=Project_Hail_Mary&oldid=7",
          revision: "7",
          licence: "CC-BY-SA-4.0",
          title: "Project Hail Mary",
        },
      ],
    };
  }
  async person(params) {
    // The wire envelope needs both lists.
    if (params.name === "wrapped") return { biographies: [] };
    return {
      biographies: [
        {
          language: params.languages[0] ?? "en",
          text: `${params.name} writes.`,
          sourceName: "Wikipedia",
          licence: "CC-BY-SA-4.0",
        },
      ],
      pictures: [
        {
          imageUrl: "https://upload.wikimedia.org/a.jpg",
          sourceName: "Wikimedia Commons",
          credit: params.ids[0]?.value,
        },
      ],
    };
  }
}

class MediaDownload extends MediaDownloadEntrypoint {
  async downloadMedia(params, sink) {
    // The wire envelope is not a valid return value.
    if (params.urls[0] === "https://wrapped.example/") return { images: [] };
    // A granted sink cannot carry preconditions, so it refuses them.
    if (params.urls[0] === "https://conditional.example/") {
      const body = new Blob([new Uint8Array(1)]).stream();
      for (const options of [{ ifNoneMatch: true }, { ifMatch: "e1" }]) {
        await assert.rejects(sink.put("0", body, options), (err) => err.code === "unsupported");
      }
      return [{ url: params.urls[0], stored: false, error: "refused" }];
    }
    const images = [];
    for (const [i, url] of params.urls.entries()) {
      if (url.endsWith("/missing.jpg")) {
        images.push({ url, stored: false, error: "HTTP 404" });
        continue;
      }
      const bytes = new TextEncoder().encode(`img:${i}`);
      await sink.put(String(i), new Blob([bytes]).stream(), {
        contentType: "image/jpeg",
        contentLength: bytes.length,
      });
      images.push({ url, stored: true, contentType: "image/jpeg" });
    }
    return images;
  }
}

class MetadataFiles extends MetadataFilesEntrypoint {
  async parse(params) {
    const text = new TextDecoder().decode(params.bytes);
    // Not a record: no `present` list.
    if (text === "bare") return { title: "x" };
    return {
      present: ["title", "credits"],
      title: `${params.dialect}:${params.fileName}:${text}`,
      credits: [{ name: "Ada", role: "narrator" }],
      creditRoles: ["narrator"],
    };
  }
  async render(params) {
    if (params.dialect === "bytes") return new TextEncoder().encode("raw");
    if (params.dialect === "number") return 7;
    return `${params.fields.join(",")}=${params.record.title ?? ""}|${params.existing.length}`;
  }
}

class Provisioning extends ProvisioningEntrypoint {
  async provision(request) {
    calls.provision = {
      kind: request.grant.kind,
      token: request.grant.token,
      inputs: JSON.parse(request.inputsJson),
      bucketBefore: this.env.CONFIG?.greeting,
    };
    if (request.grant.token === "bad") throw new PluginError("forbidden", "token cannot");
    if (request.grant.token === "bare") return { settingsJson: undefined };
    return provisioned({
      settings: { bucket: "books", port: 443, tls: true },
      secrets: { access_key_id: "id-1234" },
      summary: ["Created bucket books"],
    });
  }
  async deprovision(request) {
    calls.deprovision = request.grant.kind;
  }
}

class Ai extends AiEntrypoint {
  async models() {
    if (this.env.CONFIG?.aiBroken) return {};
    return {
      models: [
        {
          modelId: "tiny",
          task: "textEmbeddings",
          revision: "r1",
          dimensions: 2,
          maxTokens: 512,
          languages: ["en"],
        },
        {
          modelId: "ears",
          task: "speechToText",
          revision: "r2",
          languages: ["en"],
          maxAudioMs: 30000,
          wordTimes: true,
        },
      ],
    };
  }
  async run(params) {
    const texts = params.input.textEmbeddings.texts;
    if (params.model === "ears") {
      const { audio, language, hints } = params.input.speechToText;
      const samples = unpackSpeechSamples(audio);
      calls.heard = { samples: [...samples], language, hints };
      if (samples.length === 1) return { output: { speechToText: { revision: "r2" } } };
      return {
        output: {
          speechToText: {
            text: "It was",
            words: [
              { text: "It", startMs: 0, endMs: 80 },
              { text: "was", startMs: 80, endMs: 160 },
            ],
            language: "en",
            revision: "r2",
            confidence: 93,
          },
        },
      };
    }
    if (params.model !== "tiny") throw new PluginError("not_found", "no such model");
    if (texts[0].text === "call") {
      // `env.ACTIVITY` and `env.PATRONS` go through the adapter's grant.
      if (this.env.ACTIVITY) {
        const { ACTIVITY, PATRONS } = this.env;
        const book = { asin: "B0X" };
        calls.activity = {
          parts: Object.keys(ACTIVITY),
          added: await ACTIVITY.wishlist.add({ patronId: "7", book, title: "T" }),
          removed: await ACTIVITY.wishlist.remove({ patronId: "7", book }).catch((e) => e.code),
          followed: await ACTIVITY.follows?.add({ patronId: "7", kind: "series", id: "s" }),
          statuses: await ACTIVITY.progress.listStatuses({ limit: 5 }),
          patrons: await PATRONS.list(),
          link: await PATRONS.linkUrl({ externalId: "9", label: "@riley" }),
          linked: [await PATRONS.linked("known"), await PATRONS.linked("other")],
          unlinked: await PATRONS.unlink("9"),
          redeemed: [
            await PATRONS.redeemCode({
              kind: "patron",
              code: "ABCD-2345",
              externalId: "9",
              label: "@riley",
            }),
            await PATRONS.redeemCode({ kind: "library", codeHash: "h" }),
          ],
        };
      }
      // So do `env.LIBRARY` and `env.DISCOVER`.
      if (this.env.LIBRARY) {
        const { LIBRARY, DISCOVER } = this.env;
        const book = { asin: "B0X" };
        calls.library = {
          parts: [Object.keys(LIBRARY), Object.keys(DISCOVER)],
          walked: await LIBRARY.books.search(),
          book: await LIBRARY.books.get({ book }),
          names: await LIBRARY.books.names({ kind: "series", limit: 5 }),
          downloads: await LIBRARY.downloads.list(),
          failed: await LIBRARY.downloads.list({ state: "failed" }),
          asked: await LIBRARY.downloads.request({ book, forPatron: "7" }),
          prints: await LIBRARY.fingerprints.list(),
          listings: await LIBRARY.listings.list({ limit: 3 }),
          print: await LIBRARY.fingerprints.get({ digest: "ab" }),
          printEnd: await LIBRARY.fingerprints.get({ digest: "ab", offset: 9 }),
          stores: await DISCOVER.search({ query: "wolf" }),
          shelves: await DISCOVER.shelves.list("7"),
          shelf: await DISCOVER.shelves.get({ patronId: "7", shelfId: "new" }),
        };
      }
      // `env.AI` round-trips through the adapter's ai grant.
      calls.aiRun = await this.env.AI.run("@library/text-embeddings", {
        text: "a query",
        role: "query",
      });
      calls.aiRefused = await this.env.AI.run("@nobody/none", { text: ["a"] }).catch(
        (err) => err.code,
      );
      calls.aiUnnamed = await this.env.AI.run("", { text: "a" }).catch((err) => err.code);
      calls.aiNoText = await this.env.AI.run("@embedder/tiny", {}).catch((err) => err.code);
      calls.aiHeard = await this.env.AI.run("@library/speech-to-text", {
        audio: new Int16Array([1, -2, 300]),
        language: "en",
        hints: ["Winston Smith"],
      });
      calls.aiHeardBytes = await this.env.AI.run("@ears/ears", {
        audio: new Uint8Array([1, 0]),
      });
      calls.aiNoAudio = await this.env.AI.run("@ears/ears", { audio: [1, 2] }).catch(
        (err) => err.code,
      );
      calls.aiBadHints = await this.env.AI.run("@ears/ears", {
        audio: new Int16Array(1),
        hints: [7],
      }).catch((err) => err.code);
    }
    if (texts[0].text === "no bytes") return { output: { textEmbeddings: { dimensions: 2 } } };
    return {
      output: {
        textEmbeddings: {
          dimensions: 2,
          vectors: packEmbeddingVectors(
            texts.map((t) => [t.text.length, t.role === "query" ? 1 : 0]),
          ),
          revision: "r1",
          fallbacks: [],
        },
      },
    };
  }
}

class ObservabilityDestination extends ObservabilityDestinationEntrypoint {
  async logs(batch) {
    calls.observabilityLogs = batch;
    const text = new TextDecoder().decode(batch.body);
    if (text === "partial") return observabilityOutcome.partial(2, "too old");
    if (text === "retry") return observabilityOutcome.retry(1500, "busy");
    if (text === "fail") return observabilityOutcome.failed("bad key");
    if (text === "garbage") return { kind: "maybe" };
    return observabilityOutcome.ok();
  }

  async dataPoints(batch) {
    calls.observabilityDataPoints = batch;
    return observabilityOutcome.ok();
  }

  async query(request) {
    calls.observabilityQuery = request;
    if (request.sql === "refuse") throw new PluginError("invalid_params", "only SELECT");
    return {
      columns: ["sql", "max"],
      rows: request.sql === "text" ? "[[1,2]]" : [[request.sql, request.maxRows]],
      truncated: request.maxRows < 2,
      ...(request.sql === "omit" ? { omittedKeys: request.pagedOutKeys } : {}),
    };
  }

  async hotRows(request) {
    calls.observabilityHotRows = request;
    const [table] = request.tables;
    if (table === "files") {
      return { kind: "pagedOutFiles", value: { keys: ["after:0000000000000001-3"] } };
    }
    if (table === "badFiles") return { kind: "pagedOutFiles", value: { keys: [7] } };
    if (table === "noFiles") return { kind: "pagedOutFiles" };
    if (table === "logs") {
      return {
        kind: "rows",
        value: {
          tables: [{ table: "logs", parquet: new Uint8Array([80, 65, 82, 49]) }],
          skipKeys: ["after:0000000000000001-3"],
        },
      };
    }
    if (table === "spans") return { kind: "pagedOut" };
    if (table === "metrics") {
      return {
        kind: "err",
        value: { code: "unavailable", message: "disk write failed", details: "" },
      };
    }
    if (table === "bad") return { kind: "rows", value: { tables: "bad", skipKeys: [] } };
    if (table === "badKeys") return { kind: "rows", value: { tables: [], skipKeys: [7] } };
    if (table === "empty") return { kind: "rows", value: { tables: [], skipKeys: [] } };
    if (table === "noValue") return { kind: "rows" };
    if (table === "primitive") return { kind: "rows", value: 7 };
    return { kind: "maybe" };
  }
}

class Notifier extends NotifierEntrypoint {
  async send(params) {
    const { message, destination } = params;
    if (message.title === "slow down") {
      throw new PluginError("rate_limited", "busy", { retryAfterMs: 5000 });
    }
    if (message.title === "raise") {
      // `env.NOTIFY` round-trips through the adapter's notify grant.
      calls.raised = await this.env.NOTIFY.raise({
        notificationType: "sync_failed",
        fields: { account: "acct", pages: 3 },
        linkPath: "/books/42",
      });
      calls.raiseRefused = await this.env.NOTIFY.raise({
        notificationType: "undeclared",
      }).catch((err) => err.code);
      calls.raiseEmpty = await this.env.NOTIFY.raise({ notificationType: "" }).catch(
        (err) => err.code,
      );
    }
    if (message.title === "report") {
      calls.reported = await this.env.NOTIFY.report([
        { eventId: "ev-1", kind: "bounced", message: "m-1", code: "5.1.1" },
        { eventId: "ev-2", kind: "delivered", message: "m-2", occurredAtMs: 7 },
      ]);
      calls.reportRefused = await this.env.NOTIFY.report([
        { eventId: "ev-3", kind: "complaint", message: "m-1" },
      ]).catch((err) => err.code);
      calls.reportEmpty = await this.env.NOTIFY.report([]).catch((err) => err.code);
    }
    if (message.title === "split") {
      return {
        messageId: "<m-1@example.com>",
        state: "accepted",
        recipients: [
          { recipient: "k1", label: "a***@example.com", state: "accepted" },
          { recipient: "k2", label: "b***@example.com", state: "rejected", code: "550" },
        ],
      };
    }
    if (message.title === "lost") return { state: "ambiguous" };
    if (message.title === "silent") return undefined;
    return {
      providerId: `${destination.kind}:${destination.destinationId}:${message.text}`,
      ...(message.title === "placed" ? { place: "chat:room:1" } : {}),
    };
  }
  async validateDestination(params) {
    const address = JSON.parse(params.addressJson);
    if (address.email === "bad") return { label: "no address" };
    if (!address.email) throw new PluginError("invalid_params", "email is required");
    return {
      addressJson: JSON.stringify({ email: address.email.toLowerCase() }),
      label: "a***@example.com",
    };
  }
}

// --- Granted database errors across the adapter → author RPC boundary -----

// The canonical `limit_exceeded` the fake channel answers with `413`.
const requestLimit = { limit: "maxRequestBytes", cap: 100, used: 200 };

// A session that streams, so reads try `/db/execute-streamed` first.
const streamingCaps = {
  sqlContractVersion: 1,
  atomicBatch: true,
  returning: true,
  affectedRows: true,
  schemaMigrations: true,
  cancellation: true,
  timing: true,
  maxBinds: 999,
  maxStatements: 100,
  maxResultRows: 10000,
  maxPayloadBytes: 1 << 20,
  maxResultBytes: 1 << 20,
  maxCellBytes: 1 << 20,
  maxRequestBytes: 1 << 20,
  maxAtomicResultBytes: 1 << 20,
  maxStreamedResultBytes: 64 << 20,
  maxStreamedResultRows: 250_000,
  pluginDatabases: true,
  maxFunctionArgs: 127,
  maxSchemaColumns: 2000,
  maxPatternBytes: 50000,
  maxLoweredStatementBytes: 0,
  consistentBackupRead: true,
};

/**
 * Runs the author's database reads against the channel answers the fake is
 * set to, collecting each outcome. `DB` has no `/db/limits` route (reads go
 * inline); `SDB` streams.
 *
 * @param env - The author's invocation env.
 * @returns Each read's `{ value }` or `{ err }`, by probe name.
 */
async function probeGrantedDatabases(env) {
  const out = {};
  const settle = (promise) =>
    promise.then(
      (value) => ({ value }),
      (err) => ({ err }),
    );
  granted.db = { execute: 413 };
  out.inline413 = await settle(env.DB.prepare("INSERT INTO t VALUES (1)").run());
  granted.db = { execute: 503 };
  out.inline503 = await settle(env.DB.prepare("SELECT 1").all());
  granted.db = { execute: "ok", streamed: 404 };
  out.streamed404 = await settle(env.SDB.prepare("SELECT 1").all());
  out.iterate404 = await settle(
    (async () => {
      const rows = [];
      for await (const row of env.SDB.prepare("SELECT 1").iterate()) rows.push(row);
      return rows;
    })(),
  );
  granted.db = { execute: "ok", streamed: 413 };
  out.streamed413 = await settle(env.SDB.prepare("SELECT 1").all());
  granted.db = { execute: "ok", streamed: "throw" };
  out.streamedThrow = await settle(env.SDB.prepare("SELECT 1").all());
  granted.db = undefined;
  return out;
}

/**
 * Stands in for Workers RPC between the adapter and the author isolate: an
 * error thrown by a stub method arrives as a plain `Error` carrying only its
 * message, as workerd delivers it, so a `PluginError` loses its code and
 * `details` unless the transport reports it inside the reply.
 *
 * @param target - The transport the adapter handed out.
 * @returns The transport as the author isolate sees it.
 */
function rpcStub(target) {
  return new Proxy(target, {
    get(obj, prop) {
      const value = Reflect.get(obj, prop, obj);
      if (typeof value !== "function") return value;
      const method = async (...args) => {
        try {
          return await value.apply(obj, args);
        } catch (err) {
          throw new Error(err instanceof Error ? err.message : String(err));
        }
      };
      // A detached stub property is itself a stub: `m.call(...)` asks the
      // remote for a method named `call`, as workerd does.
      return new Proxy(method, {
        get(fn, key) {
          if (key === "call" || key === "apply" || key === "bind") {
            return () => {
              throw new Error(`The RPC receiver does not implement the method "${key}".`);
            };
          }
          return Reflect.get(fn, key);
        },
      });
    },
  });
}

/**
 * The author entrypoint as the adapter reaches it: transports cross RPC.
 *
 * @param author - The author entrypoint instance.
 * @returns The entrypoint whose `bookclerk*` methods see RPC transports.
 */
function acrossRpc(author) {
  const crossing = (arg) =>
    arg && typeof arg === "object" && Array.isArray(arg.databases)
      ? {
          ...arg,
          databases: arg.databases.map((entry) =>
            entry.transport ? { ...entry, transport: rpcStub(entry.transport) } : entry,
          ),
        }
      : arg;
  // Like workerd below enhanced error serialization: a thrown error arrives
  // as a plain `Error` with only its message, so typed failures must travel
  // through `bookclerkSettle` as values.
  const hop = async (value, obj, args) => {
    try {
      return await value.apply(obj, args);
    } catch (err) {
      throw new Error(err instanceof Error ? err.message : String(err));
    }
  };
  return new Proxy(author, {
    get(obj, prop) {
      const value = Reflect.get(obj, prop, obj);
      if (
        typeof value !== "function" ||
        typeof prop !== "string" ||
        !prop.startsWith("bookclerk")
      ) {
        return value;
      }
      if (prop === "bookclerkSettle") {
        return async (method, list) => {
          const reply = await hop(value, obj, [
            method,
            Array.isArray(list) ? list.map(crossing) : list,
          ]);
          // The commit ran, then the hop back to the adapter dropped.
          if (Array.isArray(list) && list.includes("txn-reply-lost")) {
            throw new Error("Network connection lost.");
          }
          return reply;
        };
      }
      return (...args) => hop(value, obj, args.map(crossing));
    },
  });
}

// --- Granted channel fake -------------------------------------------------

const granted = {
  requests: [],
  cancelState: { polls: 0, release: null, mode: "hold" },
  async fetch(url, init = {}) {
    const u = new URL(url);
    this.requests.push({
      path: u.pathname,
      method: init.method ?? "GET",
      headers: init.headers ?? {},
      body: init.body,
    });
    if (u.pathname === "/progress") return new Response(null, { status: 200 });
    if (u.pathname.startsWith("/library/") || u.pathname.startsWith("/discover/")) {
      (this.library ??= []).push({
        path: u.pathname,
        auth: init.headers?.Authorization,
        body: JSON.parse(init.body),
      });
      const books = { books: [{ title: u.pathname }] };
      return Response.json(
        {
          "/library/search": books,
          "/library/get": { workId: "w1" },
          "/library/names": { names: [] },
          "/library/downloads": { downloads: [] },
          "/library/request": { outcome: "queued" },
          "/library/fingerprints": { copies: [{ editionId: "e1" }] },
          "/library/listings": { listings: [{ editionId: "e1" }] },
          // Bytes travel as base64, and no bytes may be left out.
          "/library/fingerprint":
            JSON.parse(init.body).offset === 0 ? { bytes: "AQD/", size: 9 } : { size: 9 },
          "/discover/search": books,
          "/discover/shelves": { shelves: [{ shelfId: "new", title: "New", books: 3 }] },
          "/discover/shelf": books,
        }[u.pathname],
      );
    }
    if (u.pathname.startsWith("/activity/") || u.pathname.startsWith("/patrons/")) {
      const body = JSON.parse(init.body);
      (this.activity ??= []).push({
        path: u.pathname,
        auth: init.headers?.Authorization,
        body,
      });
      if (body.change?.kind === "removeWish") {
        return Response.json(
          { error: { code: "forbidden", message: "not approved" } },
          { status: 403 },
        );
      }
      return Response.json(
        {
          "/activity/list": {
            entries: [{ kind: "readingStatus", value: { workId: "w1", status: "reading" } }],
          },
          "/activity/change": { outcome: "saved" },
          "/patrons/list": { patrons: [{ patronId: "7", name: "Riley" }] },
          "/patrons/link": { url: "https://l/#t", expiresAtUnixMs: 1 },
          "/patrons/linked": { patronId: body.externalId === "known" ? "7" : null },
          "/patrons/unlink": {},
          "/patrons/redeem": { patronId: body.kind === "patron" ? "7" : null },
        }[u.pathname],
      );
    }
    if (u.pathname === "/ai/run") {
      const body = JSON.parse(init.body);
      (this.aiRuns ??= []).push({ auth: init.headers?.Authorization, body });
      if (body.model === "@nobody/none") {
        return Response.json(
          { error: { code: "not_found", message: "no deployed plugin serves it" } },
          { status: 404 },
        );
      }
      if (body.input.speechToText) {
        const bare = body.model === "@ears/ears";
        return Response.json({
          model: "@ears/ears",
          output: {
            speechToText: bare
              ? { text: "", words: [], revision: "r2" }
              : {
                  text: "It was",
                  words: [{ text: "It", startMs: 0, endMs: 80 }, {}],
                  language: "en",
                  revision: "r2",
                  confidence: 93,
                },
          },
        });
      }
      const vectors = Buffer.from(packEmbeddingVectors([[0.5, -1]])).toString("base64");
      return Response.json({
        model: "@embedder/tiny",
        output: { textEmbeddings: { dimensions: 2, vectors, revision: "r1", fallbacks: [0] } },
      });
    }
    if (u.pathname === "/notify/raise") {
      const body = JSON.parse(init.body);
      (this.raises ??= []).push({ auth: init.headers?.Authorization, body });
      if (body.notificationType === "undeclared") {
        return Response.json(
          { error: { code: "invalid_params", message: "type not declared" } },
          { status: 400 },
        );
      }
      return Response.json({ notificationId: "ntf-1" });
    }
    if (u.pathname === "/notify/report") {
      const body = JSON.parse(init.body);
      (this.reports ??= []).push({ auth: init.headers?.Authorization, body });
      if (body.reports[0].kind === "complaint") {
        return Response.json(
          { error: { code: "forbidden", message: "kind not declared" } },
          { status: 403 },
        );
      }
      return Response.json({ recorded: 1, ignored: 0, unmatched: ["ev-2"] });
    }
    if (u.pathname === "/put") {
      const bytes = new Uint8Array(await new Response(init.body).arrayBuffer());
      this.puts = [...(this.puts ?? []), { key: u.searchParams.get("key"), bytes }];
      return Response.json({ key: u.searchParams.get("key"), bytesWritten: bytes.length });
    }
    if (u.pathname.startsWith("/sockets/")) {
      const body = JSON.parse(init.body);
      (this.sockets ??= []).push({ path: u.pathname, auth: init.headers?.Authorization, body });
      switch (u.pathname) {
        case "/sockets/connect":
          return Response.json({
            socket: "g1_s2",
            url: body.url,
            protocol: body.protocols[0],
            attachment: body.attachment,
          });
        case "/sockets/list":
          if (this.socketsGone) {
            return Response.json(
              { error: { code: "unavailable", message: "broker restarting" } },
              { status: 503 },
            );
          }
          this.socketsGone = true;
          return Response.json({ sockets: [{ socket: "g1_s1", url: "wss://a/", attachment: "" }] });
        default:
          return Response.json({});
      }
    }
    if (u.pathname.startsWith("/bucket/")) {
      const store = (this.bucket ??= new Map());
      const key = u.searchParams.get("key");
      switch (u.pathname) {
        case "/bucket/put": {
          const text = await new Response(init.body).text();
          store.set(key, { text, contentType: init.headers["content-type"] });
          return Response.json({ key, bytesWritten: text.length, etag: '"e1"' });
        }
        case "/bucket/get": {
          const row = store.get(key);
          const offset = Number(u.searchParams.get("offset") ?? 0);
          return new Response(row.text.slice(offset), {
            headers: {
              "x-bookclerk-size": String(row.text.length),
              "x-bookclerk-content-type": row.contentType,
              "x-bookclerk-etag": '"e1"',
            },
          });
        }
      }
      const body = JSON.parse(init.body);
      if (body.key?.startsWith("..")) {
        return Response.json(
          { error: { code: "invalid_params", message: "bucket key segment `..`" } },
          { status: 400 },
        );
      }
      switch (u.pathname) {
        case "/bucket/head": {
          const row = store.get(body.key);
          return Response.json({ object: row ? { key: body.key, size: row.text.length } : null });
        }
        case "/bucket/list":
          return Response.json({
            objects: [...store.keys()]
              .filter((k) => k.startsWith(body.prefix))
              .map((k) => ({ key: k, size: store.get(k).text.length })),
          });
        case "/bucket/delete":
          store.delete(body.key);
          return Response.json({});
        default:
          return Response.json({});
      }
    }
    if (u.pathname.startsWith("/kv/")) {
      const body = JSON.parse(init.body);
      const store = (this.kv ??= new Map());
      switch (u.pathname) {
        case "/kv/get": {
          const row = store.get(body.key);
          return Response.json(
            row
              ? { found: true, value: row.value, metadata: row.metadata, expirationUnixMs: 0 }
              : { found: false },
          );
        }
        case "/kv/put":
          store.set(body.key, {
            value: body.value,
            metadata: body.options.metadata,
            options: body.options,
          });
          return Response.json({ expirationUnixMs: 0 });
        case "/kv/delete":
          return Response.json({ existed: store.delete(body.key) });
        case "/kv/list":
          return Response.json({
            keys: [...store.keys()]
              .filter((k) => k.startsWith(body.options.prefix))
              .map((key) => ({ key, metadata: store.get(key).metadata, expirationUnixMs: 61_000 })),
            listComplete: true,
            cursor: "",
          });
        default:
          return new Response("nope", { status: 404 });
      }
    }
    if (u.pathname === "/db/limits") {
      if (init.headers?.Authorization === "Bearer stok") {
        return new Response(encodeDbCapabilitiesReply({ ok: streamingCaps }), { status: 200 });
      }
      return new Response("not found", { status: 404 });
    }
    if (u.pathname === "/db/execute") {
      const mode = this.db?.execute;
      if (mode === 413) return new Response(limitExceededMessage(requestLimit), { status: 413 });
      if (mode === "ok") {
        const request = decodeExecuteRequest(new Uint8Array(init.body));
        const reply = {
          operationId: request.operationId,
          statements: request.statements.map(() => ({ rows: [], columns: [], rowsAffected: 0 })),
          timing: { attemptElapsedUs: 0, dbExecutionUs: 0, dbTimingSource: "" },
        };
        return new Response(encodeExecuteResultReply({ ok: reply }), { status: 200 });
      }
      return new Response("database adapter is restarting", { status: 503 });
    }
    if (u.pathname === "/db/execute-streamed") {
      const mode = this.db?.streamed;
      if (mode === "throw") throw new TypeError("granted channel reset");
      if (mode === 413) return new Response(limitExceededMessage(requestLimit), { status: 413 });
      return new Response("not found", { status: 404 });
    }
    if (u.pathname === "/queues/send") {
      const sent = JSON.parse(init.body);
      return Response.json(
        { messageIds: sent.messages.map((_, i) => `q-${i + 1}`) },
        { status: 200 },
      );
    }
    if (u.pathname === "/cancel") {
      this.cancelState.polls += 1;
      if (init.signal?.aborted) throw new Error("aborted");
      if (this.cancelState.mode === "hold") {
        // First poll lapses (204 → re-arm); the second waits for the test to fire cancellation.
        if (this.cancelState.polls === 1) {
          await new Promise((r) => setTimeout(r, 0));
          return new Response(null, { status: 204 });
        }
        await new Promise((resolve) => (this.cancelState.release = resolve));
        return Response.json({ cancelled: true }, { status: 200 });
      }
      // `idle` mode: keep answering 204 until the adapter aborts the poll.
      await new Promise((resolve, reject) => {
        const t = setTimeout(resolve, 1);
        init.signal?.addEventListener("abort", () => {
          clearTimeout(t);
          reject(new Error("aborted"));
        });
      });
      return new Response(null, { status: 204 });
    }
    return new Response("nope", { status: 404 });
  },
};

const Adapter = wrapPluginFromBinding();
const env = {
  PLUGIN: acrossRpc(new Plugin({}, {})),
  PLUGIN_STOREFRONT: acrossRpc(new Storefront({}, {})),
  PLUGIN_STORAGE: acrossRpc(new Storage({}, {})),
  PLUGIN_DATABASE_ADAPTER: acrossRpc(new DatabaseAdapter({}, {})),
  PLUGIN_CLI: acrossRpc(new Cli({}, {})),
  PLUGIN_METADATA: acrossRpc(new Metadata({}, {})),
  PLUGIN_MEDIA_DOWNLOAD: acrossRpc(new MediaDownload({}, {})),
  PLUGIN_METADATA_FILES: acrossRpc(new MetadataFiles({}, {})),
  PLUGIN_NOTIFIER: acrossRpc(new Notifier({}, {})),
  PLUGIN_OBSERVABILITY_DESTINATION: acrossRpc(new ObservabilityDestination({}, {})),
  PLUGIN_AI: acrossRpc(new Ai({}, {})),
  PLUGIN_PROVISIONING: acrossRpc(new Provisioning({}, {})),
  GRANTED: granted,
  BRIDGE_TOKEN: "t",
};
const adapter = new Adapter({}, env);

const contextJson = JSON.stringify(
  toBridgeJson({
    invocation: { id: "inv-1", accountId: "acct" },
    config: jsonPayload({ greeting: "hi", who: "acct" }),
    secrets: jsonPayload({ token: "s3cr3t" }),
    queues: { NOTIFY: "qtok" },
    kv: { KV: "ktok" },
    buckets: { FILES: "btok" },
    databases: { DB: "dtok" },
    sockets: { SOCKETS: "socktok" },
  }),
);

async function invoke(
  iface,
  method,
  paramsCodec,
  params,
  { caps = null, target = null, ctx = contextJson } = {},
) {
  const body = W.encodeMessage(paramsCodec, params ?? {}, caps ? capTableFor(caps) : undefined);
  return adapter.invoke(iface, method, ctx, caps ? JSON.stringify(caps) : null, target, body);
}

function capTableFor(descriptors) {
  let next = 0;
  return {
    exportCap() {
      const index = next++;
      assert.ok(index < descriptors.length, "test exported more caps than descriptors");
      return index;
    },
    importCap() {
      throw new Error("request encode never imports");
    },
  };
}

function decodeReply(reply, resultsCodec, caps) {
  assert.ok(reply.body instanceof Uint8Array, `reply carries bytes: ${JSON.stringify(reply)}`);
  assert.ok(Array.isArray(reply.caps));
  const table = {
    exportCap() {
      throw new Error("reply decode never exports");
    },
    importCap(index) {
      return index === null ? null : (caps ?? reply.caps)[index];
    },
  };
  return W.decodeMessage(resultsCodec, reply.body, table).result;
}

// --- ContentSource --------------------------------------------------------

{
  const reply = await invoke(
    "ContentSource",
    "searchCatalog",
    W.ContentSourceSearchCatalogParamsCodec,
    {
      params: { query: "dune", region: "us", limit: 5, page: 1 },
    },
  );
  assert.deepEqual(reply.caps, []);
  const result = decodeReply(reply, W.ContentSourceSearchCatalogResultsCodec);
  assert.equal(result.kind, "ok");
  assert.equal(result.value.hits.length, 2);
  assert.equal(result.value.hits[0].productId, "p1");
  assert.equal(result.value.hits[0].title, "hit for dune");
  assert.equal(result.value.hits[0].credits[0].name, "A");
  assert.deepEqual(calls.storefront, [["searchCatalog", "dune"]]);
}

{
  const missing = decodeReply(
    await invoke("ContentSource", "purchaseHint", W.ContentSourcePurchaseHintParamsCodec, {
      params: { productId: "unknown" },
    }),
    W.ContentSourcePurchaseHintResultsCodec,
  );
  assert.equal(missing.kind, "ok");
  assert.equal(missing.value.found, false);
  assert.equal(missing.value.hint.productId, "", "null hint encodes as the default struct");
  const found = decodeReply(
    await invoke("ContentSource", "purchaseHint", W.ContentSourcePurchaseHintParamsCodec, {
      params: { productId: "known" },
    }),
    W.ContentSourcePurchaseHintResultsCodec,
  );
  assert.equal(found.value.found, true);
  assert.equal(found.value.hint.productId, "known");
  assert.deepEqual(found.value.records, [], "a bare hint carries no records");
  const searched = decodeReply(
    await invoke("ContentSource", "purchaseHint", W.ContentSourcePurchaseHintParamsCodec, {
      params: { title: "Known", lookup: "title" },
    }),
    W.ContentSourcePurchaseHintResultsCodec,
  );
  assert.equal(searched.value.found, true);
  assert.equal(searched.value.hint.productId, "narrated");
  assert.deepEqual(
    searched.value.records.map((priced) => [
      priced.record.productId,
      priced.record.expressionKind,
      priced.hint.priceLabel,
    ]),
    [
      ["narrated", "narration", "$10"],
      ["cast", "dramatisation", "$20"],
    ],
  );
  const batch = decodeReply(
    await invoke("ContentSource", "purchaseHints", W.ContentSourcePurchaseHintsParamsCodec, {
      params: {
        queries: [{ productId: "known" }, { title: "Known", lookup: "title" }, { productId: "x" }],
      },
    }),
    W.ContentSourcePurchaseHintsResultsCodec,
  );
  assert.deepEqual(
    batch.value.results.map((result) => [result.found, result.records.length]),
    [
      [true, 0],
      [true, 2],
      [false, 0],
    ],
  );
  const detail = decodeReply(
    await invoke("ContentSource", "catalogDetail", W.ContentSourceCatalogDetailParamsCodec, {
      params: { productId: "known" },
    }),
    W.ContentSourceCatalogDetailResultsCodec,
  );
  assert.equal(detail.value.found, true);
  assert.equal(detail.value.hit.title, "Known");
}

{
  const revoked = decodeReply(
    await invoke("ContentSource", "revokeAccount", W.ContentSourceRevokeAccountParamsCodec, {
      params: { accountId: "a1", credentials: new Uint8Array([1, 2, 3]) },
    }),
    W.ContentSourceRevokeAccountResultsCodec,
  );
  assert.equal(revoked.kind, "ok");
  assert.deepEqual(calls.storefront.at(-1), ["revokeAccount", "a1", [1, 2, 3]]);
  const refused = decodeReply(
    await invoke("ContentSource", "revokeAccount", W.ContentSourceRevokeAccountParamsCodec, {
      params: { accountId: "bad" },
    }),
    W.ContentSourceRevokeAccountResultsCodec,
  );
  assert.equal(refused.kind, "err");
}

{
  const page = decodeReply(
    await invoke("ContentSource", "listSeries", W.ContentSourceListSeriesParamsCodec, {
      params: { storeSeriesId: "S1", name: "Saga", region: "us", page: 1, limit: 20 },
    }),
    W.ContentSourceListSeriesResultsCodec,
  );
  assert.equal(page.kind, "ok");
  assert.deepEqual(calls.storefront.at(-1), ["listSeries", "S1", 1]);
  assert.equal(page.value.found, true);
  assert.equal(page.value.profile.name, "Saga");
  assert.equal(page.value.nextPage, 2);
  assert.equal(page.value.hits[0].credits[0].storeContributorId, "A1");
  assert.equal(page.value.hits[0].seriesEntries[0].storeSeriesId, "S1");
  const unsupported = decodeReply(
    await invoke("ContentSource", "listContributor", W.ContentSourceListContributorParamsCodec, {
      params: { storeContributorId: "A1", region: "us", page: 1, limit: 20 },
    }),
    W.ContentSourceListContributorResultsCodec,
  );
  assert.equal(unsupported.kind, "err");
  assert.equal(unsupported.value.code, "unsupported");
}

{
  const feeds = decodeReply(
    await invoke("ContentSource", "listFeeds", W.ContentSourceListFeedsParamsCodec, {}),
    W.ContentSourceListFeedsResultsCodec,
  );
  assert.equal(feeds.kind, "ok");
  assert.deepEqual(calls.storefront.at(-1), ["listFeeds"]);
  assert.equal(feeds.value.feeds[0].feedId, "fiction");
  assert.equal(feeds.value.feeds[0].kind, "bestseller");
  assert.equal(feeds.value.feeds[0].refreshEveryHours, 168);
  assert.deepEqual(feeds.value.feeds[0].mediaKinds, ["print"]);
  const page = decodeReply(
    await invoke("ContentSource", "readFeed", W.ContentSourceReadFeedParamsCodec, {
      params: { feedId: "fiction", region: "us", cursor: "", limit: 15 },
    }),
    W.ContentSourceReadFeedResultsCodec,
  );
  assert.equal(page.kind, "ok");
  assert.deepEqual(calls.storefront.at(-1), ["readFeed", "fiction", ""]);
  assert.equal(page.value.listDate, "2026-12-06");
  assert.equal(page.value.nextCursor, "p2");
  assert.equal(page.value.entries[0].rank, 1);
  assert.equal(page.value.entries[0].weeksOnList, 4);
  assert.equal(page.value.entries[0].hit.identifiers[0].value, "9780000000001");

  // A page without an entries list is refused, not read as an empty last
  // page; a list without feeds is refused too.
  const noEntries = decodeReply(
    await invoke("ContentSource", "readFeed", W.ContentSourceReadFeedParamsCodec, {
      params: { feedId: "missing", region: "us", cursor: "", limit: 0 },
    }),
    W.ContentSourceReadFeedResultsCodec,
  );
  assert.equal(noEntries.kind, "err");
  assert.equal(noEntries.value.code, "internal");
  calls.feedsMissing = true;
  const noFeeds = decodeReply(
    await invoke("ContentSource", "listFeeds", W.ContentSourceListFeedsParamsCodec, {}),
    W.ContentSourceListFeedsResultsCodec,
  );
  calls.feedsMissing = false;
  assert.equal(noFeeds.kind, "err");
  assert.equal(noFeeds.value.code, "internal");
}

{
  // Wanted titles pass through; a page without its list is refused rather
  // than read as an empty shelf.
  const page = async (cursor) =>
    decodeReply(
      await invoke(
        "ContentSource",
        "listWantedTitles",
        W.ContentSourceListWantedTitlesParamsCodec,
        { params: { accountId: "a1", cursor } },
      ),
      W.ContentSourceListWantedTitlesResultsCodec,
    );
  const wanted = await page("70");
  assert.equal(wanted.kind, "ok");
  assert.deepEqual(calls.storefront.at(-1), ["listWantedTitles", "a1", "70"]);
  assert.equal(wanted.value.nextCursor, "72");
  assert.equal(wanted.value.titles[0].title, "Worth the Wait");
  assert.deepEqual(wanted.value.titles[0].authors, ["Jess Marlow"]);
  assert.equal(wanted.value.titles[0].identifiers[0].scheme, "hardcoverBook");
  const missing = await page("missing");
  assert.equal(missing.kind, "err");
  assert.equal(missing.value.code, "internal");
}

{
  // Episodes: a page, an unchanged show, and a reply without its list.
  const page = async (token) =>
    decodeReply(
      await invoke("ContentSource", "listEpisodes", W.ContentSourceListEpisodesParamsCodec, {
        params: { showId: "show", address: "https://example.org/feed", token, limit: 200 },
      }),
      W.ContentSourceListEpisodesResultsCodec,
    );
  const changed = await page("t1");
  assert.equal(changed.kind, "ok");
  assert.deepEqual(calls.storefront.at(-1), [
    "listEpisodes",
    "show",
    "https://example.org/feed",
    200,
  ]);
  assert.equal(changed.value.show.title, "The Example Hour");
  assert.equal(changed.value.episodes[0].record.parentProductId, "show");
  assert.equal(changed.value.episodes[0].kind, "bonus");
  assert.equal(changed.value.episodes[0].number, 7);
  assert.equal(changed.value.nextCursor, "200");
  assert.equal(changed.value.personal, true);
  const same = await page("same");
  assert.equal(same.kind, "ok");
  assert.equal(same.value.unchanged, true);
  assert.deepEqual(same.value.episodes, []);
  const missing = await page("missing");
  assert.equal(missing.kind, "err");
  assert.equal(missing.value.code, "internal");
}

{
  // Personal state: entries and outcomes pass through; a reply without its
  // list is refused rather than read as "nothing".
  const read = decodeReply(
    await invoke(
      "ContentSource",
      "readPersonalState",
      W.ContentSourceReadPersonalStateParamsCodec,
      {
        params: {
          accountId: "a1",
          productIds: ["B001"],
          syncToken: "t1",
          cursor: "",
          fields: { position: true, finished: true, ratings: true, review: true },
        },
      },
    ),
    W.ContentSourceReadPersonalStateResultsCodec,
  );
  assert.equal(read.kind, "ok");
  assert.deepEqual(calls.storefront.at(-1), ["readPersonalState", "a1", ["B001"]]);
  assert.equal(read.value.entries[0].productId, "B001");
  assert.equal(read.value.entries[0].positionMs, 61000);
  assert.equal(read.value.entries[0].finished, "unfinished");
  assert.equal(read.value.entries[0].ratingOverall, 4);
  assert.equal(read.value.entries[0].reviewText, "Lovely narration.");
  assert.equal(read.value.syncToken, "t2");
  const readMissing = decodeReply(
    await invoke(
      "ContentSource",
      "readPersonalState",
      W.ContentSourceReadPersonalStateParamsCodec,
      { params: { accountId: "a1", productIds: ["missing"] } },
    ),
    W.ContentSourceReadPersonalStateResultsCodec,
  );
  assert.equal(readMissing.kind, "err");
  assert.equal(readMissing.value.code, "internal");
  const wrote = decodeReply(
    await invoke(
      "ContentSource",
      "writePersonalState",
      W.ContentSourceWritePersonalStateParamsCodec,
      {
        params: {
          accountId: "a1",
          changes: [
            { fields: { position: true }, entry: { productId: "B001", positionMs: 1000 } },
            { fields: { ratings: true }, entry: { productId: "B002", ratingOverall: 0 } },
          ],
        },
      },
    ),
    W.ContentSourceWritePersonalStateResultsCodec,
  );
  assert.equal(wrote.kind, "ok");
  assert.deepEqual(calls.storefront.at(-1), ["writePersonalState", "a1", ["B001", "B002"]]);
  assert.equal(wrote.value.outcomes[0].status, "applied");
  assert.equal(wrote.value.outcomes[1].status, "refused");
}

{
  const offers = decodeReply(
    await invoke("ContentSource", "qualityOffers", W.ContentSourceQualityOffersParamsCodec, {
      params: { accountId: "a1", titleIds: ["known", "other"] },
    }),
    W.ContentSourceQualityOffersResultsCodec,
  );
  assert.equal(offers.kind, "ok");
  assert.deepEqual(calls.storefront.at(-1), ["qualityOffers", "a1", ["known", "other"]]);
  assert.equal(offers.value.offers.length, 2);
  assert.equal(offers.value.offers[0].found, true);
  assert.equal(offers.value.offers[0].offer.codec, "aac");
  assert.equal(offers.value.offers[0].offer.aacProfile, "xhe");
  assert.equal(offers.value.offers[0].offer.bitrateKbps, 137);
  assert.equal(offers.value.offers[1].found, false);
}

{
  const answered = decodeReply(
    await invoke("ContentSource", "loginRequest", W.ContentSourceLoginRequestParamsCodec, {
      params: {
        sessionId: "s1",
        method: "GET",
        target: "/api/portal/sign-in/t/",
        headers: [{ name: "accept", value: "text/html" }],
        body: new Uint8Array(0),
      },
    }),
    W.ContentSourceLoginRequestResultsCodec,
  );
  assert.equal(answered.kind, "ok");
  assert.deepEqual(calls.storefront.at(-1), [
    "loginRequest",
    "s1",
    "GET",
    "/api/portal/sign-in/t/",
  ]);
  assert.equal(answered.value.status, 302);
  assert.deepEqual(answered.value.headers, [
    { name: "location", value: "/api/portal/sign-in/t/next" },
  ]);
  assert.equal(answered.value.finished, false);
  const last = decodeReply(
    await invoke("ContentSource", "loginRequest", W.ContentSourceLoginRequestParamsCodec, {
      params: {
        sessionId: "s1",
        method: "POST",
        target: "/api/portal/sign-in/t/done",
        headers: [],
        body: new Uint8Array(0),
      },
    }),
    W.ContentSourceLoginRequestResultsCodec,
  );
  assert.equal(last.kind, "ok");
  assert.equal(last.value.finished, true);
}

{
  const refreshed = decodeReply(
    await invoke(
      "ContentSource",
      "refreshCredentials",
      W.ContentSourceRefreshCredentialsParamsCodec,
      {
        params: { accountId: "a1", refreshWithinMs: 1_800_000 },
      },
    ),
    W.ContentSourceRefreshCredentialsResultsCodec,
  );
  assert.equal(refreshed.kind, "ok");
  assert.deepEqual(calls.storefront.at(-1), ["refreshCredentials", "a1", 1_800_000]);
  assert.equal(new TextDecoder().decode(refreshed.value.refreshedCredentials), "fresh");
  assert.equal(refreshed.value.validUntilUnixMs, 1_700_000_000_000);
}

{
  const result = decodeReply(
    await invoke("ContentSource", "diagnose", W.ContentSourceDiagnoseParamsCodec, {}),
    W.ContentSourceDiagnoseResultsCodec,
  );
  assert.deepEqual(result, {
    kind: "ok",
    value: { lines: ["greeting=hi", "secret=s3cr3t", "inv=inv-1"] },
  });
  const accounts = decodeReply(
    await invoke("ContentSource", "listAccounts", W.ContentSourceListAccountsParamsCodec, {}),
    W.ContentSourceListAccountsResultsCodec,
  );
  assert.equal(accounts.value.accounts[0].accountId, "a1");
  const health = decodeReply(
    await invoke("ContentSource", "health", W.ContentSourceHealthParamsCodec, {}),
    W.ContentSourceHealthResultsCodec,
  );
  assert.deepEqual(health, { kind: "ok", value: { ok: true, detail: "" } });
}

// author throw → `err` inside the reply, never a transport failure
{
  const reply = await invoke("ContentSource", "login", W.ContentSourceLoginParamsCodec, {
    params: { accountId: "a", username: "u", password: "p" },
  });
  assert.equal(reply.error, undefined, "author failures are not transport failures");
  const result = decodeReply(reply, W.ContentSourceLoginResultsCodec);
  assert.deepEqual(result, {
    kind: "err",
    value: { code: "unsupported", message: "login not implemented", details: "" },
  });
}

// --- Destination ----------------------------------------------------------

{
  const found = decodeReply(
    await invoke("Destination", "head", W.DestinationHeadParamsCodec, { key: "present" }),
    W.DestinationHeadResultsCodec,
  );
  assert.equal(found.kind, "ok");
  assert.equal(found.value.found, true);
  assert.equal(found.value.meta.key, "present");
  assert.equal(found.value.meta.size, 3);
  assert.equal(found.value.meta.contentType, "text/plain");
  assert.equal(found.value.meta.etag, "");
  assert.equal(found.value.meta.sha256.byteLength, 0);
  const missing = decodeReply(
    await invoke("Destination", "head", W.DestinationHeadParamsCodec, { key: "absent" }),
    W.DestinationHeadResultsCodec,
  );
  assert.equal(missing.value.found, false);
  assert.equal(missing.value.meta.key, "");
}

{
  const page = decodeReply(
    await invoke("Destination", "list", W.DestinationListParamsCodec, {
      options: { prefix: "", cursor: "", limit: 0 },
    }),
    W.DestinationListResultsCodec,
  );
  assert.deepEqual(
    calls.list,
    {
      prefix: undefined,
      cursor: undefined,
      limit: undefined,
      withSignatures: undefined,
      modifiedSinceMs: undefined,
    },
    "zero values → omitted",
  );
  assert.deepEqual(page, {
    kind: "ok",
    value: {
      objects: [{ key: "a/1", size: 3, etag: "", modifiedAtMs: 0, versionId: "", signature: "" }],
      nextCursor: "next",
      signaturesIncluded: false,
      modifiedSinceApplied: false,
    },
  });
  await invoke("Destination", "list", W.DestinationListParamsCodec, {
    options: { prefix: "a/", cursor: "c", limit: 5, withSignatures: true, modifiedSinceMs: 1234 },
  });
  assert.deepEqual(calls.list, {
    prefix: "a/",
    cursor: "c",
    limit: 5,
    withSignatures: true,
    modifiedSinceMs: 1234,
  });
}

{
  const copy = decodeReply(
    await invoke("Destination", "copy", W.DestinationCopyParamsCodec, { from: "ab", to: "cde" }),
    W.DestinationCopyResultsCodec,
  );
  assert.deepEqual(copy, { kind: "ok", value: { bytesCopied: 5 } });
  const del = decodeReply(
    await invoke("Destination", "delete", W.DestinationDeleteParamsCodec, { key: "x" }),
    W.DestinationDeleteResultsCodec,
  );
  assert.deepEqual(del, { kind: "ok" });
  const commit = decodeReply(
    await invoke("Destination", "commit", W.DestinationCommitParamsCodec, {
      key: "k",
      commitToken: "tok",
    }),
    W.DestinationCommitResultsCodec,
  );
  assert.equal(commit.value.key, "k");
  assert.equal(commit.value.bytesWritten, 7);
  assert.equal(commit.value.etag, "tok");
  const abort = decodeReply(
    await invoke("Destination", "abortStage", W.DestinationAbortStageParamsCodec, {
      key: "k",
      commitToken: "tok",
    }),
    W.DestinationAbortStageResultsCodec,
  );
  assert.deepEqual(abort, {
    kind: "err",
    value: { code: "not_found", message: "no such stage", details: "" },
  });
}

{
  const opts = { noOverwrite: false, ifSourceMatch: "" };
  const move = decodeReply(
    await invoke("Destination", "move", W.DestinationMoveParamsCodec, {
      from: "a",
      to: "b",
      options: { noOverwrite: true, ifSourceMatch: "e1" },
    }),
    W.DestinationMoveResultsCodec,
  );
  assert.deepEqual(move, { kind: "ok", value: { atomic: true, alreadyMoved: false } });
  assert.deepEqual(calls.move, {
    from: "a",
    to: "b",
    options: { noOverwrite: true, ifSourceMatch: "e1" },
  });
  await invoke("Destination", "move", W.DestinationMoveParamsCodec, {
    from: "a",
    to: "b",
    options: opts,
  });
  assert.deepEqual(
    calls.move.options,
    { noOverwrite: undefined, ifSourceMatch: undefined },
    "zero values → omitted",
  );

  const pairs = decodeReply(
    await invoke("Destination", "moveMany", W.DestinationMoveManyParamsCodec, {
      request: {
        target: {
          kind: "pairs",
          value: [
            { from: "x", to: "y" },
            { from: "taken", to: "z" },
          ],
        },
        cursor: "",
        limit: 0,
        options: opts,
      },
    }),
    W.DestinationMoveManyResultsCodec,
  );
  assert.equal(pairs.kind, "ok");
  assert.equal(pairs.value.atomic, true);
  assert.equal(pairs.value.objectsMoved, 1);
  assert.equal(pairs.value.nextCursor, "");
  assert.deepEqual(
    pairs.value.results.map((r) => [r.key, r.error.code]),
    [
      ["x", ""],
      ["taken", "conflict"],
    ],
  );
  const prefix = decodeReply(
    await invoke("Destination", "moveMany", W.DestinationMoveManyParamsCodec, {
      request: {
        target: { kind: "prefix", value: { from: "a/", to: "b/" } },
        cursor: "page1",
        limit: 10,
        options: opts,
      },
    }),
    W.DestinationMoveManyResultsCodec,
  );
  assert.equal(calls.moveMany.cursor, "page1");
  assert.equal(calls.moveMany.limit, 10);
  assert.equal(prefix.value.nextCursor, "page2");
  assert.equal(prefix.value.atomic, false);
  const tooMany = decodeReply(
    await invoke("Destination", "moveMany", W.DestinationMoveManyParamsCodec, {
      request: {
        target: {
          kind: "pairs",
          value: Array.from({ length: MAX_BATCH_KEYS + 1 }, (_, i) => ({
            from: `f${i}`,
            to: `t${i}`,
          })),
        },
        cursor: "",
        limit: 0,
        options: opts,
      },
    }),
    W.DestinationMoveManyResultsCodec,
  );
  assert.equal(tooMany.kind, "err");
  assert.equal(tooMany.value.code, "payload_too_large");

  for (const etag of ["", "v1"]) {
    const deleted = decodeReply(
      await invoke("Destination", "deleteIfMatch", W.DestinationDeleteIfMatchParamsCodec, {
        key: "source",
        etag,
      }),
      W.DestinationDeleteIfMatchResultsCodec,
    );
    if (etag === "") {
      assert.equal(deleted.kind, "err");
      assert.equal(deleted.value.code, "invalid_params");
      assert.equal(calls.deleteIfMatch, undefined);
    } else {
      assert.equal(deleted.kind, "ok");
      assert.deepEqual(calls.deleteIfMatch, { key: "source", etag });
    }
  }

  const del = decodeReply(
    await invoke("Destination", "deleteMany", W.DestinationDeleteManyParamsCodec, {
      keys: ["ok", "bad", "blank"],
    }),
    W.DestinationDeleteManyResultsCodec,
  );
  assert.deepEqual(
    del.value.results.map((r) => [r.key, r.error.code, r.error.message]),
    [
      ["ok", "", ""],
      ["bad", "not_found", "nope"],
      // A failure with an empty code must never read as success.
      ["blank", "internal", "refused"],
    ],
  );
  const empty = decodeReply(
    await invoke("Destination", "deleteMany", W.DestinationDeleteManyParamsCodec, { keys: [] }),
    W.DestinationDeleteManyResultsCodec,
  );
  assert.equal(empty.kind, "err");
  assert.equal(empty.value.code, "invalid_params");

  const heads = decodeReply(
    await invoke("Destination", "headMany", W.DestinationHeadManyParamsCodec, {
      keys: ["present", "absent"],
    }),
    W.DestinationHeadManyResultsCodec,
  );
  assert.equal(heads.value.objects.length, 2);
  assert.equal(heads.value.objects[0].found, true);
  assert.equal(heads.value.objects[0].meta.versionId, "v1");
  assert.equal(heads.value.objects[1].found, false);

  const translated = decodeReply(
    await invoke("Destination", "translateKeys", W.DestinationTranslateKeysParamsCodec, {
      keys: ["A: B/c.m4b", "plain.jpg"],
    }),
    W.DestinationTranslateKeysResultsCodec,
  );
  assert.equal(translated.kind, "ok");
  assert.deepEqual(translated.value.keys, ["A_ B/c.m4b", "plain.jpg"]);

  const feed = decodeReply(
    await invoke("Destination", "changes", W.DestinationChangesParamsCodec, {
      request: { cursor: "", limit: 0 },
    }),
    W.DestinationChangesResultsCodec,
  );
  assert.deepEqual(calls.changes, { cursor: undefined, limit: undefined });
  assert.equal(feed.value.cursor, "c2");
  assert.equal(feed.value.complete, true);
  assert.deepEqual(
    feed.value.changes.map((c) => [c.key, c.kind, c.info.etag]),
    [
      ["a/1", "upserted", "e1"],
      ["a/2", "removed", ""],
    ],
  );

  // A change kind newer than this SDK reads as `changed`, not as an error.
  const futureKind = {
    dataWords: 1,
    pointerCount: 2,
    write(st) {
      st.setText(0, "k");
      st.setUint16(0, 3);
    },
  };
  const future = W.decodeMessage(W.ObjectChangeCodec, W.encodeMessage(futureKind, {}));
  assert.equal(future.kind, "changed");
  assert.equal(future.key, "k");
}

// --- EventConsumer: one author call per batch -----------------------------

{
  const event = (id) => ({
    eventId: id,
    eventType: "book_acquired",
    schemaVersion: 2,
    occurredAtUnixMs: 1_700_000_000_000,
    deliveryAttempt: 1,
    accountId: "acct",
    source: "echo",
    correlationId: "",
    causationId: "",
    deduplicationKey: id,
    payload: enc.encode("{}"),
    invocationSequence: 0,
    resumePending: false,
    checkpointJson: "",
    checkpointSchemaVersion: 0,
  });
  const result = decodeReply(
    await invoke("EventConsumer", "event", W.EventConsumerEventParamsCodec, {
      batch: { events: [event("evt-1"), event("evt-2")] },
    }),
    W.EventConsumerEventResultsCodec,
  );
  assert.equal(calls.event, 1, "the whole batch is one author call");
  assert.deepEqual(result, {
    kind: "ok",
    value: [
      { kind: "ack", value: { dummy: undefined } },
      { kind: "retry", value: { retryAtUnixMs: 0, reason: "again" } },
    ],
  });
}

// --- Granted database: typed errors survive the adapter → author RPC hop ----
//
// `env.PLUGIN` is wrapped by `acrossRpc`, so every transport method the author
// calls behaves as over Workers RPC: a thrown error loses its prototype. The
// author still sees typed `PluginError`s because the binding reads through
// the transport's `*Bytes` methods, which report failures inside the reply.

{
  const ctx = JSON.stringify(
    toBridgeJson({
      invocation: { id: "inv-db", accountId: "acct" },
      databases: { DB: "dtok", SDB: "stok" },
    }),
  );
  const result = decodeReply(
    await invoke(
      "QueueConsumer",
      "queue",
      W.QueueConsumerQueueParamsCodec,
      { batch: { queue: "db-probe", messages: [] } },
      { ctx },
    ),
    W.QueueConsumerQueueResultsCodec,
  );
  assert.equal(result.kind, "ok");
  const probe = calls.dbProbe;

  // `413`: `limit_exceeded` with its parsed `limit`, not message matching.
  const tooBig = probe.inline413.err;
  assert.ok(tooBig instanceof PluginError, String(tooBig));
  assert.equal(tooBig.code, "limit_exceeded");
  assert.deepEqual(tooBig.limit, requestLimit);
  assert.deepEqual(tooBig.details, requestLimit);

  // Any other status is `unavailable`, still typed.
  const down = probe.inline503.err;
  assert.ok(down instanceof PluginError, String(down));
  assert.equal(down.code, "unavailable");
  assert.match(down.message, /database grant: 503 database adapter is restarting/);

  // A host without the streamed route answers `unsupported`, so `all()` and
  // `iterate()` fall back to the inline read instead of failing.
  assert.equal(probe.streamed404.err, undefined, String(probe.streamed404.err));
  assert.equal(probe.streamed404.value.success, true);
  assert.equal(probe.iterate404.err, undefined, String(probe.iterate404.err));
  assert.deepEqual(probe.iterate404.value, []);

  // A streamed `413` keeps its `limit` too.
  const streamedTooBig = probe.streamed413.err;
  assert.ok(streamedTooBig instanceof PluginError, String(streamedTooBig));
  assert.equal(streamedTooBig.code, "limit_exceeded");
  assert.deepEqual(streamedTooBig.limit, requestLimit);

  // A channel fetch that throws is `unavailable` rather than an untyped error.
  const reset = probe.streamedThrow.err;
  assert.ok(reset instanceof PluginError, String(reset));
  assert.equal(reset.code, "unavailable");
  assert.match(reset.message, /granted channel reset/);
}

// --- ScheduledHandler: one author call per fire; a throw is a typed error ----

{
  const fire = (cron) => ({
    cron,
    scheduledTime: 1_800_000,
    fireId: "plugin_scheduled-1",
    attempt: 2,
    deadlineUnixMs: 1_860_000,
  });
  const ok = decodeReply(
    await invoke("ScheduledHandler", "scheduled", W.ScheduledHandlerScheduledParamsCodec, {
      controller: fire("*/30 * * * *"),
    }),
    W.ScheduledHandlerScheduledResultsCodec,
  );
  assert.equal(ok.kind, "ok");
  const { signal, ...delivered } = calls.scheduled[0];
  assert.deepEqual(delivered, fire("*/30 * * * *"));
  assert.equal(signal.aborted, false, "a fire without a cancel probe never aborts");
  assert.ok(Object.isFrozen(calls.scheduled[0]), "the controller is read-only");
  const failed = decodeReply(
    await invoke("ScheduledHandler", "scheduled", W.ScheduledHandlerScheduledParamsCodec, {
      controller: fire("0 0 * * *"),
    }),
    W.ScheduledHandlerScheduledResultsCodec,
  );
  assert.equal(failed.kind, "err");
  assert.match(String(failed.value.message), /nightly failed/);

  // The host's cancel probe arrives as a granted long poll and aborts the
  // fire's signal with a `cancelled` error.
  granted.requests.length = 0;
  granted.cancelState = { polls: 0, release: null, mode: "hold" };
  const release = () => {
    if (granted.cancelState.release) granted.cancelState.release();
    else setTimeout(release, 0);
  };
  release();
  const cancelled = decodeReply(
    await invoke(
      "ScheduledHandler",
      "scheduled",
      W.ScheduledHandlerScheduledParamsCodec,
      { controller: fire("*/5 * * * *"), cancel: "c" },
      { caps: [{ kind: "cancellation", token: "tok-fire" }] },
    ),
    W.ScheduledHandlerScheduledResultsCodec,
  );
  assert.equal(cancelled.kind, "err");
  assert.equal(cancelled.value.code, "cancelled");
  const poll = granted.requests.find((r) => r.path === "/cancel");
  assert.equal(poll.headers.Authorization, "Bearer tok-fire");
}

// --- SocketHandler: messages and closes reach webSocketMessage / webSocketClose --

{
  const attachment = enc.encode(JSON.stringify({ count: 4 }));
  const ok = decodeReply(
    await invoke("SocketHandler", "message", W.SocketHandlerMessageParamsCodec, {
      event: { socket: "g1_s1", frame: { kind: "text", value: "subscribe" }, attachment },
    }),
    W.SocketHandlerMessageResultsCodec,
  );
  assert.equal(ok.kind, "ok", JSON.stringify(ok));
  const [message, opened, after, listed, tooBig, gone] = calls.sockets;
  assert.deepEqual(message, {
    kind: "message",
    id: "g1_s1",
    message: "subscribe",
    seen: { count: 4 },
  });
  assert.deepEqual(opened, {
    kind: "opened",
    id: "g1_s2",
    url: "wss://abs.example/socket.io/",
    protocol: "chat",
    attachment: { room: "lib" },
  });
  assert.deepEqual(after, { kind: "after", attachment: { count: 5 } });
  assert.deepEqual(listed, { kind: "listed", ids: ["g1_s1"] });
  assert.deepEqual(tooBig, { kind: "tooBig", code: "payload_too_large" });
  assert.deepEqual(gone, { kind: "gone", code: "unavailable" }, "a host failure keeps its code");

  const sent = granted.sockets;
  assert.ok(
    sent.every((r) => r.auth === "Bearer socktok"),
    "every call carries the sockets grant",
  );
  assert.deepEqual(
    sent.map((r) => r.path),
    [
      "/sockets/connect",
      "/sockets/send",
      "/sockets/attachment",
      "/sockets/list",
      "/sockets/list",
      "/sockets/close",
    ],
  );
  assert.deepEqual(sent[0].body.headers, [{ name: "Authorization", value: "Bearer t" }]);
  assert.deepEqual(sent[0].body.autoResponses, [
    { request: { text: "2" }, response: { text: "3" } },
  ]);
  assert.deepEqual(sent[1].body, { socket: "g1_s1", frame: { binary: "AQID" } });
  assert.deepEqual(JSON.parse(atob(sent[2].body.attachment)), { count: 5 });
  assert.deepEqual(sent[5].body, { socket: "g1_s1", code: 4000, reason: "done" });

  calls.sockets.length = 0;
  const binary = decodeReply(
    await invoke("SocketHandler", "message", W.SocketHandlerMessageParamsCodec, {
      event: { socket: "g1_s1", frame: { kind: "binary", value: new Uint8Array([9, 8]) } },
    }),
    W.SocketHandlerMessageResultsCodec,
  );
  assert.equal(binary.kind, "ok");
  assert.deepEqual(binary.value, { pollEvents: false }, "a handler returning nothing asks nothing");
  assert.ok(calls.sockets[0].message instanceof ArrayBuffer, "binary arrives as an ArrayBuffer");
  assert.deepEqual([...new Uint8Array(calls.sockets[0].message)], [9, 8]);
  assert.equal(calls.sockets[0].seen, null, "no attachment reads as null");

  const asks = decodeReply(
    await invoke("SocketHandler", "message", W.SocketHandlerMessageParamsCodec, {
      event: { socket: "g1_s1", frame: { kind: "text", value: "user_added" } },
    }),
    W.SocketHandlerMessageResultsCodec,
  );
  assert.deepEqual(asks, { kind: "ok", value: { pollEvents: true } }, "the ask reaches the host");

  const failed = decodeReply(
    await invoke("SocketHandler", "message", W.SocketHandlerMessageParamsCodec, {
      event: { socket: "g1_s1", frame: { kind: "text", value: "boom" } },
    }),
    W.SocketHandlerMessageResultsCodec,
  );
  assert.equal(failed.kind, "err");
  assert.match(String(failed.value.message), /handler failed/);

  calls.sockets.length = 0;
  const closed = decodeReply(
    await invoke("SocketHandler", "closed", W.SocketHandlerClosedParamsCodec, {
      event: {
        socket: "g1_s1",
        code: 1006,
        reason: "the socket broker stopped",
        clean: false,
        attachment,
      },
    }),
    W.SocketHandlerClosedResultsCodec,
  );
  assert.equal(closed.kind, "ok");
  assert.deepEqual(calls.sockets, [
    {
      kind: "close",
      id: "g1_s1",
      code: 1006,
      reason: "the socket broker stopped",
      wasClean: false,
      seen: { count: 4 },
    },
  ]);
}

// --- WebhookHandler.respond: the author's Response is the wire answer --------

{
  const ask = async (text) =>
    decodeReply(
      await invoke("WebhookHandler", "respond", W.WebhookHandlerRespondParamsCodec, {
        request: {
          name: "inbound",
          receivedAtUnixMs: 1_000,
          deadlineUnixMs: 3_500,
          headers: [{ name: "content-type", value: "application/json" }],
          body: enc.encode(text),
        },
      }),
      W.WebhookHandlerRespondResultsCodec,
    );
  const answered = await ask("hi");
  assert.equal(answered.kind, "ok", JSON.stringify(answered));
  assert.equal(answered.value.status, 201);
  assert.equal(answered.value.contentType, "application/json");
  assert.deepEqual(JSON.parse(new TextDecoder().decode(answered.value.body)), { echo: "hi" });
  const [request] = calls.webhooks;
  assert.equal(request.name, "inbound");
  assert.equal(request.timestamp.getTime(), 1_000);
  assert.equal(request.deadline.getTime(), 3_500);
  assert.deepEqual({ ...request.headers }, { "content-type": "application/json" });
  for (const [text, message] of [
    ["boom", /handler failed/],
    ["plain", /must return a Response/],
    ["big", /exceeds 262144/],
  ]) {
    const failed = await ask(text);
    assert.equal(failed.kind, "err", text);
    assert.match(String(failed.value.message), message);
  }
  await assert.rejects(
    () => new BookclerkEntrypoint({}, {}).bookclerkWebhookRequest({}, {}),
    /unsupported|webhookRequest/,
  );
}

// --- QueueConsumer: one author call per batch; env.<QUEUE> sends via GRANTED --

{
  const message = (id) => ({
    id,
    timestampUnixMs: 1_700_000_000_000,
    body: enc.encode('{"n":1}'),
    contentType: "json",
    attempts: 1,
    source: "echo",
  });
  const before = granted.requests.length;
  const result = decodeReply(
    await invoke("QueueConsumer", "queue", W.QueueConsumerQueueParamsCodec, {
      batch: { queue: "jobs", messages: [message("msg-1"), message("msg-2")] },
    }),
    W.QueueConsumerQueueResultsCodec,
  );
  assert.equal(calls.queue, 1, "the whole batch is one author call");
  assert.deepEqual(result, {
    kind: "ok",
    value: {
      results: [{ kind: "ack" }, { kind: "retry", value: { delaySeconds: 7, reason: "again" } }],
    },
  });
  assert.deepEqual(
    calls.queueSends,
    [{ messageIds: ["q-1"] }],
    "send returns the host-assigned ids",
  );
  const send = granted.requests.slice(before).find((r) => r.path === "/queues/send");
  assert.ok(send, "env.NOTIFY.send went through the granted channel");
  assert.equal(
    send.headers.Authorization,
    "Bearer qtok",
    "the queue grant token never reaches the author",
  );
  const body = JSON.parse(send.body);
  assert.equal(body.delaySeconds, 0);
  assert.equal(body.messages.length, 1);
  assert.equal(body.messages[0].contentType, "json");
  assert.equal(body.messages[0].delaySeconds, 3);
  assert.equal(Buffer.from(body.messages[0].body, "base64").toString(), '{"seen":"jobs"}');

  const limits = granted.requests.slice(before).find((r) => r.path === "/db/limits");
  assert.ok(limits, "env.DB.limits went through the granted channel");
  assert.equal(limits.headers.Authorization, "Bearer dtok");
  assert.ok(calls.dbLimits instanceof PluginError, String(calls.dbLimits));
  assert.equal(calls.dbLimits.code, "unsupported", calls.dbLimits.message);
  assert.match(calls.dbLimits.message, /GuestDatabase\.limits is not served by this host/);

  // env.KV: Workers KVNamespace shape over `/kv/*` with the kv-only token.
  assert.equal(calls.kvMissing, null, "absent key reads as null");
  assert.equal(calls.kvText, "page-7");
  assert.match(
    String(calls.kvJson),
    /JSON|Unexpected token/,
    "text that is not JSON fails the json decode",
  );
  assert.equal(calls.kvBytes, "page-7");
  assert.deepEqual(calls.kvList, {
    keys: [{ name: "cursor", expiration: 61, metadata: { page: 7 } }],
    list_complete: true,
  });
  assert.equal(calls.kvAfterDelete, null);
  assert.equal(calls.kvTooBig, "payload_too_large", "oversize values never leave the isolate");
  const kvCalls = granted.requests.slice(before).filter((r) => r.path.startsWith("/kv/"));
  assert.ok(kvCalls.length >= 6, "every KV op went through the granted channel");
  assert.ok(
    kvCalls.every((r) => r.headers.Authorization === "Bearer ktok"),
    "the kv grant token never reaches the author",
  );
  const put = JSON.parse(kvCalls.find((r) => r.path === "/kv/put").body);
  assert.equal(Buffer.from(put.value, "base64").toString(), "page-7");
  assert.deepEqual(put.options, {
    expirationUnixMs: 0,
    expirationTtlSeconds: 60,
    metadata: '{"page":7}',
  });
  assert.ok(!kvCalls.some((r) => r.path === "/kv/put" && JSON.parse(r.body).key === "big"));

  // env.FILES: R2-shaped bucket over `/bucket/*` with the bucket-only token.
  assert.deepEqual(calls.bucketPut, { key: "logs/a.json", bytesWritten: 12, etag: '"e1"' });
  assert.equal(calls.bucketConditional, "unsupported");
  assert.deepEqual(calls.bucketHead, { key: "logs/a.json", size: 12 });
  assert.equal(calls.bucketMissing, null);
  assert.equal(calls.bucketGet.text, "bucket");
  assert.equal(calls.bucketGet.meta.size, 12);
  assert.equal(calls.bucketGet.meta.contentType, "application/json");
  assert.deepEqual(calls.bucketList, { objects: [{ key: "logs/a.json", size: 12 }] });
  assert.equal(calls.bucketEscape, "invalid_params", "the typed error crosses the RPC hop");
  const bucketCalls = granted.requests.slice(before).filter((r) => r.path.startsWith("/bucket/"));
  assert.ok(bucketCalls.length >= 6, "every bucket op went through the granted channel");
  assert.ok(
    bucketCalls.every((r) => r.headers.Authorization === "Bearer btok"),
    "the bucket grant token never reaches the author",
  );
  assert.ok(granted.bucket.size === 0, "delete reached the host");
}

// --- JobRunner: four capability descriptors -------------------------------

const jobInvocation = {
  payloadSchemaVersion: 1,
  invocationId: "job-1",
  commandType: "echo.copy",
  payloadJson: '{"n":1}',
  idempotencyKey: "idem",
  attempt: 1,
  correlationId: "",
  causationId: "",
  deadlineUnixMs: 0,
  checkpointJson: "",
  checkpointSchemaVersion: 0,
  invocationSequence: 0,
  stepId: "",
};
const jobCaps = [
  { kind: "source", token: "tok-in" },
  { kind: "destination", token: "tok-out" },
  { kind: "progress", token: "tok-progress" },
  { kind: "cancellation", token: "tok-cancel" },
];
const jobParams = (commandType) => ({
  controller: {
    invocation: { ...jobInvocation, commandType },
    input: "in",
    output: "out",
    progress: "p",
    cancel: "c",
  },
});

{
  granted.requests.length = 0;
  granted.cancelState = { polls: 0, release: null, mode: "idle" };
  const result = decodeReply(
    await invoke("JobRunner", "job", W.JobRunnerJobParamsCodec, jobParams("echo.copy"), {
      caps: jobCaps,
    }),
    W.JobRunnerJobResultsCodec,
  );
  assert.deepEqual(result, {
    kind: "ok",
    value: { kind: "completed", value: { message: "ran echo.copy for acct", bytesCopied: 9 } },
  });
  const progress = granted.requests.find((r) => r.path === "/progress");
  assert.ok(progress, "GrantedProgress posted to the granted channel");
  assert.equal(progress.method, "POST");
  assert.equal(progress.headers.Authorization, "Bearer tok-progress");
  assert.deepEqual(JSON.parse(progress.body), { percent: 50, message: "half" });
  const cancelPoll = granted.requests.find((r) => r.path === "/cancel");
  assert.ok(cancelPoll, "the cancel watch long-polls the granted channel");
  assert.equal(cancelPoll.headers.Authorization, "Bearer tok-cancel");
  const pollsAtReturn = granted.cancelState.polls;
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(granted.cancelState.polls, pollsAtReturn, "polling stops once the job call returns");
}

{
  granted.requests.length = 0;
  granted.cancelState = { polls: 0, release: null, mode: "hold" };
  jobHooks.onProgressed = () => {
    // Fire host cancellation once the second poll is armed.
    const fire = () => {
      if (granted.cancelState.release) granted.cancelState.release();
      else setTimeout(fire, 0);
    };
    fire();
  };
  const result = decodeReply(
    await invoke("JobRunner", "job", W.JobRunnerJobParamsCodec, jobParams("cancel-me"), {
      caps: jobCaps,
    }),
    W.JobRunnerJobResultsCodec,
  );
  jobHooks.onProgressed = undefined;
  assert.deepEqual(result, {
    kind: "ok",
    value: { kind: "cancelled", value: { message: "stopped" } },
  });
  assert.equal(granted.cancelState.polls, 2, "204 re-arms the poll; 200 resolves it");
}

// bad capability table → 400
{
  const reply = await invoke("JobRunner", "job", W.JobRunnerJobParamsCodec, jobParams("x"), {
    caps: [
      { kind: "source", token: "a" },
      { kind: "bogus" },
      { kind: "progress" },
      { kind: "cancellation" },
    ],
  });
  assert.equal(reply.status, 400);
  assert.equal(reply.error.code, "invalid_params");
  const short = await adapter.invoke(
    "JobRunner",
    "job",
    contextJson,
    JSON.stringify([{ kind: "source" }]),
    null,
    W.encodeMessage(W.JobRunnerJobParamsCodec, jobParams("x"), capTableFor(jobCaps)),
  );
  assert.equal(short.status, 400, "capability index without a descriptor");
}

// --- Database.openSession → AdapterDatabaseSession.* by target -------------

{
  const opened = await invoke("Database", "openSession", W.DatabaseOpenSessionParamsCodec, {});
  assert.equal(opened.caps.length, 1);
  assert.equal(opened.caps[0].kind, "adapterSession");
  assert.match(opened.caps[0].id, /^[0-9a-f-]{32,36}$/);
  const result = decodeReply(opened, W.DatabaseOpenSessionResultsCodec);
  assert.equal(result.kind, "ok");
  assert.deepEqual(result.value, opened.caps[0], "the ok pointer is capability 0");
  const id = opened.caps[0].id;

  const caps = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "capabilities",
      W.AdapterDatabaseSessionCapabilitiesParamsCodec,
      {},
      {
        target: id,
      },
    ),
    W.AdapterDatabaseSessionCapabilitiesResultsCodec,
  );
  assert.equal(caps.kind, "ok");
  assert.equal(caps.value.sqlContractVersion, 1);
  assert.equal(caps.value.atomicBatch, true);
  assert.equal(caps.value.schemaMigrations, false);
  assert.equal(
    caps.value.maxStreamedResultBytes,
    64 * 1024 * 1024,
    "an isolate adapter's streamed budget reaches the host as advertised",
  );
  assert.equal(caps.value.maxStreamedResultRows, 250_000, "the row budget is kept");

  // executeStreamed: frames within one scalar travel inline; frames past it,
  // and frames the adapter makes on the host's read, travel as a stream the
  // host opens later; anything but a Uint8Array or a function is refused
  // (never encoded from a look-alike's `length`).
  const streamedRequest = (operationId) => ({
    request: {
      operationId,
      requestHash: "",
      statements: [],
      deadlineUnixMs: 0,
      isolation: "atomicBatch",
      receipt: { guestLen: 0, guestHash: "" },
    },
  });
  const streamed = async (operationId) => {
    const reply = await invoke(
      "AdapterDatabaseSession",
      "executeStreamed",
      W.AdapterDatabaseSessionExecuteStreamedParamsCodec,
      streamedRequest(operationId),
      { target: id },
    );
    return {
      reply,
      result: decodeReply(reply, W.AdapterDatabaseSessionExecuteStreamedResultsCodec),
    };
  };
  const readBody = async (descriptor) => {
    const opened = await adapter.openFetchStream(descriptor.id);
    assert.ok(opened.ok, `the stream opens: ${JSON.stringify(opened.err)}`);
    return new Uint8Array(await new Response(opened.ok).arrayBuffer());
  };
  const inline = (await streamed("frames-small")).result;
  assert.equal(inline.kind, "inline");
  assert.deepEqual(Array.from(inline.value), [1, 2, 3, 4]);
  assert.equal(calls.streamed.operationId, "frames-small");
  assert.equal(calls.streamed.isolation, "atomicBatch");

  const big = await streamed("frames-big");
  assert.equal(big.result.kind, "stream", "frames past one scalar travel as a stream");
  assert.equal(big.result.value.kind, "fetchStream");
  assert.deepEqual(big.reply.caps, [big.result.value]);
  const bigBody = await readBody(big.result.value);
  assert.equal(bigBody.byteLength, 262_145);
  assert.ok(bigBody.every((b) => b === 7));

  calls.lazyOpened = undefined;
  const lazy = await streamed("frames-lazy");
  assert.equal(lazy.result.kind, "stream");
  assert.equal(calls.lazyOpened, undefined, "lazy frames are made on the host's read, not before");
  assert.deepEqual(Array.from(await readBody(lazy.result.value)), [9, 8, 7]);
  assert.equal(calls.lazyOpened, "frames-lazy");
  const again = await adapter.openFetchStream(lazy.result.value.id);
  assert.equal(again.err?.code, "not_found", "a stream opens once");

  calls.lazyOpened = undefined;
  const unread = await streamed("frames-dropped");
  await adapter.releaseFetchStream(unread.result.value.id);
  const releasedStream = await adapter.openFetchStream(unread.result.value.id);
  assert.equal(releasedStream.err?.code, "not_found", "a stream the host let go of is released");
  assert.equal(calls.lazyOpened, undefined, "a released stream never runs its query");

  const lookAlike = await invoke(
    "AdapterDatabaseSession",
    "executeStreamed",
    W.AdapterDatabaseSessionExecuteStreamedParamsCodec,
    streamedRequest("frames-fake"),
    { target: id },
  );
  const refused = decodeReply(lookAlike, W.AdapterDatabaseSessionExecuteStreamedResultsCodec);
  assert.equal(refused.kind, "err", "a look-alike answer is refused, not encoded");
  assert.equal(refused.value.code, "internal");
  assert.deepEqual(lookAlike.caps, []);

  const relations = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "listUserRelations",
      W.AdapterDatabaseSessionListUserRelationsParamsCodec,
      {},
      {
        target: id,
      },
    ),
    W.AdapterDatabaseSessionListUserRelationsResultsCodec,
  );
  assert.deepEqual(relations, { kind: "ok", value: ["books", "authors"] });
  const dropped = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "dropUserRelations",
      W.AdapterDatabaseSessionDropUserRelationsParamsCodec,
      { names: ["books"] },
      { target: id },
    ),
    W.AdapterDatabaseSessionDropUserRelationsResultsCodec,
  );
  assert.deepEqual(dropped, { kind: "ok" });
  assert.deepEqual(calls.dropped, ["books"]);

  // Native subscriptions: subscribe and awaitNotifications reach the
  // session with their arguments in order; unsubscribe defaults to success.
  const subscribed = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "subscribe",
      W.AdapterDatabaseSessionSubscribeParamsCodec,
      { channels: ["jobs", "events"] },
      { target: id },
    ),
    W.AdapterDatabaseSessionSubscribeResultsCodec,
  );
  assert.deepEqual(subscribed, { kind: "ok", value: { id: "sub-1" } });
  assert.deepEqual(calls.subscribed, ["jobs", "events"]);
  const heard = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "awaitNotifications",
      W.AdapterDatabaseSessionAwaitNotificationsParamsCodec,
      { subscription: "sub-1", waitMs: 1500 },
      { target: id },
    ),
    W.AdapterDatabaseSessionAwaitNotificationsResultsCodec,
  );
  assert.deepEqual(heard, { kind: "ok", value: { channels: ["jobs"], resynced: false } });
  assert.deepEqual(calls.awaited, { subscription: "sub-1", waitMs: 1500 });
  const released = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "unsubscribe",
      W.AdapterDatabaseSessionUnsubscribeParamsCodec,
      { subscription: "sub-1" },
      { target: id },
    ),
    W.AdapterDatabaseSessionUnsubscribeResultsCodec,
  );
  assert.deepEqual(released, { kind: "ok" });
  // Transaction handles: positional arguments reach the session, and a
  // typed commit outcome travels back as its wire code.
  const begun = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "beginTransaction",
      W.AdapterDatabaseSessionBeginTransactionParamsCodec,
      { lifetimeMillis: 2500, label: "claim_redeem" },
      { target: id },
    ),
    W.AdapterDatabaseSessionBeginTransactionResultsCodec,
  );
  assert.deepEqual(begun, { kind: "ok", value: { id: "txn-1", replacesInPlace: false } });
  assert.deepEqual(calls.begun, { lifetimeMillis: 2500, label: "claim_redeem" });
  const unknown = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "commitTransaction",
      W.AdapterDatabaseSessionCommitTransactionParamsCodec,
      { handle: "txn-1" },
      { target: id },
    ),
    W.AdapterDatabaseSessionCommitTransactionResultsCodec,
  );
  assert.equal(calls.committed, "txn-1");
  assert.equal(unknown.kind, "err");
  assert.equal(unknown.value.code, "outcome_unknown");
  const commitAs = async (handle) =>
    decodeReply(
      await invoke(
        "AdapterDatabaseSession",
        "commitTransaction",
        W.AdapterDatabaseSessionCommitTransactionParamsCodec,
        { handle },
        { target: id },
      ),
      W.AdapterDatabaseSessionCommitTransactionResultsCodec,
    );
  const untyped = await commitAs("txn-untyped");
  assert.equal(untyped.value.code, "outcome_unknown", "an untyped commit failure is unknown");
  const driver = await commitAs("txn-driver-code");
  assert.equal(driver.value.code, "outcome_unknown", "a driver error code is not an answer");
  const pluginDriver = await commitAs("txn-plugin-driver-code");
  assert.equal(
    pluginDriver.value.code,
    "outcome_unknown",
    "a PluginError with a driver code is not an answer",
  );
  const emptyWire = await commitAs("txn-empty-wire-code");
  assert.equal(emptyWire.value.code, "outcome_unknown", "the serialized code is the one checked");
  const lost = await commitAs("txn-reply-lost");
  assert.equal(calls.committed, "txn-reply-lost");
  assert.equal(lost.value.code, "outcome_unknown", "a commit whose reply was lost is unknown");
  const skew = await commitAs("txn-skew");
  assert.equal(skew.value.code, "transaction_aborted", "a typed commit failure keeps its code");
  const noSnapshots = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "openSnapshot",
      W.AdapterDatabaseSessionOpenSnapshotParamsCodec,
      { lifetimeMillis: 0 },
      { target: id },
    ),
    W.AdapterDatabaseSessionOpenSnapshotResultsCodec,
  );
  assert.equal(noSnapshots.kind, "err");
  assert.equal(noSnapshots.value.code, "unsupported", "snapshots are optional");
  const rolledBack = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "rollbackTransaction",
      W.AdapterDatabaseSessionRollbackTransactionParamsCodec,
      { handle: "gone" },
      { target: id },
    ),
    W.AdapterDatabaseSessionRollbackTransactionResultsCodec,
  );
  assert.deepEqual(rolledBack, { kind: "ok" }, "rolling back an unknown handle succeeds");
  const unsupported = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "bootstrap",
      W.AdapterDatabaseSessionBootstrapParamsCodec,
      {},
      { target: id },
    ),
    W.AdapterDatabaseSessionBootstrapResultsCodec,
  );
  assert.deepEqual(unsupported, {
    kind: "err",
    value: { code: "unsupported", message: "bootstrap not implemented", details: "" },
  });

  const noTarget = await invoke(
    "AdapterDatabaseSession",
    "close",
    W.AdapterDatabaseSessionCloseParamsCodec,
    {},
  );
  assert.equal(noTarget.status, 400, "session calls need X-Bookclerk-Target");

  const closed = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "close",
      W.AdapterDatabaseSessionCloseParamsCodec,
      {},
      { target: id },
    ),
    W.AdapterDatabaseSessionCloseResultsCodec,
  );
  assert.deepEqual(closed, { kind: "ok" });
  const gone = decodeReply(
    await invoke(
      "AdapterDatabaseSession",
      "capabilities",
      W.AdapterDatabaseSessionCapabilitiesParamsCodec,
      {},
      {
        target: id,
      },
    ),
    W.AdapterDatabaseSessionCapabilitiesResultsCodec,
  );
  assert.equal(gone.kind, "err");
  assert.equal(gone.value.code, "invalid_params", "closed sessions are released");
}

// --- PluginWorker.databaseMigrations (no context header) ------------------

{
  const result = decodeReply(
    await invoke(
      "PluginWorker",
      "databaseMigrations",
      W.PluginWorkerDatabaseMigrationsParamsCodec,
      { binding: "DB" },
      {
        ctx: null,
      },
    ),
    W.PluginWorkerDatabaseMigrationsResultsCodec,
  );
  assert.deepEqual(result, {
    kind: "ok",
    value: {
      migrations: [
        {
          id: "DB-001",
          operations: [
            { kind: "schema", value: "CREATE TABLE seen (id TEXT)" },
            { kind: "data", value: "INSERT INTO seen VALUES ('x')" },
          ],
        },
      ],
    },
  });
}

// --- PluginCli ------------------------------------------------------------

{
  const schema = decodeReply(
    await invoke("PluginCli", "describe", W.PluginCliDescribeParamsCodec, {}),
    W.PluginCliDescribeResultsCodec,
  );
  assert.equal(schema.kind, "ok");
  assert.equal(schema.value.commands[0].name, "ping");
}

// --- RemoteLibrary: pollEvents carries ackFollows; ackEvents reaches the author --

{
  const seen = { polls: [], acks: [], cursors: [] };
  class Library extends RemoteLibraryEntrypoint {
    async pollEvents(params) {
      seen.polls.push(params);
      return [{ provider: "", externalUserId: "u1", displayName: "ada" }];
    }
    async ackEvents(params) {
      seen.acks.push(params);
    }
    async listeningSessions(params) {
      seen.cursors.push(params.cursor);
      return {
        items: [
          {
            sessionId: "s1",
            externalUserId: "u1",
            asin: "B00TEST001",
            startedAtUnixMs: 1_798_000_000_000,
            endedAtUnixMs: 1_798_000_060_000,
            listenedSeconds: 59.5,
          },
        ],
        cursor: "next",
        more: true,
      };
    }
  }
  const withLibrary = new Adapter({}, { ...env, PLUGIN_REMOTE_LIBRARY: new Library({}, {}) });
  const call = (method, paramsCodec, params) =>
    withLibrary.invoke(
      "RemoteLibrary",
      method,
      contextJson,
      null,
      null,
      W.encodeMessage(paramsCodec, params),
    );
  const polled = decodeReply(
    await call("pollEvents", W.RemoteLibraryPollEventsParamsCodec, {
      params: { ackFollows: true },
    }),
    W.RemoteLibraryPollEventsResultsCodec,
  );
  assert.equal(polled.kind, "ok");
  assert.deepEqual(
    polled.value.users.map((u) => u.externalUserId),
    ["u1"],
  );
  // A host that predates the params sends none: ackFollows reads false.
  await call("pollEvents", W.RemoteLibraryPollEventsParamsCodec, {});
  assert.deepEqual(
    seen.polls.map((p) => p?.ackFollows === true),
    [true, false],
  );
  const acked = decodeReply(
    await call("ackEvents", W.RemoteLibraryAckEventsParamsCodec, {
      params: { externalUserIds: ["u1"] },
    }),
    W.RemoteLibraryAckEventsResultsCodec,
  );
  assert.equal(acked.kind, "ok");
  assert.deepEqual(seen.acks, [{ externalUserIds: ["u1"] }]);
  const history = decodeReply(
    await call("listeningSessions", W.RemoteLibraryListeningSessionsParamsCodec, {
      params: { cursor: "last" },
    }),
    W.RemoteLibraryListeningSessionsResultsCodec,
  );
  assert.equal(history.kind, "ok");
  assert.deepEqual(seen.cursors, ["last"]);
  assert.equal(history.value.cursor, "next");
  assert.equal(history.value.more, true);
  assert.equal(history.value.items[0].sessionId, "s1");
  assert.equal(history.value.items[0].isbn, undefined);
  assert.equal(history.value.items[0].listenedSeconds, 59.5);
  // A library that keeps no sessions says so.
  await assert.rejects(
    new RemoteLibraryEntrypoint({}, {}).listeningSessions({ cursor: "" }),
    (err) => err.code === "unsupported",
  );
  // The base class acknowledges nothing and succeeds.
  class Draining extends RemoteLibraryEntrypoint {}
  assert.equal(await new Draining({}, {}).ackEvents({ externalUserIds: ["u1"] }), undefined);
}

// --- MetadataProvider -----------------------------------------------------

{
  const health = decodeReply(
    await invoke("MetadataProvider", "health", W.MetadataProviderHealthParamsCodec, {}),
    W.MetadataProviderHealthResultsCodec,
  );
  assert.equal(health.kind, "ok");
  assert.equal(health.value.ok, true);

  const found = decodeReply(
    await invoke("MetadataProvider", "lookup", W.MetadataProviderLookupParamsCodec, {
      params: { identifiers: [{ scheme: "isbn", value: "9780441172719" }] },
    }),
    W.MetadataProviderLookupResultsCodec,
  );
  assert.equal(found.kind, "ok");
  assert.equal(found.value.records.length, 1);
  const [record] = found.value.records;
  assert.equal(record.title, "Dune");
  assert.equal(record.mediaKind, "print");
  assert.deepEqual(
    record.identifiers.map((id) => id.scheme),
    ["isbn", "openLibraryWork"],
  );
  assert.equal(record.credits[0].name, "Frank Herbert");
  assert.equal(record.seriesEntries[0].position, "1");

  const none = decodeReply(
    await invoke("MetadataProvider", "lookup", W.MetadataProviderLookupParamsCodec, {
      params: { identifiers: [{ scheme: "asin", value: "B000000000" }] },
    }),
    W.MetadataProviderLookupResultsCodec,
  );
  assert.equal(none.kind, "ok");
  assert.deepEqual(none.value.records, []);

  const searched = decodeReply(
    await invoke("MetadataProvider", "search", W.MetadataProviderSearchParamsCodec, {
      params: { title: "Dune", author: "Herbert" },
    }),
    W.MetadataProviderSearchResultsCodec,
  );
  assert.equal(searched.value.records[0].title, "Dune by Herbert");

  const wrapped = decodeReply(
    await invoke("MetadataProvider", "search", W.MetadataProviderSearchParamsCodec, {
      params: { title: "wrapped" },
    }),
    W.MetadataProviderSearchResultsCodec,
  );
  assert.equal(wrapped.kind, "err", "a non-array return is an error, not an empty answer");
  assert.equal(wrapped.value.code, "internal");

  const chapters = decodeReply(
    await invoke("MetadataProvider", "chapters", W.MetadataProviderChaptersParamsCodec, {
      params: { identifiers: [{ scheme: "asin", value: "B002V1OF70" }] },
    }),
    W.MetadataProviderChaptersResultsCodec,
  );
  assert.equal(chapters.kind, "ok");
  assert.equal(chapters.value.found, true);
  assert.equal(chapters.value.accurate, true);
  assert.equal(chapters.value.brandIntroMs, 2000);
  assert.deepEqual(
    chapters.value.chapters.map((c) => [c.title, c.depth]),
    [
      ["Book One", 0],
      ["Chapter 1", 1],
    ],
  );

  const missing = decodeReply(
    await invoke("MetadataProvider", "chapters", W.MetadataProviderChaptersParamsCodec, {
      params: { identifiers: [{ scheme: "asin", value: "B000000000" }] },
    }),
    W.MetadataProviderChaptersResultsCodec,
  );
  assert.equal(missing.value.found, false);

  const editions = decodeReply(
    await invoke("MetadataProvider", "editions", W.MetadataProviderEditionsParamsCodec, {
      params: {
        identifiers: [
          { scheme: "isbn", value: "9780593135204" },
          { scheme: "isbn", value: "9780000000002" },
        ],
        mediaKinds: ["audio"],
      },
    }),
    W.MetadataProviderEditionsResultsCodec,
  );
  assert.equal(editions.kind, "ok");
  assert.equal(editions.value.groups.length, 1);
  const [group] = editions.value.groups;
  assert.equal(group.identifier.value, "9780593135204");
  assert.equal(group.workIdentifiers[0].scheme, "openLibraryWork");
  assert.equal(group.editions[0].mediaKind, "audio");
  assert.equal(group.otherIdentifiers[0].value, "9780593395561");

  const noGroups = decodeReply(
    await invoke("MetadataProvider", "editions", W.MetadataProviderEditionsParamsCodec, {
      params: { identifiers: [{ scheme: "isbn", value: "wrapped" }], mediaKinds: [] },
    }),
    W.MetadataProviderEditionsResultsCodec,
  );
  assert.equal(noGroups.kind, "err", "a reply without groups is an error, not an empty answer");
  assert.equal(noGroups.value.code, "internal");

  const passages = decodeReply(
    await invoke("MetadataProvider", "passages", W.MetadataProviderPassagesParamsCodec, {
      params: {
        identifiers: [{ scheme: "openLibraryWork", value: "OL21745884W" }],
        languages: ["en"],
      },
    }),
    W.MetadataProviderPassagesResultsCodec,
  );
  assert.equal(passages.kind, "ok");
  assert.equal(passages.value.passages.length, 1);
  assert.equal(passages.value.passages[0].kind, "plot");
  assert.equal(passages.value.passages[0].revision, "7");
  assert.equal(passages.value.passages[0].licence, "CC-BY-SA-4.0");

  const noPassages = decodeReply(
    await invoke("MetadataProvider", "passages", W.MetadataProviderPassagesParamsCodec, {
      params: { identifiers: [{ scheme: "isbn", value: "wrapped" }], languages: [] },
    }),
    W.MetadataProviderPassagesResultsCodec,
  );
  assert.equal(noPassages.kind, "err", "a reply without passages is an error, not an empty answer");
  assert.equal(noPassages.value.code, "internal");

  const person = decodeReply(
    await invoke("MetadataProvider", "person", W.MetadataProviderPersonParamsCodec, {
      params: {
        name: "Andy Weir",
        roles: ["author"],
        ids: [{ source: "audible", value: "B00G0WYW92", marketplace: "us" }],
        workIdentifiers: [{ scheme: "openLibraryWork", value: "OL21745884W" }],
        languages: ["en"],
      },
    }),
    W.MetadataProviderPersonResultsCodec,
  );
  assert.equal(person.kind, "ok");
  assert.equal(person.value.biographies[0].text, "Andy Weir writes.");
  assert.equal(person.value.biographies[0].licence, "CC-BY-SA-4.0");
  assert.equal(person.value.biographies[0].sourceUrl, undefined);
  assert.equal(person.value.pictures[0].credit, "B00G0WYW92");

  const noPictures = decodeReply(
    await invoke("MetadataProvider", "person", W.MetadataProviderPersonParamsCodec, {
      params: {
        name: "wrapped",
        roles: ["narrator"],
        ids: [],
        workIdentifiers: [],
        languages: [],
      },
    }),
    W.MetadataProviderPersonResultsCodec,
  );
  assert.equal(noPictures.kind, "err", "a reply without pictures is an error, not an empty answer");
  assert.equal(noPictures.value.code, "internal");
}

// --- AiModels -------------------------------------------------------------

{
  const health = decodeReply(
    await invoke("AiModels", "health", W.AiModelsHealthParamsCodec, {}),
    W.AiModelsHealthResultsCodec,
  );
  assert.deepEqual(health, { kind: "ok", value: { ok: true, detail: "" } });

  const listed = decodeReply(
    await invoke("AiModels", "models", W.AiModelsModelsParamsCodec, {}),
    W.AiModelsModelsResultsCodec,
  );
  assert.equal(listed.kind, "ok");
  assert.deepEqual(listed.value.models, [
    {
      modelId: "tiny",
      task: "textEmbeddings",
      revision: "r1",
      dimensions: 2,
      maxTokens: 512,
      languages: ["en"],
      wordTimes: false,
    },
    {
      modelId: "ears",
      task: "speechToText",
      revision: "r2",
      languages: ["en"],
      maxAudioMs: 30000,
      wordTimes: true,
    },
  ]);

  // A speech-to-text run: the audio arrives as bytes, the words go back.
  const hear = async (samples) =>
    decodeReply(
      await invoke("AiModels", "run", W.AiModelsRunParamsCodec, {
        params: {
          model: "ears",
          input: {
            speechToText: {
              audio: packSpeechSamples(samples),
              language: "en",
              hints: ["Winston Smith"],
            },
          },
        },
      }),
      W.AiModelsRunResultsCodec,
    );
  const heard = await hear([1, -2, 300]);
  assert.equal(heard.kind, "ok");
  assert.deepEqual(calls.heard, {
    samples: [1, -2, 300],
    language: "en",
    hints: ["Winston Smith"],
  });
  assert.deepEqual(heard.value.output.speechToText, {
    text: "It was",
    words: [
      { text: "It", startMs: 0, endMs: 80 },
      { text: "was", startMs: 80, endMs: 160 },
    ],
    language: "en",
    revision: "r2",
    confidence: 93,
  });
  assert.equal(heard.value.output.textEmbeddings.vectors.length, 0, "no vectors beside the text");
  const noText = await hear([5]);
  assert.equal(noText.kind, "err", "an answer without text is the plugin's bug");
  assert.equal(noText.value.code, "internal");

  const run = async (model, texts, ctx = contextJson) =>
    decodeReply(
      await invoke(
        "AiModels",
        "run",
        W.AiModelsRunParamsCodec,
        {
          params: {
            model,
            input: { textEmbeddings: { texts: texts.map((text) => ({ text, role: "document" })) } },
          },
        },
        { ctx },
      ),
      W.AiModelsRunResultsCodec,
    );
  const ran = await run("tiny", ["ab", "abcd"]);
  assert.equal(ran.kind, "ok");
  const out = ran.value.output.textEmbeddings;
  assert.equal(out.dimensions, 2);
  assert.equal(out.revision, "r1");
  assert.deepEqual(unpackEmbeddingVectors(out.vectors, 2), [
    [2, 0],
    [4, 0],
  ]);
  const missing = await run("other", ["a"]);
  assert.equal(missing.kind, "err");
  assert.equal(missing.value.code, "not_found");
  const noBytes = await run("tiny", ["no bytes"]);
  assert.equal(noBytes.kind, "err", "an answer without vector bytes is the plugin's bug");
  assert.equal(noBytes.value.code, "internal");

  // The ai grant token becomes `env.AI`; the author never sees it.
  const aiCtx = JSON.stringify({ ...JSON.parse(contextJson), aiToken: "atok" });
  const called = await run("tiny", ["call"], aiCtx);
  assert.equal(called.kind, "ok");
  assert.deepEqual(calls.aiRun, {
    shape: [1, 2],
    data: [[0.5, -1]],
    model: "@embedder/tiny",
    revision: "r1",
    fallbacks: [0],
  });
  assert.equal(calls.aiRefused, "not_found", "host refusals reach the author typed");
  assert.equal(calls.aiUnnamed, "invalid_params", "a run without a model never leaves");
  assert.equal(calls.aiNoText, "invalid_params", "a run without text never leaves");
  assert.deepEqual(calls.aiHeard, {
    text: "It was",
    words: [
      { text: "It", startMs: 0, endMs: 80 },
      { text: "", startMs: 0, endMs: 0 },
    ],
    model: "@ears/ears",
    revision: "r2",
    language: "en",
    confidence: 93,
  });
  assert.deepEqual(calls.aiHeardBytes, {
    text: "",
    words: [],
    model: "@ears/ears",
    revision: "r2",
  });
  assert.equal(calls.aiNoAudio, "invalid_params", "a run without sample bytes never leaves");
  assert.equal(calls.aiBadHints, "invalid_params", "hints that are not strings never leave");
  assert.equal(granted.aiRuns.length, 4);
  assert.deepEqual(granted.aiRuns[2].body, {
    model: "@library/speech-to-text",
    input: {
      speechToText: {
        audio: Buffer.from(packSpeechSamples([1, -2, 300])).toString("base64"),
        hints: ["Winston Smith"],
        language: "en",
      },
    },
  });
  assert.deepEqual(granted.aiRuns[3].body, {
    model: "@ears/ears",
    input: { speechToText: { audio: "AQA=", hints: [] } },
  });
  assert.ok(granted.aiRuns.every((r) => r.auth === "Bearer atok"));
  assert.deepEqual(granted.aiRuns[0].body, {
    model: "@library/text-embeddings",
    input: { textEmbeddings: { texts: [{ text: "a query", role: "query" }] } },
  });

  // The bindings token becomes `env.ACTIVITY` and `env.PATRONS`, with the
  // parts the approved scopes name.
  assert.equal(calls.activity, undefined, "no token, no binding");
  const activityCtx = JSON.stringify({
    ...JSON.parse(aiCtx),
    bindingsToken: "bindtok",
    scopes: ["activity.wishlist:write", "activity.progress:read", "patrons:read", "patrons:write"],
  });
  assert.equal((await run("tiny", ["call"], activityCtx)).kind, "ok");
  assert.deepEqual(calls.activity, {
    parts: ["wishlist", "progress"],
    added: "saved",
    removed: "forbidden",
    followed: undefined,
    statuses: { entries: [{ workId: "w1", status: "reading" }] },
    patrons: { patrons: [{ patronId: "7", name: "Riley" }] },
    link: { url: "https://l/#t", expiresAtUnixMs: 1 },
    linked: ["7", undefined],
    unlinked: undefined,
    redeemed: ["7", undefined],
  });
  assert.ok(granted.activity.every((r) => r.auth === "Bearer bindtok"));
  const book = { asin: "B0X" };
  assert.deepEqual(
    granted.activity.map((r) => [r.path, r.body]),
    [
      [
        "/activity/change",
        { patronId: "7", change: { kind: "addWish", value: { book, title: "T" } } },
      ],
      ["/activity/change", { patronId: "7", change: { kind: "removeWish", value: book } }],
      ["/activity/list", { limit: 5, kind: "readingStatus" }],
      ["/patrons/list", {}],
      ["/patrons/link", { externalId: "9", label: "@riley" }],
      ["/patrons/linked", { externalId: "known" }],
      ["/patrons/linked", { externalId: "other" }],
      ["/patrons/unlink", { externalId: "9" }],
      ["/patrons/redeem", { kind: "patron", code: "ABCD-2345", externalId: "9", label: "@riley" }],
      ["/patrons/redeem", { kind: "library", codeHash: "h" }],
    ],
  );

  // The same token becomes `env.LIBRARY` and `env.DISCOVER`.
  assert.equal(calls.library, undefined, "no scope of theirs, no binding");
  const libraryCtx = JSON.stringify({
    ...JSON.parse(aiCtx),
    bindingsToken: "bindtok",
    scopes: [
      "library.books:read",
      "library.downloads:write",
      "library.fingerprints:read",
      "library.listings:read",
      "discover.search:read",
      "discover.shelves:read",
    ],
  });
  assert.equal((await run("tiny", ["call"], libraryCtx)).kind, "ok");
  assert.deepEqual(calls.library, {
    parts: [
      ["books", "downloads", "fingerprints", "listings"],
      ["search", "shelves"],
    ],
    walked: { books: [{ title: "/library/search" }] },
    book: { workId: "w1" },
    names: { names: [] },
    downloads: { downloads: [] },
    failed: { downloads: [] },
    asked: "queued",
    prints: { copies: [{ editionId: "e1" }] },
    listings: { listings: [{ editionId: "e1" }] },
    print: { bytes: Uint8Array.of(1, 0, 255), size: 9 },
    printEnd: { bytes: new Uint8Array(), size: 9 },
    stores: { books: [{ title: "/discover/search" }] },
    shelves: [{ shelfId: "new", title: "New", books: 3 }],
    shelf: { books: [{ title: "/discover/shelf" }] },
  });
  assert.ok(granted.library.every((r) => r.auth === "Bearer bindtok"));
  assert.deepEqual(
    granted.library.map((r) => [r.path, r.body]),
    [
      ["/library/search", {}],
      ["/library/get", { book }],
      ["/library/names", { kind: "series", limit: 5 }],
      ["/library/downloads", { state: "all" }],
      ["/library/downloads", { state: "failed" }],
      ["/library/request", { book, forPatron: "7" }],
      ["/library/fingerprints", {}],
      ["/library/listings", { limit: 3 }],
      ["/library/fingerprint", { digest: "ab", offset: 0 }],
      ["/library/fingerprint", { digest: "ab", offset: 9 }],
      ["/discover/search", { query: "wolf" }],
      ["/discover/shelves", { patronId: "7" }],
      ["/discover/shelf", { patronId: "7", shelfId: "new" }],
    ],
  );

  assert.throws(() => packEmbeddingVectors([[1, 2], [3]]), /differ in length/);
  assert.throws(() => unpackEmbeddingVectors(new Uint8Array(6), 2), /whole vectors/);
  assert.deepEqual([...packSpeechSamples([1, -2])], [1, 0, 254, 255]);
  assert.deepEqual([...unpackSpeechSamples(new Uint8Array([1, 0, 254, 255]))], [1, -2]);
  assert.throws(() => unpackSpeechSamples(new Uint8Array(3)), /whole samples/);
}

// --- Provisioning ---------------------------------------------------------

{
  const provision = async (token) =>
    decodeReply(
      await invoke("Provisioning", "provision", W.ProvisioningProvisionParamsCodec, {
        request: { grant: { kind: "apiToken", token }, inputsJson: '{"bucket":"books"}' },
      }),
      W.ProvisioningProvisionResultsCodec,
    );
  const done = await provision("tok");
  assert.deepEqual(calls.provision, {
    kind: "apiToken",
    token: "tok",
    inputs: { bucket: "books" },
    bucketBefore: "hi",
  });
  assert.deepEqual(done, {
    kind: "ok",
    value: {
      settingsJson: '{"bucket":"books","port":443,"tls":true}',
      secrets: [{ key: "access_key_id", value: "id-1234" }],
      summary: ["Created bucket books"],
    },
  });
  const bare = await provision("bare");
  assert.deepEqual(bare.value, { settingsJson: "{}", secrets: [], summary: [] });
  const refused = await provision("bad");
  assert.equal(refused.kind, "err");
  assert.equal(refused.value.code, "forbidden");

  const gone = decodeReply(
    await invoke("Provisioning", "deprovision", W.ProvisioningDeprovisionParamsCodec, {
      request: { grant: { kind: "none" } },
    }),
    W.ProvisioningDeprovisionResultsCodec,
  );
  assert.deepEqual(gone, { kind: "ok" });
  assert.equal(calls.deprovision, "none");
}

// --- ObservabilityDestination ---------------------------------------------

{
  const health = decodeReply(
    await invoke(
      "ObservabilityDestination",
      "health",
      W.ObservabilityDestinationHealthParamsCodec,
      {},
    ),
    W.ObservabilityDestinationHealthResultsCodec,
  );
  assert.deepEqual(health, { kind: "ok", value: { ok: true, detail: "" } });

  const batch = (text) => ({
    signal: "logs",
    encoding: "otlpJson",
    body: new TextEncoder().encode(text),
    recordCount: 3,
    attempt: 1,
    firstTimeUnixNano: 1_796_810_400_000_000_001n,
    lastTimeUnixNano: 18_446_744_073_709_551_615n,
  });
  const send = async (text) =>
    decodeReply(
      await invoke("ObservabilityDestination", "logs", W.ObservabilityDestinationLogsParamsCodec, {
        batch: batch(text),
      }),
      W.ObservabilityDestinationLogsResultsCodec,
    );
  assert.deepEqual(await send("{}"), { kind: "ok", value: { kind: "ok" } });
  assert.equal(calls.observabilityLogs.recordCount, 3);
  assert.equal(
    calls.observabilityLogs.firstTimeUnixNano,
    1_796_810_400_000_000_001n,
    "nanoseconds past 2^53 keep every digit",
  );
  assert.equal(calls.observabilityLogs.lastTimeUnixNano, 18_446_744_073_709_551_615n);
  assert.equal(new TextDecoder().decode(calls.observabilityLogs.body), "{}");
  assert.deepEqual(await send("partial"), {
    kind: "ok",
    value: { kind: "partial", value: { rejectedRecords: 2, message: "too old" } },
  });
  assert.deepEqual(await send("retry"), {
    kind: "ok",
    value: { kind: "retry", value: { retryAfterMs: 1500, message: "busy" } },
  });
  assert.deepEqual(await send("fail"), { kind: "ok", value: { kind: "failed", value: "bad key" } });
  const garbage = await send("garbage");
  assert.equal(garbage.kind, "err");
  assert.equal(garbage.value.code, "internal");

  // A signal the plugin did not implement answers `unsupported`.
  const traces = decodeReply(
    await invoke(
      "ObservabilityDestination",
      "traces",
      W.ObservabilityDestinationTracesParamsCodec,
      {
        batch: { ...batch("{}"), signal: "traces" },
      },
    ),
    W.ObservabilityDestinationTracesResultsCodec,
  );
  assert.equal(traces.kind, "err");
  assert.equal(traces.value.code, "unsupported");

  // A store's data points reach its `dataPoints` handler.
  const points = decodeReply(
    await invoke(
      "ObservabilityDestination",
      "dataPoints",
      W.ObservabilityDestinationDataPointsParamsCodec,
      {
        batch: { ...batch("points"), signal: "dataPoints" },
      },
    ),
    W.ObservabilityDestinationDataPointsResultsCodec,
  );
  assert.deepEqual(points, { kind: "ok", value: { kind: "ok" } });
  assert.equal(calls.observabilityDataPoints.signal, "dataPoints");

  const query = async (sql, maxRows) =>
    decodeReply(
      await invoke(
        "ObservabilityDestination",
        "query",
        W.ObservabilityDestinationQueryParamsCodec,
        {
          request: {
            sql,
            startTimeUnixNano: 1_796_810_400_000_000_003n,
            endTimeUnixNano: 1_796_810_400_000_000_005n,
            maxRows,
            pagedOutKeys: ["after:0000000000000002-7"],
          },
        },
      ),
      W.ObservabilityDestinationQueryResultsCodec,
    );
  const rows = await query("SELECT 1", 1);
  assert.equal(rows.kind, "ok");
  assert.deepEqual(rows.value.columns, ["sql", "max"]);
  assert.equal(new TextDecoder().decode(rows.value.rows), '[["SELECT 1",1]]');
  assert.equal(rows.value.truncated, true);
  assert.deepEqual(rows.value.omittedKeys, []);
  assert.equal(calls.observabilityQuery.startTimeUnixNano, 1_796_810_400_000_000_003n);
  assert.equal(calls.observabilityQuery.endTimeUnixNano, 1_796_810_400_000_000_005n);
  const omit = await query("omit", 5);
  assert.deepEqual(omit.value.omittedKeys, ["after:0000000000000002-7"]);
  const text = await query("text", 5);
  assert.equal(new TextDecoder().decode(text.value.rows), "[[1,2]]");
  assert.equal(text.value.truncated, false);
  const refused = await query("refuse", 5);
  assert.equal(refused.kind, "err");
  assert.equal(refused.value.code, "invalid_params");

  const hot = async (table) =>
    decodeReply(
      await invoke(
        "ObservabilityDestination",
        "hotRows",
        W.ObservabilityDestinationHotRowsParamsCodec,
        {
          request: {
            tables: [table],
            startTimeUnixNano: 1_796_810_400_000_000_007n,
            endTimeUnixNano: 0n,
            maxBytes: 40960,
          },
        },
      ),
      W.ObservabilityDestinationHotRowsResultsCodec,
    );
  const held = await hot("logs");
  assert.equal(held.kind, "rows");
  assert.equal(held.value.tables[0].table, "logs");
  assert.deepEqual(
    Array.from(held.value.tables[0].parquet),
    [80, 65, 82, 49],
    "the Parquet bytes survive /invoke",
  );
  assert.deepEqual(held.value.skipKeys, ["after:0000000000000001-3"]);
  assert.equal(calls.observabilityHotRows.startTimeUnixNano, 1_796_810_400_000_000_007n);
  assert.equal(calls.observabilityHotRows.endTimeUnixNano, 0n);
  assert.equal((await hot("spans")).kind, "pagedOut");
  assert.deepEqual(await hot("files"), {
    kind: "pagedOutFiles",
    value: { keys: ["after:0000000000000001-3"] },
  });
  for (const table of ["badFiles", "noFiles"]) {
    const bad = await hot(table);
    assert.equal(bad.kind, "err", table);
    assert.equal(bad.value.code, "internal", table);
  }
  // The author's own error keeps its code and message.
  const failed = await hot("metrics");
  assert.equal(failed.kind, "err");
  assert.equal(failed.value.code, "unavailable");
  assert.equal(failed.value.message, "disk write failed");
  const odd = await hot("other");
  assert.equal(odd.kind, "err");
  assert.equal(odd.value.code, "internal");
  // A malformed rows answer is refused, not read as "no rows".
  for (const table of ["bad", "badKeys", "noValue", "primitive"]) {
    const malformed = await hot(table);
    assert.equal(malformed.kind, "err", table);
    assert.equal(malformed.value.code, "internal", table);
  }
  const empty = await hot("empty");
  assert.equal(empty.kind, "rows");
  assert.equal(empty.value.tables.length, 0);
}

// --- Notifier -------------------------------------------------------------

{
  const health = decodeReply(
    await invoke("Notifier", "health", W.NotifierHealthParamsCodec, {}),
    W.NotifierHealthResultsCodec,
  );
  assert.deepEqual(health, { kind: "ok", value: { ok: true, detail: "" } });

  const message = (title) => ({
    notificationId: "ntf-9",
    notificationType: "job_failed",
    severity: "warning",
    title,
    text: "body",
    fields: [{ name: "job", value: "scan" }],
    alertAction: "none",
    sensitive: false,
  });
  const destination = { kind: "channel", destinationId: "dst-1", addressJson: "" };
  const send = async (title, ctx = contextJson) =>
    decodeReply(
      await invoke(
        "Notifier",
        "send",
        W.NotifierSendParamsCodec,
        { params: { message: message(title), destination } },
        { ctx },
      ),
      W.NotifierSendResultsCodec,
    );
  const sent = await send("hello");
  assert.deepEqual(sent, {
    kind: "ok",
    value: { providerId: "channel:dst-1:body", state: "accepted", recipients: [] },
  });
  const placed = await send("placed");
  assert.equal(placed.value.place, "chat:room:1", "the place reaches the host");
  const silent = await send("silent");
  assert.equal(silent.kind, "ok", "no provider id is still delivered");
  assert.equal(silent.value.providerId ?? "", "");
  const limited = await send("slow down");
  assert.equal(limited.kind, "err");
  assert.equal(limited.value.code, "rate_limited");
  // Across an RPC hop that drops an error's own properties, the settled
  // failure still carries its details.
  assert.deepEqual(JSON.parse(limited.value.details), { retryAfterMs: 5000 });

  // The notify grant token becomes `env.NOTIFY`; the author never sees it.
  // (The shared context's `NOTIFY` queue producer is dropped: a manifest
  // with notification types cannot also name a binding `NOTIFY`.)
  const { queues: _queues, ...withoutQueues } = JSON.parse(contextJson);
  const notifyCtx = JSON.stringify({ ...withoutQueues, notifyToken: "ntok" });
  const raised = await send("raise", notifyCtx);
  assert.equal(raised.kind, "ok");
  assert.deepEqual(calls.raised, { notificationId: "ntf-1" });
  assert.equal(calls.raiseRefused, "invalid_params", "host refusals reach the author typed");
  assert.equal(calls.raiseEmpty, "invalid_params", "a raise without a type never leaves");
  assert.equal(granted.raises.length, 2);
  assert.ok(granted.raises.every((r) => r.auth === "Bearer ntok"));
  assert.deepEqual(granted.raises[0].body, {
    notificationType: "sync_failed",
    fields: [
      { name: "account", value: "acct" },
      { name: "pages", value: "3" },
    ],
    linkPath: "/books/42",
    alertAction: "none",
  });

  // A notifier's later reports go through the same grant.
  const told = await send("report", notifyCtx);
  assert.equal(told.kind, "ok");
  assert.deepEqual(calls.reported, { recorded: 1, ignored: 0, unmatched: ["ev-2"] });
  assert.equal(calls.reportRefused, "forbidden");
  assert.equal(calls.reportEmpty, "invalid_params", "an empty report never leaves");
  assert.equal(granted.reports.length, 2);
  assert.equal(granted.reports[0].auth, "Bearer ntok");
  assert.deepEqual(granted.reports[0].body, {
    reports: [
      { eventId: "ev-1", kind: "bounced", message: "m-1", code: "5.1.1", occurredAtMs: 0 },
      { eventId: "ev-2", kind: "delivered", message: "m-2", occurredAtMs: 7 },
    ],
  });

  // Each recipient's own result, and an answer that never came, reach the host.
  const split = await send("split");
  assert.equal(split.value.messageId, "<m-1@example.com>");
  assert.deepEqual(
    split.value.recipients.map((r) => [r.recipient, r.state, r.code ?? ""]),
    [
      ["k1", "accepted", ""],
      ["k2", "rejected", "550"],
    ],
  );
  assert.equal((await send("lost")).value.state, "ambiguous");

  const validate = async (addressJson) =>
    decodeReply(
      await invoke("Notifier", "validateDestination", W.NotifierValidateDestinationParamsCodec, {
        params: { addressJson },
      }),
      W.NotifierValidateDestinationResultsCodec,
    );
  const ok = await validate('{"email":"Ada@Example.com"}');
  assert.deepEqual(ok, {
    kind: "ok",
    value: { addressJson: '{"email":"ada@example.com"}', label: "a***@example.com" },
  });
  const refused = await validate("{}");
  assert.equal(refused.kind, "err");
  assert.equal(refused.value.code, "invalid_params");
  const noAddress = await validate('{"email":"bad"}');
  assert.equal(noAddress.kind, "err", "an answer without addressJson is the plugin's bug");
  assert.equal(noAddress.value.code, "internal");
}

// --- MetadataFiles --------------------------------------------------------

{
  const health = decodeReply(
    await invoke("MetadataFiles", "health", W.MetadataFilesHealthParamsCodec, {}),
    W.MetadataFilesHealthResultsCodec,
  );
  assert.deepEqual(health, { kind: "ok", value: { ok: true, detail: "" } });

  const parsed = decodeReply(
    await invoke("MetadataFiles", "parse", W.MetadataFilesParseParamsCodec, {
      params: { dialect: "txt", fileName: "desc.txt", bytes: new TextEncoder().encode("hi") },
    }),
    W.MetadataFilesParseResultsCodec,
  );
  assert.equal(parsed.kind, "ok");
  assert.deepEqual(parsed.value.record.present, ["title", "credits"]);
  assert.equal(parsed.value.record.title, "txt:desc.txt:hi");
  assert.deepEqual(parsed.value.record.creditRoles, ["narrator"]);

  const bare = decodeReply(
    await invoke("MetadataFiles", "parse", W.MetadataFilesParseParamsCodec, {
      params: { dialect: "txt", fileName: "desc.txt", bytes: new TextEncoder().encode("bare") },
    }),
    W.MetadataFilesParseResultsCodec,
  );
  assert.equal(bare.kind, "err", "a return without `present` is not a record");
  assert.equal(bare.value.code, "internal");

  const render = async (dialect) =>
    decodeReply(
      await invoke("MetadataFiles", "render", W.MetadataFilesRenderParamsCodec, {
        params: {
          dialect,
          record: { present: ["title"], title: "Dune" },
          fields: ["title"],
          existing: new TextEncoder().encode("old"),
        },
      }),
      W.MetadataFilesRenderResultsCodec,
    );
  const text = await render("txt");
  assert.equal(text.kind, "ok");
  assert.equal(new TextDecoder().decode(text.value.bytes), "title=Dune|3", "a string is UTF-8");
  const bytes = await render("bytes");
  assert.equal(new TextDecoder().decode(bytes.value.bytes), "raw");
  const number = await render("number");
  assert.equal(number.kind, "err", "only bytes or a string render");
  assert.equal(number.value.code, "internal");
}

// --- MediaDownloader --------------------------------------------------------

{
  const health = decodeReply(
    await invoke("MediaDownloader", "health", W.MediaDownloaderHealthParamsCodec, {}),
    W.MediaDownloaderHealthResultsCodec,
  );
  assert.deepEqual(health, { kind: "ok", value: { ok: true, detail: "" } });

  granted.requests.length = 0;
  granted.puts = [];
  const fetched = decodeReply(
    await invoke(
      "MediaDownloader",
      "downloadMedia",
      W.MediaDownloaderDownloadMediaParamsCodec,
      {
        params: {
          urls: ["https://a.example/1.jpg", "https://a.example/missing.jpg", "https://b.example/3"],
          maxBytes: 1024,
        },
        sink: "sink",
      },
      { caps: [{ kind: "destination", token: "tok-sink" }] },
    ),
    W.MediaDownloaderDownloadMediaResultsCodec,
  );
  assert.equal(fetched.kind, "ok");
  assert.deepEqual(
    fetched.value.downloads.map((i) => [i.url, i.stored, i.error ?? ""]),
    [
      ["https://a.example/1.jpg", true, ""],
      ["https://a.example/missing.jpg", false, "HTTP 404"],
      ["https://b.example/3", true, ""],
    ],
  );
  assert.deepEqual(
    granted.puts.map((p) => [p.key, new TextDecoder().decode(p.bytes)]),
    [
      ["0", "img:0"],
      ["2", "img:2"],
    ],
    "bodies go to the sink under their index",
  );
  const put = granted.requests.find((r) => r.path === "/put");
  assert.equal(put.headers.Authorization, "Bearer tok-sink");
  assert.equal(put.headers["content-type"], "image/jpeg");

  const wrapped = decodeReply(
    await invoke(
      "MediaDownloader",
      "downloadMedia",
      W.MediaDownloaderDownloadMediaParamsCodec,
      { params: { urls: ["https://wrapped.example/"], maxBytes: 1 }, sink: "sink" },
      { caps: [{ kind: "destination", token: "tok-sink" }] },
    ),
    W.MediaDownloaderDownloadMediaResultsCodec,
  );
  assert.equal(wrapped.kind, "err");
  assert.equal(wrapped.value.code, "internal");
  assert.match(wrapped.value.message, /DownloadResult\[\]/);

  granted.requests.length = 0;
  const conditional = decodeReply(
    await invoke(
      "MediaDownloader",
      "downloadMedia",
      W.MediaDownloaderDownloadMediaParamsCodec,
      { params: { urls: ["https://conditional.example/"], maxBytes: 1 }, sink: "sink" },
      { caps: [{ kind: "destination", token: "tok-sink" }] },
    ),
    W.MediaDownloaderDownloadMediaResultsCodec,
  );
  assert.equal(conditional.kind, "ok");
  assert.equal(conditional.value.downloads[0].error, "refused");
  assert.equal(
    granted.requests.filter((r) => r.path === "/put").length,
    0,
    "a conditional write never reaches the granted channel",
  );

  const noSink = decodeReply(
    await invoke("MediaDownloader", "downloadMedia", W.MediaDownloaderDownloadMediaParamsCodec, {
      params: { urls: ["https://a.example/1.jpg"], maxBytes: 1 },
    }),
    W.MediaDownloaderDownloadMediaResultsCodec,
  );
  assert.equal(noSink.kind, "err");
  assert.equal(noSink.value.code, "invalid_params");
}

// --- Transport failures ---------------------------------------------------

{
  const unknown = await invoke("ContentSource", "bogus", W.ContentSourceHealthParamsCodec, {});
  assert.equal(unknown.status, 400);
  assert.equal(unknown.error.code, "invalid_params");
  const unknownIface = await invoke("Nope", "health", W.ContentSourceHealthParamsCodec, {});
  assert.equal(unknownIface.status, 400);
  const proto = await invoke("ContentSource", "constructor", W.ContentSourceHealthParamsCodec, {});
  assert.equal(proto.status, 400, "prototype keys are not methods");
  const streamRoute = await invoke("Destination", "get", W.DestinationHeadParamsCodec, {
    key: "k",
  });
  assert.equal(streamRoute.status, 400, "get/put stay stream routes");

  const missingBinding = await invoke(
    "RemoteLibrary",
    "health",
    W.RemoteLibraryHealthParamsCodec,
    {},
  );
  assert.equal(missingBinding.status, 404);
  assert.equal(missingBinding.error.code, "unsupported");

  const malformed = await adapter.invoke(
    "ContentSource",
    "health",
    contextJson,
    null,
    null,
    new Uint8Array([1, 2, 3]),
  );
  assert.equal(malformed.status, 400);
  const badContext = await adapter.invoke(
    "ContentSource",
    "health",
    "{not json",
    null,
    null,
    W.encodeMessage(W.ContentSourceHealthParamsCodec, {}),
  );
  assert.equal(badContext.status, 400);

  const noPlugin = new Adapter({}, { ...env, PLUGIN: undefined });
  const unavailable = await noPlugin.invoke(
    "EventConsumer",
    "event",
    contextJson,
    null,
    null,
    W.encodeMessage(W.EventConsumerEventParamsCodec, { batch: { events: [] } }),
  );
  assert.equal(unavailable.status, 500);
  assert.equal(unavailable.error.code, "unavailable");

  // The dispatcher itself throws `InvokeError`; the adapter turns it into the plain failure value.
  await assert.rejects(
    () =>
      dispatchInvoke("ContentSource", "bogus", undefined, [], null, new Uint8Array(), {
        author: () => env.PLUGIN,
        named: () => undefined,
        bindContext: (ctx) => ctx ?? {},
        importCap: () => undefined,
      }),
    (err) => err instanceof InvokeError && err.status === 400 && err.wireCode === "invalid_params",
  );
}

// --- Embed parity ---------------------------------------------------------

{
  const embed = await import(join(root, "../embed/bookclerk_plugin.js"));
  assert.equal(typeof embed.wrapPluginFromBinding, "function");
  assert.equal(typeof embed.InvokeError, "function");
  const EmbedAdapter = embed.wrapPluginFromBinding();
  const embedAdapter = new EmbedAdapter(
    {},
    { ...env, PLUGIN_STOREFRONT: new embed.StorefrontEntrypoint({}, {}) },
  );
  const reply = await embedAdapter.invoke(
    "ContentSource",
    "health",
    contextJson,
    null,
    null,
    W.encodeMessage(W.ContentSourceHealthParamsCodec, {}),
  );
  assert.deepEqual(decodeReply(reply, W.ContentSourceHealthResultsCodec), {
    kind: "ok",
    value: { ok: true, detail: "" },
  });
}

console.log("adapter /invoke dispatch ok");
