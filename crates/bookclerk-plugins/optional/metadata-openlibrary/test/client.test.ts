/**
 * Unit tests for the Open Library client against a scripted `fetch`.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type { MetadataEditionsParams } from "@bookclerk/plugin-sdk/workerd";

import {
  MAX_BODY_BYTES,
  REQUEST_GAP_MS,
  editions,
  lookup,
  readCapped,
  search,
  type ClientOptions,
  type Fetch,
} from "../src/client.ts";
import { ProviderFailure } from "../src/openlibrary.ts";

/** The credential a provider without a lookup account receives. */
const NO_ACCOUNT = { accountId: "", credentials: new Uint8Array(), refreshKeptElsewhere: false };

/** One request the scripted `fetch` saw. */
interface Seen {
  /** Requested URL. */
  url: string;
  /** Request headers. */
  headers: Headers;
  /** Abort signal the request was sent with. */
  signal: AbortSignal | null | undefined;
}

/**
 * Client options whose `fetch` answers with `reply` and records each call.
 *
 * @param reply - Builds the response, or throws to simulate a network error.
 * @returns The options and the list of requests seen.
 */
function scripted(reply: () => Response): { options: ClientOptions; seen: Seen[] } {
  const seen: Seen[] = [];
  const fetch: Fetch = (url, init) => {
    seen.push({ url, headers: new Headers(init.headers), signal: init.signal });
    return Promise.resolve().then(reply);
  };
  return { options: { fetch, version: "0.1.0", contactEmail: "ops@example.org" }, seen };
}

/**
 * Asserts that `promise` rejects with a `ProviderFailure` of `code`.
 *
 * @param promise - The call under test.
 * @param code - Expected failure code.
 * @param message - Pattern the message must match.
 */
async function rejectsWith(
  promise: Promise<unknown>,
  code: string,
  message: RegExp,
): Promise<void> {
  await assert.rejects(promise, (err: unknown) => {
    assert.ok(err instanceof ProviderFailure);
    assert.equal(err.code, code);
    assert.match(err.message, message);
    return true;
  });
}

/**
 * A chunked body that never ends, counting how many chunks were pulled.
 *
 * @returns The stream and a reader of its state.
 */
function endless(): {
  body: ReadableStream<Uint8Array>;
  state: { pulled: number; cancelled: boolean };
} {
  const state = { pulled: 0, cancelled: false };
  const chunk = new Uint8Array(64 * 1024).fill(0x20);
  const body = new ReadableStream<Uint8Array>({
    pull(controller) {
      state.pulled++;
      controller.enqueue(chunk);
    },
    cancel() {
      state.cancelled = true;
    },
  });
  return { body, state };
}

/**
 * A body that sends one chunk and then fails, as a dropped connection does.
 *
 * @returns The stream.
 */
function broken(): ReadableStream<Uint8Array> {
  let sent = false;
  return new ReadableStream<Uint8Array>({
    pull(controller) {
      if (sent) {
        controller.error(new TypeError("connection reset"));
        return;
      }
      sent = true;
      controller.enqueue(new TextEncoder().encode("{"));
    },
  });
}

const HOBBIT = readFileSync(new URL("fixtures/search-isbn.json", import.meta.url), "utf8");

test("lookup sends one identified request and maps the answer", async () => {
  const { options, seen } = scripted(() => new Response(HOBBIT, { status: 200 }));
  const records = await lookup(options, {
    credential: NO_ACCOUNT,
    identifiers: [{ scheme: "isbn", value: "978-0-547-92822-7" }],
  });
  assert.equal(records.length, 1);
  assert.equal(records[0]?.publisher, "Mariner Books");
  assert.equal(seen.length, 1);
  assert.match(
    seen[0]?.url ?? "",
    /^https:\/\/openlibrary\.org\/search\.json\?isbn=9780547928227&/,
  );
  assert.equal(
    seen[0]?.headers.get("user-agent"),
    "Bookclerk-OpenLibrary/0.1.0 (ops@example.org; https://bookclerk.app)",
  );
  assert.equal(seen[0]?.headers.get("accept"), "application/json");
  assert.ok(seen[0]?.signal instanceof AbortSignal);
  assert.equal(seen[0]?.signal.aborted, false);
});

