/**
 * The entrypoint glue, the change feed and the guided setup: settings and
 * secrets, the declared features, a staged write and its commit through
 * the `storage` entrypoint, changes read from the notification queue, and
 * the setup creating the bucket and minting its token.
 */

import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";

import { createTestKv } from "../node_modules/@bookclerk/plugin-sdk/dist/testkit-bindings.js";
import { PluginError } from "./sdk.ts";
import {
  ACCOUNT,
  BUCKET,
  FakeR2,
  KEY_ID,
  QUEUE,
  QUEUE_TOKEN,
  SECRET,
  installDigestStream,
  sha256,
} from "./fake-r2.ts";

installDigestStream();

const { default: Plugin, Provisioning, Storage } = await import("../src/index.ts");
const { RPC_FEATURES, destinationFrom, provisioningFrom } = await import("../src/destination.ts");
const { CloudflareQueue } = await import("../src/queue.ts");
const { R2Provisioning, endpointFor, grantToken, parseJurisdiction } =
  await import("../src/provision.ts");

/** UTF-8 bytes. */
const bytes = (text: string): Uint8Array<ArrayBuffer> => new TextEncoder().encode(text);
/** A one-chunk stream. */
const stream = (data: Uint8Array<ArrayBuffer>): ReadableStream<Uint8Array> =>
  new Blob([data]).stream();

let r2: FakeR2;

beforeEach(() => {
  r2 = new FakeR2();
});

/** Bindings for one instance. */
function env(config: Record<string, unknown> = {}, secrets: Record<string, string> = {}): never {
  return {
    CONFIG: { account_id: ACCOUNT, bucket: BUCKET, prefix: "library/", ...config },
    SECRETS: { access_key_id: KEY_ID, secret_access_key: SECRET, ...secrets },
    KV: createTestKv({ maxValueBytes: 1 << 20 }),
  } as never;
}

/** Asserts a call throws a plugin error code. */
function throwsWith(run: () => unknown, code: string, match: RegExp): void {
  assert.throws(run, (err: unknown) => {
    assert.ok(err instanceof PluginError, String(err));
    assert.equal(err.code, code, err.message);
    assert.match(err.message, match);
    return true;
  });
}

/** Asserts a promise rejects with a plugin error code. */
async function rejectsWith(promise: Promise<unknown>, code: string, match?: RegExp): Promise<void> {
  await assert.rejects(promise, (err: unknown) => {
    assert.ok(err instanceof PluginError, String(err));
    assert.equal(err.code, code, err.message);
    if (match !== undefined) assert.match(err.message, match);
    return true;
  });
}

test("bad settings and secrets are refused before anything is sent", () => {
  const refused = (e: never, match: RegExp) => {
    throwsWith(() => destinationFrom(e, r2.fetch), "invalid_params", match);
  };
  refused(env({ account_id: "nope" }), /account id/);
  refused(env({ account_id: undefined }), /account id/);
  refused(env({ bucket: " " }), /bucket is not set/);
  refused(env({ jurisdiction: "apac" }), /jurisdiction/);
  refused({ CONFIG: { account_id: ACCOUNT, bucket: BUCKET }, SECRETS: {} } as never, /access key/);
  refused(env({ notification_queue_id: QUEUE }), /queue API token/);
  refused(env({ notification_queue_id: "my-queue" }), /32-hex-digit/);
  refused(env({ notification_queue_id: QUEUE }, { queue_api_token: "bad token" }), /API token/);
  refused(env({ prefix: "a\u0000/" }), /prefix/);
  assert.equal(r2.seen.length, 0);
  assert.ok(
    destinationFrom(
      env({ jurisdiction: "eu", notification_queue_id: QUEUE }, { queue_api_token: QUEUE_TOKEN }),
      r2.fetch,
    ),
  );
});

test("jurisdictions pick the endpoint", () => {
  assert.equal(endpointFor(ACCOUNT, "default"), `https://${ACCOUNT}.r2.cloudflarestorage.com`);
  assert.equal(endpointFor(ACCOUNT, "eu"), `https://${ACCOUNT}.eu.r2.cloudflarestorage.com`);
  assert.equal(
    endpointFor(ACCOUNT, "fedramp"),
    `https://${ACCOUNT}.fedramp.r2.cloudflarestorage.com`,
  );
  assert.equal(parseJurisdiction(undefined), "default");
  assert.equal(parseJurisdiction("eu"), "eu");
  assert.equal(parseJurisdiction("apac"), null);
});

