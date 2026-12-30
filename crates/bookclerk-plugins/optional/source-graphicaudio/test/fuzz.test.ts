/**
 * Fuzzing for the reader of GraphicAudio product pages, as the fuzzing ADR
 * asks of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * Target `graphicaudio_catalog`: the input is one product page as the
 * public Magento store sends it, read as text the way `Response.text()`
 * reads it (invalid UTF-8 replaced). The record reaches title dialogs, the
 * listing pool and purchase answers. The seed corpus under `fuzz/` is
 * carried over from the Rust target the TypeScript guest replaces.
 *
 * Each seed is replayed, then seeded mutations of the seeds (byte edits,
 * and splices of page fragments: tags, attributes, references and the
 * markers the reader looks for) are checked against an oracle that reads
 * the raw text, not the parsed tree:
 *
 * - reading never throws, and reading the same page twice gives the same
 *   record;
 * - a page that carries neither Magento's `catalog_product_view_id_` tag nor
 *   a `data-product-id` attribute (ignoring ASCII case, as HTML attribute
 *   names do) yields no record;
 * - when the tag is followed by digits, a record's id is exactly the first
 *   tag's digits; any record's id is 1 to 20 ASCII digits that appear in
 *   the page literally, unless the page has a character reference (`&`)
 *   that an attribute value could decode to them;
 * - the title, every credit name and every genre name are non-blank,
 *   trimmed and on one line;
 * - an ISBN is 13 ASCII digits and the only identifier;
 * - the running time is 1 to 10,080 minutes, the release date is
 *   `YYYY-MM-DD`, the score is a finite number from 0 to 5, and a review
 *   count only comes with a score;
 * - a price is 0 to 10,000,000 cents with a three-letter upper-case
 *   currency, and its label is the dollar form of those cents (USD only);
 * - the product URL, the cover and the audio sample are absolute `https`
 *   links, the sample with no white space or control characters;
 * - the synopsis is non-blank with trimmed lines and no runs of blank lines.
 *
 * Target `graphicaudio_grid`: the input is one catalog grid (a search
 * answer, a series page or a related block) read as text the same way.
 * Its products reach Discover cards with the price the grid shows. The
 * oracle:
 *
 * - reading never throws, and reading the same grid twice gives the same
 *   products;
 * - a grid with no `data-price-amount` attribute (ignoring ASCII case)
 *   gives no product a price;
 * - a price is a whole number of cents from 0 to 10,000,000, and its label
 *   is `FREE` at 0 and otherwise the dollar form of those cents;
 * - a product's catalog hit carries exactly that price, in USD.
 *
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input that reproduce it.
 */

import "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import type { CatalogHit } from "@bookclerk/plugin-sdk/workerd";

const { parseProductDetail } = await import("../src/detail.ts");
const { gaCatalogHit, parseCatalogGrid, parseGridSpan } = await import("../src/catalog.ts");

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x6a11);
/** Mutated inputs checked per run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 3000);
/** Largest input worth reading; the parts of a page the reader uses are about 10 KiB. */
const MAX_INPUT_BYTES = 64 * 1024;

/** Lossy UTF-8 decoding, as `Response.text()` decodes. */
const TEXT = new TextDecoder("utf-8");
/** UTF-8 encoding. */
const ENCODER = new TextEncoder();

