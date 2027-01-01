/**
 * Unit tests for signing in and for failed requests.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  BURST,
  CatalogClient,
  MAX_BODY_BYTES,
  MAX_WAIT_MS,
  SPACING_MS,
  pauseMs,
  readCapped,
  sessionBody,
} from "../src/client.ts";
import { PATHS, ProviderFailure, hasLeadingZeros, sessionText } from "../src/protocol.ts";
import { NOW_MS, service } from "./support/service.ts";

/** A key whose rows the tests ask for. */
const KEY = "12345".padEnd(32, "0");

/**
 * Checks that a call fails the way the host understands.
 *
 * @param call - The call.
 * @param code - Expected code.
 * @param message - What the message must hold.
 * @returns The failure.
 */
async function fails(
  call: Promise<unknown>,
  code: ProviderFailure["code"],
  message: RegExp,
): Promise<ProviderFailure> {
  const err = await call.then(
    () => assert.fail("the call succeeded"),
    (e: unknown) => e,
  );
  assert.ok(err instanceof ProviderFailure);
  assert.equal(err.code, code);
  assert.match(err.message, message);
  return err;
}

test("a sign-in proves its work and signs with a new key every time", async () => {
  const url = "https://api.bookclerk.app/catalog/v1/session";
  const bodies = [await sessionBody(url, 5, 8), await sessionBody(url, 5, 8)];
  const keys = new Set<string>();
  for (const body of bodies) {
    const sent = JSON.parse(body) as {
      v: number;
      key: string;
      at: number;
      nonce: number;
      sig: string;
    };
    assert.equal(sent.v, 1);
    assert.equal(sent.at, 5);
    keys.add(sent.key);
    const text = new TextEncoder().encode(sessionText(url, sent.key, sent.at, sent.nonce));
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", text));
    assert.equal(digest[0], 0);
    const key = await crypto.subtle.importKey(
      "raw",
      Buffer.from(sent.key, "base64url"),
      { name: "Ed25519" },
      false,
      ["verify"],
    );
    const signature = Buffer.from(sent.sig, "base64url");
    assert.ok(await crypto.subtle.verify({ name: "Ed25519" }, key, signature, text));
  }
  assert.equal(keys.size, 2);
});

test("zero bits are counted from the front", () => {
  assert.ok(hasLeadingZeros(Uint8Array.of(0, 0, 0x3f, 0xff), 18));
  assert.ok(!hasLeadingZeros(Uint8Array.of(0, 0, 0x40, 0), 18));
  assert.ok(!hasLeadingZeros(Uint8Array.of(0x80, 0, 0, 0), 1));
});

test("one token serves calls until a minute before it ends", async () => {
  let now = NOW_MS;
  const { client, seen } = service(undefined, { now: () => now });
  await client.rows(KEY);
  now += 3_539_000;
  await client.rows(KEY);
  assert.deepEqual(
    seen.map((s) => s.token),
    [undefined, "token-1", "token-1"],
  );
  now += 1_000;
  await client.rows(KEY);
  assert.equal(seen.at(-1)?.token, "token-2");
});

test("a refused token is replaced once", async () => {
  const once = service((s, count) =>
    count === 1 ? new Response("no", { status: 401 }) : undefined,
  );
  assert.deepEqual(await once.client.rows(KEY), []);
  assert.deepEqual(
    once.seen.map((s) => s.token),
    [undefined, "token-1", undefined, "token-2"],
  );
  const always = service((s) =>
    s.path === PATHS.session ? undefined : new Response("no", { status: 401 }),
  );
  await fails(always.client.rows(KEY), "unavailable", /HTTP 401/);
  assert.equal(always.seen.length, 4);
});

test("refusals and broken answers become failures the host understands", async () => {
  const answer = (response: () => Response) =>
    service((s) => (s.path === PATHS.session ? undefined : response())).client.rows(KEY);
  const limited = await fails(
    answer(() => new Response("", { status: 429, headers: { "retry-after": "7" } })),
    "rate_limited",
    /fewer requests/,
  );
  assert.equal(limited.retryAfterMs, 7000);
  await fails(
    answer(() => new Response("", { status: 503 })),
    "unavailable",
    /HTTP 503/,
  );
  await fails(
    answer(() => new Response(null, { status: 302, headers: { location: "https://x.example" } })),
    "unavailable",
    /HTTP 302/,
  );
  await fails(
    answer(() => new Response("{")),
    "unavailable",
    /not JSON/,
  );
  await fails(
    answer(() => new Response("[]")),
    "unavailable",
    /not in its format/,
  );
  await fails(
    answer(() => new Response(new Uint8Array(MAX_BODY_BYTES + 1))),
    "unavailable",
    /too large/,
  );
  const broken = new ReadableStream({
    pull(controller) {
      controller.error(new Error("cut off"));
    },
  });
  await fails(
    answer(() => new Response(broken)),
    "unavailable",
    /cut off/,
  );
  await fails(
    service((s) =>
      s.path === PATHS.session ? new Response("{}", { status: 403 }) : undefined,
    ).client.rows(KEY),
    "unavailable",
    /clock/,
  );
  const down = new CatalogClient({
    fetch: () => Promise.reject(new TypeError("no route")),
    workBits: 0,
  });
  await fails(down.rows(KEY), "unavailable", /no route/);
});

