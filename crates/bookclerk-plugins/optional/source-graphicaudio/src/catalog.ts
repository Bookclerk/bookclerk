/**
 * The public Magento catalog: search, product records, Discover candidates
 * and purchase links. Nothing here signs in.
 *
 * Catalog requests send no user agent of their own, so they carry
 * Bookclerk's. The store's search answers a query it cannot match with its
 * whole catalog listing (alphabetical, none of the query's words); a search
 * that looks like that listing is retried with fewer words, then treated as
 * a miss. The page readers are sans-IO over the SDK's HTML reader.
 */

import {
  decodeHtmlEntities,
  entityPageWindow,
  parseHtml,
  seriesEntries,
  type CatalogHit,
  type EntityListing,
  type ExpandCandidatesParams,
  type HtmlElement,
  type ListSeriesParams,
  type PricedRecord,
  type PurchaseHint,
  type PurchaseHintAnswer,
  type PurchaseHintParams,
  type SearchCatalogParams,
} from "@bookclerk/plugin-sdk/workerd";

import { DEFAULT_STORE_URL, itemCover } from "./magento.ts";
import { MAX_PRICE_CENTS, parseProductDetail } from "./detail.ts";
import {
  asciiLower,
  collapse,
  isRateLimited,
  rateLimited,
  seriesPath,
  storeError,
  trim,
} from "./util.ts";

/** This guest's id, as seeds and purchase queries name it. */
export const ID = "graphicaudio";

/** Hits per search page when the host asks for `0`. */
export const DEFAULT_SEARCH_LIMIT = 20;

/** Searches tried for one query, each with one word fewer. */
const SEARCH_MAX_ATTEMPTS = 3;

/**
 * How long a longer form of a query may still answer once a shorter one has,
 * in milliseconds. The host gives a whole search seven seconds.
 */
const LONGER_FORM_WAIT_MS = 1_000;

/** Products on one page of the store's grid, when the page does not say. */
const GRID_PAGE_SIZE = 50;

/** Most products per grid page a page is believed to have. */
const MAX_GRID_PAGE_SIZE = 200;

/**
 * Most store pages one host page is read from. The host asks for at most 50
 * hits, which eight pages hold for any store page of eight products or more.
 */
const MAX_PAGES_PER_SEARCH = 8;

/** How long a search page is kept, in milliseconds. */
export const SEARCH_CACHE_MS = 5 * 60_000;

/** Search pages kept at once; the oldest is dropped first. */
const SEARCH_CACHE_PAGES = 32;

/** Words too common to tell a real answer from the catalog listing. */
const COMMON_WORDS = new Set([
  "the",
  "and",
  "for",
  "with",
  "from",
  "into",
  "book",
  "part",
  "volume",
  "vol",
  "series",
]);

/**
 * Fewest products an answer needs before it can be judged the catalog
 * listing; real answers for a series often hold a handful.
 */
const MIN_LISTING_PRODUCTS = 6;

/** Records a title lookup returns, best match first. */
export const TITLE_RECORDS = 3;

/** A letter or digit, as Rust's `char::is_alphanumeric` reads one. */
const ALNUM = /^[\p{Alphabetic}\p{N}]$/u;

/** One product of a catalog grid, search answer or related block. */
export interface CatalogProduct {
  /** Magento's numeric product id. */
  productId: string;
  /** The SKU, when the grid shows it. */
  sku?: string;
  /** The title. */
  title: string;
  /** The product page, as the grid links it. */
  url?: string;
  /** The series, when the page is a series page. */
  series?: string;
  /** The series page's path (the store's series id), when known. */
  seriesPath?: string;
  /** The cover image. */
  coverUrl?: string;
  /**
   * The price the grid shows for it, in cents (0 to 10,000,000), with its
   * dollar label: the final price when the grid shows an old one beside
   * it.
   */
  price?: ShownPrice;
}

/** An amount in cents with its dollar label. */
interface Amount {
  /** The amount, in cents. */
  cents: number;
  /** Its dollar label, `FREE` at zero. */
  label: string;
}

/** The price the store shows for a product. */
export interface ShownPrice extends Amount {
  /** The crossed-out old price beside it, while the product is on sale. */
  regular?: Amount;
}

/**
 * Puts a price, and the old one it is reduced from, on a hit or a hint.
 *
 * @param target - The hit or hint, changed in place.
 * @param price - The price.
 */
function setPrice(target: CatalogHit | PurchaseHint, price: ShownPrice): void {
  target.priceCents = BigInt(price.cents);
  target.currency = "USD";
  target.priceLabel = price.label;
  if (price.regular !== undefined) {
    target.regularPriceCents = BigInt(price.regular.cents);
    target.regularPriceLabel = price.regular.label;
  }
}

/**
 * A price with the old one shown beside it, when that is higher.
 *
 * @param price - The price now, if any.
 * @param old - The old price, if any.
 * @returns The price.
 */
function onSale(price: Amount | undefined, old: Amount | undefined): ShownPrice | undefined {
  if (price === undefined || old === undefined || old.cents <= price.cents) return price;
  return { ...price, regular: old };
}

/**
 * Whether a product is a whole-series bundle rather than one title.
 *
 * @param p - The product.
 * @returns Whether its SKU or title marks a set.
 */
export function isSeriesSet(p: CatalogProduct): boolean {
  const title = p.title.toLowerCase();
  return (
    (p.sku ?? "").toUpperCase().includes("-SET") ||
    title.includes("series set") ||
    title.endsWith(" set")
  );
}

/**
 * A query string in the form Magento's search reads: unreserved bytes
 * kept, a space as `+`, every other UTF-8 byte percent-encoded.
 *
 * @param s - The query.
 * @returns The encoded query.
 */
export function encodeQuery(s: string): string {
  let out = "";
  for (const b of new TextEncoder().encode(s)) {
    const c = String.fromCharCode(b);
    if (/[A-Za-z0-9\-_.~]/.test(c)) out += c;
    else if (c === " ") out += "+";
    else out += `%${b.toString(16).toUpperCase().padStart(2, "0")}`;
  }
  return out;
}

