/**
 * Unit tests for the entrypoint glue, with the SDK's isolate module replaced
 * by stand-ins (the real one imports `cloudflare:workers`, which only exists
 * inside workerd).
 */

import assert from "node:assert/strict";
import { mock, test } from "node:test";

import { HOBBIT, languageOf, SEED } from "./support/intake.ts";
import { lookupParams } from "./support/service.ts";

/** Stand-in for the SDK's `PluginError`. */
class PluginError extends Error {
  /** Wire code. */
  readonly code: string;

  /** `details` JSON text as passed (empty when none). */
  readonly details: string;

  /**
   * Creates an error.
   *
   * @param code - Wire code.
   * @param message - Message.
   * @param details - `details` JSON text.
   */
  constructor(code: string, message: string, details: string) {
    super(message);
    this.code = code;
    this.details = details;
  }

  /**
   * Builds an error from its wire form, as the SDK does.
   *
   * @param code - Wire code.
   * @param message - Message.
   * @param details - `details` JSON text (empty when none).
   * @returns The error.
   */
  static fromWire(code: string, message: string, details = ""): PluginError {
    return new PluginError(code, message, details);
  }
}

/** Stand-in for the SDK's entrypoint base classes. */
class Entrypoint {
  /** The bindings, as the SDK keeps them. */
  readonly env: unknown;

  /**
   * Keeps the bindings.
   *
   * @param _ctx - Execution context, unused.
   * @param env - The bindings.
   */
  constructor(_ctx: unknown, env: unknown) {
    this.env = env;
  }
}

mock.module("@bookclerk/plugin-sdk/workerd", {
  namedExports: {
    BookclerkEntrypoint: Entrypoint,
    MetadataEntrypoint: Entrypoint,
    CliEntrypoint: Entrypoint,
    cliArgs: ({ args }: { args: { name: string; value: string }[] }) =>
      Object.fromEntries(args.map(({ name, value }) => [name, value])),
    jsonPayload: (value: unknown) => value,
    PluginError,
    normalizeLanguage: languageOf,
  },
});
const { Metadata, Cli, default: Plugin } = await import("../src/index.ts");

// Every sign-in here finds its proof at the first try: the real work takes
// seconds in Node, and client.test.ts checks it.
mock.method(crypto.subtle, "digest", (_: string, bytes: Uint8Array) => {
  const digest = new Uint8Array(32);
  for (const [i, byte] of bytes.entries())
    digest[16 + (i % 16)] = (digest[16 + (i % 16)] ?? 0) + byte;
  return Promise.resolve(digest.buffer);
});

/** Milliseconds the mocked clock starts at. */
const START = 1_796_800_000_000;
mock.timers.enable({ apis: ["Date"], now: START });

/** URLs the stubbed global `fetch` saw. */
const seen: string[] = [];

/** What the stubbed global `fetch` answers next. */
let reply: () => Response = () => new Response("", { status: 503 });
globalThis.fetch = (input: string | URL | Request) => {
  seen.push(String(input));
  return Promise.resolve().then(reply);
};

/** Bindings: the plugin reads none. */
const ENV = { CONFIG: {} } as never;

const metadata = new Metadata({} as never, ENV);

/**
 * Asserts that a call fails with a wire error.
 *
 * @param call - The call.
 * @param code - Expected code.
 * @param details - Expected details text.
 */
async function rejects(call: Promise<unknown>, code: string, details: string): Promise<void> {
  await assert.rejects(call, (err: unknown) => {
    assert.ok(err instanceof PluginError);
    assert.equal(err.code, code);
    assert.equal(err.details, details);
    return true;
  });
}

test("describe names the plugin and health asks nothing", async () => {
  assert.deepEqual(await new Plugin({} as never, ENV).describe(), {
    displayName: "Bookclerk catalog",
  });
  assert.deepEqual(await metadata.health(), { ok: true, detail: "" });
  assert.equal(seen.length, 0);
});

test("calls sign in through global fetch and report failures as PluginErrors", async () => {
  const identifiers = [{ scheme: "openLibraryWork", value: "OL1W" } as const];
  await rejects(metadata.passages({ identifiers, languages: [] }), "unavailable", "");
  assert.deepEqual(seen, ["https://api.bookclerk.app/catalog/v1/session"]);
  mock.timers.setTime(START + 60_000);
  reply = () => new Response("", { status: 429, headers: { "retry-after": "60" } });
  await rejects(
    metadata.lookup(lookupParams(identifiers)),
    "rate_limited",
    '{"retryAfterMs":60000}',
  );
  await rejects(
    metadata.passages({ identifiers, languages: [] }),
    "rate_limited",
    '{"retryAfterMs":60000}',
  );
  const { credential } = lookupParams([]);
  await rejects(
    metadata.search({ title: "Dune", author: "Frank Herbert", credential }),
    "rate_limited",
    '{"retryAfterMs":60000}',
  );
  await rejects(
    metadata.editions({ identifiers, mediaKinds: ["audio"], credential }),
    "rate_limited",
    '{"retryAfterMs":60000}',
  );
  assert.equal(seen.length, 2, "a failed sign-in answers for the next minute");
  const nobody = { name: "x", roles: [], ids: [], workIdentifiers: [], languages: ["en"] };
  assert.deepEqual(await metadata.person(nobody), { biographies: [], pictures: [] });
});

test("an unexpected error passes through unchanged", async () => {
  const identifiers = null as never;
  await assert.rejects(metadata.lookup(lookupParams(identifiers)), TypeError);
});

