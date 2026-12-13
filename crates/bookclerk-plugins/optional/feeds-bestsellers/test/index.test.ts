/**
 * Unit tests for the entrypoint and the list reads, with the SDK's isolate
 * module replaced by stand-ins (the real one imports `cloudflare:workers`,
 * which only exists inside workerd).
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { mock, test } from "node:test";

/** Stand-in for the SDK's `PluginError`. */
class PluginError extends Error {
  /** Wire code. */
  readonly code: string;

  /**
   * Creates an error.
   *
   * @param code - Wire code.
   * @param message - Message.
   */
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }

  /**
   * Builds an error from its wire form, as the SDK does.
   *
   * @param code - Wire code.
   * @param message - Message.
   * @returns The error.
   */
  static fromWire(code: string, message: string): PluginError {
    return new PluginError(code, message);
  }
}

/** Stand-in for the SDK's entrypoint base classes. */
class Entrypoint {
  /** Bindings. */
  readonly env: unknown;

  /**
   * Keeps the bindings, as `WorkerEntrypoint` does.
   *
   * @param _ctx - Execution context (unused).
   * @param env - Bindings.
   */
  constructor(_ctx: unknown, env: unknown) {
    this.env = env;
  }
}

mock.module("@bookclerk/plugin-sdk/workerd", {
  namedExports: { BookclerkEntrypoint: Entrypoint, StorefrontEntrypoint: Entrypoint, PluginError },
});
const {
  Storefront,
  default: Plugin,
  enabledSources,
  readList,
  settingsOf,
  statusError,
} = await import("../src/index.ts");

/**
 * A fixture's text.
 *
 * @param name - File name under `test/fixtures/`.
 * @returns Its text.
 */
function fixture(name: string): string {
  return readFileSync(new URL(`fixtures/${name}`, import.meta.url), "utf8");
}

/** Settings with every source on, reading the United States charts. */
const BOTH = {
  nyt: true,
  nytApiKey: "secret-key",
  aba: true,
  apple: true,
  appleCountry: "us",
};

/** Settings with every source off. */
const OFF = { nyt: false, aba: false, apple: false, appleCountry: "us" };

/**
 * Asserts that `call` fails with a `PluginError` of `code`.
 *
 * @param call - The failing call.
 * @param code - The wire code.
 */
async function rejectsWith(call: Promise<unknown>, code: string): Promise<void> {
  await assert.rejects(call, (err: unknown) => {
    assert.ok(err instanceof PluginError, String(err));
    assert.equal(err.code, code);
    return true;
  });
}

test("settings turn a source on only with its switch, and the NYT with its key", () => {
  assert.deepEqual(settingsOf({}), OFF);
  const s = settingsOf({
    CONFIG: { nyt_enabled: true, aba_enabled: "yes" },
    SECRETS: { nyt_api_key: "  key " },
  });
  assert.deepEqual(s, { ...OFF, nyt: true, nytApiKey: "key" });
  assert.deepEqual(enabledSources(s), ["nyt"]);
  assert.deepEqual(enabledSources({ ...OFF, nyt: true, aba: true, apple: true }), ["aba", "apple"]);
  assert.deepEqual(settingsOf({ CONFIG: { nyt_enabled: true }, SECRETS: { nyt_api_key: " " } }), {
    ...OFF,
    nyt: true,
  });
  assert.deepEqual(settingsOf({ CONFIG: { apple_enabled: true, apple_country: "de" } }), {
    ...OFF,
    apple: true,
    appleCountry: "de",
  });
  // An unknown country, or an inherited key, reads the United States.
  for (const country of ["xx", "constructor", 7]) {
    assert.equal(settingsOf({ CONFIG: { apple_country: country } }).appleCountry, "us");
  }
});

test("statuses map to wire codes", () => {
  assert.equal(statusError("x", 401).code, "unauthorized");
  assert.equal(statusError("x", 403).code, "unauthorized");
  assert.equal(statusError("x", 404).code, "not_found");
  assert.equal(statusError("x", 429).code, "rate_limited");
  assert.equal(statusError("x", 500).code, "unavailable");
});

test("an NYT list is read with the key and becomes print entries", async () => {
  const seen: string[] = [];
  const page = await readList(
    BOTH,
    { feedId: "nyt-hardcover-fiction", region: "us", cursor: "", limit: 0 },
    (url) => {
      seen.push(url);
      return Promise.resolve(new Response(fixture("nyt.json")));
    },
  );
  assert.equal(seen.length, 1);
  assert.equal(new URL(seen[0] ?? "").searchParams.get("api-key"), "secret-key");
  assert.equal(page.listDate, "2026-12-13");
  assert.deepEqual(
    page.entries.map((e) => [e.rank, e.hit.productId, e.hit.mediaKind, e.hit.origin]),
    [
      [1, "9781954118812", "print", "Hardcover Fiction"],
      [2, "9780385550345", "print", "Hardcover Fiction"],
    ],
  );
});

