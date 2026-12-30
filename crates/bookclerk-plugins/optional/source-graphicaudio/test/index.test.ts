/**
 * The entrypoint glue: describe, the scan state migrations, and each
 * storefront method reaching its module with the instance's settings.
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

import { ACCESS, STORE, html, installFake, type FakeStore } from "./fake-ga.ts";

const main = await import("../src/index.ts");
const { Storefront, default: GraphicAudioPlugin } = main;
const { LINKS_PATH, PRODUCTS_PATH } = await import("../src/client.ts");

/** The fake of the running test. */
let fake: FakeStore | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

/** The real product page fixture. */
const PAGE = readFileSync(new URL("./fixtures/product-1716.html", import.meta.url), "utf8");

/**
 * A storefront for one settings document, with no scan state database.
 *
 * @param config - The instance settings.
 * @returns The entrypoint.
 */
function storefront(
  config: Record<string, unknown> = { store_url: `${STORE}/`, base_url: ACCESS, access: "device" },
): InstanceType<typeof Storefront> {
  return new Storefront({} as never, { CONFIG: config } as never);
}

test("the main module exports only entrypoint classes", () => {
  // workerd reads every named export of the main module as an entrypoint.
  for (const [name, value] of Object.entries(main)) {
    assert.equal(typeof value, "function", name);
    assert.ok((value as { prototype: unknown }).prototype instanceof Entrypoint, name);
  }
});

test("describe names the store, its sign-in and its catalog", async () => {
  const plugin = new GraphicAudioPlugin({} as never, {} as never);
  const describe = await plugin.describe();
  assert.equal(describe.displayName, "GraphicAudio");
  assert.equal(describe.portalAuthMode, "password");
  assert.equal(describe.sortKey, 2);
  assert.deepEqual(describe.aliases, ["ga", "graphic-audio"]);
  assert.deepEqual(describe.rpcFeatures, ["rpc.scalarLimits", "rpc.streams"]);
  assert.equal(describe.brand?.id, "graphicaudio");
  assert.deepEqual(describe.catalog, {
    detailByIsbn: false,
    priceByIsbn: false,
    priceByAsin: false,
    detailByProductId: true,
    qualityOffers: false,
    seriesListing: true,
    contributorListing: false,
    relatedListing: true,
    feeds: false,
    personalReads: {
      position: true,
      finished: false,
      ratings: false,
      review: false,
      readingStatus: false,
      readingDates: false,
    },
    personalWrites: {
      position: true,
      finished: false,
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

test("the package and the manifest carry one version", () => {
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  const package_ = JSON.parse(
    readFileSync(new URL("../package.json", import.meta.url), "utf8"),
  ) as { version: string };
  assert.match(
    manifest,
    new RegExp(`^version = "${package_.version.replaceAll(".", "\\.")}"$`, "m"),
  );
});

test("health and diagnose answer without the store", async () => {
  fake = installFake(() => assert.fail("no request expected"));
  const s = storefront();
  assert.deepEqual(await s.health(), { ok: true, detail: "graphicaudio source plugin ready" });
  assert.deepEqual(await s.diagnose(), ["graphicaudio plugin diagnose: ok"]);
  assert.deepEqual(await s.listDeals({} as never), []);
  assert.equal(fake.seen.length, 0);
});

test("catalog calls reach the configured store", async () => {
  const grid = `<ol><li class="product-item" data-product-id="1716">
    <a class="product" href="${STORE}/catalog/product/view/id/1716"><h2 class="product-item-name">Mistborn 1: The Final Empire 1 of 3</h2></a></li></ol>`;
  fake = installFake((seen) => {
    if (seen.path === "/catalogsearch/result/") return html(grid);
    if (seen.path === "/catalog/product/view/id/1716") return html(PAGE);
    return undefined;
  });
  const s = storefront();
  const hits = await s.searchCatalog({
    query: "mistborn",
    region: "us",
    limit: 5,
    page: 1,
  } as never);
  assert.deepEqual(
    hits.map((h) => h.productId),
    ["1716"],
  );
  assert.equal((await s.catalogDetail({ productId: "1716" } as never))?.publisher, "GraphicAudio");
  const related = await s.expandCandidates({
    source: "audible",
    productId: "B0",
    title: "Mistborn",
    series: "Mistborn",
    region: "us",
    limit: 3,
  } as never);
  assert.deepEqual(
    related.map((h) => h.productId),
    ["1716"],
  );
  const query = {
    title: "Mistborn 1: The Final Empire 1 of 3",
    region: "us",
    withPrice: true,
    lookup: "title",
  } as PurchaseHintParams;
  const answer = await s.purchaseHint(query);
  assert.equal(answer.hint?.priceCents, 990n);
  const batch = await s.purchaseHints({
    queries: [query, { region: "us" } as PurchaseHintParams],
  } as never);
  assert.equal(batch.length, 2);
  assert.equal((batch[1] as { hint: unknown }).hint, null);
  assert.ok(fake.seen.every((seen) => seen.url.startsWith(`${STORE}/`)));
});

test("login, scan and fetch reach the configured access path", async () => {
  fake = installFake((seen) => {
    if (seen.path === "/access/activation/login") return { token: "tok" };
    if (seen.path === `/access${PRODUCTS_PATH}`) return [{ Id: "7", ProductName: "Seven" }];
    if (seen.path === `/access${LINKS_PATH}`) return { Hi: "https://media.ga.test/7.mp3" };
    return undefined;
  });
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
  const credentials = login.credentials ?? new Uint8Array();
  const page = await s.scan({
    pluginDataDir: "",
    accountId: "e@x",
    pageSize: 0,
    importEpisodes: false,
    importPlusTitles: false,
    credential: { accountId: "e@x", credentials, refreshKeptElsewhere: false },
    cursor: "",
    syncToken: "",
  } as ScanParams);
  assert.deepEqual(
    page.books.map((b) => b.title),
    ["Seven"],
  );
  // The fetch reads its own settings, not the instance's.
  const fetched = await storefront({ access: "web" }).fetchTitle({
    pluginDataDir: "",
    accountId: "e@x",
    titleId: "7",
    credentials,
    sourceConfig: {
      schemaVersion: 1,
      mediaType: "application/json",
      payload: new TextEncoder().encode(JSON.stringify({ base_url: ACCESS, access: "device" })),
    },
    fetch: { widevine: false, xheAac: false, downloadCover: true, downloadPdf: false },
    refreshKeptElsewhere: false,
    resume: [],
  } as unknown as FetchTitleParams);
  assert.deepEqual(
    fetched.files.map((f) => f.role),
    ["part"],
  );
  assert.ok(fake.seen.every((seen) => seen.url.startsWith(`${ACCESS}/`)));
});
