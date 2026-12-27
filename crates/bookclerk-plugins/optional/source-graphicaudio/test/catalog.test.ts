/**
 * The public catalog against a fake store: search and its listing
 * fallback, product records, Discover candidates and purchase answers,
 * ported from the native guest's wiremock tests, plus the page readers.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { afterEach, test } from "node:test";

import type {
  ExpandCandidatesParams,
  PurchaseHintParams,
  SearchCatalogParams,
} from "@bookclerk/plugin-sdk/workerd";

import { STORE, html, installFake, type FakeStore, type Seen } from "./fake-ga.ts";

const {
  Catalog,
  DEFAULT_SEARCH_LIMIT,
  SEARCH_CACHE_MS,
  SearchCache,
  decodeBase64,
  encodeQuery,
  formatUsd,
  gaCatalogHit,
  gaTitleScore,
  gaTitlesMatch,
  isSeriesSet,
  looksLikeFallbackListing,
  moneyLabelCents,
  parseCatalogGrid,
  parseGaPriceHtml,
  parsePrimaryProduct,
  parseRelatedProducts,
  searchWords,
  seriesNameFromPage,
  seriesPageUrl,
  titleMatches,
} = await import("../src/catalog.ts");
const { seriesPath } = await import("../src/util.ts");

/** The fake of the running test. */
let fake: FakeStore | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

/** The real product page fixture. */
const PAGE = readFileSync(new URL("./fixtures/product-1716.html", import.meta.url), "utf8");

/**
 * Search params.
 *
 * @param query - The query.
 * @param over - Fields to change.
 * @returns The params.
 */
function search(query: string, over: Partial<SearchCatalogParams> = {}): SearchCatalogParams {
  return { query, region: "us", limit: 20, page: 1, sort: "relevance", field: "any", ...over };
}

/**
 * A grid item.
 *
 * @param id - The product id.
 * @param title - The title.
 * @param extra - Extra markup inside the item.
 * @returns The `<li>`.
 */
function item(id: number, title: string, extra = ""): string {
  return `<li class="item product product-item" data-sku="SKU${id}">
    <a href="${STORE}/catalog/product/view/id/${id}" class="product">
      <h2 class="product name product-item-name">${title}</h2>
    </a>
    <div class="price" data-product-id="${id}"></div>${extra}
  </li>`;
}

/**
 * A search results grid listing `titles` (product ids from 9000).
 *
 * @param titles - The titles.
 * @returns The page.
 */
function grid(titles: readonly string[]): string {
  return `<ol class="products list items product-items">${titles.map((t, i) => item(9000 + i, t)).join("")}</ol>`;
}

/** The catalog's alphabetical listing, sent for a query it cannot match. */
const LISTING = [
  "1632",
  "A Call to Arms",
  "Abaddon's Gate",
  "Age of Aztec",
  "Alloy of Law",
  "Ancillary Justice",
];

/**
 * A fake store answering searches from a table keyed `q` or `q|p`.
 *
 * @param pages - The answers.
 * @param rest - Answers for other requests.
 * @returns The fake.
 */
function searches(
  pages: Record<string, readonly string[]>,
  rest: (seen: Seen) => unknown = () => undefined,
): FakeStore {
  return installFake((seen) => {
    if (seen.path !== "/catalogsearch/result/") return rest(seen);
    const q = seen.query.get("q") ?? "";
    const p = seen.query.get("p");
    const titles = pages[p === null ? q : `${q}|${p}`];
    return titles === undefined ? undefined : html(grid(titles));
  });
}

/**
 * The search queries the fake saw.
 *
 * @param f - The fake.
 * @returns `q` (with `|p` for later pages), in order.
 */
function asked(f: FakeStore): string[] {
  return f.seen
    .filter((s) => s.path === "/catalogsearch/result/")
    .map((s) => {
      const p = s.query.get("p");
      return `${s.query.get("q") ?? ""}${p === null ? "" : `|${p}`}`;
    });
}

test("a zero limit returns the default page", async () => {
  const titles = Array.from({ length: 25 }, (_, i) => `Title ${i}`);
  fake = searches({ title: titles });
  const hits = await new Catalog(`${STORE}/`).search(search("title", { limit: 0 }));
  assert.equal(hits.length, DEFAULT_SEARCH_LIMIT);
  assert.equal(hits[0]?.title, "Title 0");
  assert.equal(hits[0]?.origin, "search");
  assert.equal(hits[0]?.expressionKind, "dramatisation");
});

test("punctuation and a trailing author are dropped for the listing", async () => {
  fake = searches({
    "Mistborn The Final Empire Sanderson": LISTING,
    "Mistborn The Final Empire": [
      "Mistborn 1: The Final Empire 1 of 3",
      "Mistborn 1: The Final Empire 2 of 3",
    ],
  });
  const hits = await new Catalog(STORE).search(search("Mistborn: The Final Empire Sanderson"));
  assert.deepEqual(
    hits.map((h) => h.title),
    ["Mistborn 1: The Final Empire 1 of 3", "Mistborn 1: The Final Empire 2 of 3"],
  );
  assert.deepEqual(asked(fake), [
    "Mistborn The Final Empire Sanderson",
    "Mistborn The Final Empire",
    "Mistborn The Final",
  ]);
});