test("describe declares what R2 does natively", async () => {
  const described = await new Plugin({} as never, {} as never).describe();
  assert.equal(described.displayName, "Cloudflare R2");
  for (const feature of [
    "rpc.scalarLimits",
    "rpc.streams",
    "storage.copy",
    "storage.translateKeys",
    "storage.conditionalWrite",
    "storage.deleteIfMatch",
    "storage.changes",
  ]) {
    assert.ok(described.rpcFeatures?.includes(feature), feature);
  }
  assert.ok(!RPC_FEATURES.includes("storage.checkedWrite"));
});

test("a staged write commits through the destination", async () => {
  const dest = destinationFrom(env(), r2.fetch);
  const staged = await dest.put("book/a.m4b", stream(bytes("audio")), {
    commitToken: "sc-1",
    stageOnly: true,
    contentType: "audio/mp4",
  });
  assert.equal(staged.bytesWritten, 5);
  assert.equal(r2.objects.has("library/book/a.m4b"), false, "a staged write is not published");
  const committed = await dest.commit("book/a.m4b", "sc-1");
  assert.equal(committed.bytesWritten, 5);
  const published = r2.objects.get("library/book/a.m4b");
  assert.equal(new TextDecoder().decode(published?.data), "audio");
  assert.equal(published?.meta["commit-token"], "sc-1");
  assert.equal(published?.meta["sha256"], sha256("audio"));
  assert.equal(
    [...r2.objects.keys()].filter((name) => name.includes(".bookclerk-stage")).length,
    0,
    "the stage is gone",
  );
  const again = await dest.commit("book/a.m4b", "sc-1");
  assert.equal(again.bytesWritten, 5);
  await dest.put("book/a.m4b", stream(bytes("v2")), { ifNoneMatch: true }).then(
    () => assert.fail("an existing object refuses ifNoneMatch"),
    (err: unknown) => {
      assert.ok(err instanceof PluginError && err.code === "conflict");
    },
  );
});

test("the storage entrypoint delegates every call to the destination", async (t) => {
  // The entrypoint sends with the isolate's own `fetch`; point it at the fake.
  t.mock.method(globalThis, "fetch", (input: string, init: RequestInit) => r2.fetch(input, init));
  const storage = new Storage({} as never, env() as never);
  await storage.put("k", stream(bytes("v")), {});
  assert.equal((await storage.head("k"))?.size, 1);
  assert.deepEqual(
    (await storage.list({})).objects.map((o) => o.key),
    ["k"],
  );
  const read = await storage.get("k");
  assert.equal(await new Response(read.body).text(), "v");
  assert.equal((await storage.copy("k", "k2")).bytesCopied, 1);
  await storage.delete("k2");
  assert.equal(await storage.head("k2"), null);
  await assert.rejects(
    storage.deleteIfMatch("k", (await storage.head("k"))?.etag ?? ""),
    /does not enforce If-Match/,
  );
  assert.equal((await storage.head("k"))?.size, 1, "R2 keeps what it cannot delete safely");
  await storage.put("s", stream(bytes("x")), { commitToken: "t", stageOnly: true });
  await storage.abortStage("s", "t");
  await storage.put("c", stream(bytes("x")), { commitToken: "t2", stageOnly: true });
  assert.equal((await storage.commit("c", "t2")).bytesWritten, 1);
  assert.deepEqual(await storage.translateKeys(["a"]), ["a"]);
  const page = await storage.changes({});
  assert.equal(page.complete, false);
  assert.equal(page.cursor, "none", "no queue: the host lists");
});

/** An R2 event notification body. */
function event(action: string, key: string, extra: Record<string, unknown> = {}): string {
  return JSON.stringify({
    account: ACCOUNT,
    action,
    bucket: BUCKET,
    object: { key, size: 5, eTag: "e1" },
    eventTime: "2026-11-30T12:00:00.000Z",
    ...extra,
  });
}

test("the feed reads the queue, acknowledges confirmed pages and hands back the rest", async () => {
  const dest = destinationFrom(
    env({ notification_queue_id: QUEUE }, { queue_api_token: QUEUE_TOKEN }),
    r2.fetch,
  );
  const start = await dest.changes({});
  assert.equal(start.complete, false, "the first page only gives the position");
  r2.queue = [
    { body: btoa(event("PutObject", "library/a.m4b")), leaseId: "l1", leased: false },
    { body: event("DeleteObject", "library/b.m4b"), leaseId: "l2", leased: false },
    { body: event("PutObject", "elsewhere/c"), leaseId: "l3", leased: false },
    { body: "not json", leaseId: "l4", leased: false },
  ];
  const page = await dest.changes({ cursor: start.cursor });
  assert.deepEqual(
    page.changes.map((c) => [c.key, c.kind, c.info?.etag]),
    [
      ["a.m4b", "upserted", '"e1"'],
      ["b.m4b", "removed", undefined],
    ],
  );
  assert.equal(page.complete, false, "an unreadable message means changes may be missed");
  assert.deepEqual(r2.acked, [], "nothing is acknowledged before the host confirms");
  const pull = r2.seen.find((r) => r.url.pathname.endsWith("/messages/pull"));
  assert.equal(pull?.headers["authorization"], `Bearer ${QUEUE_TOKEN}`);
  const asked = JSON.parse(new TextDecoder().decode(pull?.body)) as Record<string, number>;
  assert.equal(asked["batch_size"], 10);
  assert.ok((asked["visibility_timeout_ms"] ?? 0) > 0);
  const next = await dest.changes({ cursor: page.cursor });
  assert.deepEqual(r2.acked.sort(), ["l1", "l2", "l3", "l4"]);
  assert.deepEqual(next.changes, []);
  assert.equal(next.complete, true);
});

