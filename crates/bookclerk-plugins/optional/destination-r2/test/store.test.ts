/**
 * The R2 store against the in-memory R2: small and multipart writes,
 * integrity sidecars (the native guest's included), reads and ranges,
 * listings, copies, deletes, conditional writes, retries and errors.
 */

import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";

import { PluginError } from "./sdk.ts";
import {
  ObjectStoreDestination,
  stageKey,
} from "../node_modules/@bookclerk/plugin-sdk/dist/object-store.js";

import {
  BUCKET,
  ENDPOINT,
  FakeR2,
  KEY_ID,
  SECRET,
  installDigestStream,
  sha256,
} from "./fake-r2.ts";

const {
  BucketStore,
  headerSafe,
  isSidecar,
  normalizePrefix,
  parseSidecar,
  partSizeFor,
  sidecarKey,
  MAX_OBJECT_BYTES,
  PART_REQUEST_BUDGET,
} = await import("@bookclerk/bucket-store/store");
type BucketStore = InstanceType<typeof BucketStore>;

installDigestStream();

/** UTF-8 bytes. */
const bytes = (text: string): Uint8Array => new TextEncoder().encode(text);
/** A stream over bytes, delivered in chunks of `chunk`. */
function stream(data: Uint8Array, chunk = 3): ReadableStream<Uint8Array> {
  let at = 0;
  return new ReadableStream({
    pull(controller) {
      if (at >= data.length) {
        controller.close();
        return;
      }
      controller.enqueue(data.slice(at, at + chunk));
      at += chunk;
    },
  });
}
/** Reads a stream whole. */
async function drain(body: ReadableStream<Uint8Array>): Promise<string> {
  return new TextDecoder().decode(await new Response(body).arrayBuffer());
}
/** Hex to bytes. */
const unhex = (hex: string): Uint8Array =>
  Uint8Array.from(hex.match(/../g) ?? [], (h) => parseInt(h, 16));
/** Bytes to hex. */
const tohex = (data: Uint8Array | undefined): string =>
  [...(data ?? [])].map((b) => b.toString(16).padStart(2, "0")).join("");

/** Asserts a promise rejects with a plugin error code. */
async function rejectsWith(promise: Promise<unknown>, code: string, match?: RegExp): Promise<void> {
  await assert.rejects(promise, (err: unknown) => {
    assert.ok(err instanceof PluginError, String(err));
    assert.equal(err.code, code, err.message);
    if (match !== undefined) assert.match(err.message, match);
    return true;
  });
}

let r2: FakeR2;
/** A store over the fake, with five-byte parts. */
function store(
  prefix = "library/",
  extra: Partial<{ copyObjectMaxBytes: number; copyPartBytes: number }> = {},
): BucketStore {
  return new BucketStore(
    {
      endpoint: ENDPOINT,
      bucket: BUCKET,
      prefix,
      credentials: { accessKeyId: KEY_ID, secretAccessKey: SECRET },
    },
    { fetch: r2.fetch, sleep: () => Promise.resolve(), partFloor: 5, ...extra },
  );
}

beforeEach(() => {
  r2 = new FakeR2();
});

test("a small write is one signed PutObject with its digest and token", async () => {
  const s = store();
  const written = await s.put("a/b c.m4b", stream(bytes("hey")), {
    contentType: "audio/mp4",
    contentLength: 3,
    commitToken: "tok",
  });
  assert.equal(written.bytesWritten, 3);
  assert.equal(tohex(written.sha256), sha256("hey"));
  const object = r2.objects.get("library/a/b c.m4b");
  assert.ok(object !== undefined);
  assert.equal(written.etag, object.etag);
  assert.deepEqual(object.meta, { sha256: sha256("hey"), "commit-token": "tok" });
  assert.equal(object.contentType, "audio/mp4");
  assert.equal(r2.s3Requests().length, 1);
  const head = await s.head("a/b c.m4b");
  assert.ok(head !== null);
  assert.equal(head.size, 3);
  assert.equal(head.etag, object.etag);
  assert.equal(head.signature, object.etag);
  assert.equal(head.contentType, "audio/mp4");
  assert.equal(head.commitToken, "tok");
  assert.equal(tohex(head.sha256), sha256("hey"));
  assert.equal(head.modifiedAtMs, Math.floor(r2.now / 1000) * 1000);
  assert.equal(await s.head("missing"), null);
});

