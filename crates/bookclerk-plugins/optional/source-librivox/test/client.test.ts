import "./sdk.ts";
import { NOTHING, book, serve } from "./fake.ts";

import assert from "node:assert/strict";
import { afterEach, beforeEach, mock, test } from "node:test";

const client = await import("../src/client.ts");

beforeEach(() => {
  client.resetClient();
  mock.timers.enable({ apis: ["setTimeout", "Date"], now: 1_000_000_000_000 });
});
afterEach(() => {
  mock.timers.reset();
  mock.restoreAll();
});

/** Lets every ready promise run. */
async function settle(): Promise<void> {
  for (let i = 0; i < 20; i++) await new Promise((resolve) => setImmediate(resolve));
}

test("requests to LibriVox start at least a second apart", async () => {
  const seen = serve(() => NOTHING);
  const calls = [1, 2, 3].map((id) => client.findBook(String(id)));
  await settle();
  assert.equal(seen.urls.length, 1);
  mock.timers.tick(client.MIN_GAP_MS);
  await settle();
  assert.equal(seen.urls.length, 2);
  mock.timers.tick(client.MIN_GAP_MS);
  await Promise.all(calls);
  assert.equal(seen.urls.length, 3);
});

test("the same question at once is asked once", async () => {
  const seen = serve(() => ({ books: [book({ id: "86", title: "Emma" })] }));
  const both = [client.findBooks({ id: "86", limit: 1 }), client.findBooks({ id: "86", limit: 1 })];
  await settle();
  mock.timers.tick(client.MIN_GAP_MS);
  const [a, b] = await Promise.all(both);
  assert.deepEqual(a, b);
  assert.equal(seen.urls.length, 1);
});

test("answers are reused until they are stale", async () => {
  const seen = serve(() => ({ books: [book({ id: "86", title: "Emma" })] }));
  await client.findBook("86");
  await client.findBook("86");
  assert.equal(seen.urls.length, 1);
  mock.timers.tick(client.CACHE_MS);
  assert.equal(client.heldBook("86"), undefined);
  await client.findBook("86");
  assert.equal(seen.urls.length, 2);
});

test("a long line of requests is refused, not queued", async () => {
  serve(() => NOTHING);
  const line = client.MAX_WAIT_MS / client.MIN_GAP_MS + 1;
  const calls = Array.from({ length: line }, (_, i) => client.findBook(String(i + 1)));
  await assert.rejects(client.findBook("999"), { code: "unavailable" });
  for (let i = 0; i < line; i++) {
    await settle();
    mock.timers.tick(client.MIN_GAP_MS);
  }
  await Promise.all(calls);
});

test("a request waiting its turn is dropped when an earlier one is told to slow down", async () => {
  let asked = 0;
  serve(() => {
    asked += 1;
    return new Response("", { status: 429, headers: { "retry-after": "60" } });
  });
  const first = assert.rejects(client.findBook("1"), { code: "rate_limited" });
  const second = assert.rejects(client.findBook("2"), { code: "rate_limited" });
  await first;
  await settle();
  mock.timers.tick(client.MIN_GAP_MS);
  await second;
  assert.equal(asked, 1);
});

test("only the newest answers are kept", async () => {
  serve((url) => ({ books: [book({ id: url.searchParams.get("id") ?? "", title: "T" })] }));
  for (let id = 1; id <= 65; id++) {
    const call = client.findBook(String(id));
    await settle();
    mock.timers.tick(client.MIN_GAP_MS);
    await call;
  }
  assert.equal(client.heldBook("1"), undefined);
  assert.equal(client.heldBook("65")?.id, "65");
});

test("a lost connection is unavailable", async () => {
  mock.method(globalThis, "fetch", () => Promise.reject(new TypeError("reset")));
  await assert.rejects(client.archiveMp3s("item"), { code: "unavailable" });
});

test("an answer over the size limit is refused", async () => {
  const chunk = new Uint8Array(1024 * 1024);
  let left = 20;
  const body = new ReadableStream<Uint8Array>({
    pull(controller) {
      if (left-- > 0) controller.enqueue(chunk);
      else controller.close();
    },
  });
  serve(() => new Response(body));
  await assert.rejects(client.archiveMp3s("item"), { code: "unavailable", message: /too large/ });
});