test("a shortened query is judged by its own words", async () => {
  const parts = [
    "Mistborn 1: The Final Empire 1 of 3",
    "Mistborn 1: The Final Empire 2 of 3",
    "Mistborn 1: The Final Empire 3 of 3",
    "Mistborn 2: The Well of Ascension 1 of 3",
    "Mistborn 2: The Well of Ascension 2 of 3",
    "Mistborn 2: The Well of Ascension 3 of 3",
  ];
  fake = searches({ "Mistborn Brandon Sanderson": LISTING, "Mistborn Brandon": parts });
  const hits = await new Catalog(STORE).search(search("Mistborn Brandon Sanderson"));
  assert.equal(hits.length, parts.length);
});

test("a shortened query without telling words is not sent", async () => {
  fake = searches({ "The Sanderson": LISTING, The: LISTING });
  assert.deepEqual(await new Catalog(STORE).search(search("The Sanderson")), []);
  assert.deepEqual(asked(fake), ["The Sanderson"]);
});

test("every attempt getting the listing answers nothing; a person search is kept", async () => {
  fake = searches({
    "Final Empire Sanderson Novel": LISTING,
    "Final Empire Sanderson": LISTING,
    "Final Empire": LISTING,
    "Brandon Sanderson": ["Alloy of Law", "Mistborn 1: The Final Empire 1 of 3"],
  });
  const catalog = new Catalog(STORE);
  assert.deepEqual(await catalog.search(search("Final Empire, Sanderson (Novel)")), []);
  assert.equal(asked(fake).length, 3);
  const byAuthor = await catalog.search(search("Brandon Sanderson", { field: "author" }));
  assert.equal(byAuthor.length, 2);
  assert.equal(byAuthor[0]?.rankHint, 1);
  // The listing's order says nothing about the person: no ranks.
  const unknown = await catalog.search(search("Final Empire", { field: "author" }));
  assert.ok(unknown.length > 0);
  assert.ok(unknown.every((hit) => hit.rankHint === undefined));
});

/**
 * A full page of the store's grid, as its toolbar counts it.
 *
 * @param start - The place of its first product in the answer, from 1.
 * @param total - Products in the whole answer.
 * @param size - Products on a full page.
 * @returns The page.
 */
function fullPage(start: number, total: number, size = 50): string {
  const last = Math.min(start + size - 1, total);
  const rows = Array.from({ length: last - start + 1 }, (_, i) =>
    item(start + i, `Mistborn part ${start + i}`),
  );
  return `<p class="toolbar-amount">Items <span class="toolbar-number">${start}</span>-<span
    class="toolbar-number">${last}</span> of <span class="toolbar-number">${total}</span></p>
    <ol class="products">${rows.join("")}</ol>`;
}

test("later pages are cut from the store's own pages, each read once", async () => {
  fake = installFake((seen) => {
    if (seen.query.get("q") !== "Mistborn") return html(grid(LISTING));
    return html(fullPage((Number(seen.query.get("p") ?? "1") - 1) * 50 + 1, 120));
  });
  const catalog = new Catalog(STORE);
  const page = async (n: number): Promise<[string[], (number | undefined)[]]> => {
    const hits = await catalog.search(search("Mistborn Sanderson", { page: n, limit: 32 }));
    return [hits.map((h) => h.productId), hits.map((h) => h.rankHint)];
  };
  const places = (from: number, to: number): number[] =>
    Array.from({ length: to - from + 1 }, (_, i) => from + i);
  for (const [n, from, to] of [
    [1, 1, 32],
    [2, 33, 64],
    [3, 65, 96],
    [4, 97, 120],
  ] as const) {
    assert.deepEqual(await page(n), [places(from, to).map(String), places(from, to)], `page ${n}`);
  }
  assert.deepEqual(await page(5), [[], []], "nothing past the end");
  assert.deepEqual(asked(fake), ["Mistborn Sanderson", "Mistborn", "Mistborn|2", "Mistborn|3"]);
});

test("small store pages still fill a whole page", async () => {
  let size = 12;
  fake = installFake((seen) => {
    const page = Number(seen.query.get("p") ?? "1");
    return html(fullPage((page - 1) * size + 1, 120, size));
  });
  const catalog = new Catalog(STORE);
  const found: string[] = [];
  for (const [page, count] of [
    [1, 50],
    [2, 50],
    [3, 20],
  ] as const) {
    const hits = await catalog.search(search("Mistborn", { page, limit: 50 }));
    assert.equal(hits.length, count, `page ${page}`);
    found.push(...hits.map((h) => h.productId));
  }
  assert.deepEqual(
    found,
    Array.from({ length: 120 }, (_, i) => String(i + 1)),
  );
  // Pages too small to fill one are an error: a short page would say that
  // there is nothing after it.
  size = 5;
  await assert.rejects(catalog.search(search("Elantris", { limit: 50 })), { code: "unavailable" });
});

test("a first page that is the whole answer has no later pages", async () => {
  fake = searches({ Mistborn: ["Mistborn 1: The Final Empire 1 of 3"] });
  const catalog = new Catalog(STORE);
  assert.deepEqual(await catalog.search(search("Mistborn", { page: 2 })), []);
  assert.deepEqual(asked(fake), ["Mistborn"]);
  const popular = await catalog.search(search("Mistborn", { sort: "popularity" }));
  assert.deepEqual(
    popular.map((h) => h.rankHint),
    [undefined],
  );
  assert.deepEqual(await catalog.search(search(" :;- ")), []);
});