test("lookup with no served identifier makes no request", async () => {
  const { options, seen } = scripted(() => new Response(HOBBIT));
  assert.deepEqual(
    await lookup(options, {
      credential: NO_ACCOUNT,
      identifiers: [{ scheme: "asin", value: "B0036S4B2G" }],
    }),
    [],
  );
  assert.equal(seen.length, 0);
});

test("search filters hits by title", async () => {
  const { options, seen } = scripted(() => new Response(HOBBIT));
  assert.equal((await search(options, { credential: NO_ACCOUNT, title: "Hobbit" })).length, 1);
  assert.equal((await search(options, { credential: NO_ACCOUNT, title: "Dune" })).length, 0);
  assert.equal(seen.length, 2);
});

test("a 404 is no match", async () => {
  const { options } = scripted(() => new Response("", { status: 404 }));
  assert.deepEqual(await search(options, { credential: NO_ACCOUNT, title: "Hobbit" }), []);
});

test("error statuses are unavailable", async () => {
  for (const status of [500, 503, 403]) {
    const { options } = scripted(() => new Response("", { status }));
    await rejectsWith(
      search(options, { credential: NO_ACCOUNT, title: "Hobbit" }),
      "unavailable",
      new RegExp(`HTTP ${status}`),
    );
  }
});

test("HTTP 429 is rate_limited with the asked wait", async () => {
  const { options } = scripted(
    () => new Response("", { status: 429, headers: { "retry-after": "7" } }),
  );
  await assert.rejects(
    search(options, { credential: NO_ACCOUNT, title: "Hobbit" }),
    (err: unknown) => {
      assert.ok(err instanceof ProviderFailure);
      assert.equal(err.code, "rate_limited");
      assert.equal(err.retryAfterMs, 7000);
      return true;
    },
  );
  const bare = scripted(() => new Response("", { status: 429 }));
  await assert.rejects(editions(bare.options, editionsParams(["audio"])), (err: unknown) => {
    assert.ok(err instanceof ProviderFailure);
    assert.equal(err.code, "rate_limited");
    assert.equal(err.retryAfterMs, undefined);
    return true;
  });
});

/**
 * `editions` params naming one ISBN-13, one ISBN-10 of another work and an ASIN.
 *
 * @param mediaKinds - The wanted carriers.
 * @returns The params.
 */
function editionsParams(mediaKinds: MetadataEditionsParams["mediaKinds"]): MetadataEditionsParams {
  return {
    credential: NO_ACCOUNT,
    identifiers: [
      { scheme: "isbn", value: "9780593135204" },
      { scheme: "isbn", value: "0441172717" },
      { scheme: "asin", value: "B08FHBV4ZX" },
    ],
    mediaKinds,
  };
}

test("editions places ISBNs, then asks for audio editions a second later", async () => {
  const placement = readFileSync(
    new URL("../fuzz/placement_response/seed_00_two_works.json", import.meta.url),
    "utf8",
  );
  const audio = readFileSync(
    new URL("../fuzz/audio_response/seed_00_two_works.json", import.meta.url),
    "utf8",
  );
  const bodies = [placement, audio];
  const { options, seen } = scripted(() => new Response(bodies.shift() ?? "{}"));
  const slept: number[] = [];
  options.sleep = (ms) => {
    slept.push(ms);
    return Promise.resolve();
  };
  const answer = await editions(options, editionsParams(["audio"]));
  assert.equal(seen.length, 2);
  assert.deepEqual(slept, [REQUEST_GAP_MS]);
  assert.match(
    new URL(seen[0]!.url).searchParams.get("q") ?? "",
    /^isbn:\(9780593135204 OR 9780441172719\)$/,
  );
  assert.match(new URL(seen[1]!.url).searchParams.get("q") ?? "", /format:/);
  for (const request of seen)
    assert.match(request.headers.get("user-agent") ?? "", /ops@example\.org/);
  const byIsbn = new Map(answer.groups.map((g) => [g.identifier.value, g]));
  assert.deepEqual([...byIsbn.keys()].sort(), ["0441172717", "9780593135204"]);
  const phm = byIsbn.get("9780593135204")!;
  assert.deepEqual(phm.workIdentifiers, [{ scheme: "openLibraryWork", value: "OL21745884W" }]);
  assert.equal(phm.editions[0]?.mediaKind, "audio");
  assert.ok(phm.editions[0]?.identifiers.some((i) => i.value === "9781713630296"));
  assert.ok(phm.otherIdentifiers.length > 0);
  assert.ok(!phm.otherIdentifiers.some((i) => i.value === "9780593135204"));
  assert.equal(byIsbn.get("0441172717")?.editions[0]?.title, "Dune (Unabridged Audio CD)");
});

