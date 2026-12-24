/**
 * The testkit's in-memory `KV`, `WEBHOOKS` and bucket bindings hold the
 * host's limits and error codes. The Python testkit's are checked against
 * the same cases.
 */
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const dist = join(dirname(fileURLToPath(import.meta.url)), "../dist");
const { createTestBucket, createTestBuckets, createTestKv, createTestWebhooks } = await import(
  join(dist, "testkit.js")
);
const { PluginError } = await import(join(dist, "errors.js"));

/**
 * Asserts `run` rejects with a plugin error of `code`.
 *
 * @param {Function} run - The call.
 * @param {string} code - The expected code.
 */
async function rejectsWith(run, code) {
  await assert.rejects(
    async () => run(),
    (err) => err instanceof PluginError && err.code === code,
  );
}

// KV: values, metadata, expiry, listing and limits.
{
  let clock = 1_000_000;
  const kv = createTestKv({ maxValueBytes: 16, maxKeys: 3, now: () => clock });
  assert.equal(await kv.get("missing"), null);
  await kv.put("a", "hello", { metadata: { n: 1 } });
  assert.equal(await kv.get("a"), "hello");
  assert.deepEqual(await kv.getWithMetadata("a"), { value: "hello", metadata: { n: 1 } });
  await kv.put("j", JSON.stringify({ x: [1] }));
  assert.deepEqual(await kv.get("j", "json"), { x: [1] });
  assert.deepEqual(
    new Uint8Array(await kv.get("a", "arrayBuffer")),
    new TextEncoder().encode("hello"),
  );
  await kv.put("t", new Uint8Array([1, 2]), { expirationTtl: 10 });
  assert.notEqual(await kv.get("t"), null);
  await rejectsWith(() => kv.put("four", "x"), "forbidden");
  await kv.put("a", "again");
  clock += 10_000;
  assert.equal(await kv.get("t"), null, "expired keys read as absent");
  await kv.put("four", "x");
  await rejectsWith(() => kv.put("", "x"), "invalid_params");
  await rejectsWith(() => kv.put("k".repeat(513), "x"), "payload_too_large");
  await rejectsWith(() => kv.get("k".repeat(513)), "payload_too_large");
  await rejectsWith(() => kv.put("a", "x".repeat(17)), "payload_too_large");
  await rejectsWith(() => kv.put("a", "x", { metadata: "m".repeat(1100) }), "payload_too_large");
  await rejectsWith(() => kv.put("a", "x", { expirationTtl: -1 }), "invalid_params");
  const first = await kv.list({ limit: 2 });
  assert.deepEqual(
    first.keys.map((k) => k.name),
    ["a", "four"],
  );
  assert.equal(first.list_complete, false);
  const rest = await kv.list({ cursor: first.cursor });
  assert.deepEqual(rest, { keys: [{ name: "j" }], list_complete: true });
  assert.deepEqual((await kv.list({ prefix: "f" })).keys, [{ name: "four" }]);
  await rejectsWith(() => kv.list({ limit: 257 }), "invalid_params");
  // Keys page in UTF-8 byte order, as the host's store and the Python testkit do.
  const order = createTestKv();
  await order.put("a\u{1F600}", "1");
  await order.put("a\uFFFD", "2");
  assert.deepEqual(
    (await order.list()).keys.map((k) => k.name),
    ["a\uFFFD", "a\u{1F600}"],
  );
  await kv.delete("j");
  await kv.delete("j");
  assert.deepEqual([...kv.snapshot().keys()], ["a", "four"]);
  kv.failNext("get", PluginError.fromWire("unavailable", "down"));
  await rejectsWith(() => kv.get("a"), "unavailable");
  assert.equal(await kv.get("a"), "again", "a failure fires once");
  // The namespace cap never passes the ABI's.
  const big = createTestKv({ maxValueBytes: 10 * 1024 * 1024 });
  await rejectsWith(() => big.put("k", new Uint8Array(1024 * 1024 + 1)), "payload_too_large");
}