test("a series page the store sends for every page is not repeated", async () => {
  fake = installFake(() => html(fullPage(1, 60)));
  const catalog = new Catalog(STORE);
  assert.equal((await catalog.search(search("Mistborn", { limit: 50 }))).length, 50);
  assert.deepEqual(await catalog.search(search("Mistborn", { limit: 50, page: 2 })), []);
});

test("a later page that is the listing answers nothing", async () => {
  fake = installFake((seen) =>
    html(seen.query.get("p") === null ? fullPage(1, 90) : grid(LISTING)),
  );
  const hits = await new Catalog(STORE).search(search("Mistborn", { page: 3 }));
  assert.equal(hits.length, 10, "only what page one held");
});

test("the shorter forms of a query are asked for together", async () => {
  let running = 0;
  let most = 0;
  fake = installFake(async (seen) => {
    running += 1;
    most = Math.max(most, running);
    await new Promise((resolve) => setTimeout(resolve, 5));
    running -= 1;
    return html(grid(seen.query.get("q") === "Mistborn" ? ["Mistborn 1 of 3"] : LISTING));
  });
  const hits = await new Catalog(STORE).search(search("Mistborn Brandon Sanderson"));
  assert.deepEqual(
    hits.map((h) => h.title),
    ["Mistborn 1 of 3"],
  );
  assert.equal(most, 2);
  assert.equal(fake.seen.length, 3);
});

test("a longer form that answers does not wait for a shorter one", async () => {
  let release: (() => void) | undefined;
  const stalled = new Promise<void>((resolve) => (release = resolve));
  fake = installFake(async (seen) => {
    const q = seen.query.get("q");
    if (q === "Mistborn") await stalled;
    return html(grid(q === "Mistborn Brandon" ? ["Mistborn 1 of 3"] : LISTING));
  });
  const hits = await new Catalog(STORE).search(search("Mistborn Brandon Sanderson"));
  assert.equal(hits.length, 1);
  release?.();
});

test("a shorter form that answers does not wait long for a longer one", async () => {
  let release: (() => void) | undefined;
  const stalled = new Promise<void>((resolve) => (release = resolve));
  let limit = false;
  fake = installFake(async (seen) => {
    const q = seen.query.get("q");
    if (q?.endsWith("Brandon") === true) await stalled;
    if (limit && q === "Elantris") return new Response("slow", { status: 429 });
    return html(grid(q === "Mistborn" ? ["Mistborn 1 of 3"] : LISTING));
  });
  const catalog = new Catalog(STORE);
  const hits = await catalog.search(search("Mistborn Brandon Sanderson"));
  assert.equal(hits.length, 1);
  // "Slow down" does not wait for the stalled form either.
  limit = true;
  await assert.rejects(catalog.search(search("Elantris Brandon Sanderson")), {
    code: "rate_limited",
  });
  release?.();
});

test("a page that overlaps the first one stays whole", async () => {
  // The store put a book in front after page one was kept.
  fake = installFake((seen) =>
    html(seen.query.get("p") === null ? fullPage(1, 150) : fullPage(50, 150)),
  );
  const catalog = new Catalog(STORE);
  assert.equal((await catalog.search(search("Mistborn", { limit: 32 }))).length, 32);
  assert.equal((await catalog.search(search("Mistborn", { limit: 32, page: 2 }))).length, 32);
});

test("a search page is read again once it is old", async (t) => {
  t.mock.timers.enable({ apis: ["Date"], now: 1_000 });
  fake = searches({ Mistborn: ["Mistborn 1 of 3"] });
  const catalog = new Catalog(STORE);
  await catalog.search(search("Mistborn"));
  await catalog.search(search("Mistborn"));
  assert.equal(fake.seen.length, 1);
  t.mock.timers.tick(SEARCH_CACHE_MS);
  await catalog.search(search("Mistborn"));
  assert.equal(fake.seen.length, 2);
  // The oldest pages make room for new ones.
  for (let i = 0; i < 40; i++) await catalog.search(search(`Elantris${i}`)).catch(() => undefined);
  const cache = new SearchCache();
  for (let i = 0; i < 40; i++) cache.set(String(i), { products: [] });
  assert.equal(cache.get("0"), undefined);
  assert.notEqual(cache.get("39"), undefined);
});