/** Fragments spliced into pages: what the reader looks for, and what breaks it. */
const FRAGMENTS = [
  'data-price-amount="',
  ' data-price-type="finalPrice"',
  '<li class="product-item" data-product-id="9">',
  '<p class="toolbar-amount">',
  '<span class="toolbar-number">',
  '<span class="toolbar-number">50</span>',
  "catalog_product_view_id_",
  "catalog_product_view_id_123",
  'data-product-id="',
  ' DATA-PRODUCT-ID="&#52;2"',
  '<meta name="title" content="',
  " [Dramatized Adaptation]",
  '<h1><span class="series-name">',
  '<span class="episode-name">',
  '<div class="product-description">',
  "<br>",
  "\n\n\n",
  '<meta property="product:price:amount" content="',
  '<meta property="product:price:currency" content="',
  '<div class="aw-ar-rating-container" title="',
  '<a class="action view">(',
  '<div class="product-runningtime">Approximate Running Time: ',
  '<div class="product-releasedate">Release Date: ',
  '<div class="product-genre">Genre: ',
  '<div class="product-isbn"><span aria-hidden="true">ISBN #: ',
  '<div class="product-media-player"><audio src="',
  '<link itemprop="image" href="',
  '<meta property="og:url" content="',
  "https://",
  "http://",
  "&amp;",
  "&#x0A;",
  "&nbsp;",
  "\u0085",
  "　",
  "<script>",
  "</div>",
  "<!--",
  '"',
  "'",
  ">",
  "<",
  "9.99",
  "USD",
  "4.9",
  "1e309",
  "NaN",
  "Dec 1, 2013",
  "6 Hours",
  "9781648812989",
  '<a href="/our-productions/series/',
  '<a href="https://www.graphicaudio.net/our-productions/series/k-r/mistborn.html?p=2#top">',
  '<a href="/our-productions/series/a-e.html">',
  '<a href="/our-productions/series/../../admin.html">',
  "OUR-PRODUCTIONS/SERIES/K-R/MISTBORN.HTML",
  "Stand-Alone Title",
];

/**
 * Every seed of a target, by name.
 *
 * @param target - The target, `graphicaudio_catalog` by default.
 * @returns Name and bytes, sorted by name.
 */
function seeds(target = "graphicaudio_catalog"): [string, Uint8Array][] {
  const dir = new URL(`../fuzz/${target}/`, import.meta.url);
  return readdirSync(dir)
    .sort()
    .map((name) => [name, new Uint8Array(readFileSync(new URL(name, dir)))]);
}

/**
 * A small deterministic PRNG (mulberry32).
 *
 * @param seed - The seed.
 * @returns A function giving floats in `[0, 1)`.
 */