/**
 * Standard base64 decoded leniently: other characters are skipped and
 * decoding stops at `=`.
 *
 * @param input - The text.
 * @returns The bytes.
 */
export function decodeBase64(input: string): Uint8Array {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  const out: number[] = [];
  let buf = 0;
  let bits = 0;
  for (const ch of input) {
    if (ch === "=") break;
    const v = alphabet.indexOf(ch);
    if (v < 0) continue;
    buf = (buf << 6) | v;
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out.push((buf >> bits) & 0xff);
      buf &= (1 << bits) - 1;
    }
  }
  return Uint8Array.from(out);
}

/**
 * The first non-blank value of `name` on `el` or an element under it.
 *
 * @param el - The element.
 * @param name - The attribute.
 * @param self - Whether `el`'s own attribute counts.
 * @returns The trimmed value, or `undefined`.
 */
function firstAttr(el: HtmlElement, name: string, self = false): string | undefined {
  const own = self ? el.attr(name) : undefined;
  if (own !== undefined && trim(own) !== "") return trim(own);
  for (const child of el.select(`[${name}]`)) {
    const v = trim(child.attr(name) ?? "");
    if (v !== "") return v;
  }
  return undefined;
}

/**
 * The digits after `product-image-container-` in any attribute of `el` or
 * an element under it (the grid's image box is named after the product).
 *
 * @param el - The grid item.
 * @returns The id, or `undefined`.
 */
function imageContainerId(el: HtmlElement): string | undefined {
  const marker = "product-image-container-";
  for (const node of [el, ...el.select("*")]) {
    for (const value of node.attributes.values()) {
      const at = value.indexOf(marker);
      if (at < 0) continue;
      const id = /^[0-9]+/.exec(value.slice(at + marker.length))?.[0];
      if (id !== undefined) return id;
    }
  }
  return undefined;
}

/**
 * A grid item's title: its name element, else its base64
 * `data-product-name`.
 *
 * @param el - The grid item.
 * @returns The title, or `undefined`.
 */
function itemTitle(el: HtmlElement): string | undefined {
  const named = el.selectFirst(".product-item-name, .product.name a, h2.product-name");
  const t = named === undefined ? "" : trim(named.text());
  if (t !== "") return t;
  const b64 = firstAttr(el, "data-product-name");
  if (b64 === undefined) return undefined;
  let decoded: string;
  try {
    decoded = new TextDecoder("utf-8", { fatal: true }).decode(decodeBase64(b64));
  } catch {
    return undefined;
  }
  const name = trim(decoded);
  return name === "" ? undefined : name;
}

/**
 * A `data-price-amount` value as cents and their dollar label: a plain
 * decimal number of dollars, at most 10,000,000 cents, a negative amount
 * read as free.
 *
 * @param raw - The attribute's value.
 * @returns The price, or `undefined` for anything else.
 */
function priceAmount(raw: string): Amount | undefined {
  if (!/^[+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)?$/.test(raw)) return undefined;
  const cents = Math.round(Number(raw) * 100);
  if (!Number.isFinite(cents) || cents > MAX_PRICE_CENTS) return undefined;
  return { cents: Math.max(0, cents), label: formatUsd(cents) };
}

/**
 * A grid item's price: its `finalPrice` amount, else its first
 * `data-price-amount`, with the `oldPrice` it is reduced from.
 *
 * @param el - The grid item.
 * @returns The price, or `undefined` when the item shows none it can read.
 */
function itemPrice(el: HtmlElement): ShownPrice | undefined {
  const nodes = el.select("[data-price-amount]");
  const typed = (type: string): HtmlElement | undefined =>
    nodes.find((node) => trim(node.attr("data-price-type") ?? "") === type);
  const amount = (node: HtmlElement | undefined): Amount | undefined =>
    node === undefined ? undefined : priceAmount(trim(node.attr("data-price-amount") ?? ""));
  return onSale(amount(typed("finalPrice") ?? nodes[0]), amount(typed("oldPrice")));
}

/**
 * The products of a catalog grid under `root`, first occurrence of each id.
 *
 * @param root - The parsed page or block.
 * @returns The products, in page order.
 */
function gridProducts(root: HtmlElement): CatalogProduct[] {
  const out: CatalogProduct[] = [];
  const seen = new Set<string>();
  for (const item of root.select("li.item.product.product-item, li.product-item")) {
    const productId = firstAttr(item, "data-product-id", true) ?? imageContainerId(item);
    if (productId === undefined || seen.has(productId)) continue;
    seen.add(productId);
    const skuRaw = trim(item.attr("data-sku") ?? "");
    const sku = skuRaw === "" ? undefined : skuRaw;
    const product: CatalogProduct = {
      productId,
      title: itemTitle(item) ?? sku ?? `GraphicAudio ${productId}`,
    };
    if (sku !== undefined) product.sku = sku;
    const url = item
      .select("a.product, a.product-item-link, a.product-item-photo")
      .map((a) => trim(a.attr("href") ?? ""))
      .find((h) => h !== "");
    if (url !== undefined) product.url = url;
    const cover = itemCover(item);
    if (cover !== undefined) product.coverUrl = cover;
    const price = itemPrice(item);
    if (price !== undefined) product.price = price;
    out.push(product);
  }
  return out;
}

/**
 * The products of a catalog grid (a series page or a search answer).
 *
 * @param html - The page.
 * @returns The products, in page order.
 */
export function parseCatalogGrid(html: string): CatalogProduct[] {
  return gridProducts(parseHtml(html));
}

/** What a grid page's toolbar says about the whole listing. */
export interface GridSpan {
  /** Products per page (1 to {@link MAX_GRID_PAGE_SIZE}). */
  size: number;
  /** Products in the listing, over every page. */
  total: number;
}

/**
 * How many products a listing has and how many a page of it holds, as the
 * first page's toolbar says: "Items 1-50 of 246", or "7 Items" for a listing
 * on one page.
 *
 * @param root - The parsed first page.
 * @returns The span, or `undefined` when the toolbar says neither.
 */