test("a search the store did not answer is an error, not an empty answer", async () => {
  fake = installFake(() => html("down", 500));
  await assert.rejects(new Catalog(STORE).search(search("Mistborn")), { code: "unavailable" });
  fake.restore();
  // A shorter form that fails is not a miss either, unless a longer one
  // answered.
  fake = installFake((seen) => {
    const q = seen.query.get("q");
    if (q === "Mistborn Brandon Sanderson") return html(grid(LISTING));
    return q === "Mistborn Brandon" ? html(grid(["Mistborn 1 of 3"])) : html("down", 500);
  });
  const found = await new Catalog(STORE).search(search("Mistborn Brandon Sanderson"));
  assert.equal(found.length, 1);
  fake.restore();
  fake = installFake((seen) =>
    seen.query.get("q") === "Mistborn Sanderson" ? html(grid(LISTING)) : html("down", 500),
  );
  await assert.rejects(new Catalog(STORE).search(search("Mistborn Sanderson")), {
    code: "unavailable",
  });
  fake.restore();
  fake = installFake((seen) => {
    if (seen.query.get("q") === "Mistborn Brandon Sanderson") return html(grid(LISTING));
    return seen.query.get("q") === "Mistborn" ? html("", 429) : html(grid(["Mistborn 1 of 3"]));
  });
  await assert.rejects(new Catalog(STORE).search(search("Mistborn Brandon Sanderson")), {
    code: "rate_limited",
  });
  fake.restore();
  fake = installFake(() => html("", 429, { "retry-after": "12" }));
  await assert.rejects(new Catalog(STORE).search(search("Mistborn")), (err) => {
    assert.ok(err instanceof PluginError);
    assert.equal(err.code, "rate_limited");
    assert.deepEqual(err.details, { retryAfterMs: 12_000 });
    return true;
  });
});

test("a search that lands on a product page answers that product", async () => {
  const landed = `<html><body class="catalog-product-view">
    <div data-product-id="1716" data-product-sku="MISTBORN0101"></div>
    <h1 class="page-title"><span>Mistborn 1 of 3</span></h1>
  </body></html>`;
  fake = installFake((seen) => (seen.path === "/catalogsearch/result/" ? html(landed) : undefined));
  const found = await new Catalog(STORE).searchPage("mistborn", 1);
  assert.deepEqual(
    found?.products.map((p) => [p.productId, p.title, p.sku]),
    [["1716", "Mistborn 1 of 3", "MISTBORN0101"]],
  );
  assert.deepEqual(await new Catalog(STORE).searchPage("  ", 1), { products: [] });
});

test("catalog detail reads the product page", async () => {
  fake = installFake((seen) => {
    if (seen.path === "/catalog/product/view/id/1716") return html(PAGE);
    // A redirect target that is another product's page.
    if (seen.path === "/catalog/product/view/id/42") return html(PAGE);
    if (seen.path === "/catalog/product/view/id/8") return html("oops", 500);
    return undefined;
  });
  const catalog = new Catalog(STORE);
  const hit = await catalog.detail(" 1716 ");
  assert.equal(hit?.productId, "1716");
  assert.deepEqual(hit?.identifiers, [{ scheme: "isbn", value: "9781648812989" }]);
  assert.equal(await catalog.detail("42"), null);
  assert.equal(await catalog.detail("7"), null);
  await assert.rejects(catalog.detail("8"), { code: "unavailable" });
  assert.equal(await catalog.detail("../admin"), null);
  assert.equal(await catalog.detail(""), null);
  assert.equal(fake.seen.length, 4, "only numeric ids reach the store");
  fake.restore();
  fake = installFake(() => html("", 429));
  await assert.rejects(catalog.detail("1"), { code: "rate_limited" });
});

/**
 * Expand params.
 *
 * @param over - Fields to change.
 * @returns The params.
 */
function seed(over: Partial<ExpandCandidatesParams> = {}): ExpandCandidatesParams {
  return {
    source: "graphicaudio",
    productId: "1716",
    title: "Mistborn",
    region: "us",
    limit: 10,
    ...over,
  };
}

test("expansion gathers related titles, the series page and a series search", async () => {
  const product = `<a href="/our-productions/series/m-r/mistborn.html">Series</a>
    <div class="products-related"><ol>${item(1, "Related One")}</ol></div>`;
  const series = `<html><body class="catalog-category-view"><h1 class="page-title">Mistborn</h1>
    <ol>${item(1, "Related One")}${item(2, "Series Two")}</ol></body></html>`;
  fake = searches({ Cosmere: ["Series Two", "Search Three"] }, (seen) => {
    if (seen.path === "/catalog/product/view/id/1716") return html(product);
    if (seen.path === "/our-productions/series/m-r/mistborn.html") return html(series);
    return undefined;
  });
  const hits = await new Catalog(STORE).expand(seed({ series: " Cosmere " }));
  assert.deepEqual(
    hits.map((h) => [h.productId, h.origin, h.seriesEntries[0]?.name]),
    [
      ["1", "graphicaudio related/series for “Mistborn”", undefined],
      ["2", "graphicaudio related/series for “Mistborn”", "Mistborn"],
      ["9000", "graphicaudio catalog search (“Cosmere”)", undefined],
      ["9001", "graphicaudio catalog search (“Cosmere”)", undefined],
    ],
  );
  assert.deepEqual(await new Catalog(STORE).expand(seed({ limit: 0 })), []);
});

