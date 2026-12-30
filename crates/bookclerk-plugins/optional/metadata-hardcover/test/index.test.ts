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
const { PERSONAL_FIELDS } = await import("../src/personal.ts");
const { encodeCredentials } = await import("../src/signin.ts");
const { VERSION } = await import("../src/version.ts");

/**
 * A request body as JSON, or the text when it is not JSON (a form body).
 *
 * @param body - The body text.
 * @returns The parsed body.
 */
function jsonOf(body: string): unknown {
  try {
    return JSON.parse(body) as unknown;
  } catch {
    return body;
  }
}

/** Requests the stubbed global `fetch` saw. */
const seen: { url: string; auth: string | null; body?: unknown }[] = [];
/** What the stubbed global `fetch` answers next. */
let reply: () => Response = () => new Response(JSON.stringify({ data: { byIsbn: [] } }));
globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
  seen.push({
    url: String(input),
    auth: new Headers(init?.headers).get("authorization"),
    body:
      typeof init?.body === "string" && init.body.startsWith("{") ? jsonOf(init.body) : undefined,
  });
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
      brand: {
        id: "hardcover",
        name: "Hardcover",
        bg: "#111828",
        fg: "#EEF2FE",
        accent: "#6366F1",
        iconUrl: "https://www.google.com/s2/favicons?domain=hardcover.app&sz=128",
      },
      catalog: {
        detailByIsbn: false,
        priceByIsbn: false,
        priceByAsin: false,
        detailByProductId: false,
        qualityOffers: false,
        seriesListing: false,
        contributorListing: false,
        relatedListing: false,
        feeds: false,
        personalReads: PERSONAL_FIELDS,
        personalWrites: PERSONAL_FIELDS,
        personalMatch: "identifiers",
        ratingScale: { kind: "halfStars", steps: 0, dimensions: false },
        wantedTitles: true,
        openTitles: false,
        storeRecords: false,
        detailByAsin: false,
        customerReviews: false,
      },
    },
  );
});

test("personal state reads by identifiers and answers only the asked fields", async () => {
  const storefront = new Storefront({} as never, {
    CONFIG: { lookup_account: undefined },
    SECRETS: {},
    OAUTH: {},
  });
  const answers: unknown[] = [
    { data: { byEdition: [], byIsbn: [{ isbn_13: "9780143127741", book_id: 7 }], byAsin: [] } },
    {
      data: {
        me: [
          {
            user_books: [
              {
                id: 70,
                book_id: 7,
                status_id: 2,
                rating: 3.5,
                review_raw: "Good.",
                updated_at: "2026-01-02T03:04:05Z",
                user_book_reads: [{ id: 700, started_at: "2026-01-01", finished_at: null }],
              },
            ],
          },
        ],
      },
    },
  ];
  reply = () => new Response(JSON.stringify(answers.shift()));
  seen.length = 0;
  const read = await storefront.readPersonalState({
    accountId: "42",
    credential,
    productIds: ["w1"],
    syncToken: "",
    cursor: "",
    fields: { ...PERSONAL_FIELDS, review: false },
    titles: [
      { productId: "w1", identifiers: [{ scheme: "isbn", value: "0143127748" }], storeRef: "" },
    ],
  });
  assert.equal(seen.length, 2);
  assert.equal(seen[0]?.auth, "Bearer test-token-123");
  assert.deepEqual(read.entries, [
    {
      productId: "w1",
      finished: "unknown",
      readingStatus: "reading",
      storeRef: "7",
      readingStatusChangedAtUnixMs: Date.parse("2026-01-02T03:04:05Z"),
      ratingSteps: 7,
      ratingsChangedAtUnixMs: Date.parse("2026-01-02T03:04:05Z"),
      startedOn: "2026-01-01",
      readingDatesChangedAtUnixMs: Date.parse("2026-01-02T03:04:05Z"),
    },
  ]);
  seen.length = 0;
  const none = await storefront.readPersonalState({
    accountId: "42",
    credential,
    productIds: ["B0"],
    syncToken: "",
    cursor: "",
    fields: PERSONAL_FIELDS,
    titles: [],
  });
  assert.deepEqual(none.entries, []);
  assert.equal(seen.length, 0, "product ids alone ask nothing");
  reply = () => new Response(JSON.stringify({ data: { byIsbn: [] } }));
});

