/**
 * The entrypoint glue: describe, the scan state migrations, the API origin
 * setting, and each storefront method reaching its module.
 */

import { Entrypoint } from "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { afterEach, test } from "node:test";

import type {
  FetchTitleParams,
  LoginParams,
  PurchaseHintParams,
  ScanParams,
} from "@bookclerk/plugin-sdk/workerd";

import { BASE, installFake, type FakeLibro } from "./fake-libro.ts";

const main = await import("../src/index.ts");
const { Storefront, default: LibroPlugin } = main;
const { DEFAULT_BASE_URL, DOWNLOAD_MANIFEST_PATH, LIBRARY_PATH, OAUTH_TOKEN_PATH, baseUrl } =
  await import("../src/client.ts");
const { PLUGIN_VERSION, exploreSearchPath } = await import("../src/catalog.ts");

/** The fake of the running test. */
let fake: FakeLibro | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

/** Path prefix of `explore/audiobook_details/{isbn}`. */
const DETAILS = exploreSearchPath().replace("explore/search", "explore/audiobook_details/");

/**
 * A storefront for one settings document, with no scan state database.
 *
 * @param config - The instance settings.
 * @returns The entrypoint.
 */
function storefront(
  config: Record<string, unknown> = { base_url: `${BASE}/`, container: "m4b" },
): InstanceType<typeof Storefront> {
  return new Storefront({} as never, { CONFIG: config } as never);
}

/**
 * Credential bytes for a signed-in account.
 *
 * @returns The JSON blob.
 */
function credentials(): Uint8Array {
  return new TextEncoder().encode(
    JSON.stringify({ access_token: "tok", token_type: "Bearer", email: "e@x" }),
  );
}

test("the main module exports only entrypoint classes", () => {
  // workerd reads every named export of the main module as an entrypoint.
  for (const [name, value] of Object.entries(main)) {
    assert.equal(typeof value, "function", name);
    assert.ok((value as { prototype: unknown }).prototype instanceof Entrypoint, name);
  }
});

test("describe names the store, its sign-in and its catalog", async () => {
  const plugin = new LibroPlugin({} as never, {} as never);
  const describe = await plugin.describe();
  assert.equal(describe.displayName, "Libro.fm");
  assert.equal(describe.portalAuthMode, "password");
  assert.equal(describe.sortKey, 1);
  assert.deepEqual(describe.aliases, ["libro.fm", "librofm"]);
  assert.deepEqual(describe.rpcFeatures, ["rpc.scalarLimits", "rpc.streams"]);
  assert.equal(describe.brand?.id, "libro");
  assert.deepEqual(describe.catalog, {
    detailByIsbn: true,
    priceByIsbn: true,
    priceByAsin: false,
    detailByProductId: true,
    qualityOffers: false,
    seriesListing: false,
    contributorListing: false,
    relatedListing: true,
    feeds: false,
    personalReads: {
      position: true,
      finished: true,
      ratings: false,
      review: false,
      readingStatus: false,
      readingDates: false,
    },
    personalWrites: {
      position: true,
      finished: true,
      ratings: false,
      review: false,
      readingStatus: false,
      readingDates: false,
    },
    personalMatch: "products",
    wantedTitles: false,
    openTitles: false,
    storeRecords: false,
    episodeListing: false,
    showAddresses: false,
    ratingScale: { kind: "wholeStars", steps: 0, dimensions: false },
  });
  assert.ok(plugin.databaseMigrations("SCAN_STATE").length > 0);
  assert.deepEqual(plugin.databaseMigrations("OTHER"), []);
});

test("the catalog user agent names this plugin's version", () => {
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  const package_ = JSON.parse(
    readFileSync(new URL("../package.json", import.meta.url), "utf8"),
  ) as { version: string };
  assert.match(manifest, new RegExp(`^version = "${PLUGIN_VERSION.replaceAll(".", "\\.")}"$`, "m"));
  assert.equal(package_.version, PLUGIN_VERSION);
});

test("the API origin setting overrides Libro.fm's own", () => {
  assert.equal(baseUrl(undefined), DEFAULT_BASE_URL);
  assert.equal(baseUrl({}), DEFAULT_BASE_URL);
  assert.equal(baseUrl({ base_url: 7 }), DEFAULT_BASE_URL);
  assert.equal(baseUrl({ base_url: "  " }), DEFAULT_BASE_URL);
  assert.equal(baseUrl({ base_url: " https://x.test// " }), "https://x.test");
});

test("health and diagnose answer without the store", async () => {
  fake = installFake(() => assert.fail("no request expected"));
  const s = storefront();
  assert.deepEqual(await s.health(), { ok: true, detail: "libro source plugin ready" });
  assert.deepEqual(await s.diagnose(), ["libro plugin diagnose: ok"]);
  assert.deepEqual(await s.listDeals({} as never), []);
  assert.equal(fake.seen.length, 0);
});