test("a series listing pages the series page by its path", async () => {
  const rows = Array.from({ length: 23 }, (_, i) => item(i + 1, `Part ${String(i + 1)}`)).join("");
  const page = `<html><body class="catalog-category-view"><h1 class="page-title">Mistborn</h1>
    <ol>${rows}</ol></body></html>`;
  fake = installFake((seen) =>
    seen.path === "/our-productions/series/m-r/mistborn.html" ? html(page) : undefined,
  );
  const catalog = new Catalog(STORE);
  const base = { region: "", limit: 20 };
  const first = await catalog.listSeries({
    ...base,
    storeSeriesId: "our-productions/series/m-r/mistborn.html",
    page: 1,
  });
  assert.equal(first.found, true);
  assert.equal(first.profile.name, "Mistborn");
  assert.equal(first.profile.url, `${STORE}/our-productions/series/m-r/mistborn.html`);
  assert.equal(first.hits.length, 20);
  assert.equal(first.nextPage, 2);
  assert.equal(first.total, 23);
  assert.deepEqual(first.hits[0]?.seriesEntries, [
    { name: "Mistborn", storeSeriesId: "our-productions/series/m-r/mistborn.html" },
  ]);
  const last = await catalog.listSeries({
    ...base,
    storeSeriesId: "our-productions/series/m-r/mistborn.html",
    page: 2,
  });
  assert.deepEqual(
    last.hits.map((h) => h.productId),
    ["21", "22", "23"],
  );
  assert.equal(last.nextPage, undefined);
  const gone = { found: false, profile: {}, hits: [] };
  assert.deepEqual(
    await catalog.listSeries({
      ...base,
      storeSeriesId: "our-productions/series/x/y.html",
      page: 1,
    }),
    gone,
  );
  // A store failure is an error, so the host keeps the series due.
  fake.restore();
  fake = installFake(() => new Response("down", { status: 503 }));
  await assert.rejects(
    catalog.listSeries({
      ...base,
      storeSeriesId: "our-productions/series/m-r/mistborn.html",
      page: 1,
    }),
  );
  // Only a series page under the store's origin is fetched.
  assert.deepEqual(
    await catalog.listSeries({ ...base, storeSeriesId: "../../admin", page: 1 }),
    gone,
  );
});

test("series ids are series page paths and nothing else", () => {
  assert.equal(
    seriesPath("https://www.graphicaudio.net/our-productions/series/m-r/mistborn.html?x=1"),
    "our-productions/series/m-r/mistborn.html",
  );
  assert.equal(
    seriesPath("/our-productions/series/m-r/Mistborn.html"),
    "our-productions/series/m-r/mistborn.html",
  );
  assert.equal(seriesPath("/our-productions/series/a-e.html"), undefined);
  assert.equal(seriesPath("/our-productions/series.html"), undefined);
  assert.equal(seriesPath("/our-productions/series/../secret.html"), undefined);
  assert.equal(seriesPath("/catalog/product/view/id/1"), undefined);
});

test("a bare product id seed answers the related list alone", async () => {
  // The product page links its series, whose page is never read for it.
  const product = `<a href="/our-productions/series/m-r/mistborn.html">Series</a>
    <div class="products-related"><ol>${item(1, "Related One")}</ol></div>`;
  fake = searches({}, (seen) => {
    if (seen.path === "/catalog/product/view/id/1716") return html(product);
    if (seen.path === "/our-productions/series/m-r/mistborn.html")
      return assert.fail("the series page was read for a bare seed");
    return undefined;
  });
  const hits = await new Catalog(STORE).expand(seed({ title: "" }));
  assert.deepEqual(
    hits.map((h) => h.title),
    ["Related One"],
  );
  assert.deepEqual(asked(fake), []);
});

test("expansion from another store searches only a named series; failures are skipped", async () => {
  fake = searches({ Mistborn: ["Mistborn 1"] }, () => html("down", 500));
  const catalog = new Catalog(STORE);
  assert.deepEqual(await catalog.expand(seed({ source: "audible" })), []);
  const own = await catalog.expand(seed());
  assert.deepEqual(
    own.map((h) => h.title),
    ["Mistborn 1"],
  );
  assert.equal(own[0]?.origin, "graphicaudio catalog search (“Mistborn”)");
  fake.restore();
  fake = installFake(() => html("", 429));
  await assert.rejects(catalog.expand(seed()), { code: "rate_limited" });
});

/**
 * Purchase params.
 *
 * @param over - Fields to change.
 * @returns The params.
 */
function purchase(over: Partial<PurchaseHintParams> = {}): PurchaseHintParams {
  return { region: "us", withPrice: true, lookup: "product", ...over };
}

test("a product page gives its price, and a 429 reaches the host", async () => {
  fake = installFake(() => html('<span data-price-amount="17.4" class="price"></span>'));
  const catalog = new Catalog(STORE);
  const hint = (await catalog.purchaseAnswer(purchase({ productId: "7", title: "Mistborn" }))).hint;
  assert.deepEqual(hint, {
    productId: "7",
    url: `${STORE}/catalog/product/view/id/7`,
    title: "Mistborn",
    priceCents: 1740n,
    currency: "USD",
    priceLabel: "$17.40",
  });
  fake.restore();
  fake = installFake(() => html("", 429, { "retry-after": "12" }));
  await assert.rejects(catalog.purchaseAnswer(purchase({ productId: "7" })), {
    code: "rate_limited",
  });
  fake.restore();
  fake = installFake(() => html("", 500));
  const failed = await catalog.purchaseAnswer(purchase({ productId: "7" }));
  assert.equal(failed.hint?.priceCents, undefined);
  assert.equal(failed.incomplete, true, "the host asks for the price again");
});

