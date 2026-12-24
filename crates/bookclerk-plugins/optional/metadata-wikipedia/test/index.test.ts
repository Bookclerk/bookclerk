/**
 * Unit tests for the entrypoint glue, with the SDK's isolate module replaced
 * by stand-ins (the real one imports `cloudflare:workers`, which only exists
 * inside workerd).
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { mock, test } from "node:test";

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
  namedExports: { BookclerkEntrypoint: Entrypoint, MetadataEntrypoint: Entrypoint, PluginError },
});
const { Metadata, default: Plugin, guarded } = await import("../src/index.ts");
const { VERSION } = await import("../src/version.ts");

/** Requests the stubbed global `fetch` saw. */
const seen: { url: string; agent: string | null }[] = [];
/** What the stubbed global `fetch` answers next. */
let reply: () => Response = () =>
  new Response(JSON.stringify({ query: { search: [] } }), { status: 200 });
globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
  seen.push({ url: String(input), agent: new Headers(init?.headers).get("user-agent") });
  return Promise.resolve().then(reply);
};

const metadata = new Metadata({} as never, { CONFIG: { contact_email: "ops@example.org" } });

test("the version matches plugin.toml", () => {
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  const line = manifest.split("\n").find((l) => l.startsWith("version = "));
  assert.equal(line, `version = "${VERSION}"`);
});

test("describe names the plugin", async () => {
  assert.deepEqual(
    await new Plugin({} as never, { CONFIG: { contact_email: undefined } }).describe(),
    { displayName: "Wikipedia" },
  );
});

test("health answers without a request", async () => {
  seen.length = 0;
  assert.deepEqual(await metadata.health(), { ok: true, detail: "" });
  assert.equal(seen.length, 0);
});

test("passages goes through global fetch with the contact email", async () => {
  seen.length = 0;
  assert.deepEqual(
    await metadata.passages({
      identifiers: [{ scheme: "openLibraryWork", value: "OL21745884W" }],
      languages: ["en"],
    }),
    { passages: [] },
  );
  assert.equal(seen.length, 1);
  assert.match(seen[0]?.agent ?? "", /^Bookclerk-Wikipedia\/.* \(ops@example\.org; /);
});

test("person goes through global fetch", async () => {
  seen.length = 0;
  assert.deepEqual(
    await metadata.person({
      name: "Scott Brick",
      roles: ["narrator"],
      ids: [],
      workIdentifiers: [],
      languages: ["en"],
    }),
    { biographies: [], pictures: [] },
  );
  assert.equal(new URL(seen[0]?.url ?? "").hostname, "query.wikidata.org");
});

test("rate limits become rate_limited PluginErrors with the wait", async () => {
  reply = () => new Response("", { status: 429, headers: { "retry-after": "3" } });
  await assert.rejects(
    metadata.passages({
      identifiers: [{ scheme: "openLibraryWork", value: "OL21745884W" }],
      languages: [],
    }),
    (err: unknown) => {
      assert.ok(err instanceof PluginError);
      assert.equal(err.code, "rate_limited");
      assert.equal(err.details, JSON.stringify({ retryAfterMs: 3000 }));
      return true;
    },
  );
});

test("other errors pass through unchanged", async () => {
  await assert.rejects(
    guarded(() => Promise.reject(new RangeError("unexpected"))),
    RangeError,
  );
  const { ProviderFailure } = await import("../src/wikipedia.ts");
  await assert.rejects(
    guarded(() => Promise.reject(new ProviderFailure("unavailable", "down"))),
    (err: unknown) => err instanceof PluginError && err.details === "",
  );
});
