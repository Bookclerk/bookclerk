/**
 * The entrypoint glue, addressing and the change feed: settings, the
 * declared features, virtual-hosted and path-style requests, temporary
 * credentials, the write-condition probe on S3-compatible stores, the
 * `storage` entrypoint, and changes read from the SQS notification queue.
 */

import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";

import { createTestKv } from "../node_modules/@bookclerk/plugin-sdk/dist/testkit-bindings.js";
import { PluginError } from "./sdk.ts";
import {
  BUCKET,
  CUSTOM,
  ENDPOINT,
  FakeS3,
  KEY_ID,
  QUEUE_URL,
  SECRET,
  VIRTUAL,
  installDigestStream,
  sha256,
} from "./fake-s3.ts";

installDigestStream();

const { default: Plugin, Storage } = await import("../src/index.ts");
const { RPC_FEATURES, destinationFrom, endpointFor } = await import("../src/destination.ts");
const { SqsQueue, parseQueueUrl } = await import("../src/sqs.ts");

/** UTF-8 bytes. */
const bytes = (text: string): Uint8Array<ArrayBuffer> => new TextEncoder().encode(text);
/** A one-chunk stream. */
const stream = (data: Uint8Array<ArrayBuffer>): ReadableStream<Uint8Array> =>
  new Blob([data]).stream();

let s3: FakeS3;

beforeEach(() => {
  s3 = new FakeS3();
});