test("catalog calls reach the configured origin", async () => {
  const row = { isbn: "9781427201447", title: "Dune", authors: ["Frank Herbert"] };
  fake = installFake((seen) => {
    if (seen.path === exploreSearchPath()) {
      return { audiobook_collection: { audiobooks: [row] } };
    }
    if (seen.path === `${DETAILS}9781427201447`) {
      return {
        data: {
          audiobook: row,
          related_audiobooks: [{ isbn: "9780441013593", title: "Hyperion" }],
          purchase_info: { price: "9.99", for_sale: true },
        },
      };
    }
    return undefined;
  });
  const s = storefront();
  const hits = await s.searchCatalog({ query: "dune", region: "us", limit: 5, page: 1 } as never);
  assert.deepEqual(
    hits.map((h) => h.productId),
    ["9781427201447"],
  );
  // The ISBN wins over the product id; a blank ISBN falls back to it.
  assert.equal(
    (await s.catalogDetail({ productId: "B0ASIN", isbn: " 9781427201447 " } as never))?.origin,
    "libro details",
  );
  assert.equal(
    (await s.catalogDetail({ productId: "9781427201447", isbn: " " } as never))?.title,
    "Dune",
  );
  assert.equal(await s.catalogDetail({ productId: "B0ASIN" } as never), null);
  const related = await s.expandCandidates({
    source: "libro",
    productId: "9781427201447",
    title: "Dune",
    region: "us",
    limit: 3,
  } as never);
  assert.deepEqual(
    related.map((h) => h.title),
    ["Hyperion"],
  );
  const query = { isbn: "9781427201447", region: "us", withPrice: true } as PurchaseHintParams;
  const answer = await s.purchaseHint(query);
  assert.equal(answer.hint?.priceCents, 999n);
  const batch = await s.purchaseHints({
    queries: [query, { region: "us" } as PurchaseHintParams],
  } as never);
  assert.equal(batch.length, 2);
  assert.equal((batch[0] as { hint: { productId: string } }).hint.productId, "9781427201447");
  assert.equal((batch[1] as { hint: unknown }).hint, null);
  assert.ok(fake.seen.every((seen) => seen.url.startsWith(`${BASE}/`)));
});

test("a fetch reads the origin and container from its own settings", async () => {
  fake = installFake((seen) => {
    if (seen.path === DOWNLOAD_MANIFEST_PATH) {
      // The zip container asks for the ZIP manifest (no `format`) first.
      assert.equal(seen.query.get("format"), null);
      return { parts: [{ url: "https://dl.libro.fm/a.zip", size_bytes: 3 }] };
    }
    return undefined;
  });
  // The instance names another origin; the fetch's settings win.
  const s = storefront({ base_url: "https://wrong.test", container: "m4b" });
  const params = {
    pluginDataDir: "",
    accountId: "e@x",
    titleId: "9781427201447",
    credentials: credentials(),
    sourceConfig: {
      schemaVersion: 1,
      mediaType: "application/json",
      payload: new TextEncoder().encode(JSON.stringify({ base_url: BASE, container: "zip" })),
    },
    fetch: { widevine: false, xheAac: false, downloadCover: true, downloadPdf: false },
    refreshKeptElsewhere: false,
    resume: [],
  } as unknown as FetchTitleParams;
  const fetched = await s.fetchTitle(params);
  assert.deepEqual(
    fetched.files.map((f) => [f.key, f.role]),
    [["part-0001", "archive"]],
  );
  assert.equal(fake.seen[0]?.url.startsWith(`${BASE}/`), true);
});

test("login and scan reach the configured origin", async () => {
  fake = installFake((seen) =>
    seen.path === OAUTH_TOKEN_PATH
      ? { access_token: "tok", token_type: "Bearer" }
      : { page: 1, total_pages: 1, audiobooks: [] },
  );
  const s = storefront();
  const login = await s.login({
    pluginDataDir: "",
    marketplace: "",
    force: false,
    external: false,
    showQr: false,
    extra: {},
    email: "e@x",
    password: "p",
  } as LoginParams);
  assert.equal(login.account.accountId, "e@x");
  const page = await s.scan({
    pluginDataDir: "",
    accountId: "e@x",
    pageSize: 0,
    importEpisodes: false,
    importPlusTitles: false,
    credential: {
      accountId: "e@x",
      credentials: login.credentials ?? new Uint8Array(),
      refreshKeptElsewhere: false,
    },
    cursor: "",
    syncToken: "",
  } as ScanParams);
  assert.equal(page.complete, true);
  assert.deepEqual(fake.paths(), [OAUTH_TOKEN_PATH, LIBRARY_PATH]);
  assert.ok(fake.seen.every((seen) => seen.url.startsWith(`${BASE}/`)));
});
