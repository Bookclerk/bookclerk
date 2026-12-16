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
  namedExports: {
    BookclerkEntrypoint: Entrypoint,
    MetadataEntrypoint: Entrypoint,
    StorefrontEntrypoint: Entrypoint,
    PluginError,
  },
});
const { Metadata, Storefront, default: Plugin } = await import("../src/index.ts");
const { encodeCredentials } = await import("../src/signin.ts");
const { VERSION } = await import("../src/version.ts");

/** Requests the stubbed global `fetch` saw. */
const seen: { url: string; auth: string | null }[] = [];
/** What the stubbed global `fetch` answers next. */
let reply: () => Response = () => new Response(JSON.stringify({ data: { byIsbn: [] } }));
globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
  seen.push({ url: String(input), auth: new Headers(init?.headers).get("authorization") });
  return Promise.resolve().then(reply);
};

const metadata = new Metadata({} as never, {
  CONFIG: { lookup_account: undefined },
  SECRETS: {},
  OAUTH: {},
});

/** The credential the host hands over for a linked account. */
const credential = {
  accountId: "42",
  credentials: encodeCredentials({
    accessToken: "test-token-123",
    refreshToken: "refresh-token-1",
    expiresAtMs: Date.now() + 3_600_000,
    clientId: "client-1",
  }),
  refreshKeptElsewhere: true,
};

/** No linked account. */
const none = { accountId: "", credentials: new Uint8Array(), refreshKeptElsewhere: false };

test("describe names the plugin", async () => {
  assert.deepEqual(
    await new Plugin({} as never, {
      CONFIG: { lookup_account: undefined },
      SECRETS: {},
      OAUTH: {},
    }).describe(),
    {
      displayName: "Hardcover",
      portalAuthMode: "oauth",
    },
  );
});

test("the version matches plugin.toml", () => {
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  assert.ok(manifest.split("\n").includes(`version = "${VERSION}"`), VERSION);
});

test("health answers without a request", async () => {
  seen.length = 0;
  assert.deepEqual(await metadata.health(), { ok: true, detail: "" });
  assert.equal(seen.length, 0);
});

test("lookup and search go through global fetch with the linked account's token", async () => {
  seen.length = 0;
  assert.deepEqual(
    await metadata.lookup({
      identifiers: [{ scheme: "isbn", value: "9780547928227" }],
      credential,
    } as never),
    [],
  );
  reply = () => new Response(JSON.stringify({ data: { search: null } }));
  assert.deepEqual(await metadata.search({ title: "Dune", credential } as never), []);
  assert.equal(seen.length, 2);
  assert.equal(seen[0]?.auth, "Bearer test-token-123");
});

test("provider failures become PluginErrors with the same code", async () => {
  await assert.rejects(metadata.search({ title: " ", credential } as never), (err: unknown) => {
    assert.ok(err instanceof PluginError);
    assert.equal(err.code, "invalid_params");
    assert.equal(err.details, "");
    return true;
  });
  await assert.rejects(
    metadata.search({ title: "Dune", credential: none } as never),
    (err: unknown) => {
      assert.ok(err instanceof PluginError);
      assert.equal(err.code, "unauthorized");
      return true;
    },
  );
});

test("editions goes through global fetch and carries Retry-After on 429", async () => {
  seen.length = 0;
  reply = () => new Response(JSON.stringify({ data: { editions: [] } }));
  assert.deepEqual(
    await metadata.editions({
      identifiers: [{ scheme: "isbn", value: "9780593135204" }],
      mediaKinds: ["audio"],
      credential,
    } as never),
    { groups: [] },
  );
  assert.equal(seen.length, 1);
  reply = () => new Response("", { status: 429, headers: { "retry-after": "3" } });
  await assert.rejects(
    metadata.editions({
      identifiers: [{ scheme: "isbn", value: "9780593135204" }],
      mediaKinds: [],
      credential,
    } as never),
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
  await assert.rejects(metadata.search({ title: "Dune", credential } as never), RangeError);
});

test("the storefront scans nothing and refreshes only near expiry", async () => {
  const storefront = new Storefront({} as never, {
    CONFIG: { lookup_account: undefined },
    SECRETS: {},
    OAUTH: {},
  });
  assert.deepEqual(await storefront.scan({} as never), {
    books: [],
    removed: [],
    nextCursor: "",
    syncToken: "",
    complete: true,
    storePages: 0,
  });
  assert.deepEqual(await storefront.searchCatalog({ query: "Dune" } as never), []);
  seen.length = 0;
  const fresh = await storefront.refreshCredentials({
    accountId: "42",
    credentials: credential.credentials,
    refreshWithinMs: 60_000,
  } as never);
  assert.equal(fresh.refreshedCredentials, undefined);
  assert.equal(seen.length, 0);
  reply = () =>
    new Response(
      JSON.stringify({
        access_token: "new-access-1",
        refresh_token: "new-refresh-1",
        token_type: "Bearer",
        expires_in: 604800,
      }),
    );
  const renewed = await storefront.refreshCredentials({
    accountId: "42",
    credentials: credential.credentials,
    refreshWithinMs: 7_200_000,
  } as never);
  assert.ok(renewed.refreshedCredentials instanceof Uint8Array);
  assert.equal(seen[0]?.url, "https://api.hardcover.app/oauth2/token");
  await assert.rejects(
    storefront.refreshCredentials({
      accountId: "42",
      credentials: new Uint8Array(),
      refreshWithinMs: 0,
    } as never),
    (err: unknown) => err instanceof PluginError && err.code === "unauthorized",
  );
  const page = await storefront.loginRequest({ sessionId: "unknown", target: "/x" } as never);
  assert.equal(page.status, 404);
});

test("the storefront links an account through the relay", async () => {
  const storefront = new Storefront({} as never, {
    CONFIG: { lookup_account: undefined },
    SECRETS: {},
    OAUTH: {},
  });
  const session = "AbCdEfGhIjKlMnOpQrStUv";
  const path = "/api/portal/sign-in/0123456789abcdef0123456789abcdef";
  const answers = [
    {
      session,
      state: session,
      startUrl: `https://link.bookclerk.app/v1/start/${session}`,
      clientId: "client-1",
      redirectUri: "https://link.bookclerk.app/v1/hardcover",
      issuer: "https://api.hardcover.app",
      expiresAt: 0,
    },
    { access_token: "a-1", refresh_token: "r-1", token_type: "Bearer", expires_in: 604800 },
    { data: { me: [{ id: 42, username: "reader" }] } },
  ];
  reply = () => new Response(JSON.stringify(answers.shift()), { status: 201 });
  const started = await storefront.loginStart({
    signIn: { path, origin: "https://library.example" },
  } as never);
  assert.equal(started.sessionId, session);
  reply = () => new Response(JSON.stringify(answers.shift()));
  const target = `${path}/callback?code=c-1&state=${session}&iss=${encodeURIComponent("https://api.hardcover.app")}`;
  const page = await storefront.loginRequest({ sessionId: session, target } as never);
  assert.equal(page.status, 200);
  const linked = await storefront.loginComplete({ sessionId: session } as never);
  assert.equal(linked.account.accountId, "42");
  assert.equal(linked.account.label, "reader");
  assert.equal(linked.account.scanEnabled, false);
  assert.ok((linked.credentials?.length ?? 0) > 0);
});
