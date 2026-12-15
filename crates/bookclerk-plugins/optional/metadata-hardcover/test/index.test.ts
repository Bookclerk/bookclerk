/**
 * Unit tests for the Hardcover entrypoint glue, with the SDK's isolate module replaced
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
const { Metadata, default: Plugin } = await import("../src/index.ts");
const { VERSION } = await import("../src/version.ts");

/** Requests the stubbed global `fetch` saw. */
const seen: { url: string; auth: string | null }[] = [];
/** What the stubbed global `fetch` answers next. */
let reply: () => Response = () => new Response(JSON.stringify({ data: { byIsbn: [] } }));
globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
  seen.push({ url: String(input), auth: new Headers(init?.headers).get("authorization") });
  return Promise.resolve().then(reply);
};

const metadata = new Metadata({} as never, { CONFIG: {}, SECRETS: { api_key: "test-token-123" } });

test("describe names the plugin", async () => {
  assert.deepEqual(await new Plugin({} as never, { CONFIG: {}, SECRETS: {} }).describe(), {
    displayName: "Hardcover",
  });
});

test("the version matches plugin.toml", () => {
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  assert.match(manifest, new RegExp(`^version = "${VERSION.replace(/\./g, "\\.")}"$`, "m"));
});

test("health answers without a request and names a missing key", async () => {
  seen.length = 0;
  assert.deepEqual(await metadata.health(), { ok: true, detail: "" });
  const keyless = new Metadata({} as never, { CONFIG: {}, SECRETS: {} });
  const health = await keyless.health();
  assert.equal(health.ok, true);
  assert.match(health.detail, /api_key/);
  const ungranted = new Metadata({} as never, { CONFIG: {} } as never);
  assert.match((await ungranted.health()).detail, /api_key/);
  assert.equal(seen.length, 0);
});

test("lookup and search go through global fetch with the API key", async () => {
  seen.length = 0;
  assert.deepEqual(
    await metadata.lookup({ identifiers: [{ scheme: "isbn", value: "9780547928227" }] }),
    [],
  );
  reply = () => new Response(JSON.stringify({ data: { search: null } }));
  assert.deepEqual(await metadata.search({ title: "Dune" }), []);
  assert.equal(seen.length, 2);
  assert.equal(seen[0]?.auth, "Bearer test-token-123");
});

test("provider failures become PluginErrors with the same code", async () => {
  await assert.rejects(metadata.search({ title: " " }), (err: unknown) => {
    assert.ok(err instanceof PluginError);
    assert.equal(err.code, "invalid_params");
    assert.equal(err.details, "");
    return true;
  });
  const keyless = new Metadata({} as never, { CONFIG: {}, SECRETS: {} });
  await assert.rejects(keyless.search({ title: "Dune" }), (err: unknown) => {
    assert.ok(err instanceof PluginError);
    assert.equal(err.code, "unauthorized");
    return true;
  });
});

test("editions goes through global fetch and carries Retry-After on 429", async () => {
  seen.length = 0;
  reply = () => new Response(JSON.stringify({ data: { editions: [] } }));
  assert.deepEqual(
    await metadata.editions({
      identifiers: [{ scheme: "isbn", value: "9780593135204" }],
      mediaKinds: ["audio"],
    }),
    { groups: [] },
  );
  assert.equal(seen.length, 1);
  reply = () => new Response("", { status: 429, headers: { "retry-after": "3" } });
  await assert.rejects(
    metadata.editions({
      identifiers: [{ scheme: "isbn", value: "9780593135204" }],
      mediaKinds: [],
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
  // Fetch and body failures are ProviderFailures, so break the header read.
  reply = () =>
    ({
      status: 200,
      ok: true,
      headers: {
        get: () => {
          throw new RangeError("unexpected");
        },
      },
    }) as unknown as Response;
  await assert.rejects(metadata.search({ title: "Dune" }), RangeError);
});