/** Bindings for one instance. */
function env(
  config: Record<string, unknown> = {},
  secrets: Record<string, string> = { access_key_id: KEY_ID, secret_access_key: SECRET },
  extra: Record<string, unknown> = {},
): never {
  return {
    CONFIG: { bucket: BUCKET, region: "us-east-1", prefix: "library/", ...config },
    SECRETS: secrets,
    KV: createTestKv({ maxValueBytes: 1 << 20 }),
    ...extra,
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

test("bad settings are refused before anything is sent", () => {
  const refused = (e: never, match: RegExp) => {
    throwsWith(() => destinationFrom(e, s3.fetch), "invalid_params", match);
  };
  refused(env({ bucket: " " }), /bucket is not set/);
  refused(env({ region: "US East" }), /region/);
  refused(env({ endpoint: "ftp://minio.lan" }), /http\(s\) origin/);
  refused(env({ endpoint: "https://minio.lan/path" }), /no path/);
  refused(env({ endpoint: "https://[" }), /not a URL/);
  refused(env({ prefix: "a\u0000/" }), /prefix/);
  refused(env({ notification_queue_url: "https://example.com/123456789012/q" }), /Amazon SQS/);
  refused(env({}, { access_key_id: KEY_ID }), /both/);
  assert.equal(s3.seen.length, 0);
  assert.ok(destinationFrom(env({ notification_queue_url: QUEUE_URL }), s3.fetch));
});

test("endpoints: Amazon S3 by region, or the operator's own", () => {
  assert.deepEqual(endpointFor(undefined, "eu-west-1"), {
    origin: "https://s3.eu-west-1.amazonaws.com",
    custom: false,
  });
  assert.equal(
    endpointFor(undefined, "cn-north-1").origin,
    "https://s3.cn-north-1.amazonaws.com.cn",
  );
  assert.deepEqual(endpointFor("minio.example.com", "us-east-1"), {
    origin: "https://minio.example.com",
    custom: true,
  });
  assert.equal(endpointFor("http://192.168.1.5:9000", "x").origin, "http://192.168.1.5:9000");
});

test("queue URLs must name an SQS queue", () => {
  assert.deepEqual(parseQueueUrl(QUEUE_URL), {
    url: QUEUE_URL,
    origin: "https://sqs.us-east-1.amazonaws.com",
    region: "us-east-1",
  });
  assert.equal(
    parseQueueUrl("https://eu-west-1.queue.amazonaws.com/123456789012/q.fifo").region,
    "eu-west-1",
  );
  assert.equal(
    parseQueueUrl("https://sqs.cn-north-1.amazonaws.com.cn/123456789012/q").region,
    "cn-north-1",
  );
  for (const [url, match] of [
    ["http://sqs.us-east-1.amazonaws.com/123456789012/q", /https/],
    ["https://sqs.us-east-1.amazonaws.com", /account and a queue/],
    ["https://sqs.us-east-1.amazonaws.com/123456789012", /account and a queue/],
    ["https://sqs.US.amazonaws.com/123456789012/q", /Amazon SQS/],
    ["https://sqs.us-east-1.amazonaws.com/1234/q", /12-digit/],
    ["https://sqs.us-east-1.amazonaws.com/123456789012/bad name", /queue name/],
    ["https://sqs.us-east-1.amazonaws.com/123456789012/.fifo", /queue name/],
    [`https://sqs.us-east-1.amazonaws.com/123456789012/${"q".repeat(81)}`, /queue name/],
  ] as const) {
    throwsWith(() => parseQueueUrl(url), "invalid_params", match);
  }
});

test("describe declares what the store does natively", async () => {
  const described = await new Plugin({} as never, {} as never).describe();
  assert.equal(described.displayName, "S3 / MinIO");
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

test("Amazon S3 is addressed virtual-hosted unless path style is forced", async () => {
  const virtual = destinationFrom(env(), s3.fetch);
  await virtual.put("a.m4b", stream(bytes("audio")), {});
  assert.equal(s3.objects.has("library/a.m4b"), true);
  assert.deepEqual(
    [...new Set(s3.s3Requests().map((r) => r.url.origin))],
    [VIRTUAL],
    "every request names the bucket in the host",
  );
  s3.seen.length = 0;
  const path = destinationFrom(env({ force_path_style: "true" }), s3.fetch);
  assert.equal((await path.head("a.m4b"))?.size, 5);
  assert.deepEqual([...new Set(s3.s3Requests().map((r) => r.url.origin))], [ENDPOINT]);
  assert.equal(s3.s3Requests()[0]?.url.pathname, `/${BUCKET}/library/a.m4b`);
});

test("temporary keys sign with their session token", async () => {
  s3.sessionToken = "session-token";
  const dest = destinationFrom(
    env({}, { access_key_id: KEY_ID, secret_access_key: SECRET, session_token: "session-token" }),
    s3.fetch,
  );
  await dest.put("t", stream(bytes("x")), {});
  assert.equal(s3.s3Requests()[0]?.headers["x-amz-security-token"], "session-token");
  const without = destinationFrom(env(), s3.fetch);
  await rejectsWith(without.head("t"), "forbidden", /session token/);
});

test("host values supply the key when the destination has none", async () => {
  const dest = destinationFrom(
    env(
      {},
      {},
      {
        HOST_ENV: { AWS_PROFILE: "books" },
        HOST_FILES: {
          "~/.aws/credentials": `[books]\naws_access_key_id = ${KEY_ID}\naws_secret_access_key = ${SECRET}\n`,
        },
      },
    ),
    s3.fetch,
  );
  await dest.put("h", stream(bytes("host")), {});
  assert.equal(new TextDecoder().decode(s3.objects.get("library/h")?.data), "host");
});

test("a store that enforces write conditions keeps them atomic after one probe", async () => {
  const dest = destinationFrom(env({ endpoint: CUSTOM }), s3.fetch);
  await dest.put("c", stream(bytes("one")), { ifNoneMatch: true });
  const probes = s3.s3Requests().filter((r) => r.url.pathname.includes(".bookclerk-probe/"));
  assert.ok(probes.length >= 6, "the probe ran");
  assert.equal(
    [...s3.objects.keys()].some((k) => k.includes(".bookclerk-probe/")),
    false,
    "the probe cleans up",
  );
  assert.equal(s3.uploads.size, 0, "the probe's upload is aborted");
  assert.equal(s3.s3Requests()[0]?.url.origin, CUSTOM, "custom endpoints may be http");
  assert.equal(s3.s3Requests()[0]?.url.pathname.startsWith(`/${BUCKET}/`), true, "path style");
  s3.seen.length = 0;
  await rejectsWith(dest.put("c", stream(bytes("two")), { ifNoneMatch: true }), "conflict");
  assert.equal(
    s3.s3Requests().filter((r) => r.url.pathname.includes(".bookclerk-probe/")).length,
    0,
    "the answer is kept",
  );
  const sent = s3.s3Requests().find((r) => r.method === "PUT");
  assert.equal(sent?.headers["if-none-match"], "*", "the service decides the condition");
  const enforced = await dest.put("d", stream(bytes("one")), { ifNoneMatch: true });
  assert.equal(enforced.conditionCheckedFirst, undefined, "an enforced condition is atomic");
});

test("a store that ignores write conditions gets checked writes", async () => {
  s3.ignoreConditions = true;
  const dest = destinationFrom(env({ endpoint: CUSTOM }), s3.fetch);
  await dest.put("c", stream(bytes("one")), { ifNoneMatch: true });
  s3.seen.length = 0;
  await rejectsWith(
    dest.put("c", stream(bytes("two")), { ifNoneMatch: true }),
    "conflict",
    /exists/,
  );
  assert.equal(s3.s3Requests().filter((r) => r.method === "PUT").length, 0, "nothing is written");
  const etag = s3.objects.get("library/c")?.etag ?? "";
  await rejectsWith(
    dest.put("c", stream(bytes("two")), { ifMatch: '"stale"' }),
    "conflict",
    /changed/,
  );
  const replaced = await dest.put("c", stream(bytes("two")), { ifMatch: etag });
  assert.equal(replaced.bytesWritten, 3);
  assert.equal(replaced.conditionCheckedFirst, true, "the host is told it was not atomic");
  const written = s3
    .s3Requests()
    .filter((r) => r.method === "PUT")
    .at(-1);
  assert.equal(written?.headers["if-match"], undefined, "no condition the store would drop");
});

test("a probe that cannot write its scratch object fails the write and is asked again", async () => {
  s3.failures.push(403);
  const dest = destinationFrom(env({ endpoint: CUSTOM }), s3.fetch);
  await rejectsWith(dest.put("c", stream(bytes("one")), { ifNoneMatch: true }), "forbidden");
  await dest.put("c", stream(bytes("one")), { ifNoneMatch: true });
  assert.equal(new TextDecoder().decode(s3.objects.get("library/c")?.data), "one");
});

/** Requests the fake saw for the delete probe's scratch objects. */
const deleteProbes = () =>
  s3.s3Requests().filter((r) => r.url.pathname.includes("/.bookclerk-probe/delete-"));

test("Amazon S3 deletes only the listed version, without a probe", async () => {
  const dest = destinationFrom(env(), s3.fetch);
  await dest.put("drop/a.m4b", stream(bytes("one")), {});
  const listed = (await dest.list({ prefix: "drop/" })).objects[0]?.etag ?? "";
  // An upload that lands after every check the guest could make, as the
  // delete reaches the service.
  s3.beforeDelete = (key) => {
    s3.beforeDelete = null;
    s3.store(key, bytes("newer upload"));
  };
  await rejectsWith(dest.deleteIfMatch("drop/a.m4b", listed), "conflict", /kept/);
  assert.equal(
    new TextDecoder().decode(s3.objects.get("library/drop/a.m4b")?.data),
    "newer upload",
  );
  const sent = s3.s3Requests().find((r) => r.method === "DELETE");
  assert.equal(sent?.headers["if-match"], listed, "the service decides the condition");
  const now = s3.objects.get("library/drop/a.m4b")?.etag ?? "";
  await dest.deleteIfMatch("drop/a.m4b", now);
  assert.equal(s3.objects.size, 0);
  await dest.deleteIfMatch("drop/a.m4b", now);
  assert.equal(deleteProbes().length, 0);
});

test("a delete whose reply was lost still counts as done", async () => {
  const dest = destinationFrom(env(), async (input, init) => {
    const reply = await s3.fetch(input, init);
    if (init.method === "DELETE" && !lost) {
      lost = true;
      return new Response(null, { status: 503 });
    }
    return reply;
  });
  let lost = false;
  await dest.put("a", stream(bytes("one")), {});
  await dest.deleteIfMatch("a", s3.objects.get("library/a")?.etag ?? "");
  assert.equal(lost, true);
  assert.equal(s3.objects.has("library/a"), false);
});

test("only one plain ETag may condition a delete", async () => {
  const dest = destinationFrom(env(), s3.fetch);
  const kept = s3.store("library/a", bytes("one"));
  s3.store("library/b", bytes("two"));
  for (const etag of ["", 'W/"x"', `"x", ${kept.etag}`, '"a\nb"']) {
    await rejectsWith(dest.deleteIfMatch("a", etag), "invalid_params");
  }
  // A star is sent as the ETag `"*"`, never as "any version".
  await rejectsWith(dest.deleteIfMatch("a", "*"), "conflict");
  assert.equal(s3.objects.has("library/a"), true);
});

test("a refused delete reports why and keeps the object", async () => {
  const dest = destinationFrom(env(), s3.fetch);
  const { etag } = s3.store("library/a", bytes("one"));
  s3.failures.push(403);
  await rejectsWith(dest.deleteIfMatch("a", etag), "forbidden");
  assert.equal(s3.objects.has("library/a"), true);
});

test("a compatible store that enforces delete conditions is trusted after one probe", async () => {
  const dest = destinationFrom(env({ endpoint: CUSTOM }), s3.fetch);
  const { etag } = s3.store("library/a", bytes("one"));
  await rejectsWith(dest.deleteIfMatch("a", '"stale"'), "conflict");
  assert.ok(deleteProbes().length > 0, "the probe ran");
  s3.seen.length = 0;
  await dest.deleteIfMatch("a", etag);
  assert.equal(deleteProbes().length, 0, "the answer is kept");
  assert.equal(s3.objects.size, 0, "the probe cleans up");
});

test("a compatible store that ignores delete conditions never sees the delete", async () => {
  s3.ignoreDeleteConditions = true;
  const dest = destinationFrom(env({ endpoint: CUSTOM }), s3.fetch);
  const { etag } = s3.store("library/a", bytes("one"));
  await rejectsWith(dest.deleteIfMatch("a", etag), "unsupported", /If-Match/);
  await rejectsWith(dest.deleteIfMatch("a", etag), "unsupported");
  assert.deepEqual([...s3.objects.keys()], ["library/a"]);
});

test("a store that refuses every conditioned delete is not trusted", async () => {
  // Answers 412 whatever the ETag is, so a matching delete would never work.
  const dest = destinationFrom(env({ endpoint: CUSTOM }), (input, init) =>
    init.method === "DELETE" && new Headers(init.headers).has("if-match")
      ? Promise.resolve(new Response(null, { status: 412 }))
      : s3.fetch(input, init),
  );
  const { etag } = s3.store("library/a", bytes("one"));
  await rejectsWith(dest.deleteIfMatch("a", etag), "unsupported");
});

test("a store that answers 412 but deletes anyway is not trusted", async () => {
  s3.ignoreDeleteConditions = true;
  const dest = destinationFrom(env({ endpoint: CUSTOM }), async (input, init) => {
    const reply = await s3.fetch(input, init);
    return init.method === "DELETE" ? new Response(null, { status: 412 }) : reply;
  });
  const { etag } = s3.store("library/a", bytes("one"));
  await rejectsWith(dest.deleteIfMatch("a", etag), "unsupported");
  assert.equal(s3.objects.has("library/a"), true);
});

test("a delete probe that could not finish is asked again", async () => {
  const dest = destinationFrom(env({ endpoint: CUSTOM }), s3.fetch);
  const { etag } = s3.store("library/a", bytes("one"));
  s3.failures.push(403);
  await rejectsWith(dest.deleteIfMatch("a", etag), "forbidden");
  let busy = true;
  const flaky = destinationFrom(env({ endpoint: CUSTOM }), (input, init) => {
    if (busy && init.method === "DELETE" && new Headers(init.headers).has("if-match")) {
      busy = false;
      return Promise.resolve(new Response(null, { status: 503 }));
    }
    return s3.fetch(input, init);
  });
  await rejectsWith(flaky.deleteIfMatch("a", etag), "unavailable");
  await flaky.deleteIfMatch("a", etag);
  await dest.deleteIfMatch("a", etag);
  assert.equal(s3.objects.size, 0);
});

test("a version-checked delete drops only that version's digest record", async () => {
  const dest = destinationFrom(env(), s3.fetch);
  const { etag } = s3.store("library/a", bytes("one"));
  const record = (of: string) =>
    `library/a.bookclerk-integrity/${Buffer.from(of).toString("hex")}.json`;
  s3.store(record(etag), bytes("{}"));
  s3.store(record('"other"'), bytes("{}"));
  await dest.deleteIfMatch("a", etag);
  assert.deepEqual([...s3.objects.keys()], [record('"other"')]);
});

test("a staged write commits through the storage entrypoint", async (t) => {
  t.mock.method(globalThis, "fetch", (input: string, init: RequestInit) => s3.fetch(input, init));
  const storage = new Storage({} as never, env() as never);
  await storage.put("book/a.m4b", stream(bytes("audio")), {
    commitToken: "sc-1",
    stageOnly: true,
    contentType: "audio/mp4",
  });
  assert.equal(s3.objects.has("library/book/a.m4b"), false);
  assert.equal((await storage.commit("book/a.m4b", "sc-1")).bytesWritten, 5);
  const published = s3.objects.get("library/book/a.m4b");
  assert.equal(published?.meta["commit-token"], "sc-1");
  assert.equal(published?.meta["sha256"], sha256("audio"));
  assert.equal((await storage.head("book/a.m4b"))?.size, 5);
  assert.deepEqual(
    (await storage.list({})).objects.map((o) => o.key),
    ["book/a.m4b"],
  );
  assert.equal(await new Response((await storage.get("book/a.m4b")).body).text(), "audio");
  assert.equal((await storage.copy("book/a.m4b", "b")).bytesCopied, 5);
  await storage.delete("b");
  await storage.put("d", stream(bytes("gone")), {});
  await storage.deleteIfMatch("d", s3.objects.get("library/d")?.etag ?? "");
  assert.equal(s3.objects.has("library/d"), false);
  await storage.put("s", stream(bytes("x")), { commitToken: "t", stageOnly: true });
  await storage.abortStage("s", "t");
  assert.deepEqual(await storage.translateKeys(["a"]), ["a"]);
  const page = await storage.changes({});
  assert.equal(page.cursor, "none", "no queue: the host lists");
});

/** An S3 event notification body. */
function event(name: string, key: string): string {
  return JSON.stringify({
    Records: [
      {
        eventName: name,
        eventTime: "2026-11-30T12:00:00.000Z",
        s3: { bucket: { name: BUCKET }, object: { key, size: 5, eTag: "e1", sequencer: "0A" } },
      },
    ],
  });
}

test("the feed reads SQS, deletes confirmed messages and releases the rest", async () => {
  const dest = destinationFrom(env({ notification_queue_url: QUEUE_URL }), s3.fetch);
  const start = await dest.changes({});
  assert.equal(start.complete, false, "the first page only gives the position");
  s3.queue = [
    { body: event("ObjectCreated:Put", "library/a+b.m4b"), receipt: "r1", leased: false },
    {
      body: JSON.stringify({
        Type: "Notification",
        Message: event("ObjectRemoved:Delete", "library/c"),
      }),
      receipt: "r2",
      leased: false,
    },
    { body: event("ObjectCreated:Put", "elsewhere/c"), receipt: "r3", leased: false },
    { body: "not json", receipt: "r4", leased: false },
  ];
  const page = await dest.changes({ cursor: start.cursor });
  assert.deepEqual(
    page.changes.map((c) => [c.key, c.kind, c.info?.etag]),
    [
      ["a b.m4b", "upserted", '"e1"'],
      ["c", "removed", undefined],
    ],
  );
  assert.equal(page.complete, false, "an unreadable message means changes may be missed");
  assert.deepEqual(s3.acked, []);
  const receive = s3.seen.find((r) => r.headers["x-amz-target"] === "AmazonSQS.ReceiveMessage");
  const asked = JSON.parse(new TextDecoder().decode(receive?.body)) as Record<string, number>;
  assert.equal(asked["MaxNumberOfMessages"], 10);
  assert.ok((asked["VisibilityTimeout"] ?? 0) > 0);
  const next = await dest.changes({ cursor: page.cursor });
  assert.deepEqual(s3.acked.sort(), ["r1", "r2", "r3", "r4"]);
  assert.deepEqual(next.changes, []);
});

test("the queue client signs for SQS and reports refusals", async () => {
  const queue = parseQueueUrl(QUEUE_URL);
  const credentials = () => Promise.resolve({ accessKeyId: KEY_ID, secretAccessKey: SECRET });
  const good = new SqsQueue(queue, credentials, s3.fetch);
  s3.queue = Array.from({ length: 12 }, (_, i) => ({
    body: event("ObjectCreated:Put", `library/${i}`),
    receipt: `r${i}`,
    leased: false,
  }));
  const received = await good.receive(50);
  assert.equal(received.messages.length, 10);
  assert.equal(received.missed, false);
  await good.release(received.messages.map((m) => m.receipt));
  assert.equal(s3.retried.length, 10);
  const all = s3.queue.map((m) => m.receipt);
  await good.delete(all);
  assert.equal(s3.queue.length, 0);
  assert.equal(
    s3.seen.filter((r) => r.headers["x-amz-target"] === "AmazonSQS.DeleteMessageBatch").length,
    2,
    "batches of ten",
  );
  await good.delete([]);
  const wrongKey = new SqsQueue(
    queue,
    () => Promise.resolve({ accessKeyId: "AKIAOTHER000000001", secretAccessKey: SECRET }),
    s3.fetch,
  );
  await rejectsWith(wrongKey.receive(1), "forbidden", /InvalidSignatureException: unknown key/);
  const missing = new SqsQueue(
    { ...queue, url: `${queue.origin}/123456789012/other` },
    credentials,
    s3.fetch,
  );
  await rejectsWith(missing.receive(1), "internal", /QueueDoesNotExist/);
  const garbled = new SqsQueue(queue, credentials, () =>
    Promise.resolve(new Response("<html>", { status: 200 })),
  );
  await rejectsWith(garbled.receive(1), "internal", /not a JSON object/);
  const down = new SqsQueue(queue, credentials, () => Promise.reject(new Error("reset")));
  await rejectsWith(down.receive(1), "unavailable", /reset/);
  const busy = new SqsQueue(queue, credentials, () =>
    Promise.resolve(new Response("{}", { status: 503 })),
  );
  await rejectsWith(busy.receive(1), "unavailable", /HTTP 503/);
});