test("an ABA list is the matching table of the page", async () => {
  const page = await readList(
    BOTH,
    { feedId: "aba-hardcover-fiction", region: "us", cursor: "", limit: 0 },
    () => Promise.resolve(new Response(fixture("aba.html"))),
  );
  assert.equal(page.listDate, "2026-12-09");
  assert.equal(page.entries.length, 2);
  // A list the page lacks is a failure, so the last stored list stays.
  await rejectsWith(
    readList(BOTH, { feedId: "aba-young-adult", region: "us", cursor: "", limit: 0 }, () =>
      Promise.resolve(new Response(fixture("aba.html"))),
    ),
    "unavailable",
  );
});

test("reads refuse cursors, unknown or switched-off feeds and bad answers", async () => {
  const never = (): Promise<Response> => Promise.reject(new Error("no request expected"));
  await rejectsWith(
    readList(BOTH, { feedId: "nyt-hardcover-fiction", region: "us", cursor: "2", limit: 0 }, never),
    "invalid_cursor",
  );
  await rejectsWith(
    readList(BOTH, { feedId: "nyt-unknown", region: "us", cursor: "", limit: 0 }, never),
    "not_found",
  );
  await rejectsWith(
    readList(
      { ...OFF, nyt: true },
      { feedId: "nyt-hardcover-fiction", region: "us", cursor: "", limit: 0 },
      never,
    ),
    "not_found",
  );
  const params = { feedId: "nyt-hardcover-fiction", region: "us", cursor: "", limit: 0 };
  const answer = (body: string, init?: ResponseInit) => () =>
    Promise.resolve(new Response(body, init));
  await rejectsWith(readList(BOTH, params, answer("", { status: 401 })), "unauthorized");
  await rejectsWith(readList(BOTH, params, answer("<html>")), "unavailable");
  await rejectsWith(readList(BOTH, params, answer("{}")), "unavailable");
  await rejectsWith(
    readList(BOTH, params, answer("{}", { headers: { "content-length": "99999999" } })),
    "payload_too_large",
  );
  await rejectsWith(
    readList(BOTH, params, answer("x".repeat(4 * 1024 * 1024 + 1))),
    "payload_too_large",
  );
  await rejectsWith(
    readList(
      BOTH,
      { feedId: "aba-hardcover-fiction", region: "us", cursor: "", limit: 0 },
      answer("", { status: 503 }),
    ),
    "unavailable",
  );
});

/**
 * A fetcher answering Apple's chart and lookup URLs from fixtures, and
 * recording every URL asked.
 *
 * @param chart - The chart fixture.
 * @param seen - Where the asked URLs go.
 * @param lookup - The lookup's answer.
 * @returns The fetcher.
 */
function appleFetcher(
  chart: string,
  seen: string[],
  lookup: () => Response = () => new Response(fixture("apple-lookup.json")),
): (url: string) => Promise<Response> {
  return (url) => {
    seen.push(url);
    return Promise.resolve(
      new URL(url).pathname === "/lookup" ? lookup() : new Response(fixture(chart)),
    );
  };
}

test("an Apple ebook chart keeps the cover ISBNs Apple's lookup confirms", async () => {
  const seen: string[] = [];
  const page = await readList(
    { ...BOTH, appleCountry: "gb" },
    { feedId: "apple-paid-ebooks", region: "gb", cursor: "", limit: 0 },
    appleFetcher("apple-ebooks.json", seen),
  );
  assert.equal(seen.length, 2);
  assert.equal(seen[0], "https://itunes.apple.com/gb/rss/toppaidebooks/limit=100/json");
  const lookup = new URL(seen[1] ?? "");
  assert.equal(lookup.searchParams.get("isbn"), "9781954118812,9780385550345,9781111111113");
  assert.equal(lookup.searchParams.get("country"), "gb");
  assert.equal(page.listDate, "2026-12-12");
  // The cover-less entry has no ISBN, and the lookup answered another id
  // for the fourth one's cover: both are dropped.
  assert.deepEqual(
    page.entries.map((e) => [e.rank, e.hit.productId, e.hit.mediaKind, e.hit.identifiers]),
    [
      [1, "1000000001", "ebook", [{ scheme: "isbn", value: "9781954118812" }]],
      [3, "1000000003", "ebook", [{ scheme: "isbn", value: "9780385550345" }]],
    ],
  );
  const first = page.entries[0]?.hit;
  assert.equal(first?.origin, "Top Paid Ebooks");
  assert.equal(first?.publisher, "Example & Sons");
  assert.equal(first?.description, "A made-up novel for tests.");
  assert.deepEqual(
    first?.credits.map((c) => c.name),
    ["Ann Author", "Bo Author"],
  );
});