test("a long prefix keeps the feed's state key under the KV limit", async () => {
  const prefix = `${"p".repeat(500)}/`;
  const dest = destinationFrom(
    env({ prefix, notification_queue_id: QUEUE }, { queue_api_token: QUEUE_TOKEN }),
    r2.fetch,
  );
  const start = await dest.changes({});
  assert.equal(start.complete, false, "the first page only gives the position");
});

test("the queue client reports refusals and checks its settings", async () => {
  const queue = new CloudflareQueue({ account: ACCOUNT, queue: QUEUE, token: "wrong" }, r2.fetch);
  await rejectsWith(queue.receive(5), "forbidden", /HTTP 401 .*Authentication error/);
  const good = new CloudflareQueue(
    { account: ACCOUNT, queue: QUEUE, token: QUEUE_TOKEN },
    r2.fetch,
  );
  r2.queue = [{ body: event("PutObject", "library/a"), leaseId: "x", leased: false }];
  const received = await good.receive(50);
  assert.equal(received.messages.length, 1);
  assert.equal(received.missed, false);
  await good.release(["x"]);
  assert.deepEqual(r2.retried, ["x"]);
  await good.delete([]);
  await good.release([]);
  await good.delete(["x"]);
  assert.deepEqual(r2.acked, ["x"]);
  const garbled = new CloudflareQueue({ account: ACCOUNT, queue: QUEUE, token: QUEUE_TOKEN }, () =>
    Promise.resolve(new Response("<html>", { status: 200 })),
  );
  await rejectsWith(garbled.receive(1), "internal", /not JSON/);
  const down = new CloudflareQueue({ account: ACCOUNT, queue: QUEUE, token: QUEUE_TOKEN }, () =>
    Promise.reject(new Error("reset")),
  );
  await rejectsWith(down.receive(1), "unavailable", /reset/);
  const broken = new CloudflareQueue({ account: ACCOUNT, queue: QUEUE, token: QUEUE_TOKEN }, () =>
    Promise.resolve(new Response("oops", { status: 502 })),
  );
  await rejectsWith(broken.receive(1), "unavailable", /HTTP 502/);
  assert.throws(
    () => new CloudflareQueue({ account: "x", queue: QUEUE, token: "t" }, r2.fetch),
    /32 hex/,
  );
  assert.throws(
    () => new CloudflareQueue({ account: ACCOUNT, queue: QUEUE, token: "a b" }, r2.fetch),
    /token/,
  );
});

/** A setup with a pasted token. */
const grant = (token = "pasted-token") => ({ grant: { kind: "api_token", token } }) as never;

test("the setup creates the bucket and mints a token scoped to it", async () => {
  const setup = provisioningFrom(env({ account_id: "", jurisdiction: "eu" }, {}), r2.fetch);
  const done = await setup.provision(grant());
  const settings = JSON.parse(done.settingsJson) as Record<string, string>;
  assert.deepEqual(settings, { account_id: ACCOUNT, bucket: BUCKET, jurisdiction: "eu" });
  const minted = [...r2.tokens.entries()][0];
  assert.ok(minted !== undefined);
  const [id, token] = minted;
  assert.deepEqual(done.secrets, [
    { key: "access_key_id", value: id },
    { key: "secret_access_key", value: sha256(token.value) },
  ]);
  assert.deepEqual(token.body, {
    name: `Bookclerk ${BUCKET}`,
    policies: [
      {
        effect: "allow",
        permission_groups: [{ id: "c".repeat(32) }],
        resources: { [`com.cloudflare.edge.r2.bucket.${ACCOUNT}_eu_${BUCKET}`]: "*" },
      },
    ],
  });
  assert.deepEqual(done.summary, [
    `Created bucket ${BUCKET}`,
    `Created an API token that can read and write only ${BUCKET}`,
  ]);
  const create = r2.seen.find((r) => r.url.pathname.endsWith("/r2/buckets"));
  assert.equal(create?.headers["cf-r2-jurisdiction"], "eu");
  // A second setup reuses the bucket and deletes the first token.
  const again = provisioningFrom(env({}, { access_key_id: id }), r2.fetch);
  const second = await again.provision(grant());
  assert.deepEqual(second.summary, [
    `Using your existing bucket ${BUCKET}`,
    `Created an API token that can read and write only ${BUCKET}`,
    "Deleted the token an earlier setup created",
  ]);
  assert.equal(r2.tokens.has(id), false);
  // One whose earlier token is already gone says nothing about it.
  const third = await provisioningFrom(env({}, { access_key_id: id }), r2.fetch).provision(grant());
  assert.equal(third.summary.length, 2);
  // Deprovision deletes the token the setup recorded.
  const recorded = [...r2.tokens.keys()].at(-1) ?? "";
  await provisioningFrom(env({}, { access_key_id: recorded }), r2.fetch).deprovision(grant());
  assert.equal(r2.tokens.has(recorded), false);
  await provisioningFrom(env({}, { access_key_id: recorded }), r2.fetch).deprovision(grant());
  await provisioningFrom(env({}, { access_key_id: "not-a-token-id" }), r2.fetch).deprovision({
    grant: { kind: "none" },
  } as never);
});