test("a title hint picks the best match, sets left out", async () => {
  const titles = ["Mistborn Series Set", "Mistborn The Final Empire Part One", "Elantris"];
  fake = searches({ "Mistborn The Final Empire Brandon": titles }, () =>
    html('<div class="price-box">Price: $1,299.50 now</div>'),
  );
  const catalog = new Catalog(STORE);
  const { hint, incomplete } = await catalog.purchaseAnswer(
    purchase({ title: "Mistborn The Final Empire", authors: "Brandon", withPrice: true }),
  );
  assert.equal(incomplete, false);
  assert.equal(hint?.productId, "9001");
  assert.equal(hint?.title, "Mistborn The Final Empire Part One");
  assert.equal(hint?.priceCents, 129950n);
  assert.equal((await catalog.purchaseAnswer(purchase({ title: " " }))).hint, null);
  assert.equal(
    (await catalog.purchaseAnswer(purchase({ title: "Nothing Here At All" }))).hint,
    null,
  );
});

test("a title lookup returns matching listings as priced records", async () => {
  const page = `<ol>${item(1716, "Mistborn 1: The Final Empire 1 of 3")}${item(9999, "Warbreaker 1 of 3")}</ol>`;
  fake = installFake((seen) => {
    if (seen.path === "/catalogsearch/result/") {
      assert.equal(seen.query.get("q"), "Mistborn 1: The Final Empire 1 of 3 Brandon Sanderson");
      return html(page);
    }
    if (seen.path === "/catalog/product/view/id/1716") return html(PAGE);
    assert.fail(`unexpected ${seen.path}`);
  });
  const catalog = new Catalog(STORE);
  const answer = await catalog.purchaseAnswer(
    purchase({
      title: "Mistborn 1: The Final Empire 1 of 3",
      authors: "Brandon Sanderson",
      lookup: "title",
    }),
  );
  assert.equal(answer.records.length, 1);
  const listing = answer.records[0];
  assert.equal(listing?.record.productId, "1716");
  assert.ok(listing?.record.credits.some((c) => c.role === "narrator"));
  assert.equal(listing?.hint.priceCents, 990n);
  assert.equal(listing?.hint.priceLabel, "$9.90");
  assert.equal(answer.hint?.productId, "1716");

  // A product lookup keeps the bare answer, with no records.
  const product = await catalog.purchaseAnswer(purchase({ productId: "1716", withPrice: false }));
  assert.deepEqual(product.records, []);
  assert.equal(product.hint?.productId, "1716");
});

test("a priced record without a readable page falls back to the grid row", async () => {
  fake = installFake((seen) => {
    if (seen.path === "/catalogsearch/result/")
      return html(`<ol>${item(5, "Dune Messiah Part One")}</ol>`);
    if (seen.path === "/catalog/product/view/id/5") {
      return html('<div class="price-wrapper"><span>$4.00</span></div>');
    }
    return undefined;
  });
  const answer = await new Catalog(STORE).purchaseAnswer(
    purchase({ title: "Dune Messiah Part One", lookup: "title" }),
  );
  assert.equal(answer.records[0]?.record.origin, "purchase search");
  assert.equal(answer.records[0]?.hint.priceCents, 400n);
  const unpriced = await new Catalog(STORE).purchaseAnswer(
    purchase({ title: "Dune Messiah Part One", lookup: "title", withPrice: false }),
  );
  assert.equal(unpriced.records[0]?.hint.priceCents, undefined);
});

test("a title lookup the store did not answer is not finished", async () => {
  const byTitle = purchase({ title: "Dune Messiah Part One", lookup: "title" });
  fake = installFake(() => html("down", 500));
  const untried = { hint: null, records: [], incomplete: true };
  assert.deepEqual(await new Catalog(STORE).purchaseAnswer(byTitle), untried);
  const bare = purchase({ title: "Dune Messiah Part One", lookup: "unspecified" });
  assert.deepEqual(await new Catalog(STORE).purchaseAnswer(bare), untried);
  fake.restore();
  // The search answered and the product page did not: the search row's own
  // price stands in until the host asks again.
  const row = item(
    5,
    "Dune Messiah Part One",
    '<span data-price-amount="4" data-price-type="finalPrice"></span>',
  );
  fake = installFake((seen) =>
    seen.path === "/catalogsearch/result/" ? html(`<ol>${row}</ol>`) : html("down", 500),
  );
  const partial = await new Catalog(STORE).purchaseAnswer(byTitle);
  assert.equal(partial.incomplete, true);
  assert.equal(partial.hint?.priceCents, 400n);
});

test("search words drop punctuation but keep apostrophes inside words", () => {
  assert.deepEqual(searchWords("Mistborn: The Final Empire — Sanderson"), [
    "Mistborn",
    "The",
    "Final",
    "Empire",
    "Sanderson",
  ]);
  assert.deepEqual(searchWords("'Ender's Game' (1/3)"), ["Ender's", "Game", "1", "3"]);
  assert.deepEqual(searchWords("Ender’s"), ["Ender’s"]);
  assert.deepEqual(searchWords(" :;- "), []);
});