test("the schedule contributes unless it is off or lacks a part it needs", async (t) => {
  const log = t.mock.method(console, "info", () => {});
  const copy = {
    storeIdentifiers: [{ scheme: "isbn", value: "9780593135204" }],
    store: "libro",
    files: [{ algorithm: "chromaprint-1", digest: "00".repeat(32), hashes: 3, durationMs: 371 }],
  };
  const fingerprints = { list: async () => ({ copies: [copy] }) };
  const listings = { list: async () => ({ listings: [HOBBIT] }) };
  const broken = { list: () => Promise.reject(new Error("disk")) };
  let kv = new Map<string, string>();
  const env = {
    CONFIG: { contribute: true },
    SECRETS: { signing_key: SEED },
    KV: {
      get: async (key: string) => kv.get(key) ?? null,
      put: async (key: string, value: string) => void kv.set(key, value),
    },
    LIBRARY: { fingerprints, listings },
  };
  const fire = { signal: new AbortController().signal } as never;
  const fired = (change: object) =>
    new Plugin({} as never, { ...env, ...change } as never).scheduled(fire);
  const claims = "https://api.bookclerk.app/catalog/v1/claims";
  const offer = "https://api.bookclerk.app/catalog/v1/fingerprints/offer";
  /** The requests sent since the last call. */
  const sent = (): string[] => seen.splice(0);
  const said = (): unknown[] => {
    const lines = log.mock.calls.map(({ arguments: [line] }) => line as unknown);
    log.mock.resetCalls();
    return lines;
  };
  sent();
  reply = () => Response.json({ answers: ["known"] });
  await fired({ CONFIG: { contribute: false } });
  await fired({ SECRETS: {} });
  await fired({ SECRETS: undefined });
  await fired({ LIBRARY: undefined });
  await fired({ LIBRARY: {} });
  await fired({ KV: undefined });
  assert.deepEqual(sent(), []);
  await fired({});
  assert.deepEqual(sent(), [claims, offer]);
  assert.deepEqual(said(), [
    "contributed store facts: walked, 1 stated, 0 skipped",
    "contributed fingerprints: walked, 1 offered, 0 uploaded, 0 skipped",
  ]);
  await fired({});
  assert.deepEqual([sent(), said()], [[], []], "the next walks are not due");
  // Each does without the other's part of the library.
  kv = new Map();
  await fired({ LIBRARY: { listings } });
  assert.deepEqual(sent(), [claims]);
  await fired({ LIBRARY: { fingerprints } });
  assert.deepEqual(sent(), [offer]);
  // One that fails is reported, and does not stop the other.
  kv = new Map();
  await assert.rejects(fired({ LIBRARY: { fingerprints, listings: broken } }), /disk/);
  assert.deepEqual(sent(), [offer]);
  kv = new Map();
  await assert.rejects(fired({ LIBRARY: { fingerprints: broken, listings } }), /disk/);
  assert.deepEqual(sent(), [claims]);
});

test("only a deliberate global command sends text and displays checked public fields", async () => {
  const cli = new Cli({} as never, ENV);
  assert.match((await cli.describe()).commands[0]!.about ?? "", /global catalog/);
  const start = seen.length;
  for (const [command, query, limit] of [
    ["lookup", "Dune", "2"],
    ["search", "??", "2"],
    ["search", "a".repeat(1601), "2"],
    ["search", "Dune", "51"],
    ["search", "Dune", "1.5"],
    ["search", "Dune", "0"],
  ] as const) {
    const result = await cli.invoke({
      command,
      args: [
        { name: "query", value: query },
        { name: "limit", value: limit },
      ],
    });
    assert.equal(result.exitCode, 2);
    assert.equal(result.stdout, "");
    assert.equal(result.payload.payload.byteLength, 0);
    assert.ok(!result.stderr.includes(query));
  }
  assert.equal(seen.length, start);
  mock.timers.setTime(START + 300_000);
  const hit = {
    id: "W00000000000000000000000001",
    title: "Dune",
    authors: ["Frank Herbert"],
    score: 1,
  };
  const original = globalThis.fetch;
  const sent: string[] = [];
  const keys = new Set<string>();
  let background = false;
  globalThis.fetch = async (input, init) => {
    if (String(input).endsWith("/session")) {
      const { key } = JSON.parse(String(init?.body)) as { key: string };
      keys.add(key);
      return Response.json({
        token: keys.size === 1 ? "token" : "other",
        tier: "basic",
        expires_in: 3600,
      });
    }
    if (String(input).endsWith("/lookup") || String(input).endsWith("/records")) {
      assert.equal(new Headers(init?.headers).get("authorization"), "Bearer other");
      background = true;
      return Response.json({ generation: "g", rows: {}, records: {} });
    }
    assert.equal(String(input), "https://api.bookclerk.app/catalog/v1/search");
    assert.equal(new Headers(init?.headers).get("authorization"), "Bearer token");
    sent.push(String(init?.body));
    return Response.json({
      meaning: false,
      books: [{ ...hit, private: "discard" }],
      extra: "discard",
    });
  };
  try {
    const result = await cli.invoke({
      command: "search",
      args: [{ name: "query", value: "author:herbert" }],
    });
    assert.equal(result.exitCode, 0);
    assert.deepEqual(JSON.parse(result.stdout), { meaning: false, books: [hit] });
    assert.deepEqual(
      sent.map((body) => JSON.parse(body) as unknown),
      [{ text: "author:herbert", limit: 10 }],
    );
    await metadata.lookup(lookupParams([{ scheme: "openLibraryWork", value: "OL1W" }]));
    assert.ok(background);
    assert.equal(keys.size, 2);
  } finally {
    globalThis.fetch = original;
  }
});
