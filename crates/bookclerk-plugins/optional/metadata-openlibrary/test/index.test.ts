/**
 * Unit tests for the entrypoint glue, with the SDK's isolate module replaced
 * by stand-ins (the real one imports `cloudflare:workers`, which only exists
 * inside workerd).
 */

import assert from "node:assert/strict";
import { mock, test } from "node:test";

/** The credential a provider without a lookup account receives. */
const NO_ACCOUNT = { accountId: "", credentials: new Uint8Array(), refreshKeptElsewhere: false };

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

/** Requests the stubbed global `fetch` saw. */
const seen: { url: string; agent: string | null }[] = [];
/** What the stubbed global `fetch` answers next. */
let reply: () => Response = () => new Response(JSON.stringify({ docs: [] }));
globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
  seen.push({ url: String(input), agent: new Headers(init?.headers).get("user-agent") });
  return Promise.resolve().then(reply);
};

const metadata = new Metadata({} as never, { CONFIG: { contact_email: "ops@example.org" } });

test("describe names the plugin", async () => {
  assert.deepEqual(
    await new Plugin({} as never, { CONFIG: { contact_email: undefined } }).describe(),
    { displayName: "Open Library" },
  );
});

test("health answers without a request", async () => {
  seen.length = 0;
  assert.deepEqual(await metadata.health(), { ok: true, detail: "" });
  assert.equal(seen.length, 0);
});

test("lookup and search go through global fetch with the contact email", async () => {
  seen.length = 0;
  assert.deepEqual(
    await metadata.lookup({
      credential: NO_ACCOUNT,
      identifiers: [{ scheme: "isbn", value: "9780547928227" }],
    }),
    [],
  );
  assert.deepEqual(await metadata.search({ credential: NO_ACCOUNT, title: "Dune" }), []);
  assert.equal(seen.length, 2);
  assert.match(seen[0]?.agent ?? "", /\(ops@example\.org; /);
});

test("provider failures become PluginErrors with the same code", async () => {
  await assert.rejects(metadata.search({ credential: NO_ACCOUNT, title: " " }), (err: unknown) => {
    assert.ok(err instanceof PluginError);
    assert.equal(err.code, "invalid_params");
    return true;
  });
  reply = () => new Response("", { status: 503 });
  await assert.rejects(
    metadata.search({ credential: NO_ACCOUNT, title: "Dune" }),
    (err: unknown) => {
      assert.ok(err instanceof PluginError);
      assert.equal(err.code, "unavailable");
      return true;
    },
  );
});

test("editions goes through global fetch and carries Retry-After on 429", async () => {
  seen.length = 0;
  reply = () => new Response(JSON.stringify({ docs: [] }));
  assert.deepEqual(
    await metadata.editions({
      credential: NO_ACCOUNT,
      identifiers: [{ scheme: "isbn", value: "9780593135204" }],
      mediaKinds: ["audio"],
    }),
    { groups: [] },
  );
  assert.equal(seen.length, 1, "no placed work, so no audio search");
  reply = () => new Response("", { status: 429, headers: { "retry-after": "3" } });
  await assert.rejects(
    metadata.editions({
      credential: NO_ACCOUNT,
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
  await assert.rejects(metadata.search({ credential: NO_ACCOUNT, title: "Dune" }), RangeError);
});