// WEBHOOKS: leases, acks, retries, missed and limits.
{
  const hooks = createTestWebhooks();
  assert.equal(await hooks.url("changes"), "https://library.example/hooks/changes");
  assert.equal(await createTestWebhooks({ baseUrl: null }).url("changes"), null);
  hooks.deliver("changes", "one", { "x-sig": "s" });
  hooks.deliver("changes", new Uint8Array([2]));
  hooks.deliver("other", "elsewhere");
  const first = await hooks.pull("changes", { batchSize: 1 });
  assert.equal(first.missed, false);
  assert.equal(first.messages.length, 1);
  const [one] = first.messages;
  assert.equal(new TextDecoder().decode(one.body), "one");
  assert.deepEqual(one.headers, { "x-sig": "s" });
  assert.equal(one.attempts, 1);
  assert.ok(one.timestamp instanceof Date);
  assert.equal(hooks.waiting("changes"), 1);
  await hooks.ack("changes", { retries: [one.leaseId] });
  assert.deepEqual(hooks.retried("changes"), [one.leaseId]);
  const again = await hooks.pull("changes");
  assert.equal(again.messages.length, 2);
  assert.equal(again.messages[0].attempts, 2, "a retried request comes back first");
  await hooks.ack("other", { acks: [again.messages[0].leaseId] });
  assert.deepEqual(hooks.acked("other"), [], "a lease settles only under its own name");
  await hooks.ack("changes", { acks: again.messages.map((m) => m.leaseId) });
  assert.equal(hooks.acked("changes").length, 2);
  assert.equal(hooks.waiting("changes"), 0);
  hooks.markMissed("changes");
  assert.equal((await hooks.pull("changes")).missed, true);
  assert.equal((await hooks.pull("changes")).missed, false);
  await rejectsWith(() => hooks.pull("changes", { batchSize: 0 }), "invalid_params");
  await rejectsWith(() => hooks.pull("changes", { batchSize: 101 }), "invalid_params");
  await rejectsWith(
    () => hooks.pull("changes", { visibilityTimeoutMs: 43_200_001 }),
    "invalid_params",
  );
  // Names and leases are checked as the real binding checks them.
  await rejectsWith(() => hooks.pull("Changes"), "invalid_params");
  await rejectsWith(() => hooks.url("bad name"), "invalid_params");
  await rejectsWith(() => hooks.ack("changes", { acks: ["bad lease!"] }), "invalid_params");
  await rejectsWith(() => hooks.ack("changes", { acks: Array(101).fill("l") }), "invalid_params");
  await rejectsWith(
    () => hooks.ack("changes", { acks: ["l1"], retries: ["l1"] }),
    "invalid_params",
  );
}

// Buckets: the cases the host's own binding and the other SDKs' fakes run.
{
  const cases = JSON.parse(
    readFileSync(
      join(dist, "../../../crates/bookclerk-plugin-abi/fixtures/bucket/cases.json"),
      "utf8",
    ),
  );
  const text = (value) =>
    typeof value === "string" ? value : value.repeat.repeat(value.times) + (value.then ?? "");
  const stream = (body) => new Blob([body]).stream();
  const bucket = createTestBucket();
  for (const key of cases.keys.accepted.map(text)) assert.equal(await bucket.head(key), null);
  for (const key of cases.keys.refused.map(text)) {
    await rejectsWith(() => bucket.head(key), "invalid_params");
    await rejectsWith(() => bucket.get(key), "invalid_params");
    await rejectsWith(() => bucket.put(key, stream("x")), "invalid_params");
    await rejectsWith(() => bucket.delete(key), "invalid_params");
  }
  for (const prefix of cases.listPrefixes.accepted.map(text)) await bucket.list({ prefix });
  for (const prefix of cases.listPrefixes.refused.map(text)) {
    await rejectsWith(() => bucket.list({ prefix }), "invalid_params");
  }
  let cursor;
  const run = {
    async head({ key, missing, size, contentType }) {
      const meta = await bucket.head(key);
      if (missing) return assert.equal(meta, null);
      assert.deepEqual([meta.key, meta.size, meta.contentType], [key, size, contentType]);
      assert.ok(meta.etag && meta.modifiedAtMs);
    },
    async get({ key, range, size, contentType, body }) {
      const read = await bucket.get(key, range && { range });
      assert.equal(await new Response(read.body).text(), body);
      assert.equal(read.meta.size, size);
      if (contentType) assert.equal(read.meta.contentType, contentType);
    },
    async put({ key, body, contentType, contentLength }) {
      const put = await bucket.put(key, stream(body), { contentType, contentLength });
      assert.deepEqual([put.key, put.bytesWritten], [key, new Blob([body]).size]);
    },
    delete: ({ key }) => bucket.delete(key),
    async list({ prefix, limit, cursor: resume, keys, more }) {
      const page = await bucket.list({ prefix, limit, cursor: resume ? cursor : undefined });
      assert.deepEqual(
        page.objects.map((object) => object.key),
        keys,
      );
      assert.equal(page.nextCursor !== undefined, more);
      cursor = page.nextCursor;
    },
  };
  for (const [index, step] of cases.steps.entries()) {
    try {
      if (step.error) await rejectsWith(() => run[step.op](step), step.error);
      else await run[step.op](step);
    } catch (err) {
      throw new Error(`bucket step ${index} ${JSON.stringify(step)}`, { cause: err });
    }
  }
}