test("the alphabetical catalog listing is recognised", () => {
  const query = searchWords("Mistborn: The Final Empire Sanderson");
  const product = (id: string, title: string, series?: string) =>
    series === undefined ? { productId: id, title } : { productId: id, title, series };
  const listing = LISTING.map((t, i) => product(String(i), t));
  assert.ok(looksLikeFallbackListing(listing, query));
  assert.ok(!looksLikeFallbackListing(listing.slice(0, 5), query));
  const matches = [product("4", "Mistborn 1: The Final Empire 1 of 3")];
  assert.ok(!looksLikeFallbackListing(matches, query));
  const series = [product("7", "Alloy of Law"), product("6", "The Well of Ascension", "Mistborn")];
  assert.ok(!looksLikeFallbackListing(series, searchWords("Mistborn")));
  assert.ok(!looksLikeFallbackListing([...listing].reverse(), query));
  assert.ok(!looksLikeFallbackListing(listing, searchWords("The 1 of")));
});

test("a product page's old price is what a sale lowers", () => {
  const amount = (value: string, type: string): string =>
    `<span id="x" data-price-amount="${value}" data-price-type="${type}" class="price"></span>`;
  const sale = `<div class="price-box">${amount("9.99", "finalPrice")}${amount("29.99", "oldPrice")}</div>`;
  assert.deepEqual(parseGaPriceHtml(sale), {
    cents: 999,
    label: "$9.99",
    regular: { cents: 2999, label: "$29.99" },
  });
  // The old price may come first; an equal one is no sale.
  const reversed = `<div class="price-box">${amount("29.99", "oldPrice")}${amount("9.99", "finalPrice")}</div>`;
  assert.equal(parseGaPriceHtml(reversed)?.cents, 999);
  assert.equal(parseGaPriceHtml(reversed)?.regular?.cents, 2999);
  const same = `<div class="price-box">${amount("9.99", "finalPrice")}${amount("9.99", "oldPrice")}</div>`;
  assert.equal(parseGaPriceHtml(same)?.regular, undefined);
  // A related product's old price says nothing about this one.
  const plain = `<div class="price-box">${amount("9.99", "finalPrice")}</div>`;
  assert.equal(parseGaPriceHtml(plain + sale)?.regular, undefined);
});

test("catalog detail keeps the old price of a sale", async () => {
  const box = `<div class="price-box" data-product-id="1716"></div>`;
  assert.ok(PAGE.includes(box));
  const page = PAGE.replace(
    box,
    `<div class="price-box" data-product-id="1716">
      <span data-price-amount="9.9" data-price-type="finalPrice"></span>
      <span data-price-amount="29.99" data-price-type="oldPrice"></span></div>`,
  );
  fake = installFake((seen) =>
    seen.path === "/catalog/product/view/id/1716" ? html(page) : undefined,
  );
  const hit = await new Catalog(STORE).detail("1716");
  assert.deepEqual([hit?.priceCents, hit?.priceLabel], [990n, "$9.90"]);
  assert.deepEqual([hit?.regularPriceCents, hit?.regularPriceLabel], [2999n, "$29.99"]);
});

test("a grid item's final price reaches its catalog hit", () => {
  const page = `<ol>
    <li class="product-item" data-product-id="1"><div class="price-box">
      <span data-price-amount="29.99" data-price-type="oldPrice"></span>
      <span data-price-amount="19.99" data-price-type="finalPrice"></span></div></li>
    <li class="product-item" data-product-id="2"><span data-price-amount="0"></span></li>
    <li class="product-item" data-product-id="3"><span data-price-amount="12.5e9"></span></li>
    <li class="product-item" data-product-id="4"><span data-price-amount="ten"></span></li>
    <li class="product-item" data-product-id="5"></li>
  </ol>`;
  const products = parseCatalogGrid(page);
  assert.deepEqual(
    products.map((p) => p.price),
    [
      { cents: 1999, label: "$19.99", regular: { cents: 2999, label: "$29.99" } },
      { cents: 0, label: "FREE" },
      undefined,
      undefined,
      undefined,
    ],
  );
  const hit = gaCatalogHit(products[0] ?? { productId: "", title: "" }, "search");
  assert.deepEqual([hit.priceCents, hit.currency, hit.priceLabel], [1999n, "USD", "$19.99"]);
  assert.deepEqual([hit.regularPriceCents, hit.regularPriceLabel], [2999n, "$29.99"]);
  const bare = gaCatalogHit(products[4] ?? { productId: "", title: "" }, "search");
  assert.deepEqual(
    [bare.priceCents, bare.currency, bare.priceLabel],
    [undefined, undefined, undefined],
  );
});

test("grid readers handle ids, titles and covers the store writes several ways", () => {
  const name = Buffer.from("Base64 Títle").toString("base64");
  const page = `<ol>
    <li class="product-item"><div id="product-image-container-321"></div>
      <img src="data:image/png;base64,AAA"><img data-src="https://cdn.test/placeholder.jpg">
      <img src="https://cdn.test/media/catalog/product/cache/580bce3b044d0b0a78a636a27ee66f51/c/o/c.jpg"><span data-product-name="${name}"></span></li>
    <li class="product-item" data-product-id="654" data-sku="SKU-SET"></li>
    <li class="product-item"><span data-product-name="//8="></span><i data-product-id="777"></i></li>
    <li class="product-item">no id</li>
  </ol>`;
  const products = parseCatalogGrid(page);
  assert.deepEqual(
    products.map((p) => [p.productId, p.title, p.coverUrl]),
    [
      ["321", "Base64 Títle", "https://cdn.test/media/catalog/product/c/o/c.jpg"],
      ["654", "SKU-SET", undefined],
      ["777", "GraphicAudio 777", undefined],
    ],
  );
  assert.ok(isSeriesSet(products[1] ?? { productId: "", title: "" }));
  assert.ok(isSeriesSet({ productId: "1", title: "Red Rising Saga (Series Set)" }));
  assert.ok(!isSeriesSet({ productId: "1", title: "Settlers" }));
  assert.deepEqual(parseRelatedProducts(page).length, 3);
  assert.deepEqual([...decodeBase64("aGk=garbage")], [104, 105]);
});