test("a failed sign-in is not tried again for a minute", async () => {
  let now = NOW_MS;
  const { client, seen } = service(
    (_, count) => (count === 0 ? new Response("", { status: 503 }) : undefined),
    { now: () => now },
  );
  await fails(client.rows(KEY), "unavailable", /HTTP 503/);
  now += 59_999;
  await fails(client.rows(KEY), "unavailable", /HTTP 503/);
  assert.equal(seen.length, 1);
  now += 1;
  assert.deepEqual(await client.rows(KEY), []);
  assert.equal(seen.length, 3);
});

test("records without a usable id cost no request", async () => {
  const { client, seen } = service();
  assert.equal((await client.records(["nonsense"], "E", [])).records.size, 0);
  assert.equal(seen.length, 0);
});

test("pauses are capped and default to a minute", () => {
  assert.equal(pauseMs("60"), 60_000);
  assert.equal(pauseMs(null), 60_000);
  assert.equal(pauseMs("soon"), 60_000);
  assert.equal(pauseMs("999999999"), 3_600_000);
});

test("bodies are read whole up to their cap", async () => {
  assert.equal((await readCapped(new Response(null), 4))?.length, 0);
  assert.equal((await readCapped(new Response("four"), 4))?.length, 4);
  assert.equal(await readCapped(new Response("fives"), 4), undefined);
});

test("requests keep under the service's rate, and too long a queue is refused", async () => {
  let now = NOW_MS;
  const sentAt: number[] = [];
  const { client } = service(
    (s) => {
      if (s.path !== PATHS.session) sentAt.push(now);
      return undefined;
    },
    {
      now: () => now,
      sleep: async (ms) => {
        now += ms;
      },
    },
  );
  for (let i = 0; i < 100; i++) await client.rows(KEY);
  assert.equal(sentAt[BURST - 1], NOW_MS, "a burst goes at once");
  for (const at of sentAt)
    assert.ok(sentAt.filter((t) => t >= at && t < at + 60_000).length <= 30, "30 a minute");

  // Calls that wait together queue up behind each other.
  const queued = service(undefined, { now: () => NOW_MS, sleep: async () => {} }).client;
  for (let i = 0; i < BURST + MAX_WAIT_MS / SPACING_MS; i++) await queued.rows(KEY);
  const refused = await fails(queued.rows(KEY), "rate_limited", /waiting/);
  assert.equal(refused.retryAfterMs, MAX_WAIT_MS + SPACING_MS);

  // Without a stand-in clock the wait is a timer.
  const start = Date.now();
  const timed = service(undefined, { now: Date.now, sleep: undefined as never }).client;
  for (let i = 0; i <= BURST; i++) await timed.rows(KEY);
  assert.ok(Date.now() - start >= SPACING_MS - 50);
});

test("global search retries stale authorization once, checks every hit and rejects repeated ids", async () => {
  const hit = { id: "W00000000000000000000000001", title: "Dune", authors: [], score: 0.8 };
  let books: unknown[] = [hit];
  const { client, seen } = service((request, count) =>
    request.path === PATHS.search
      ? count === 1
        ? new Response("", { status: 401 })
        : Response.json({ books, meaning: true })
      : undefined,
  );
  assert.deepEqual(await client.search("Dune", 1), { books, meaning: true });
  assert.deepEqual(
    seen.map((row) => row.token),
    [undefined, "token-1", undefined, "token-2"],
  );
  for (const invalid of [
    [hit, hit],
    [{ ...hit, id: "wrong" }],
    [{ ...hit, score: 2 }],
    [{ ...hit, authors: [{}] }],
    [{ ...hit, title: "" }],
  ]) {
    books = invalid;
    await fails(client.search("Dune", 2), "unavailable", /search/);
  }
  books = [hit, { ...hit, id: "W00000000000000000000000002" }];
  await fails(client.search("Dune", 1), "unavailable", /search/);
});