test("the setup refuses what it cannot do", async () => {
  const setup = (config: Record<string, unknown> = {}, secrets: Record<string, string> = {}) =>
    provisioningFrom(env(config, secrets), r2.fetch);
  await rejectsWith(
    setup().provision({ grant: { kind: "none" } } as never),
    "invalid_params",
    /API token/,
  );
  await rejectsWith(setup({ bucket: "" }).provision(grant()), "invalid_params", /bucket name/);
  await rejectsWith(setup({ bucket: "Books" }).provision(grant()), "invalid_params", /lowercase/);
  await rejectsWith(
    setup({ jurisdiction: "apac" }).provision(grant()),
    "invalid_params",
    /jurisdiction/,
  );
  await rejectsWith(setup({ account_id: "nope" }).provision(grant()), "invalid_params", /32 hex/);
  await rejectsWith(
    setup().provision(grant("wrong")),
    "unauthorized",
    /could not create the bucket/,
  );
  r2.accounts = [];
  await rejectsWith(setup({ account_id: "" }).provision(grant()), "invalid_params", /no account/);
  r2.accounts = [
    { id: ACCOUNT, name: "a" },
    { id: "d".repeat(32), name: "b" },
  ];
  await rejectsWith(setup({ account_id: "" }).provision(grant()), "invalid_params", /2 accounts/);
  await rejectsWith(
    setup({ account_id: "" }).provision(grant("wrong")),
    "unauthorized",
    /list accounts/,
  );
  r2.canGrant = false;
  await rejectsWith(setup().provision(grant()), "forbidden", /cannot grant/);
  await rejectsWith(
    setup({}, { access_key_id: "e".repeat(32) }).deprovision({ grant: { kind: "none" } } as never),
    "unauthorized",
  );
  await rejectsWith(
    setup({ account_id: "" }, { access_key_id: "e".repeat(32) }).deprovision(grant()),
    "invalid_params",
    /not set/,
  );
  await rejectsWith(
    setup({ account_id: "zz" }, { access_key_id: "e".repeat(32) }).deprovision(grant()),
    "invalid_params",
  );
  await rejectsWith(
    setup({}, { access_key_id: "e".repeat(32) }).deprovision(grant("wrong")),
    "unauthorized",
    /delete the bucket's token/,
  );
  const down = new R2Provisioning(
    { config: { account_id: ACCOUNT, bucket: BUCKET }, secrets: {} },
    () => Promise.reject(new Error("reset")),
  );
  await rejectsWith(down.provision(grant()), "unavailable", /reset/);
  assert.equal(grantToken({ kind: "api_token", token: "  " } as never), null);
});

test("the provisioning entrypoint runs the setup with the isolate's fetch", async (t) => {
  t.mock.method(globalThis, "fetch", (input: string, init: RequestInit) => r2.fetch(input, init));
  const entry = new Provisioning({} as never, env() as never);
  const done = await entry.provision(grant());
  assert.equal(done.secrets.length, 2);
  const id = done.secrets[0]?.value ?? "";
  await new Provisioning({} as never, env({}, { access_key_id: id }) as never).deprovision(grant());
  assert.equal(r2.tokens.size, 0);
});

test("the main module exports only entrypoint classes", async () => {
  // workerd reads every named export of the main module as an entrypoint and
  // refuses to start the isolate when one is not a handler.
  const exports = await import("../src/index.ts");
  for (const [name, value] of Object.entries(exports)) {
    assert.equal(typeof value, "function", `export ${name} is not an entrypoint class`);
  }
});