test("a primary product falls back to the JSON name, then to its id", () => {
  const json = parsePrimaryProduct('catalog_product_view_id_55 {"name":"Tom &amp; Jerry"}', "u");
  assert.deepEqual(json, { productId: "55", title: "Tom & Jerry", url: "u" });
  assert.equal(parsePrimaryProduct("catalog_product_view_id_9", "u")?.title, "GraphicAudio 9");
  assert.equal(parsePrimaryProduct("<p>nothing</p>", "u"), undefined);
});

test("series links and listing headings are read with care", () => {
  assert.equal(
    seriesPageUrl(
      '<a href="/our-productions/series/">x</a><a href="/our-productions/series/a-e.html">x</a><a href="/our-productions/series/m-r/mistborn.html">x</a>',
      `${STORE}/`,
    ),
    `${STORE}/our-productions/series/m-r/mistborn.html`,
  );
  assert.equal(
    seriesPageUrl('<a href="https://other.test/our-productions/series/x/y.html">x</a>', STORE),
    "https://other.test/our-productions/series/x/y.html",
  );
  assert.equal(seriesPageUrl('<a href="/our-productions/series.html">x</a>', STORE), undefined);
  assert.equal(
    seriesNameFromPage(
      '<body class="page-products catalogsearch-result-index"><h1 class="page-title"><span>Search</span></h1></body>',
    ),
    undefined,
  );
  assert.equal(
    seriesNameFromPage(
      "<h1 class=\"page-title\"><span>Search\n   results  for: 'Dune'</span></h1>",
    ),
    undefined,
  );
  assert.equal(
    seriesNameFromPage(
      '<head><script>var c = "catalogsearch-result-index";</script></head><body class="catalog-category-view"><h1 class="page-title"><span>The Stormlight Archive</span></h1></body>',
    ),
    "The Stormlight Archive",
  );
  assert.equal(seriesNameFromPage("<p>no heading</p>"), undefined);
});

test("title matching needs a long whole phrase", () => {
  assert.ok(gaTitlesMatch("mistborn", "mistborn"));
  assert.ok(gaTitlesMatch("mistborn the final empire", "mistborn the final empire part one"));
  assert.ok(!gaTitlesMatch("man", "the man"));
  assert.ok(!gaTitlesMatch("", "x"));
  assert.ok(!gaTitlesMatch("ashes of man", "ashes of man and the long dark road home"));
  assert.equal(gaTitleScore("a", "a"), 1);
  assert.equal(gaTitleScore("abcd", "abcdefgh"), 0.5);
  assert.equal(gaTitleScore("xyz", "abc"), 0);
  assert.deepEqual(titleMatches("!!", [{ productId: "1", title: "x" }]), []);
  const many = [
    "Dune Part One",
    "Dune Part One",
    "Dune Part One B",
    "Dune Part One C",
    "Dune Part One D",
  ];
  const picked = titleMatches(
    "Dune Part One",
    many.map((title, i) => ({ productId: i === 1 ? "0" : String(i), title })),
  );
  assert.deepEqual(
    picked.map((p) => p.productId),
    ["0", "2", "3"],
  );
});

test("prices and queries are written the store's way", () => {
  assert.equal(formatUsd(0), "FREE");
  assert.equal(formatUsd(1205), "$12.05");
  assert.equal(moneyLabelCents("FREE!"), 0);
  assert.equal(moneyLabelCents(""), undefined);
  assert.equal(moneyLabelCents("$."), undefined);
  assert.equal(moneyLabelCents("$99999999"), undefined);
  assert.equal(moneyLabelCents("$1,5.5.5"), 1550);
  assert.deepEqual(parseGaPriceHtml('data-price-amount="0"'), { cents: 0, label: "FREE" });
  assert.equal(parseGaPriceHtml('data-price-amount="x'), undefined);
  assert.deepEqual(parseGaPriceHtml('data-price-amount="abc" <div class="price-box">$2</div>'), {
    cents: 200,
    label: "$2.00",
  });
  assert.equal(
    parseGaPriceHtml(
      '<div class="price-box">no dollars</div><div class="product-info-price">$ none</div>',
    ),
    undefined,
  );
  assert.equal(encodeQuery("Ender's Game ü"), "Ender%27s+Game+%C3%BC");
  const hit = gaCatalogHit(
    { productId: "42", title: "The Spider", series: "The Spider", url: "u", coverUrl: "c" },
    "search",
  );
  assert.equal(hit.url, "u");
  assert.equal(hit.coverUrl, "c");
  assert.deepEqual(hit.seriesEntries, [{ name: "The Spider" }]);
});