function gridSpan(root: HtmlElement): GridSpan | undefined {
  const toolbar = root.selectFirst(".toolbar-amount");
  const numbers = (toolbar?.select(".toolbar-number") ?? []).map((node) => {
    const digits = trim(node.text());
    return /^[0-9]{1,7}$/.test(digits) ? Number(digits) : NaN;
  });
  const [first, last, all] = numbers;
  if (numbers.length === 1 && first !== undefined && Number.isInteger(first)) {
    return { size: GRID_PAGE_SIZE, total: first };
  }
  if (numbers.length !== 3 || first !== 1 || last === undefined || all === undefined) {
    return undefined;
  }
  // A comparison with NaN is false, so an unreadable number says nothing.
  return last >= 1 && last <= MAX_GRID_PAGE_SIZE && all >= last
    ? { size: last, total: all }
    : undefined;
}

/**
 * {@link gridSpan} of a page as it was sent.
 *
 * @param html - The page.
 * @returns The span, or `undefined`.
 */
export function parseGridSpan(html: string): GridSpan | undefined {
  return gridSpan(parseHtml(html));
}

/**
 * The related titles on a product page: the grids inside its related
 * blocks, else every grid on the page.
 *
 * @param html - The page.
 * @returns The products, first occurrence of each id.
 */
export function parseRelatedProducts(html: string): CatalogProduct[] {
  const root = parseHtml(html);
  const out: CatalogProduct[] = [];
  const seen = new Set<string>();
  for (const block of root.select(
    ".products-related, #catalog\\.product\\.related, .block.related",
  )) {
    for (const p of gridProducts(block)) {
      if (seen.has(p.productId)) continue;
      seen.add(p.productId);
      out.push(p);
    }
  }
  return out.length > 0 ? out : gridProducts(root);
}

/**
 * The product a search landed on when the store redirected to its page.
 *
 * @param html - The page.
 * @param pageUrl - Where it was fetched from.
 * @returns The product, or `undefined` when the page names none.
 */
export function parsePrimaryProduct(html: string, pageUrl: string): CatalogProduct | undefined {
  const root = parseHtml(html);
  const marker = "catalog_product_view_id_";
  let productId = firstAttr(root, "data-product-id");
  if (productId === undefined) {
    const at = html.indexOf(marker);
    const id = at < 0 ? "" : (/^[0-9]*/.exec(html.slice(at + marker.length))?.[0] ?? "");
    if (id !== "") productId = id;
  }
  if (productId === undefined) return undefined;
  const heading = root.selectFirst("h1.page-title span, h1.page-title, .page-title");
  let title = heading === undefined ? "" : trim(heading.text());
  if (title === "") {
    const at = html.indexOf('"name":"');
    if (at >= 0) {
      const rest = html.slice(at + 8);
      const end = rest.indexOf('"');
      if (end >= 0) title = trim(decodeHtmlEntities(rest.slice(0, end)));
    }
  }
  const product: CatalogProduct = {
    productId,
    title: title === "" ? `GraphicAudio ${productId}` : title,
    url: pageUrl,
  };
  const sku = firstAttr(root, "data-product-sku");
  if (sku !== undefined) product.sku = sku;
  return product;
}

/**
 * The series page a product page links to, absolute.
 *
 * @param html - The product page.
 * @param storeBase - The store origin, for relative links.
 * @returns The URL, or `undefined`.
 */
export function seriesPageUrl(html: string, storeBase: string): string | undefined {
  for (const a of parseHtml(html).select('a[href*="/our-productions/series/"]')) {
    const href = trim(a.attr("href") ?? "");
    if (href === "") continue;
    if (href.split("/").length - 1 < 5 && !href.endsWith(".html")) continue;
    if (href.endsWith("/series.html") || href.includes("/series/a-e.html")) continue;
    if (href.startsWith("http")) return href;
    return `${storeBase.replace(/\/+$/, "")}/${href.replace(/^\/+/, "")}`;
  }
  return undefined;
}

/**
 * The series a listing page is for: its heading, unless the page is a
 * search answer or a product page.
 *
 * @param html - The page.
 * @returns The series name, or `undefined`.
 */
export function seriesNameFromPage(html: string): string | undefined {
  const root = parseHtml(html);
  const body = root.selectFirst("body");
  const classes = body?.classes() ?? [];
  if (classes.includes("catalogsearch-result-index") || classes.includes("catalog-product-view")) {
    return undefined;
  }
  const heading = root.selectFirst("h1.page-title span, h1.page-title");
  if (heading === undefined) return undefined;
  const name = trim(heading.text());
  const plain = collapse(name);
  return plain === "" || plain.toLowerCase().startsWith("search results for") ? undefined : name;
}

/**
 * Splits a query into words: letters and digits, with an apostrophe kept
 * only inside a word.
 *
 * @param raw - The query.
 * @returns The words.
 */
export function searchWords(raw: string): string[] {
  const chars = [...raw];
  const isAlnum = (c: string | undefined): boolean => c !== undefined && ALNUM.test(c);
  const folded = chars
    .map((c, i) => {
      const inside = i > 0 && isAlnum(chars[i - 1]) && isAlnum(chars[i + 1]);
      return isAlnum(c) || ((c === "'" || c === "’") && inside) ? c : " ";
    })
    .join("");
  return folded.split(/\s+/u).filter((w) => w !== "");
}

/**
 * Lower-case words with apostrophes dropped and other marks as breaks.
 *
 * @param text - The text.
 * @returns The words.
 */
export function plainWords(text: string): string[] {
  const out = [...text]
    .filter((c) => c !== "'" && c !== "’")
    .map((c) => (ALNUM.test(c) ? ([...c.toLowerCase()][0] ?? c) : " "))
    .join("");
  return out.split(/\s+/u).filter((w) => w !== "");
}

/**
 * The words of a query that can tell a real answer from the listing: three
 * or more characters and not {@link COMMON_WORDS}.
 *
 * @param queryWords - The words sent.
 * @returns The telling words.
 */