function prng(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * Whether a code point is Unicode `White_Space`, written out.
 *
 * @param c - The code point.
 * @returns Whether it is white space.
 */
function isSpace(c: number): boolean {
  return (
    (c >= 0x09 && c <= 0x0d) ||
    c === 0x20 ||
    c === 0x85 ||
    c === 0xa0 ||
    c === 0x1680 ||
    (c >= 0x2000 && c <= 0x200a) ||
    c === 0x2028 ||
    c === 0x2029 ||
    c === 0x202f ||
    c === 0x205f ||
    c === 0x3000
  );
}

/**
 * Whether text is trimmed of white space at both ends.
 *
 * @param text - The text.
 * @returns Whether neither end is white space.
 */
function trimmed(text: string): boolean {
  const points = [...text];
  const first = points[0]?.codePointAt(0);
  const last = points[points.length - 1]?.codePointAt(0);
  return (first === undefined || !isSpace(first)) && (last === undefined || !isSpace(last));
}

/**
 * Whether text is non-blank, trimmed and on one line.
 *
 * @param text - The text.
 * @returns Whether it is.
 */
function oneLine(text: string): boolean {
  return text !== "" && trimmed(text) && !/[\n\r]/.test(text);
}

/**
 * Whether `link` is an absolute `https` link.
 *
 * @param link - The link.
 * @returns Whether it is.
 */
function https(link: string): boolean {
  return link.startsWith("https://") && link.length > "https://".length;
}

/**
 * A record as comparable JSON (bigints as strings).
 *
 * @param hit - The record.
 * @returns The JSON.
 */
function snapshot(hit: CatalogHit | undefined): string {
  return JSON.stringify(hit ?? null, (_k, v: unknown) => (typeof v === "bigint" ? `${v}n` : v));
}

/**
 * Checks one input against every invariant.
 *
 * @param data - The page's bytes.
 */
function check(data: Uint8Array): void {
  if (data.length > MAX_INPUT_BYTES) return;
  const page = TEXT.decode(data);
  const hit = parseProductDetail(page);
  assert.equal(snapshot(parseProductDetail(page)), snapshot(hit), "two reads of one page differ");
  if (hit === undefined) return;
  const lower = page.replace(/[A-Z]/g, (c) => c.toLowerCase());
  assert.ok(
    lower.includes("catalog_product_view_id_") || lower.includes("data-product-id"),
    "a record from a page with no product id marker",
  );
  const id = hit.productId;
  assert.match(id, /^[0-9]{1,20}$/, `product id ${JSON.stringify(id)}`);
  const tag = /catalog_product_view_id_([0-9]+)/.exec(page);
  const at = page.indexOf("catalog_product_view_id_");
  if (tag !== null && tag.index === at) assert.equal(id, tag[1], "the page-cache tag's id");
  assert.ok(page.includes(id) || page.includes("&"), `product id ${id} not in the page`);
  assert.ok(oneLine(hit.title), `title ${JSON.stringify(hit.title)}`);
  for (const credit of hit.credits) assert.ok(oneLine(credit.name), `credit ${credit.name}`);
  for (const genre of hit.genres) {
    for (const piece of genre.path) assert.ok(oneLine(piece.name), `genre ${piece.name}`);
  }
  assert.ok(hit.seriesEntries.length <= 1, "at most one series");
  for (const entry of hit.seriesEntries) {
    assert.ok(oneLine(entry.name), `series ${JSON.stringify(entry.name)}`);
    assert.ok(!/^stand-alone/i.test(entry.name), "the stand-alone pseudo-series");
    const id = entry.storeSeriesId;
    if (id === undefined) continue;
    // A series id is a series page's path under the store origin, written
    // out here rather than read from the guest's own pattern.
    assert.match(
      id,
      /^our-productions\/series\/[a-z0-9-]+(?:\/[a-z0-9-]+)*\.html$/,
      `series id ${JSON.stringify(id)}`,
    );
    assert.ok(
      !/^our-productions\/series\/[a-z]-[a-z]\.html$/.test(id),
      `a letter shelf as a series id: ${id}`,
    );
    assert.ok(!id.includes(".."), `series id ${id} climbs`);
    // It comes from a link on the page: the path is in the page, ignoring
    // case (a character reference may spell it, so `&` excuses it).
    assert.ok(lower.includes(id) || page.includes("&"), `series id ${id} is not in the page`);
  }
  if (!lower.includes("our-productions/series/") && !page.includes("&")) {
    assert.ok(
      hit.seriesEntries.every((e) => e.storeSeriesId === undefined),
      "a series id from a page with no series link",
    );
  }
  for (const ident of hit.identifiers) {
    assert.equal(ident.scheme, "isbn", "only an ISBN is read");
    assert.match(ident.value, /^[0-9]{13}$/, "ISBN");
  }
  if (hit.lengthMinutes !== undefined) {
    assert.ok(hit.lengthMinutes >= 1n && hit.lengthMinutes <= 10_080n, "length");
  }
  if (hit.publishedAt !== undefined) assert.match(hit.publishedAt, /^[0-9]{4}-[0-9]{2}-[0-9]{2}$/);
  if (hit.ratingOverall !== undefined) {
    const s = hit.ratingOverall;
    assert.ok(Number.isFinite(s) && s >= 0 && s <= 5, `score ${s}`);
  }
  if (hit.ratingCount !== undefined) {
    assert.notEqual(hit.ratingOverall, undefined, "a review count without a score");
    assert.ok(hit.ratingCount >= 0n, "review count");
  }
  if (hit.priceCents === undefined) {
    assert.equal(hit.currency, undefined, "a currency without a price");
    assert.equal(hit.priceLabel, undefined, "a label without a price");
  } else {
    const cents = hit.priceCents;
    assert.ok(cents >= 0n && cents <= 10_000_000n, `price ${cents}`);
    assert.match(hit.currency ?? "", /^[A-Z]{3}$/, "currency");
    const expected =
      hit.currency === "USD"
        ? `$${cents / 100n}.${String(cents % 100n).padStart(2, "0")}`
        : undefined;
    assert.equal(hit.priceLabel, expected, "price label");
  }
  if (hit.sampleUrl !== undefined) {
    const dirty = [...hit.sampleUrl].some((ch) => {
      const c = ch.codePointAt(0) ?? 0;
      return isSpace(c) || c < 0x20 || (c >= 0x7f && c <= 0x9f);
    });
    assert.ok(!dirty, `sample ${JSON.stringify(hit.sampleUrl)}`);
  }
  for (const link of [hit.url, hit.coverUrl, hit.sampleUrl]) {
    if (link !== undefined) assert.ok(https(link), `link ${JSON.stringify(link)}`);
  }
  if (hit.description !== undefined) {
    assert.ok(
      hit.description.split("\n").some((l) => l !== ""),
      "blank synopsis",
    );
    assert.ok(!hit.description.includes("\n\n\n"), "a run of blank lines");
    for (const line of hit.description.split("\n")) {
      assert.ok(trimmed(line), `untrimmed synopsis line ${JSON.stringify(line)}`);
    }
  }
}

/**
 * One mutation of a seed: a byte edit, a fragment spliced in, a range cut
 * out, or a range doubled.
 *
 * @param seed - The input.
 * @param random - The PRNG.
 * @returns The mutated input.
 */
function mutate(seed: Uint8Array, random: () => number): Uint8Array {
  const at = Math.floor(random() * (seed.length + 1));
  const roll = random();
  if (roll < 0.25 && seed.length > 0) {
    const out = new Uint8Array(seed);
    out[Math.min(at, seed.length - 1)] = Math.floor(random() * 256);
    return out;
  }
  if (roll < 0.65) {
    const fragment = ENCODER.encode(FRAGMENTS[Math.floor(random() * FRAGMENTS.length)] ?? "");
    const out = new Uint8Array(seed.length + fragment.length);
    out.set(seed.subarray(0, at));
    out.set(fragment, at);
    out.set(seed.subarray(at), at + fragment.length);
    return out;
  }
  const len = Math.floor(random() * Math.min(256, seed.length - at + 1));
  if (roll < 0.85) {
    const out = new Uint8Array(seed.length - len);
    out.set(seed.subarray(0, at));
    out.set(seed.subarray(at + len), at);
    return out;
  }
  const out = new Uint8Array(seed.length + len);
  out.set(seed.subarray(0, at + len));
  out.set(seed.subarray(at, at + len), at + len);
  out.set(seed.subarray(at + len), at + 2 * len);
  return out;
}

test("graphicaudio_catalog seeds and their mutations hold the oracle", () => {
  const corpus = seeds();
  assert.ok(corpus.length >= 8, "the seed corpus is present");
  for (const [name, bytes] of corpus) {
    try {
      check(bytes);
    } catch (err) {
      assert.fail(`seed ${name}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  const random = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const [name, seed] = corpus[Math.floor(random() * corpus.length)] as [string, Uint8Array];
    let input = mutate(seed, random);
    while (random() < 0.4) input = mutate(input, random);
    try {
      check(input);
    } catch (err) {
      assert.fail(
        `FUZZ_SEED=${SEED} iteration ${i} (from ${name}) input ${JSON.stringify(TEXT.decode(input))}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }
});

test("named graphicaudio_catalog seeds keep their meaning", () => {
  const page = (name: string): CatalogHit | undefined =>
    parseProductDetail(
      TEXT.decode(readFileSync(new URL(`../fuzz/graphicaudio_catalog/${name}`, import.meta.url))),
    );
  const live = page("page_live_mistborn_1716");
  assert.equal(live?.productId, "1716");
  assert.equal(live?.priceLabel, "$9.90");
  assert.equal(page("page_search_no_product"), undefined);
  assert.equal(page("page_bad_id_blank_title"), undefined);
  assert.deepEqual(page("page_stand_alone")?.seriesEntries, []);
  assert.equal(live?.seriesEntries[0]?.storeSeriesId, "our-productions/series/k-r/mistborn.html");
  // A letter shelf linked first is an index; the series page after it is
  // the id.
  assert.equal(
    page("page_series_after_shelf")?.seriesEntries[0]?.storeSeriesId,
    "our-productions/series/s-z/the-shadow.html",
  );
  // A link that climbs out of the series pages names no series id.
  assert.equal(page("page_series_climbing_link")?.seriesEntries[0]?.storeSeriesId, undefined);
  assert.ok(page("page_sample_player")?.sampleUrl?.startsWith("https://"));
  assert.notEqual(page("page_upper_case_attribute"), undefined);
});

/**
 * Checks one grid against the `graphicaudio_grid` oracle.
 *
 * @param data - The grid's bytes.
 */
function checkGrid(data: Uint8Array): void {
  if (data.length > MAX_INPUT_BYTES) return;
  const text = TEXT.decode(data);
  const products = parseCatalogGrid(text);
  assert.deepEqual(parseCatalogGrid(text), products, "a second read differs");
  const span = parseGridSpan(text);
  if (span !== undefined) {
    // The search reads store pages by these numbers, so they are bounded.
    assert.ok(text.toLowerCase().includes("toolbar-number"), "a span from a page with no toolbar");
    assert.ok(Number.isInteger(span.size) && span.size >= 1 && span.size <= 200, "page size");
    assert.ok(Number.isInteger(span.total) && span.total >= 0 && span.total < 1e7, "total");
  }
  const priced = text.toLowerCase().includes("data-price-amount");
  for (const product of products) {
    const price = product.price;
    const hit = gaCatalogHit(product, "fuzz");
    if (price === undefined) {
      assert.deepEqual(
        [hit.priceCents, hit.currency, hit.priceLabel],
        [undefined, undefined, undefined],
      );
      continue;
    }
    assert.ok(priced, "a price from a grid with no price amount");
    assert.ok(Number.isInteger(price.cents), `cents ${price.cents}`);
    assert.ok(price.cents >= 0 && price.cents <= 10_000_000, `cents ${price.cents}`);
    const dollars = Math.floor(price.cents / 100);
    const expected =
      price.cents === 0 ? "FREE" : `$${dollars}.${String(price.cents % 100).padStart(2, "0")}`;
    assert.equal(price.label, expected, "price label");
    assert.deepEqual(
      [hit.priceCents, hit.currency, hit.priceLabel],
      [BigInt(price.cents), "USD", expected],
    );
    // The old price beside it is a sale's, so it is above the price.
    const old = price.regular;
    assert.deepEqual(
      [hit.regularPriceCents, hit.regularPriceLabel],
      [old && BigInt(old.cents), old?.label],
    );
    if (old === undefined) continue;
    assert.ok(text.includes("oldPrice"), "a regular price from a grid with no old price");
    assert.ok(Number.isInteger(old.cents) && old.cents <= 10_000_000, `old cents ${old.cents}`);
    assert.ok(old.cents > price.cents, `on sale from ${old.cents} to ${price.cents}`);
  }
}

test("graphicaudio_grid seeds and their mutations hold the oracle", () => {
  const corpus = seeds("graphicaudio_grid");
  assert.ok(corpus.length >= 3, "the seed corpus is present");
  for (const [name, bytes] of corpus) {
    try {
      checkGrid(bytes);
    } catch (err) {
      assert.fail(`seed ${name}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  const random = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const [name, seed] = corpus[Math.floor(random() * corpus.length)] as [string, Uint8Array];
    let input = mutate(seed, random);
    while (random() < 0.4) input = mutate(input, random);
    try {
      checkGrid(input);
    } catch (err) {
      assert.fail(
        `FUZZ_SEED=${SEED} iteration ${i} (from ${name}) input ${JSON.stringify(TEXT.decode(input))}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }
});

test("named graphicaudio_grid seeds keep their meaning", () => {
  const grid = (name: string) =>
    parseCatalogGrid(
      TEXT.decode(readFileSync(new URL(`../fuzz/graphicaudio_grid/${name}`, import.meta.url))),
    ).map((p) => [p.productId, p.price?.label]);
  assert.deepEqual(grid("grid_final_and_old_price"), [
    ["1716", "$9.90"],
    ["2001", "FREE"],
  ]);
  assert.deepEqual(grid("grid_no_price"), [["42", undefined]]);
  const usual = parseCatalogGrid(
    TEXT.decode(
      readFileSync(new URL("../fuzz/graphicaudio_grid/grid_final_and_old_price", import.meta.url)),
    ),
  ).map((p) => p.price?.regular?.label);
  assert.deepEqual(usual, ["$14.99", undefined]);
  const span = (name: string) =>
    parseGridSpan(
      TEXT.decode(readFileSync(new URL(`../fuzz/graphicaudio_grid/${name}`, import.meta.url))),
    );
  assert.deepEqual(span("grid_toolbar_span"), { size: 50, total: 246 });
  assert.deepEqual(span("grid_toolbar_total"), { size: 50, total: 7 });
  assert.equal(span("grid_toolbar_hostile"), undefined);
  assert.equal(span("grid_no_price"), undefined);
  assert.deepEqual(grid("grid_hostile_amounts"), [
    ["1", undefined],
    ["2", "FREE"],
    ["3", undefined],
    ["4", "$9.99"],
  ]);
});