test("editions without audio wanted makes one request", async () => {
  const { options, seen } = scripted(
    () => new Response('{"docs":[{"key":"/works/OL1W","title":"T","isbn":["9780593135204"]}]}'),
  );
  options.sleep = () => assert.fail("no second request");
  const answer = await editions(options, editionsParams(["print"]));
  assert.equal(seen.length, 1);
  assert.equal(answer.groups.length, 1);
  assert.deepEqual(answer.groups[0]?.editions, []);
});

test("editions with no ISBN or no placed work stops early", async () => {
  const none = scripted(() => assert.fail("no request"));
  const answer = await editions(none.options, {
    credential: NO_ACCOUNT,
    identifiers: [{ scheme: "asin", value: "B08FHBV4ZX" }],
    mediaKinds: [],
  });
  assert.deepEqual(answer, { groups: [] });
  const missing = scripted(() => new Response("", { status: 404 }));
  assert.deepEqual(await editions(missing.options, editionsParams([])), { groups: [] });
  assert.equal(missing.seen.length, 1);
});

test("a network error is unavailable", async () => {
  const { options } = scripted(() => {
    throw new TypeError("connection reset");
  });
  await rejectsWith(
    search(options, { credential: NO_ACCOUNT, title: "Hobbit" }),
    "unavailable",
    /request failed: connection reset/,
  );
  const { options: odd } = scripted(() => {
    throw "boom";
  });
  await rejectsWith(
    search(odd, { credential: NO_ACCOUNT, title: "Hobbit" }),
    "unavailable",
    /request failed: boom/,
  );
});

test("a body that is not JSON is unavailable", async () => {
  const { options } = scripted(() => new Response("<html>"));
  await rejectsWith(
    search(options, { credential: NO_ACCOUNT, title: "Hobbit" }),
    "unavailable",
    /not JSON/,
  );
});

test("an oversized body is refused before and after reading", async () => {
  const declared = scripted(
    () => new Response("{}", { headers: { "content-length": String(MAX_BODY_BYTES + 1) } }),
  );
  await rejectsWith(
    search(declared.options, { credential: NO_ACCOUNT, title: "Hobbit" }),
    "unavailable",
    /too large/,
  );
  const actual = scripted(() => new Response(" ".repeat(MAX_BODY_BYTES + 1)));
  await rejectsWith(
    search(actual.options, { credential: NO_ACCOUNT, title: "Hobbit" }),
    "unavailable",
    /too large/,
  );
});

test("a body without a length is cut off at the cap", async () => {
  const { body, state } = endless();
  const chunked = scripted(() => new Response(body));
  await rejectsWith(
    search(chunked.options, { credential: NO_ACCOUNT, title: "Hobbit" }),
    "unavailable",
    /too large/,
  );
  assert.equal(state.cancelled, true);
  assert.ok(state.pulled * 64 * 1024 <= MAX_BODY_BYTES + 2 * 64 * 1024);
});

test("readCapped reads a missing body as empty", async () => {
  assert.deepEqual(await readCapped(new Response(null), 10), new Uint8Array());
});

test("a body that fails after the headers is unavailable", async () => {
  const { options } = scripted(() => new Response(broken()));
  await rejectsWith(
    search(options, { credential: NO_ACCOUNT, title: "Hobbit" }),
    "unavailable",
    /response failed: connection reset/,
  );
  const { options: odd } = scripted(
    () =>
      ({
        status: 200,
        ok: true,
        headers: new Headers(),
        body: { getReader: () => ({ read: () => Promise.reject("boom") }) },
      }) as unknown as Response,
  );
  await rejectsWith(
    search(odd, { credential: NO_ACCOUNT, title: "Hobbit" }),
    "unavailable",
    /response failed: boom/,
  );
});