export function tellingWords(queryWords: readonly string[]): string[] {
  return queryWords.flatMap(plainWords).filter((w) => [...w].length >= 3 && !COMMON_WORDS.has(w));
}

/**
 * Whether a product holds at least half of the telling words in its title
 * or series.
 *
 * @param p - The product.
 * @param telling - The telling words.
 * @returns Whether it answers the query.
 */
function answersQuery(p: CatalogProduct, telling: readonly string[]): boolean {
  const text = plainWords(p.title);
  if (p.series !== undefined) text.push(...plainWords(p.series));
  const held = telling.filter((w) => text.includes(w)).length;
  return held * 2 >= telling.length;
}

/**
 * Whether an answer looks like the catalog listing: enough products, none
 * answering the query, titles in alphabetical order.
 *
 * @param products - The answer.
 * @param queryWords - The words sent.
 * @returns Whether to treat it as no answer.
 */
export function looksLikeFallbackListing(
  products: readonly CatalogProduct[],
  queryWords: readonly string[],
): boolean {
  const telling = tellingWords(queryWords);
  if (telling.length === 0 || products.length < MIN_LISTING_PRODUCTS) return false;
  if (products.some((p) => answersQuery(p, telling))) return false;
  const titles = products.map((p) => p.title.toLowerCase());
  return titles.every((t, i) => i === 0 || (titles[i - 1] ?? "") <= t);
}

/**
 * Words of a title as compared: ASCII letters and digits, lower case.
 *
 * @param raw - The title.
 * @returns The normalized title.
 */
export function normalizeGaTitle(raw: string): string {
  return asciiLower(raw)
    .replace(/[^a-z0-9]+/g, " ")
    .trim();
}

/**
 * Whether two normalized titles name the same thing: equal, or the shorter
 * (eight or more characters, at least 55% of the longer) is a whole phrase
 * of the longer.
 *
 * @param query - The asked title, normalized.
 * @param hit - The store title, normalized.
 * @returns Whether they match.
 */
export function gaTitlesMatch(query: string, hit: string): boolean {
  if (query === "" || hit === "") return false;
  if (query === hit) return true;
  const [shorter, longer] = query.length <= hit.length ? [query, hit] : [hit, query];
  if (shorter.length < 8) return false;
  return (
    shorter.length / longer.length >= 0.55 &&
    (longer.startsWith(`${shorter} `) ||
      longer.endsWith(` ${shorter}`) ||
      longer.includes(` ${shorter} `))
  );
}

/**
 * How closely two normalized titles match: 1 when equal, the length ratio
 * when one holds the other, else 0.
 *
 * @param query - The asked title, normalized.
 * @param hit - The store title, normalized.
 * @returns The score.
 */
export function gaTitleScore(query: string, hit: string): number {
  if (query === hit) return 1;
  const [shorter, longer] = query.length <= hit.length ? [query, hit] : [hit, query];
  return longer.includes(shorter) ? shorter.length / longer.length : 0;
}

/**
 * The best title matches among search products, sets left out.
 *
 * @param queryTitle - The asked title.
 * @param products - The search answer.
 * @returns At most {@link TITLE_RECORDS}, best first, store order on ties.
 */
export function titleMatches(
  queryTitle: string,
  products: readonly CatalogProduct[],
): CatalogProduct[] {
  const q = normalizeGaTitle(queryTitle);
  if (q === "") return [];
  const scored = products
    .filter((p) => !isSeriesSet(p) && gaTitlesMatch(q, normalizeGaTitle(p.title)))
    .map((p) => ({ p, score: gaTitleScore(q, normalizeGaTitle(p.title)) }));
  // `sort` is stable, so equally good matches keep the store's order.
  scored.sort((a, b) => b.score - a.score);
  const out: CatalogProduct[] = [];
  for (const { p } of scored) {
    if (out.length >= TITLE_RECORDS) break;
    if (!out.some((o) => o.productId === p.productId)) out.push(p);
  }
  return out;
}

/**
 * The lean record for a grid product.
 *
 * @param p - The product.
 * @param origin - Why it was found.
 * @returns The record.
 */
export function gaCatalogHit(p: CatalogProduct, origin: string): CatalogHit {
  const hit: CatalogHit = {
    productId: p.productId,
    title: p.title,
    origin,
    genres: [],
    abridgement: "unknown",
    workKind: "book",
    expressionKind: "dramatisation",
    mediaKind: "audio",
    identifiers: [],
    credits: [],
    seriesEntries: seriesEntries(p.series, undefined, p.seriesPath),
    explicitness: "unknown",
  };
  if (p.url !== undefined) hit.url = p.url;
  if (p.coverUrl !== undefined) hit.coverUrl = p.coverUrl;
  // The grid's price reaches the card at once, before any purchase lookup
  // opens the product page.
  if (p.price !== undefined) setPrice(hit, p.price);
  return hit;
}

/**
 * The dollar label of a price, `FREE` at zero or less.
 *
 * @param cents - The price.
 * @returns The label.
 */
export function formatUsd(cents: number): string {
  if (cents <= 0) return "FREE";
  return `$${Math.floor(cents / 100)}.${String(cents % 100).padStart(2, "0")}`;
}

/**
 * Cents of a money label (`$12.99`, `1,299.00`, `FREE`): leading marks
 * skipped, commas ignored, digits up to the next other mark.
 *
 * @param raw - The label.
 * @returns The cents, or `undefined`.
 */
export function moneyLabelCents(raw: string): number | undefined {
  const s = trim(raw);
  if (s === "") return undefined;
  const lower = asciiLower(s);
  if (lower === "free" || lower === "free!") return 0;
  let num = "";
  let dot = false;
  for (const c of s) {
    if (c >= "0" && c <= "9") num += c;
    else if (c === "." && !dot) {
      num += c;
      dot = true;
    } else if (c === ",") continue;
    else if (num !== "") break;
  }
  const amount = num === "" || num === "." ? NaN : Number(num);
  if (!Number.isFinite(amount)) return undefined;
  const cents = Math.round(amount * 100);
  return cents <= MAX_PRICE_CENTS ? cents : undefined;
}