// Buckets: what only this binding's callers meet, and the test controls.
{
  const bucket = createTestBucket({ now: () => 42 });
  const stream = (body) => new Blob([body]).stream();
  for (const option of [
    { ifMatch: "e" },
    { ifNoneMatch: true },
    { stageOnly: true },
    { commitToken: "t" },
    { sha256: new Uint8Array(32) },
  ]) {
    await rejectsWith(() => bucket.put("k", stream("x"), option), "unsupported");
  }
  assert.equal(bucket.copy, undefined, "a bucket binding has no copy");
  const big = new Uint8Array(150_000).fill(7);
  const put = await bucket.put("k", stream(big), { ifNoneMatch: false });
  const head = await bucket.head("k");
  assert.deepEqual(head, { key: "k", size: big.length, etag: put.etag, modifiedAtMs: 42 });
  let chunks = 0;
  for await (const chunk of (await bucket.get("k")).body) {
    assert.ok(chunk.length <= 65_536);
    chunks += 1;
  }
  assert.equal(chunks, 3, "a large object arrives in several chunks");
  await rejectsWith(() => bucket.get("k", { range: { offset: 0, length: NaN } }), "invalid_params");
  await rejectsWith(() => bucket.list({ limit: 1_000_000 }), "invalid_params");
  await rejectsWith(() => bucket.list({ cursor: "c".repeat(4097) }), "invalid_params");
  await rejectsWith(() => bucket.list({ cursor: "made up" }), "invalid_cursor");

  const cut = new ReadableStream({
    pull(controller) {
      controller.error(new Error("cut"));
    },
  });
  await assert.rejects(bucket.put("k", cut), /cut/);
  assert.deepEqual([...bucket.snapshot()], [["k", big]], "a broken body changes nothing");

  const calls = {
    head: () => bucket.head("k"),
    list: () => bucket.list(),
    get: () => bucket.get("k"),
    put: () => bucket.put("other", stream("x")),
    delete: () => bucket.delete("other"),
  };
  for (const [op, call] of Object.entries(calls)) {
    bucket.failNext(op, PluginError.fromWire("unavailable", "down"));
    await rejectsWith(call, "unavailable");
    await call();
  }

  const manifest = (rows) => `api_version = 3
id = "bucket_probe"
version = "0.1.0"
runtime = "workerd"
entrypoints = ["cli"]
${rows}
[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
[capabilities.network]
mode = "deny"
`;
  const buckets = createTestBuckets(
    manifest('[[buckets]]\nbinding = "FILES"\n[[buckets]]\nbinding = "CACHE"'),
  );
  assert.deepEqual(Object.keys(buckets), ["FILES", "CACHE"]);
  await buckets.FILES.put("k", stream("x"));
  assert.equal(buckets.CACHE.snapshot().size, 0, "each binding is its own bucket");
  assert.deepEqual(createTestBuckets(manifest("")), {});
  assert.throws(
    () => createTestBuckets(manifest('[[buckets]]\nbinding = "files"')),
    /binding must be/,
  );
}

console.log("testkit-bindings: ok");