test("an empty body is stored", async () => {
  const s = store();
  const written = await s.put("empty", stream(new Uint8Array(0)), {});
  assert.equal(written.bytesWritten, 0);
  assert.equal(r2.objects.get("library/empty")?.data.length, 0);
  const read = await s.get("empty", undefined);
  assert.equal(await drain(read.body), "");
});

test("a large write is a multipart upload whose digest goes to a sidecar", async () => {
  const s = store();
  const data = bytes("0123456789abcdefghij-xyz");
  const written = await s.put("big.m4b", stream(data, 4), { commitToken: "t1" });
  const object = r2.objects.get("library/big.m4b");
  assert.ok(object !== undefined);
  assert.equal(new TextDecoder().decode(object.data), "0123456789abcdefghij-xyz");
  assert.match(object.etag, /-5"$/);
  assert.equal(object.meta["sha256"], undefined, "not known when the upload started");
  assert.equal(object.meta["commit-token"], "t1");
  const sidecar = r2.objects.get(sidecarKey("library/big.m4b", object.etag));
  assert.ok(sidecar !== undefined, "sidecar written");
  assert.deepEqual(JSON.parse(new TextDecoder().decode(sidecar.data)), {
    etag: object.etag,
    sha256_hex: sha256(data),
    commit_token: "t1",
  });
  assert.equal(written.etag, object.etag);
  assert.equal(tohex(written.sha256), sha256(data));
  const head = await s.head("big.m4b");
  assert.equal(tohex(head?.sha256), sha256(data));
  assert.equal(head?.commitToken, "t1");
  const page = await s.list("", undefined, 100);
  assert.deepEqual(
    page.objects.map((o) => o.key),
    ["big.m4b"],
    "sidecars are not listed",
  );
  await s.delete("big.m4b");
  assert.equal(r2.objects.size, 0, "the sidecar goes with its object");
  assert.equal(r2.uploads.size, 0);
});

test("a large write with a declared digest keeps it on the object", async () => {
  const s = store();
  const data = bytes("0123456789abcdefghij");
  await s.put("big", stream(data), { sha256: unhex(sha256(data)), contentLength: data.length });
  const object = r2.objects.get("library/big");
  assert.equal(object?.meta["sha256"], sha256(data));
  assert.equal(r2.objects.size, 1, "no sidecar");
});

test("a body that differs from what was declared is refused and its upload aborted", async () => {
  const s = store();
  const data = bytes("0123456789abcdefghij");
  await rejectsWith(
    s.put("big", stream(data), { sha256: unhex(sha256("other")) }),
    "internal",
    /sha256 does not match/,
  );
  await rejectsWith(
    s.put("big", stream(data), { contentLength: 12 }),
    "internal",
    /declared length/,
  );
  await rejectsWith(s.put("big", stream(data), { contentLength: 30 }), "internal", /declared 30/);
  await rejectsWith(
    s.put("small", stream(bytes("ab")), { contentLength: 3 }),
    "internal",
    /declared 3/,
  );
  assert.equal(r2.uploads.size, 0, "every upload was aborted");
  assert.equal(r2.objects.size, 0);
  await rejectsWith(
    s.put("huge", stream(bytes("x")), { contentLength: MAX_OBJECT_BYTES + 1 }),
    "payload_too_large",
  );
});

test("objects the native guest wrote read the same", async () => {
  const s = store();
  // A single PutObject with its digest in metadata.
  r2.store(
    "library/one.m4b",
    bytes("abc"),
    { sha256: sha256("abc"), "commit-token": "n1" },
    "audio/mp4",
  );
  const one = await s.head("one.m4b");
  assert.equal(tohex(one?.sha256), sha256("abc"));
  assert.equal(one?.commitToken, "n1");
  // A streamed (multipart) write: the digest is in a sidecar bound to the ETag.
  const two = r2.store("library/two.m4b", bytes("defg"), { "commit-token": "n2" });
  r2.store(
    sidecarKey("library/two.m4b", two.etag),
    bytes(JSON.stringify({ etag: two.etag, sha256_hex: sha256("defg"), commit_token: "n2" })),
  );
  const read = await s.get("two.m4b", undefined);
  assert.equal(tohex(read.object.sha256), sha256("defg"));
  assert.equal(read.object.commitToken, "n2");
  assert.equal(await drain(read.body), "defg");
  // A sidecar for an older body is not trusted.
  const three = r2.store("library/three", bytes("new"));
  r2.store(
    sidecarKey("library/three", '"older"'),
    bytes(JSON.stringify({ etag: '"older"', sha256_hex: sha256("old") })),
  );
  assert.equal((await s.head("three"))?.sha256, undefined);
  assert.equal(three.meta["sha256"], undefined);
  // The older single-file record goes with its object.
  r2.store("library/three.bookclerk-meta.json", bytes("{}"));
  await s.delete("three");
  assert.equal(r2.objects.has("library/three.bookclerk-meta.json"), false);
});

test("sidecar records are read strictly", () => {
  const etag = '"e"';
  assert.equal(parseSidecar(bytes("not json"), etag), null);
  assert.equal(parseSidecar(bytes("[]"), etag), null);
  assert.equal(parseSidecar(bytes('{"etag":"\\"x\\""}'), etag), null);
  assert.deepEqual(parseSidecar(bytes('{"etag":"\\"e\\"","sha256_hex":1}'), etag), { etag });
  assert.equal(parseSidecar(new Uint8Array([0xff]), etag), null);
  assert.equal(isSidecar("a.bookclerk-integrity/x.json"), true);
  assert.equal(isSidecar("a"), false);
});

test("ranged reads", async () => {
  const s = store();
  r2.store("library/r", bytes("0123456789"));
  const part = await s.get("r", { offset: 2, length: 3 });
  assert.equal(await drain(part.body), "234");
  assert.equal(part.object.size, 10);
  assert.equal(await drain((await s.get("r", { offset: 7 })).body), "789");
  assert.equal(await drain((await s.get("r", { offset: 10 })).body), "", "at the end: empty");
  await rejectsWith(s.get("r", { offset: 11 }), "invalid_params", /past object size/);
  await rejectsWith(s.get("r", { offset: 8, length: 5 }), "invalid_params", /past object size/);
  await rejectsWith(s.get("missing", undefined), "not_found");
  await rejectsWith(s.get("missing", { offset: 1 }), "not_found");
});

test("listings strip the prefix, page by token, and skip pages of sidecars", async () => {
  const s = store();
  for (const name of ["a", "b", "c", "d"]) r2.store(`library/x/${name}`, bytes(name));
  r2.store("other/x", bytes("no"));
  const first = await s.list("x/", undefined, 3);
  assert.deepEqual(
    first.objects.map((o) => o.key),
    ["x/a", "x/b", "x/c"],
  );
  assert.equal(first.objects[0]?.size, 1);
  assert.equal(first.objects[0]?.etag, r2.objects.get("library/x/a")?.etag);
  assert.equal(first.objects[0]?.signature, first.objects[0]?.etag);
  assert.ok(first.objects[0]?.modifiedAtMs !== undefined);
  assert.ok(first.nextCursor !== undefined);
  const second = await s.list("x/", first.nextCursor, 3);
  assert.deepEqual(
    second.objects.map((o) => o.key),
    ["x/d"],
  );
  assert.equal(second.nextCursor, undefined);
  // A page of sidecars only is skipped.
  r2.objects.clear();
  r2.store("library/a", bytes("a"));
  r2.store("library/a.bookclerk-integrity/1.json", bytes("{}"));
  r2.store("library/a.bookclerk-integrity/2.json", bytes("{}"));
  r2.store("library/b", bytes("b"));
  const skipped = await s.list("", undefined, 1);
  assert.deepEqual(
    skipped.objects.map((o) => o.key),
    ["a"],
  );
  const next = await s.list("", skipped.nextCursor, 1);
  assert.deepEqual(
    next.objects.map((o) => o.key),
    ["b"],
  );
  await rejectsWith(s.list("", "garbage", 10), "invalid_cursor");
  // No prefix.
  const bare = store("");
  assert.deepEqual(
    (await bare.list("", undefined, 10)).objects.map((o) => o.key),
    ["library/a", "library/b"],
  );
});

test("conditional writes are decided by R2, on PutObject and on completion", async () => {
  const s = store();
  await s.putConditional("k", stream(bytes("one")), {}, { kind: "ifNoneMatch" });
  await rejectsWith(
    s.putConditional("k", stream(bytes("two")), {}, { kind: "ifNoneMatch" }),
    "conflict",
  );
  const etag = r2.objects.get("library/k")?.etag ?? "";
  await rejectsWith(
    s.putConditional("k", stream(bytes("two")), {}, { kind: "ifMatch", etag: '"nope"' }),
    "conflict",
  );
  await s.putConditional("k", stream(bytes("two")), {}, { kind: "ifMatch", etag });
  assert.equal(new TextDecoder().decode(r2.objects.get("library/k")?.data), "two");
  const big = bytes("0123456789abcdefghij");
  await rejectsWith(s.putConditional("k", stream(big), {}, { kind: "ifNoneMatch" }), "conflict");
  assert.equal(r2.uploads.size, 0);
  assert.equal(new TextDecoder().decode(r2.objects.get("library/k")?.data), "two");
  await s.putConditional("big", stream(big), {}, { kind: "ifNoneMatch" });
  const sent = r2.s3Requests().filter((r) => r.headers["if-none-match"] === "*");
  assert.ok(
    sent.some((r) => r.url.searchParams.has("uploadId")),
    "sent on the completion",
  );
});

test("server-side copies are pinned to the source and keep its integrity", async () => {
  const s = store();
  await s.put("src", stream(bytes("abc")), { commitToken: "c1" });
  assert.equal(await s.copy("src", "dst"), 3);
  const copied = r2.objects.get("library/dst");
  assert.equal(copied?.meta["sha256"], sha256("abc"));
  assert.equal(copied?.meta["commit-token"], "c1");
  const request = r2.s3Requests().find((r) => r.headers["x-amz-copy-source"] !== undefined);
  assert.equal(request?.headers["x-amz-copy-source"], `/${BUCKET}/library/src`);
  assert.equal(request?.headers["x-amz-copy-source-if-match"], r2.objects.get("library/src")?.etag);
  assert.equal(request?.headers["x-amz-metadata-directive"], "COPY");
  // A digest in a sidecar gets a sidecar for the copy.
  const data = bytes("0123456789abcdefghij");
  await s.put("big", stream(data), { commitToken: "c2" });
  await s.copy("big", "big2");
  const target = r2.objects.get("library/big2");
  assert.ok(target !== undefined);
  const head = await s.head("big2");
  assert.equal(tohex(head?.sha256), sha256(data));
  assert.equal(head?.commitToken, "c2");
  assert.ok(r2.objects.has(sidecarKey("library/big2", target.etag)));
  await rejectsWith(s.copy("missing", "x"), "not_found");
});

test("a commit repairs a failed multipart digest sidecar without copying the payload again", async (t) => {
  const fetch = r2.fetch;
  let refuseSidecar = true;
  let replaceAfterSidecar = false;
  const data = bytes("0123456789abcdefghij");
  t.mock.method(r2, "fetch", async (url: string, init: RequestInit) => {
    if (
      init.method === "PUT" &&
      new URL(url).pathname.includes("/library/book.bookclerk-integrity/")
    ) {
      if (refuseSidecar) return new Response(null, { status: 503 });
      if (replaceAfterSidecar) r2.store("library/book", bytes("other writer"));
    }
    return fetch(url, init);
  });
  const s = store();
  const dest = new ObjectStoreDestination(s);
  const staged = await stageKey("tok", "book");
  await dest.put("book", stream(data), { commitToken: "tok", stageOnly: true });
  await assert.rejects(dest.commit("book", "tok"));
  const copied = r2.objects.get("library/book");
  assert.ok(copied);
  assert.equal((await s.head("book"))?.sha256, undefined);
  assert.ok(await s.head(staged));
  const digest = (await s.head(staged))?.sha256;
  assert.ok(digest);

  // Reusing the token and length on different bytes cannot validate that body.
  refuseSidecar = false;
  const original = await s.head("book");
  assert.ok(original);
  r2.store("library/book", bytes("xxxxxxxxxxxxxxxxxxxx"), { "commit-token": "tok" });
  await rejectsWith(s.repairPublishedDigest(original, digest), "conflict");
  await rejectsWith(dest.commit("book", "tok"), "conflict");
  assert.ok(await s.head(staged));
  assert.equal((await s.head("book"))?.sha256, undefined);

  r2.objects.set("library/book", copied);
  replaceAfterSidecar = true;
  await rejectsWith(dest.commit("book", "tok"), "conflict");
  assert.ok(await s.head(staged));
  assert.equal((await s.head("book"))?.sha256, undefined);

  // With both original bytes and provider available, repair only the sidecar.
  replaceAfterSidecar = false;
  r2.objects.set("library/book", copied);
  r2.objects.delete(sidecarKey("library/book", copied.etag));
  const result = await dest.commit("book", "tok");
  assert.equal(tohex(result.sha256), sha256(data));
  assert.equal(tohex((await s.head("book"))?.sha256), sha256(data));
  assert.equal(await s.head(staged), null);
  assert.deepEqual(await dest.commit("book", "tok"), result);
  assert.equal(r2.s3Requests().filter((request) => request.headers["x-amz-copy-source"]).length, 1);
});

test("a large copy runs in parts with the source's metadata", async () => {
  const s = store("library/", { copyObjectMaxBytes: 8, copyPartBytes: 5 });
  const data = bytes("0123456789abcdefghij-xyz");
  await s.put("src", stream(data), {
    sha256: unhex(sha256(data)),
    contentType: "audio/mp4",
    commitToken: "t",
  });
  assert.equal(await s.copy("src", "dst"), data.length);
  const copied = r2.objects.get("library/dst");
  assert.equal(new TextDecoder().decode(copied?.data), "0123456789abcdefghij-xyz");
  assert.equal(copied?.meta["sha256"], sha256(data));
  assert.equal(copied?.meta["commit-token"], "t");
  assert.equal(copied?.contentType, "audio/mp4");
  const parts = r2.s3Requests().filter((r) => r.headers["x-amz-copy-source-range"] !== undefined);
  assert.deepEqual(
    parts.map((r) => r.headers["x-amz-copy-source-range"]),
    ["bytes=0-4", "bytes=5-9", "bytes=10-14", "bytes=15-19", "bytes=20-23"],
  );
});

test("a source rewritten during a copy fails it", async () => {
  const s = store();
  await s.put("src", stream(bytes("abc")), {});
  const fetch = r2.fetch;
  const racing = new BucketStore(
    {
      endpoint: ENDPOINT,
      bucket: BUCKET,
      prefix: "library/",
      credentials: { accessKeyId: KEY_ID, secretAccessKey: SECRET },
    },
    {
      fetch: async (url, init) => {
        if (new Headers(init.headers).has("x-amz-copy-source"))
          r2.store("library/src", bytes("changed"));
        return fetch(url, init);
      },
      sleep: () => Promise.resolve(),
    },
  );
  await rejectsWith(racing.copy("src", "dst"), "conflict", /changed while it was copied/);
  assert.equal(r2.objects.has("library/dst"), false);
  const parted = new BucketStore(
    {
      endpoint: ENDPOINT,
      bucket: BUCKET,
      prefix: "library/",
      credentials: { accessKeyId: KEY_ID, secretAccessKey: SECRET },
    },
    {
      fetch: async (url, init) => {
        if (new Headers(init.headers).has("x-amz-copy-source-range"))
          r2.store("library/src", bytes("again"));
        return fetch(url, init);
      },
      sleep: () => Promise.resolve(),
      copyObjectMaxBytes: 1,
      copyPartBytes: 2,
    },
  );
  await rejectsWith(parted.copy("src", "dst"), "conflict");
  assert.equal(r2.uploads.size, 0, "the copy's upload was aborted");
});

test("retryable failures are tried again, conditional writes are not", async () => {
  const s = store();
  r2.store("library/k", bytes("v"));
  r2.failures.push(500, 503);
  assert.equal(await drain((await s.get("k", undefined)).body), "v");
  r2.failures.push(429, 500, 500, 500);
  await rejectsWith(s.head("k"), "unavailable");
  r2.failures.length = 0;
  r2.failures.push(500);
  await rejectsWith(
    s.putConditional("new", stream(bytes("x")), {}, { kind: "ifNoneMatch" }),
    "unavailable",
  );
  r2.failures.push(429, 429, 429, 429);
  await rejectsWith(s.delete("k"), "rate_limited");
  r2.failures.length = 0;
  const thrown = new BucketStore(
    {
      endpoint: ENDPOINT,
      bucket: BUCKET,
      prefix: "",
      credentials: { accessKeyId: KEY_ID, secretAccessKey: SECRET },
    },
    { fetch: () => Promise.reject(new Error("reset")), sleep: () => Promise.resolve() },
  );
  await rejectsWith(thrown.head("k"), "internal", /reset/);
});

test("refusals map to plugin errors", async () => {
  const wrong = new BucketStore(
    {
      endpoint: ENDPOINT,
      bucket: BUCKET,
      prefix: "",
      credentials: { accessKeyId: KEY_ID, secretAccessKey: "wrong" },
    },
    { fetch: r2.fetch, sleep: () => Promise.resolve() },
  );
  await rejectsWith(wrong.list("", undefined, 10), "forbidden", /SignatureDoesNotMatch/);
  const otherBucket = new BucketStore(
    {
      endpoint: ENDPOINT,
      bucket: "music",
      prefix: "",
      credentials: { accessKeyId: KEY_ID, secretAccessKey: SECRET },
    },
    { fetch: r2.fetch, sleep: () => Promise.resolve() },
  );
  await rejectsWith(otherBucket.list("", undefined, 10), "internal", /does not exist/);
  const s = store();
  await rejectsWith(s.head("a/../b"), "invalid_params", /dot segment/);
  await rejectsWith(s.head("a\u0001b"), "invalid_params", /control character/);
  await rejectsWith(
    s.put("k", stream(bytes("x")), { contentType: "bad\ntype" }),
    "invalid_params",
    /content type/,
  );
  await rejectsWith(
    s.put("k", stream(bytes("x")), { commitToken: "é" }),
    "invalid_params",
    /commit token/,
  );
});

test("settings are checked when the store is made", () => {
  const make =
    (endpoint: string, bucket = BUCKET, prefix = "", key = KEY_ID) =>
    () =>
      new BucketStore(
        { endpoint, bucket, prefix, credentials: { accessKeyId: key, secretAccessKey: SECRET } },
        { fetch: r2.fetch },
      );
  for (const bad of [
    "http://x.example",
    "not a url",
    "https://u:p@x.example",
    "https://x.example/path",
    "https://x.example/?q",
  ]) {
    assert.throws(make(bad), /endpoint/, bad);
  }
  assert.throws(make(ENDPOINT, " "), /bucket/);
  assert.throws(make(ENDPOINT, BUCKET, "", ""), /access key/);
  assert.throws(make(ENDPOINT, BUCKET, "a\u0000/"), /prefix/);
  assert.equal(normalizePrefix(" /a/b "), "a/b/");
  assert.equal(normalizePrefix("//"), "");
  assert.equal(headerSafe(" x"), false);
  assert.equal(partSizeFor(5), 5);
  assert.equal(partSizeFor(5, 5 * PART_REQUEST_BUDGET + 1), 1024 * 1024);
  assert.throws(() => partSizeFor(5, MAX_OBJECT_BYTES + 1), /too large/);
});

test("a version-checked delete needs R2 to prove it enforces the condition", async () => {
  const object = r2.store("library/a", bytes("one"));
  await rejectsWith(store().deleteIfMatch("a", object.etag), "unsupported", /If-Match/);
  assert.deepEqual([...r2.objects.keys()], ["library/a"], "the object stays, the probe goes");
  // Once R2 does enforce it, the same store uses it without a new release.
  r2.ignoreDeleteConditions = false;
  const s = store();
  await rejectsWith(s.deleteIfMatch("a", '"stale"'), "conflict", /kept/);
  await s.deleteIfMatch("a", object.etag);
  assert.equal(r2.objects.size, 0);
});