/** Longest piece of a product page read as its first price box. */
const PRICE_BOX_CHARS = 4000;

/**
 * The price shown on a product page: `data-price-amount`, with the old price
 * in the same price box, else the first `$` label after a price box.
 *
 * @param html - The page.
 * @returns The price, or `undefined`.
 */
export function parseGaPriceHtml(html: string): ShownPrice | undefined {
  const attr = 'data-price-amount="';
  const at = html.indexOf(attr);
  if (at >= 0) {
    // The page's own price comes first; the next box is another product's.
    const start = Math.max(0, html.lastIndexOf("<", at));
    const next = html.indexOf("price-box", at);
    const end = Math.min(next < 0 ? html.length : next, start + PRICE_BOX_CHARS);
    const tags = html
      .slice(start, end)
      .split("<")
      .filter((tag) => tag.includes(attr));
    const amount = (tag: string | undefined): Amount | undefined => {
      const value = tag?.split(attr)[1];
      const quote = value?.indexOf('"') ?? -1;
      return value === undefined || quote < 0 ? undefined : priceAmount(value.slice(0, quote));
    };
    const typed = (type: string): string | undefined =>
      tags.find((tag) => tag.includes(`data-price-type="${type}"`));
    const price = onSale(amount(typed("finalPrice") ?? tags[0]), amount(typed("oldPrice")));
    if (price !== undefined) return price;
  }
  for (const marker of ["price-wrapper", "product-info-price", "price-box"]) {
    const idx = html.indexOf(marker);
    if (idx < 0) continue;
    const after = html.slice(idx, idx + 800).split("$")[1];
    if (after === undefined) continue;
    const cents = moneyLabelCents(`$${after.slice(0, 12)}`);
    if (cents !== undefined) return { cents, label: formatUsd(cents) };
  }
  return undefined;
}

/** One page of the store's search. */
export interface SearchPage {
  /** The products, in the store's order. */
  products: CatalogProduct[];
  /** What the page says about the whole answer, when it says it. */
  span?: GridSpan;
}

/**
 * Search pages read a moment ago. A later page of a search, and a search
 * for the same words from a book page, would otherwise read the first page
 * (and every longer query it was settled from) again.
 */
export class SearchCache {
  /** The pages by request, oldest first, each with when it was read. */
  readonly #pages = new Map<string, { at: number; page: SearchPage }>();

  /**
   * A page read within {@link SEARCH_CACHE_MS}.
   *
   * @param key - The request.
   * @returns The page, or `undefined`.
   */
  get(key: string): SearchPage | undefined {
    const kept = this.#pages.get(key);
    if (kept === undefined) return undefined;
    if (Date.now() - kept.at < SEARCH_CACHE_MS) return kept.page;
    this.#pages.delete(key);
    return undefined;
  }

  /**
   * Keeps a page, dropping the oldest past {@link SEARCH_CACHE_PAGES}.
   *
   * @param key - The request.
   * @param page - The page.
   */
  set(key: string, page: SearchPage): void {
    this.#pages.delete(key);
    this.#pages.set(key, { at: Date.now(), page });
    for (const oldest of this.#pages.keys()) {
      if (this.#pages.size <= SEARCH_CACHE_PAGES) break;
      this.#pages.delete(oldest);
    }
  }
}

/** A query the store answered with something other than its listing. */
interface Settled {
  /** The words the store was asked for. */
  sent: string[];
  /** The first page of its answer. */
  first: SearchPage;
}

/** The public catalog of one store origin. */
export class Catalog {
  /** The store origin, no trailing slash. */
  readonly base: string;
  /** Search pages read a moment ago. */
  readonly #searches: SearchCache;

  /**
   * Makes a catalog client.
   *
   * @param base - The store origin.
   * @param searches - Where search pages are kept between calls.
   */
  constructor(base: string = DEFAULT_STORE_URL, searches: SearchCache = new SearchCache()) {
    this.base = base.replace(/\/+$/, "");
    this.#searches = searches;
  }

  /**
   * A product page's URL by id.
   *
   * @param productId - The product.
   * @returns The URL.
   */
  productUrl(productId: string): string {
    return `${this.base}/catalog/product/view/id/${encodeURIComponent(productId)}`;
  }

  /**
   * One catalog page.
   *
   * @param url - The page.
   * @returns Its HTML.
   * @throws `rate_limited` for a 429; `unavailable` for another failure.
   */
  async page(url: string): Promise<string> {
    const response = await fetch(url);
    const limited = rateLimited(response);
    if (limited) throw limited;
    const body = await response.text();
    if (!response.ok) throw storeError(`catalog fetch failed (${response.status})`);
    return body;
  }

  /**
   * {@link Catalog.page}, with only a page the store says is gone (404 or
   * 410) read as no page.
   *
   * A listing the host records as done must not be one the store failed
   * to answer, so an outage or a network failure is thrown and the host
   * keeps the series due.
   *
   * @param url - The page.
   * @returns Its HTML, or `undefined` when the store has no such page.
   * @throws `rate_limited` for a 429; `unavailable` for another failure.
   */
  async pageOrGone(url: string): Promise<string | undefined> {
    let response: Response;
    try {
      response = await fetch(url);
    } catch (err) {
      throw storeError(`catalog fetch failed (${err instanceof Error ? err.message : "network"})`);
    }
    const limited = rateLimited(response);
    if (limited) throw limited;
    const body = await response.text();
    if (response.status === 404 || response.status === 410) return undefined;
    if (!response.ok) throw storeError(`catalog fetch failed (${response.status})`);
    return body;
  }

  /**
   * {@link Catalog.page}, with failures other than the store's "slow down"
   * read as no page.
   *
   * @param url - The page.
   * @returns Its HTML, or `undefined`.
   * @throws `rate_limited` when the store asks to slow down.
   */
  async pageOrMiss(url: string): Promise<string | undefined> {
    try {
      return await this.page(url);
    } catch (err) {
      if (isRateLimited(err)) throw err;
      return undefined;
    }
  }