test("the want-to-read shelf is listed as the call's account", async () => {
  const storefront = new Storefront({} as never, {
    CONFIG: { lookup_account: undefined },
    SECRETS: {},
    OAUTH: {},
  });
  const answers: unknown[] = [
    { data: { me: [{ user_books: [{ id: 70, book_id: 7 }] }] } },
    { data: { books: [{ id: 7, title: "A Book" }] } },
  ];
  reply = () => new Response(JSON.stringify(answers.shift()));
  seen.length = 0;
  const page = await storefront.listWantedTitles({ accountId: "42", credential, cursor: "" });
  assert.deepEqual(page, {
    titles: [
      {
        storeRef: "7",
        title: "A Book",
        authors: [],
        identifiers: [{ scheme: "hardcoverBook", value: "7" }],
        otherIdentifiers: [],
      },
    ],
    nextCursor: "",
  });
  assert.equal(seen.length, 2);
  assert.equal(seen[0]?.auth, "Bearer test-token-123");
  await assert.rejects(
    storefront.listWantedTitles({ accountId: "42", credential, cursor: "../7" }),
    /unknown want-to-read cursor/,
  );
  assert.equal(seen.length, 2, "a foreign cursor asks nothing");
  reply = () => new Response(JSON.stringify({ data: { byIsbn: [] } }));
});

test("personal state writes add a book on a shelf with its dates", async () => {
  const storefront = new Storefront({} as never, {
    CONFIG: { lookup_account: undefined },
    SECRETS: {},
    OAUTH: {},
  });
  const answers: unknown[] = [
    { data: { me: [{ user_books: [] }] } },
    { data: { r0: { id: 71, error: null } } },
    { data: { me: [{ user_books: [{ id: 71, book_id: 7, status_id: 3 }] }] } },
    { data: { d0: { id: 710, error: null } } },
  ];
  reply = () => new Response(JSON.stringify(answers.shift()));
  seen.length = 0;
  {
    const result = await storefront.writePersonalState({
      accountId: "42",
      credential,
      changes: [
        {
          fields: { ...PERSONAL_FIELDS, ratings: false, review: false },
          entry: {
            productId: "w1",
            storeRef: "7",
            finished: "unknown",
            readingStatus: "read",
            startedOn: "2026-01-01",
            finishedOn: "2026-02-03",
          },
        },
      ],
    });
    assert.deepEqual(result.outcomes, [{ productId: "w1", status: "applied" }]);
  }
  const [, rows, , dates] = seen.map((s) => s.body) as { variables: Record<string, unknown> }[];
  assert.deepEqual(rows?.variables["o0"], { status_id: 3, book_id: 7 });
  assert.deepEqual(dates?.variables, {
    d0: { started_at: "2026-01-01", finished_at: "2026-02-03" },
    u0: 71,
  });
  reply = () => new Response(JSON.stringify({ data: { byIsbn: [] } }));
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
  const page = await storefront.loginRequest({
    sessionId: "unknown",
    method: "GET",
    target: "/x",
    headers: [],
    body: new Uint8Array(),
  });
  assert.equal(page.status, 404);
});

test("the storefront serves its own sign-in page", async () => {
  const storefront = new Storefront({} as never, {
    CONFIG: { lookup_account: undefined },
    SECRETS: {},
    OAUTH: {},
  });
  const session = "AbCdEfGhIjKlMnOpQrStUv";
  const path = "/api/portal/sign-in/0123456789abcdef0123456789abcdef";
  reply = () =>
    new Response(
      JSON.stringify({
        session,
        state: session,
        startUrl: `https://link.bookclerk.app/v1/start/${session}`,
        clientId: "client-1",
        redirectUri: "https://link.bookclerk.app/v1/hardcover",
        issuer: "https://api.hardcover.app",
        expiresAt: 0,
        pickupUrl: `https://link.bookclerk.app/v1/sessions/${session}/pickup`,
        pickupSecret: "s3cret-pickup",
      }),
      { status: 201 },
    );
  const started = await storefront.loginStart({
    signIn: { path, origin: "https://library.example" },
  } as never);
  assert.equal(started.sessionId, session);
  assert.equal(started.url, path, "the browser starts on the plugin's own page");
  const visit = (method: string, body: string): ReturnType<typeof storefront.loginRequest> =>
    storefront.loginRequest({
      sessionId: session,
      method,
      target: path,
      headers: [],
      body: new TextEncoder().encode(body),
    });
  const steps = await visit("GET", "");
  assert.equal(steps.status, 200);
  assert.ok(!steps.finished);
  // The relay forgot this sign-in, so it fails here; link.test.ts follows a
  // whole one.
  const linked = storefront.loginComplete({ sessionId: session } as never);
  reply = () => new Response("{}", { status: 404 });
  assert.equal((await visit("POST", "code=BCDF-GHJK")).status, 410);
  await assert.rejects(linked, /declined, or took too long/);
});

test("the main module exports only entrypoints and functions", async () => {
  // workerd treats every named export of the main module as an entrypoint
  // and refuses to start an isolate whose export is a plain value.
  const exports = await import("../src/index.ts");
  for (const [name, value] of Object.entries(exports)) {
    assert.equal(typeof value, "function", `${name} must not be a plain value`);
  }
});
