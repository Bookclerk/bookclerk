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

/** Settings with both sources on. */
const BOTH = { nyt: true, nytApiKey: "secret-key", aba: true };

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
  assert.deepEqual(settingsOf({}), { nyt: false, aba: false });
  const s = settingsOf({
    CONFIG: { nyt_enabled: true, aba_enabled: "yes" },
    SECRETS: { nyt_api_key: "  key " },
  });
  assert.deepEqual(s, { nyt: true, nytApiKey: "key", aba: false });
  assert.deepEqual(enabledSources(s), ["nyt"]);
  assert.deepEqual(enabledSources({ nyt: true, aba: true }), ["aba"]);
  assert.deepEqual(settingsOf({ CONFIG: { nyt_enabled: true }, SECRETS: { nyt_api_key: " " } }), {
    nyt: true,
    aba: false,
  });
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
      { nyt: true, aba: false },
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