test("an Apple audiobook chart keeps every cover ISBN without a lookup", async () => {
  const seen: string[] = [];
  const page = await readList(
    BOTH,
    { feedId: "apple-audiobooks", region: "us", cursor: "", limit: 0 },
    appleFetcher("apple-audiobooks.json", seen),
  );
  assert.deepEqual(seen, ["https://itunes.apple.com/us/rss/topaudiobooks/limit=100/json"]);
  assert.deepEqual(
    page.entries.map((e) => [e.rank, e.hit.productId, e.hit.mediaKind, e.hit.expressionKind]),
    [
      [1, "2000000001", "audio", "narration"],
      [2, "2000000002", "audio", "narration"],
    ],
  );
});

test("Apple failures fail the read, so the last stored chart stays", async () => {
  const params = { feedId: "apple-free-ebooks", region: "us", cursor: "", limit: 0 };
  const seen: string[] = [];
  await rejectsWith(
    readList(
      BOTH,
      params,
      appleFetcher("apple-ebooks.json", seen, () => new Response("", { status: 503 })),
    ),
    "unavailable",
  );
  await rejectsWith(
    readList(
      BOTH,
      params,
      appleFetcher("apple-ebooks.json", seen, () => new Response("<html>")),
    ),
    "unavailable",
  );
  // Apple's error reply to a lookup comes with status 200.
  await rejectsWith(
    readList(
      BOTH,
      params,
      appleFetcher(
        "apple-ebooks.json",
        seen,
        () => new Response(fixture("../../fuzz/apple_lookup/seed_02.json")),
      ),
    ),
    "unavailable",
  );
  // A lookup that confirms nothing is an answer: the chart is empty.
  const none = await readList(
    BOTH,
    params,
    appleFetcher("apple-ebooks.json", seen, () => new Response('{"results":[]}')),
  );
  assert.deepEqual(none.entries, []);
  const answer = (body: string, init?: ResponseInit) => () =>
    Promise.resolve(new Response(body, init));
  await rejectsWith(readList(BOTH, params, answer("", { status: 429 })), "rate_limited");
  await rejectsWith(readList(BOTH, params, answer("[]")), "unavailable");
  await rejectsWith(readList(BOTH, params, answer("not json")), "unavailable");
  await rejectsWith(readList({ ...BOTH, apple: false }, params, answer("{}")), "not_found");
  // A chart naming no ISBN asks no lookup and is an empty list.
  const empty = await readList(BOTH, params, answer(JSON.stringify({ feed: { entry: [] } })));
  assert.deepEqual(empty.entries, []);
});

test("the entrypoint lists the feeds of the sources turned on", async () => {
  const off = new Storefront({} as never, { CONFIG: {} } as never);
  assert.deepEqual(await off.listFeeds(), { feeds: [] });
  assert.equal((await off.health()).detail, "no list source is turned on");
  const on = new Storefront({} as never, { CONFIG: { aba_enabled: true } } as never);
  const feeds = (await on.listFeeds()).feeds;
  assert.ok(feeds.length > 0);
  assert.ok(feeds.every((f) => f.feedId.startsWith("aba-")));
  assert.equal((await on.health()).detail, "lists from aba");
  globalThis.fetch = () => Promise.resolve(new Response(fixture("aba.html")));
  const page = await on.readFeed({
    feedId: "aba-hardcover-fiction",
    region: "us",
    cursor: "",
    limit: 0,
  });
  assert.equal(page.entries.length, 2);
});

test("describe is a catalog-only store with feeds", async () => {
  const described = await new Plugin({} as never, { CONFIG: {} } as never).describe();
  assert.equal(described.portalAuthMode, "none");
  assert.equal(described.catalog?.feeds, true);
  assert.equal(described.catalog?.detailByIsbn, false);
});

test("the Apple feeds name the chosen country and its language", async () => {
  const on = new Storefront(
    {} as never,
    { CONFIG: { apple_enabled: true, apple_country: "de" } } as never,
  );
  const feeds = (await on.listFeeds()).feeds;
  assert.deepEqual(
    feeds.map((f) => [f.feedId, f.regions, f.languages, f.mediaKinds, f.refreshEveryHours]),
    [
      ["apple-audiobooks", ["de"], ["de"], ["audio"], 24],
      ["apple-paid-ebooks", ["de"], ["de"], ["ebook"], 24],
      ["apple-free-ebooks", ["de"], ["de"], ["ebook"], 24],
    ],
  );
  assert.equal((await on.health()).detail, "lists from apple");
});