  /**
   * One page of the store's search, kept for a few minutes. An empty grid
   * on page 1 is a redirect to one product's page: that product and its
   * related titles answer.
   *
   * @param query - The query.
   * @param page - Page number, from 1.
   * @returns The page, or `undefined` when the request failed.
   * @throws `rate_limited` when the store asks to slow down.
   */
  async searchPage(query: string, page: number): Promise<SearchPage | undefined> {
    const q = trim(query);
    if (q === "") return { products: [] };
    const p = Math.max(1, page);
    const url = `${this.base}/catalogsearch/result/?q=${encodeQuery(q)}${p > 1 ? `&p=${p}` : ""}`;
    const kept = this.#searches.get(url);
    if (kept !== undefined) return kept;
    const html = await this.pageOrMiss(url);
    if (html === undefined) return undefined;
    const root = parseHtml(html);
    let products = gridProducts(root);
    if (products.length === 0 && p === 1) {
      const primary = parsePrimaryProduct(html, url);
      products = [...(primary === undefined ? [] : [primary]), ...parseRelatedProducts(html)];
    }
    const series = seriesNameFromPage(html);
    if (series !== undefined) for (const prod of products) prod.series ??= series;
    const answer: SearchPage = { products };
    const span = gridSpan(root);
    if (span !== undefined) answer.span = span;
    this.#searches.set(url, answer);
    return answer;
  }

  /**
   * {@link Catalog.searchPage}, with a failed request as an error: a search
   * the store did not answer is not a search that found nothing.
   *
   * @param query - The query.
   * @param page - Page number, from 1.
   * @returns The page.
   * @throws `rate_limited`; `unavailable` when the store failed.
   */
  async #answeredPage(query: string, page: number): Promise<SearchPage> {
    const found = await this.searchPage(query, page);
    if (found === undefined) throw storeError("search failed");
    return found;
  }

  /**
   * Finds the form of a query the store answers: all its words, else the
   * longest of the shorter forms whose answer is not the store's listing.
   *
   * The listing check needs the first page of answers, since a later page
   * of a real search may hold none of the query's words either. The shorter
   * forms are asked together, and the first of them in order to answer ends
   * the wait. A longer form that stalls is waited for no more than
   * {@link LONGER_FORM_WAIT_MS} once a shorter one has found something.
   *
   * @param words - The query's words.
   * @param judged - Whether an answer that looks like the listing is
   *   refused.
   * @returns The words sent and the first page, or `undefined` when every
   *   form got the listing.
   * @throws `rate_limited`; `unavailable` when the store failed.
   */
  async #settle(words: readonly string[], judged: boolean): Promise<Settled | undefined> {
    const ask = async (sent: string[]): Promise<Settled | undefined> => {
      const first = await this.#answeredPage(sent.join(" "), 1);
      return judged && looksLikeFallbackListing(first.products, sent) ? undefined : { sent, first };
    };
    const whole = await ask([...words]);
    if (whole !== undefined) return whole;
    const shorter: string[][] = [];
    for (let cut = 1; cut < SEARCH_MAX_ATTEMPTS && cut < words.length; cut++) {
      const sent = words.slice(0, words.length - cut);
      // A shortened query left with no telling words cannot be judged.
      if (tellingWords(sent).length === 0) break;
      shorter.push(sent);
    }
    let limited: unknown;
    const asked = shorter.map((sent) => {
      const answer = ask(sent);
      // A form no longer waited for may still fail.
      answer.catch((err: unknown) => {
        if (isRateLimited(err)) limited ??= err;
      });
      return answer;
    });
    // A form's answer once the longer ones had their time. One that found
    // nothing or failed never settles; "slow down" does at once.
    const inTurn = (answer: Promise<Settled | undefined>): Promise<Settled> =>
      new Promise((resolve, reject) => {
        answer.then(
          (settled) => {
            if (settled !== undefined) setTimeout(resolve, LONGER_FORM_WAIT_MS, settled);
          },
          (err: unknown) => {
            if (isRateLimited(err)) reject(err);
          },
        );
      });
    for (const [i, answer] of asked.entries()) {
      const settled = await Promise.race([answer, ...asked.slice(i + 1).map(inTurn)]);
      // "Slow down" reaches the host whatever else was found.
      if (limited !== undefined) throw limited;
      if (settled !== undefined) return settled;
    }
    return undefined;
  }

  /**
   * Catalog search, judged against the store's listing fallback (a person
   * search is never judged: names rarely appear in titles).
   *
   * The store's pages are longer than the host's, so a host page is the
   * products at its place in the store's whole order, read from the store
   * pages that hold them. A page past the end asks the store nothing.
   *
   * @param params - Query, page, limit and field.
   * @returns The hits.
   * @throws `rate_limited` when the store asks to slow down; `unavailable`
   *   when it did not answer, or its pages are too small to fill this one,
   *   so the host can say so.
   */
  async search(params: SearchCatalogParams): Promise<CatalogHit[]> {
    const words = searchWords(params.query);
    if (words.length === 0) return [];
    const limit = params.limit === 0 ? DEFAULT_SEARCH_LIMIT : params.limit;
    const namesPerson = params.field === "author" || params.field === "narrator";
    const settled = await this.#settle(words, !namesPerson);
    if (settled === undefined) return [];
    const { sent, first } = settled;
    // A page that is not full and names no total is the whole answer.
    const size = first.span?.size ?? GRID_PAGE_SIZE;
    const total =
      first.span?.total ??
      (first.products.length < size ? first.products.length : Number.POSITIVE_INFINITY);
    const start = (Math.max(1, params.page) - 1) * limit;
    const end = Math.min(start + limit, total);
    if (start >= end) return [];
    const from = Math.floor(start / size) + 1;
    const to = Math.ceil(end / size);
    // The host reads a short page as the last one, so a page that would take
    // too many requests to fill is an error, not a shorter answer.
    if (to - from >= MAX_PAGES_PER_SEARCH) {
      throw storeError(`catalog search pages hold too few products (${size})`);
    }
    const pages = await Promise.all(
      Array.from({ length: to - from + 1 }, (_, i) => from + i).map(async (page) => {
        if (page === 1) return { page, products: first.products };
        const { products } = await this.#answeredPage(sent.join(" "), page);
        const listing = !namesPerson && looksLikeFallbackListing(products, sent);
        return { page, products: listing ? [] : products };
      }),
    );
    // A search the store answers with a series page has no later pages: it
    // sends the same one again, whose products the first page already gave.
    // A page that only overlaps the first (the store added a book since)
    // stays whole, since the host reads a short page as the last one.
    const given = new Set(first.products.map((p) => p.productId));
    const products = pages.flatMap(({ page, products: found }) => {
      if (page > 1 && found.every((p) => given.has(p.productId))) return [];
      const before = (page - 1) * size;
      return found.slice(Math.max(0, start - before), Math.max(0, end - before));
    });
    const hits = products
      .filter((p) => trim(p.productId) !== "")
      .map((p) => gaCatalogHit(p, "search"));
    // Any other order has no place to give, and a person search is never
    // judged, so its answer may be the listing: that has no order worth
    // ranking by.
    if (params.sort !== "relevance" || looksLikeFallbackListing(first.products, sent)) return hits;
    // The place in GraphicAudio's own order lets catalog search put the hits
    // among the other stores' instead of after them.
    for (const [index, hit] of hits.entries()) hit.rankHint = start + index + 1;
    return hits;
  }

  /**
   * The full record of one product, from its page.
   *
   * @param productId - Magento's numeric id.
   * @returns The record, or `null` for an id that is not 1 to 20 digits, a
   *   missing page, or a page for another product (a redirect to a set).
   * @throws `rate_limited`; `unavailable` when the store fails.
   */
  async detail(productId: string): Promise<CatalogHit | null> {
    const id = trim(productId);
    if (!/^[0-9]{1,20}$/.test(id)) return null;
    const response = await fetch(this.productUrl(id));
    const limited = rateLimited(response);
    if (limited) throw limited;
    const html = await response.text();
    if (response.status === 404) return null;
    if (!response.ok) throw storeError(`catalog fetch failed (${response.status})`);
    const hit = parseProductDetail(html);
    if (hit?.productId !== id) return null;
    if (hit.priceCents !== undefined && hit.priceLabel !== undefined) {
      const stated = { cents: Number(hit.priceCents), label: hit.priceLabel };
      const price = onSale(stated, parseGaPriceHtml(html)?.regular);
      if (price !== undefined) setPrice(hit, price);
    }
    return hit;
  }

  /**
   * A product's related titles and, unless `relatedOnly`, the rest of its
   * series.
   *
   * @param productId - The product.
   * @param relatedOnly - Answer the product page's related titles alone
   *   (a seed that names only the product asks for that list).
   * @returns The products, first occurrence of each id.
   * @throws What {@link Catalog.page} throws.
   */
  async related(productId: string, relatedOnly = false): Promise<CatalogProduct[]> {
    const html = await this.page(this.productUrl(productId));
    const out = new Map<string, CatalogProduct>();
    for (const p of parseRelatedProducts(html)) if (!out.has(p.productId)) out.set(p.productId, p);
    const seriesUrl = relatedOnly ? undefined : seriesPageUrl(html, this.base);
    if (seriesUrl !== undefined) {
      const page = await this.page(seriesUrl);
      const series = seriesNameFromPage(page);
      const path = seriesPath(seriesUrl);
      for (const p of parseCatalogGrid(page)) {
        if (series !== undefined) {
          p.series = series;
          if (path !== undefined) p.seriesPath = path;
        }
        if (!out.has(p.productId)) out.set(p.productId, p);
      }
    }
    return [...out.values()];
  }

  /**
   * One page of a series by its page's path (the `storeSeriesId` this
   * store's hits carry), in the order the series page lists it.
   *
   * The store's series page answers its titles at once, so the page is a
   * slice of it.
   *
   * @param params - The series and page the host asked for.
   * @returns The page; `found` is false for a path that names no series
   *   page or a page the store says is gone.
   * @throws `rate_limited` when the store asks to slow down; `unavailable`
   *   when it fails, so the series stays due.
   */
  async listSeries(params: ListSeriesParams): Promise<EntityListing> {
    const missing: EntityListing = { found: false, profile: {}, hits: [] };
    const path = seriesPath(params.storeSeriesId);
    if (path === undefined) return missing;
    const url = `${this.base}/${path}`;
    const html = await this.pageOrGone(url);
    if (html === undefined) return missing;
    const name = seriesNameFromPage(html);
    const products = parseCatalogGrid(html).filter(
      (p) => trim(p.productId) !== "" && !isSeriesSet(p),
    );
    if (name === undefined && products.length === 0) return missing;
    for (const p of products) {
      if (name !== undefined) {
        p.series = name;
        p.seriesPath = path;
      }
    }
    const window = entityPageWindow(products.length, params.page, params.limit);
    const origin = `graphicaudio series (“${name ?? path}”)`;
    const listing: EntityListing = {
      found: true,
      profile: name === undefined ? { url } : { name, url },
      hits: products.slice(window.start, window.end).map((p) => gaCatalogHit(p, origin)),
      total: products.length,
    };
    if (window.nextPage !== undefined) listing.nextPage = window.nextPage;
    return listing;
  }

  /**
   * Discover candidates: a GraphicAudio seed's related and series titles,
   * then a search for the seed's series (or title) when the seed is
   * GraphicAudio's or names a series.
   *
   * @param seed - The title the candidates relate to.
   * @returns At most `seed.limit` candidates.
   * @throws `rate_limited` when the store asks to slow down; other
   *   failures leave that source out.
   */
  async expand(seed: ExpandCandidatesParams): Promise<CatalogHit[]> {
    const limit = seed.limit;
    if (limit <= 0) return [];
    const byId = new Map<string, CatalogHit>();
    const own = asciiLower(seed.source) === ID;
    // A seed naming only a product asks for its related list and nothing
    // else (the host's catalog fill stores the answer as that list).
    const bare =
      trim(seed.title) === "" &&
      (seed.authors === undefined || trim(seed.authors) === "") &&
      (seed.series === undefined || trim(seed.series) === "");
    if (own && seed.productId !== "") {
      try {
        for (const p of await this.related(seed.productId, bare)) {
          if (!byId.has(p.productId)) {
            byId.set(
              p.productId,
              gaCatalogHit(p, `graphicaudio related/series for “${seed.title}”`),
            );
          }
        }
      } catch (err) {
        if (isRateLimited(err)) throw err;
      }
    }
    const series = seed.series === undefined ? "" : trim(seed.series);
    // A bare seed (only a product id) asks for the related list alone, so
    // no search runs without a series or title to search for.
    const query = series !== "" ? series : own ? trim(seed.title) : "";
    if (query !== "" && byId.size < limit) {
      const found = await this.searchPage(query, 1);
      for (const p of found?.products ?? []) {
        if (!byId.has(p.productId)) {
          byId.set(p.productId, gaCatalogHit(p, `graphicaudio catalog search (“${query}”)`));
        }
      }
    }
    return [...byId.values()].slice(0, limit);
  }

  /**
   * A product page by its link (or its id), or nothing when it cannot be
   * fetched.
   *
   * @param url - The page's link, if known.
   * @param productId - The product.
   * @returns The HTML, or `undefined`.
   * @throws `rate_limited` when the store asks to slow down.
   */
  #productPage(url: string | undefined, productId: string): Promise<string | undefined> {
    return this.pageOrMiss(url ?? this.productUrl(productId));
  }

  /**
   * A title search's products, the query being the title and author.
   *
   * @param title - The title.
   * @param authors - The authors, if any.
   * @returns The products, or `undefined` when the search failed.
   * @throws `rate_limited` when the store asks to slow down.
   */
  async #titleSearch(
    title: string,
    authors: string | undefined,
  ): Promise<CatalogProduct[] | undefined> {
    const author = authors === undefined ? "" : trim(authors);
    return (await this.searchPage(author === "" ? title : `${title} ${author}`, 1))?.products;
  }

  /**
   * A purchase link: the product id asked for, else the best title match.
   * With `withPrice`, the product page's price.
   *
   * @param params - The title.
   * @returns The hint, or `null`; `incomplete` when a page the answer needed
   *   could not be read.
   * @throws `rate_limited` when the store asks to slow down.
   */
  async #hint(params: PurchaseHintParams): Promise<PurchaseHintAnswer> {
    const pid = params.productId === undefined ? "" : trim(params.productId);
    let hint: PurchaseHint | null = null;
    let incomplete = false;
    if (pid !== "") {
      hint = { productId: pid, url: this.productUrl(pid) };
      if (params.title !== undefined) hint.title = params.title;
    } else {
      const title = params.title === undefined ? "" : trim(params.title);
      if (title === "") return { hint: null, records: [] };
      const found = await this.#titleSearch(title, params.authors);
      if (found === undefined) incomplete = true;
      const best = titleMatches(title, found ?? [])[0];
      if (best !== undefined) {
        hint = {
          productId: best.productId,
          title: best.title,
          url: best.url ?? this.productUrl(best.productId),
        };
      }
    }
    if (hint !== null && params.withPrice) {
      const html = await this.#productPage(hint.url, hint.productId);
      if (html === undefined) incomplete = true;
      const price = html === undefined ? undefined : parseGaPriceHtml(html);
      if (price !== undefined) setPrice(hint, price);
    }
    return { hint, records: [], incomplete };
  }

  /**
   * One title match read from its product page as a priced record. When the
   * page cannot be read, the search row and its price stand in.
   *
   * @param p - The search product.
   * @param withPrice - Whether the hint carries the price.
   * @returns The record and its hint, and whether its page was read.
   * @throws `rate_limited` when the store asks to slow down.
   */
  async #priced(
    p: CatalogProduct,
    withPrice: boolean,
  ): Promise<{ priced: PricedRecord; read: boolean }> {
    const html = await this.#productPage(p.url, p.productId);
    const parsed = html === undefined ? undefined : parseProductDetail(html);
    const detail = parsed !== undefined && parsed.productId === p.productId ? parsed : undefined;
    let price: ShownPrice | undefined;
    const shown = html === undefined ? undefined : parseGaPriceHtml(html);
    if (detail?.priceCents !== undefined && detail.priceLabel !== undefined) {
      const stated = { cents: Number(detail.priceCents), label: detail.priceLabel };
      price = onSale(stated, shown?.regular);
    } else if (detail?.priceCents === undefined && html !== undefined) {
      price = shown;
    } else if (html === undefined) {
      price = p.price;
    }
    const record = detail ?? gaCatalogHit(p, "purchase search");
    const hint: PurchaseHint = {
      productId: p.productId,
      url: p.url ?? this.productUrl(p.productId),
    };
    if (record.title !== "") hint.title = record.title;
    if (withPrice && price !== undefined) setPrice(hint, price);
    return { priced: { record, hint }, read: html !== undefined };
  }

  /**
   * One title's purchase answer. A title lookup searches the title and
   * author and returns the best matches as priced records, their pages read
   * together; any other lookup answers with a hint alone.
   *
   * @param params - The title and how the host asks.
   * @returns The answer, `incomplete` when the store did not answer a
   *   request it needed.
   * @throws `rate_limited` when the store asks to slow down.
   */
  async purchaseAnswer(params: PurchaseHintParams): Promise<PurchaseHintAnswer> {
    const known = params.productId !== undefined && trim(params.productId) !== "";
    const title = params.title === undefined ? "" : trim(params.title);
    if (known || params.lookup !== "title" || title === "") return this.#hint(params);
    const found = await this.#titleSearch(title, params.authors);
    if (found === undefined) return { hint: null, records: [], incomplete: true };
    const read = await Promise.all(
      titleMatches(title, found).map((p) => this.#priced(p, params.withPrice)),
    );
    const records = read.map((r) => r.priced);
    return {
      hint: records[0]?.hint ?? null,
      records,
      incomplete: read.some((r) => !r.read),
    };
  }
}
