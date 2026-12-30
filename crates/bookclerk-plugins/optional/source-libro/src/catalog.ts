/**
 * Libro.fm catalog search, detail, related titles and purchase links.
 *
 * Every call goes to the Android app's signed-out catalog API
 * (`/api/vN/explore/…`, the same prefix as {@link LIBRARY_PATH}). Requests
 * carry an honest Bookclerk user agent and the app's `X-LibroFm-AppVer`
 * header, which is part of the app's API contract (the signed-in client
 * sends the same value) and without which `explore/audiobook_details`
 * answers `404`. No `Authorization`, device or OS headers are sent.
 * Libro.fm's load balancer refuses automated requests to its website pages,
 * so this module never fetches storefront HTML and never presents itself as
 * a browser.
 *
 * Search rows are lean (ISBN, title, authors, narrators, cover);
 * `explore/audiobook_details` adds description, genres, runtime, publisher,
 * series, abridgement, language, list price and related titles.
 */

import {
  PluginError,
  abridgementFromFlag,
  creditsFromNames,
  identifier,
  normalizeIdentifier,
  sampleUrl,
  seriesEntries,
  splitDisplayNames,
  type CatalogHit,
  type ExpandCandidatesParams,
  type GenreLabel,
  type PricedRecord,
  type PurchaseHint,
  type PurchaseHintAnswer,
  type PurchaseHintParams,
  type SearchCatalogParams,
} from "@bookclerk/plugin-sdk/workerd";

import { APP_VER, LIBRARY_PATH, rateLimited } from "./client.ts";
import {
  absoluteUrl,
  asObject,
  firstField,
  integerText,
  parseJson,
  rows,
  shapeError,
  text,
  trim,
  type JsonObject,
} from "./parse.ts";

/** This guest's version, named in its catalog user agent. */
export const PLUGIN_VERSION = "0.2.0";

/**
 * User agent for signed-out catalog calls: names Bookclerk and its site so
 * Libro.fm can identify (and contact) the client.
 */
export const CATALOG_USER_AGENT = `bookclerk/${PLUGIN_VERSION} (+https://bookclerk.app)`;

/** Public storefront origin, for the product links shown to people. */
const STOREFRONT_ORIGIN = "https://libro.fm";

/** Hits per search page when the host asks for `0`. */
export const DEFAULT_SEARCH_LIMIT = 20;

/** Search rows a title lookup reads in full and returns as records. */
const TITLE_HINT_ROWS = 5;

/** How many of a title lookup's rows' details are fetched at once. */
const DETAIL_CONCURRENCY = 3;

/**
 * How many related rows' details an expansion fetches at once: it reads up
 * to a couple of dozen rows inside the host's call timeout.
 */
const EXPAND_DETAIL_CONCURRENCY = 6;

/**
 * The app API prefix (`/api/vN/`) taken from {@link LIBRARY_PATH}, so the
 * APK probe's version bump moves catalog calls along with the library call.
 *
 * @returns The prefix.
 */
function apiPrefix(): string {
  return LIBRARY_PATH.endsWith("library") ? LIBRARY_PATH.slice(0, -"library".length) : "/api/v12/";
}

/**
 * Path of the app's catalog search (`GET …/explore/search?q=&page=`).
 *
 * @returns The path.
 */
export function exploreSearchPath(): string {
  return `${apiPrefix()}explore/search`;
}

/**
 * One signed-out catalog GET.
 *
 * @param base - API origin.
 * @param pathAndQuery - Path and query.
 * @returns The answer.
 */
function catalogGet(base: string, pathAndQuery: string): Promise<Response> {
  return fetch(`${base.replace(/\/+$/, "")}${pathAndQuery}`, {
    headers: {
      "user-agent": CATALOG_USER_AGENT,
      accept: "application/json",
      "x-librofm-appver": APP_VER,
    },
  });
}

/**
 * Runs `work` over `items` with at most `limit` running at once, keeping
 * the items' order in the results.
 *
 * @param items - The inputs.
 * @param limit - Most at once.
 * @param work - The work for one input.
 * @returns The results, in input order.
 */
async function ordered<T, R>(
  items: readonly T[],
  limit: number,
  work: (item: T) => Promise<R>,
): Promise<R[]> {
  const results = new Array<R>(items.length);
  let next = 0;
  const worker = async (): Promise<void> => {
    while (next < items.length) {
      const at = next++;
      results[at] = await work(items[at] as T);
    }
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker));
  return results;
}

/**
 * A hit's ISBN, as {@link identifier} normalized it.
 *
 * @param hit - The hit.
 * @returns The ISBN, or `undefined`.
 */
export function hitIsbn(hit: CatalogHit): string | undefined {
  return hit.identifiers.find((id) => id.scheme === "isbn")?.value;
}

/**
 * An ISBN in the form a hit carries (an ISBN-10 becomes its ISBN-13), so a
 * requested ISBN compares equal to the same book's row however either side
 * wrote it; anything else compares as given.
 *
 * @param isbn - The ISBN.
 * @returns The comparable form.
 */
function comparableIsbn(isbn: string): string {
  return normalizeIdentifier("isbn", isbn) ?? isbn;
}

/**
 * True for ISBN-10 (nine digits and a digit or `X`) or ISBN-13 digits.
 *
 * @param s - The candidate.
 * @returns Whether it is ISBN-shaped.
 */
function isIsbnDigits(s: string): boolean {
  return /^[0-9]{13}$/.test(s) || /^[0-9]{9}[0-9Xx]$/.test(s);
}

/**
 * An ISBN-10/13, or an ISBN-leading storefront slug (`9781…-ashes-of-man`).
 *
 * @param raw - The value.
 * @returns It, trimmed, or `undefined` when it is neither.
 */
export function isbnOrSlug(raw: string): string | undefined {
  const s = trim(raw);
  if (s === "") return undefined;
  const dash = s.indexOf("-");
  if (dash >= 0 && isIsbnDigits(s.slice(0, dash)) && s.length > dash + 1) return s;
  return isIsbnDigits(s.replaceAll("-", "")) ? s : undefined;
}

/**
 * Digits of an ISBN or ISBN-leading slug, hyphens removed.
 *
 * @param raw - The value.
 * @returns The ISBN (an `x` check upper-cased), or `undefined`.
 */
export function isbnDigits(raw: string): string | undefined {
  const s = trim(raw);
  const dash = s.indexOf("-");
  if (dash >= 0 && isIsbnDigits(s.slice(0, dash))) return s.slice(0, dash).toUpperCase();
  const compact = s.replaceAll("-", "");
  return isIsbnDigits(compact) ? compact.toUpperCase() : undefined;
}

/**
 * Names from a string (split like a display list), a `{name}` object, or a
 * list of either.
 *
 * @param value - The field.
 * @returns The names.
 */
function personNames(value: unknown): string[] {
  if (typeof value === "string") return splitDisplayNames(value);
  if (Array.isArray(value)) {
    return value.flatMap((item) => {
      const name = text(typeof item === "string" ? item : asObject(item)?.["name"]);
      return name === undefined ? [] : [name];
    });
  }
  const name = text(asObject(value)?.["name"]);
  return name === undefined ? [] : [name];
}

/**
 * The names of the first field that lists any.
 *
 * @param fields - The candidate fields, in order.
 * @returns Their names, or none.
 */
function firstPersonNames(fields: unknown[]): string[] {
  for (const field of fields) {
    const names = personNames(field);
    if (names.length > 0) return names;
  }
  return [];
}

/**
 * A display string from a string or a `{name}` object.
 *
 * @param value - The field.
 * @returns The trimmed text, or `undefined`.
 */
function namedString(value: unknown): string | undefined {
  return text(value) ?? text(asObject(value)?.["name"]);
}

/**
 * Libro.fm genres as one-piece genre labels (its genres are flat).
 *
 * @param value - A string, or a list of strings or `{name}` objects.
 * @returns A label per non-blank name.
 */
function genres(value: unknown): GenreLabel[] {
  const names = Array.isArray(value)
    ? value.map((item) => text(typeof item === "string" ? item : asObject(item)?.["name"]))
    : [text(value)];
  return names.flatMap((name) => (name === undefined ? [] : [{ path: [{ name }] }]));
}

/**
 * An abridgement flag from a boolean, a whole number (`0` is unabridged) or
 * a word.
 *
 * @param value - The field.
 * @returns The flag, or `undefined` when it says nothing.
 */
export function abridgedFlag(value: unknown): boolean | undefined {
  if (typeof value === "boolean") return value;
  if (typeof value === "number") return Number.isSafeInteger(value) ? value !== 0 : undefined;
  if (typeof value !== "string") return undefined;
  switch (trim(value).toLowerCase()) {
    case "true":
    case "1":
    case "yes":
    case "abridged":
      return true;
    case "false":
    case "0":
    case "no":
    case "unabridged":
      return false;
    default:
      return undefined;
  }
}

/**
 * A series position from a number or a non-blank string.
 *
 * @param value - The field.
 * @returns The position text, or `undefined`.
 */
function seriesPosition(value: unknown): string | undefined {
  if (typeof value === "number") return Number.isFinite(value) ? String(value) : undefined;
  return text(value);
}

/**
 * Whole minutes from an ISO-8601 duration such as `PT11H19M21S`.
 *
 * @param raw - The duration.
 * @returns The minutes, or `undefined` when malformed or zero.
 */
export function isoDurationMinutes(raw: string): number | undefined {
  const m = /^[Pp][Tt](?:(\d+)[Hh])?(?:(\d+)[Mm])?(?:(\d+)[Ss])?$/.exec(trim(raw));
  if (!m || trim(raw).length <= 2) return undefined;
  const [, h, min, s] = m;
  const total = Number(h ?? 0) * 3600 + Number(min ?? 0) * 60 + Number(s ?? 0);
  return Number.isSafeInteger(total) && total > 0 ? Math.floor(total / 60) : undefined;
}

/**
 * A positive whole number of seconds or minutes.
 *
 * @param value - The field.
 * @returns The number, or `undefined`.
 */
function positiveInt(value: unknown): number | undefined {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : undefined;
}

/**
 * Runtime in whole minutes: `length_minutes`, else `audiobook_info.duration`
 * seconds, else a top-level `duration` in seconds (over 1000) or ISO 8601.
 *
 * @param row - The row.
 * @returns The minutes, or `undefined`.
 */
function lengthMinutes(row: JsonObject): number | undefined {
  const minutes = positiveInt(row["length_minutes"]);
  if (minutes !== undefined) return minutes;
  const infoSecs = positiveInt(asObject(row["audiobook_info"])?.["duration"]);
  if (infoSecs !== undefined) return Math.floor(infoSecs / 60);
  const secs = positiveInt(row["duration"]);
  if (secs !== undefined && secs > 1000) return Math.floor(secs / 60);
  const iso = row["duration"];
  return typeof iso === "string" ? isoDurationMinutes(iso) : undefined;
}

/**
 * US cents for a list price the app API sends as a decimal string such as
 * `"33.59"` (or a JSON number).
 *
 * @param price - The field.
 * @returns The cents, or `undefined` for anything else (negative amounts,
 *   more than two decimals, values past a signed 64-bit integer).
 */
export function usdCents(price: unknown): bigint | undefined {
  let raw: string;
  if (typeof price === "string") raw = trim(price);
  else if (typeof price === "number" && Number.isFinite(price)) raw = String(price);
  else return undefined;
  const m = /^([0-9]+)(?:\.([0-9]{0,2}))?$/.exec(raw);
  if (!m) return undefined;
  const [, whole = "", frac = ""] = m;
  const cents = BigInt(whole) * 100n + BigInt(frac.padEnd(2, "0") || "0");
  return cents <= 0x7fff_ffff_ffff_ffffn ? cents : undefined;
}

/**
 * Integer cents as `$x.yy`; non-positive is `FREE`.
 *
 * @param cents - The amount.
 * @returns The label.
 */
function usdLabel(cents: bigint): string {
  if (cents <= 0n) return "FREE";
  return `$${cents / 100n}.${String(cents % 100n).padStart(2, "0")}`;
}

/**
 * One catalog API object as a catalog hit.
 *
 * @param value - The row.
 * @returns The hit, or `undefined` without a non-blank ISBN and title.
 */
export function libroHit(value: unknown): CatalogHit | undefined {
  const row = asObject(value);
  if (row === undefined) return undefined;
  const rawIsbn = row["isbn"];
  const isbnRaw = typeof rawIsbn === "string" ? rawIsbn : integerText(rawIsbn);
  const isbn = isbnRaw === undefined ? undefined : text(isbnRaw);
  const title = text(firstField(row, "title", "name"));
  if (isbn === undefined || title === undefined) return undefined;
  const info = asObject(row["audiobook_info"]);
  const seriesField = row["series"];
  const series = typeof seriesField === "string" ? seriesField : namedString(seriesField);
  const position = seriesPosition(row["series_num"]) ?? seriesPosition(row["series_number"]);
  const productId = text(row["slug"]) ?? isbn;
  const isbnId = identifier("isbn", isbn);
  let genreLabels = genres(row["genres"]);
  if (genreLabels.length === 0) genreLabels = genres(row["genre"]);
  const hit: CatalogHit = {
    productId,
    identifiers: isbnId === undefined ? [] : [isbnId],
    title,
    credits: [
      ...creditsFromNames(firstPersonNames([row["authors"], row["author"]]), "author"),
      ...creditsFromNames(
        firstPersonNames([row["narrators"], row["readBy"], info?.["narrators"]]),
        "narrator",
      ),
    ],
    seriesEntries: seriesEntries(series, position),
    url: text(row["url"]) ?? `${STOREFRONT_ORIGIN}/audiobooks/${productId}`,
    origin: "libro",
    genres: genreLabels,
    abridgement: abridgementFromFlag(abridgedFlag(row["abridged"])),
    workKind: "book",
    expressionKind: "narration",
    mediaKind: "audio",
    explicitness: "unknown",
  };
  const cover = text(firstField(row, "cover_url", "coverUrl", "image_url", "cover", "image"));
  if (cover !== undefined) hit.coverUrl = absoluteUrl(cover);
  const subtitle = text(row["subtitle"]);
  if (subtitle !== undefined) hit.subtitle = subtitle;
  const description = text(row["description"]);
  if (description !== undefined) hit.description = description;
  const publisher = namedString(row["publisher"]);
  if (publisher !== undefined) hit.publisher = publisher;
  const published = text(firstField(row, "publication_date", "datePublished", "published_at"));
  if (published !== undefined) hit.publishedAt = published;
  const languageField = firstField(row, "language", "inLanguage");
  const language = text(languageField === undefined ? info?.["audio_language"] : languageField);
  if (language !== undefined) hit.language = language;
  const minutes = lengthMinutes(row);
  if (minutes !== undefined) hit.lengthMinutes = BigInt(minutes);
  return hit;
}

/**
 * One catalog search answer as at most `limit` hits.
 *
 * Sans-IO, so the fuzz test drives the same code as the network path.
 *
 * @param body - The answer's text.
 * @param limit - Most hits.
 * @returns The hits, in order.
 * @throws `unavailable` when the answer is not the search envelope.
 */
export function parseSearchPage(body: string, limit: number): CatalogHit[] {
  const top = asObject(parseJson(body, "search"));
  if (top === undefined) throw shapeError("search is not an object");
  const collection = top["audiobook_collection"];
  if (collection === undefined || collection === null) return [];
  const object = asObject(collection);
  if (object === undefined) throw shapeError("audiobook_collection is not an object");
  const hits: CatalogHit[] = [];
  for (const row of rows(object, "audiobooks")) {
    if (hits.length >= limit) break;
    const hit = libroHit(row);
    if (hit !== undefined) hits.push(hit);
  }
  return hits;
}

/** One title from `explore/audiobook_details`. */
export interface LibroDetails {
  /** The title, with its list price and sample, when the answer had one. */
  audiobook?: CatalogHit;
  /** Related titles the app shows under it (lean rows, like search). */
  related: CatalogHit[];
  /** Whether Libro.fm sells the title (`true` when the answer does not say). */
  forSale: boolean;
}

/**
 * One `explore/audiobook_details` answer.
 *
 * Sans-IO, so the fuzz test drives the same code as the network path. The
 * list price (`purchase_info.price`) and the audio sample (`sample_url`)
 * are copied onto the audiobook.
 *
 * @param body - The answer's text.
 * @returns The details.
 * @throws `unavailable` when the answer is not the details envelope.
 */
export function parseDetails(body: string): LibroDetails {
  const top = asObject(parseJson(body, "details"));
  if (top === undefined) throw shapeError("details is not an object");
  const dataField = top["data"];
  if (dataField === undefined || dataField === null) return { related: [], forSale: true };
  const data = asObject(dataField);
  if (data === undefined) throw shapeError("data is not an object");
  const relatedRows = rows(data, "related_audiobooks");
  const purchase = asObject(data["purchase_info"]);
  const forSale = purchase?.["for_sale"];
  const details: LibroDetails = {
    related: relatedRows.flatMap((row) => libroHit(row) ?? []),
    forSale: typeof forSale === "boolean" ? forSale : true,
  };
  const audiobook = libroHit(data["audiobook"]);
  if (audiobook !== undefined) {
    audiobook.origin = "libro details";
    const cents = usdCents(purchase?.["price"]);
    if (cents !== undefined && cents > 0n) {
      audiobook.priceCents = cents;
      audiobook.currency = "USD";
      audiobook.priceLabel = usdLabel(cents);
    }
    // How many credits a title takes is stated only to a signed-in member,
    // so only whether it takes them is said here.
    const restricted = purchase?.["credit_restricted"];
    if (typeof restricted === "boolean") {
      audiobook.creditSale = restricted ? "refused" : "accepted";
    }
    const sampleField = data["sample_url"];
    const sample = typeof sampleField === "string" ? sampleUrl(sampleField) : undefined;
    if (sample !== undefined) audiobook.sampleUrl = sample;
    details.audiobook = audiobook;
  }
  return details;
}

/**
 * Reads a catalog answer's body, or the error its status means.
 *
 * @param response - The answer.
 * @param what - What was asked, for errors.
 * @returns The body text.
 * @throws `rate_limited` for a 429; `unavailable` for another failure.
 */
async function catalogBody(response: Response, what: string): Promise<string> {
  const limited = rateLimited(response);
  if (limited) throw limited;
  if (!response.ok) throw new PluginError("unavailable", `libro ${what} HTTP ${response.status}`);
  return response.text();
}

/**
 * One page of the app's catalog search.
 *
 * @param base - API origin.
 * @param query - The query.
 * @param limit - Most hits.
 * @param page - Page number, from 1.
 * @returns The hits.
 * @throws What {@link catalogBody} and {@link parseSearchPage} throw.
 */
async function searchHits(
  base: string,
  query: string,
  limit: number,
  page: number,
): Promise<CatalogHit[]> {
  if (limit <= 0) return [];
  const q = new URLSearchParams({ page: String(Math.max(1, page)), q: query });
  const response = await catalogGet(base, `${exploreSearchPath()}?${q}`);
  return parseSearchPage(await catalogBody(response, "catalog search"), limit);
}

/**
 * A title's details, `undefined` on a `404`.
 *
 * @param base - API origin.
 * @param isbn - The title.
 * @returns The details.
 * @throws What {@link catalogBody} and {@link parseDetails} throw.
 */
async function details(base: string, isbn: string): Promise<LibroDetails | undefined> {
  const path = `${apiPrefix()}explore/audiobook_details/${encodeURIComponent(isbn)}`;
  const response = await catalogGet(base, path);
  if (response.status === 404) return undefined;
  return parseDetails(await catalogBody(response, "audiobook details"));
}

/**
 * {@link details} with failures treated as a miss, except the store's
 * "slow down", which reaches the host.
 *
 * @param base - API origin.
 * @param isbn - The title.
 * @returns The details, or `undefined`.
 * @throws `rate_limited` when Libro.fm asks to slow down.
 */
async function detailsOrMiss(base: string, isbn: string): Promise<LibroDetails | undefined> {
  try {
    return await details(base, isbn);
  } catch (err) {
    if (err instanceof PluginError && err.code === "rate_limited") throw err;
    return undefined;
  }
}

/**
 * The catalog search row with exactly `isbn`.
 *
 * @param base - API origin.
 * @param isbn - The ISBN.
 * @returns The row, or `undefined`.
 * @throws What {@link searchHits} throws.
 */
async function isbnHit(base: string, isbn: string): Promise<CatalogHit | undefined> {
  const want = comparableIsbn(isbn);
  const hit = (await searchHits(base, isbn, 24, 1)).find((h) => {
    const got = hitIsbn(h);
    return got !== undefined && comparableIsbn(got) === want;
  });
  if (hit !== undefined) hit.origin = "libro catalog";
  return hit;
}

/**
 * Gives each hit of a relevance search its place in Libro.fm's own order, so
 * catalog search can put them among the other stores' instead of after
 * them. Libro.fm has no other order to ask for: for any other sort the hits
 * stay unranked.
 *
 * @param params - The host's search.
 * @param limit - Hits per page.
 * @param hits - The page's hits, in the store's order.
 * @returns The same hits.
 */
function ranked(params: SearchCatalogParams, limit: number, hits: CatalogHit[]): CatalogHit[] {
  if (params.sort !== "relevance") return hits;
  const before = (Math.max(1, params.page) - 1) * limit;
  for (const [index, hit] of hits.entries()) hit.rankHint = before + index + 1;
  return hits;
}

/**
 * Catalog search, keyed by ISBN (or the store's slug).
 *
 * @param base - API origin.
 * @param params - Query, page and limit.
 * @returns The hits.
 * @throws What {@link searchHits} throws.
 */
export async function searchCatalog(
  base: string,
  params: SearchCatalogParams,
): Promise<CatalogHit[]> {
  const q = trim(params.query);
  if (q === "") return [];
  const limit = params.limit === 0 ? DEFAULT_SEARCH_LIMIT : params.limit;
  const hits = await searchHits(base, q, limit, params.page);
  for (const hit of hits) hit.origin = "search";
  return ranked(params, limit, hits);
}

/**
 * The catalog record for one ISBN (or ISBN-leading slug): the details,
 * else the search row with exactly that ISBN, so a fuzzy hit never stands
 * in for the requested book.
 *
 * @param base - API origin.
 * @param productId - ISBN or slug; anything else finds nothing.
 * @returns The record, or `null`.
 * @throws What the fallback search throws, and `rate_limited`.
 */
export async function catalogDetail(base: string, productId: string): Promise<CatalogHit | null> {
  const slug = isbnOrSlug(productId);
  const isbn = slug === undefined ? undefined : isbnDigits(slug);
  if (isbn === undefined) return null;
  const found = await detailsOrMiss(base, isbn);
  if (found?.audiobook !== undefined) return found.audiobook;
  return (await isbnHit(base, isbn)) ?? null;
}

/**
 * A row read in full from its details, so it carries its language, price
 * and the rest of its record. A row its details call unsold (or that is the
 * ISBN already found unsold) is dropped; one with no ISBN, or whose details
 * miss, stays as the list showed it.
 *
 * @param base - API origin.
 * @param hit - The lean row.
 * @param notForSale - An ISBN known to be unsold, comparable form.
 * @returns The full row, or `undefined` when it is not for sale.
 * @throws `rate_limited` when Libro.fm asks to slow down.
 */
async function forSaleRow(
  base: string,
  hit: CatalogHit,
  notForSale?: string,
): Promise<CatalogHit | undefined> {
  const isbn = hitIsbn(hit);
  if (isbn === undefined) return hit;
  if (notForSale !== undefined && comparableIsbn(isbn) === notForSale) return undefined;
  const found = await detailsOrMiss(base, isbn);
  if (found === undefined) return hit;
  if (!found.forSale) return undefined;
  return found.audiobook ?? hit;
}

/**
 * Lean rows read in full, in order, each given `origin`.
 *
 * @param base - API origin.
 * @param hits - The rows, already cut to the count wanted.
 * @param origin - Why the rows were found.
 * @returns The rows still for sale.
 * @throws `rate_limited` when Libro.fm asks to slow down.
 */
async function readInFull(base: string, hits: CatalogHit[], origin: string): Promise<CatalogHit[]> {
  const full = await ordered(hits, EXPAND_DETAIL_CONCURRENCY, (hit) => forSaleRow(base, hit));
  return full.flatMap((hit) => {
    if (hit === undefined) return [];
    hit.origin = origin;
    return [hit];
  });
}

/**
 * The first author of a display list.
 *
 * @param authors - The list, if any.
 * @returns The first non-blank name before `,`, `;` or `&`.
 */
function primaryAuthor(authors: string | undefined): string | undefined {
  return authors
    ?.split(/[,;&]/)
    .map(trim)
    .find((name) => name !== "");
}

/**
 * Related candidates for Discover: a Libro.fm seed's related titles, else
 * more by its first author; a seed from another store gets a title and
 * author search. The seed itself is never returned, and every row is read
 * in full (the lists leave out language and price).
 *
 * @param base - API origin.
 * @param seed - The title the candidates relate to.
 * @returns The candidates.
 * @throws What the fallback search throws, and `rate_limited`.
 */
export async function expandCandidates(
  base: string,
  seed: ExpandCandidatesParams,
): Promise<CatalogHit[]> {
  const limit = seed.limit;
  if (limit <= 0) return [];
  const seedIsbn =
    (seed.isbn === undefined ? undefined : isbnDigits(seed.isbn)) ?? isbnDigits(seed.productId);
  const fromLibro = seed.source.toLowerCase() === "libro";
  if (fromLibro && seedIsbn !== undefined) {
    const found = await detailsOrMiss(base, seedIsbn);
    if (found !== undefined) {
      const related = found.related.filter((h) => hitIsbn(h) !== seedIsbn).slice(0, limit);
      if (related.length > 0) {
        return readInFull(base, related, `libro related to “${seed.title}”`);
      }
    }
  }
  const author = primaryAuthor(seed.authors);
  let query: string;
  let origin: string;
  if (author !== undefined && fromLibro) {
    query = author;
    origin = `libro more by ${author}`;
  } else if (author !== undefined) {
    query = `${trim(seed.title)} ${author}`;
    origin = `libro catalog search (“${seed.title}”)`;
  } else if (fromLibro) {
    return [];
  } else {
    query = trim(seed.title);
    origin = `libro catalog search (“${seed.title}”)`;
  }
  if (trim(query) === "") return [];
  // One extra row so dropping the seed still leaves `limit` candidates.
  const hits = (await searchHits(base, query, limit + 1, 1))
    .filter((h) => seedIsbn === undefined || hitIsbn(h) !== seedIsbn)
    .slice(0, limit);
  return readInFull(base, hits, origin);
}

/**
 * The purchase hint a hit stands for: its store page, its title (or the
 * one asked for), and its price when asked for and known.
 *
 * @param hit - The hit.
 * @param title - The title asked for, if any.
 * @param withPrice - Whether to carry the price.
 * @returns The hint.
 */
function hintFromHit(hit: CatalogHit, title: string | undefined, withPrice: boolean): PurchaseHint {
  const hint: PurchaseHint = {
    productId: hit.productId,
    url: hit.url ?? `${STOREFRONT_ORIGIN}/audiobooks/${hit.productId}`,
  };
  const shown = title ?? (hit.title === "" ? undefined : hit.title);
  if (shown !== undefined) hint.title = shown;
  if (withPrice && hit.priceCents !== undefined) {
    hint.priceCents = hit.priceCents;
    hint.listPriceCents = hit.priceCents;
    if (hit.priceLabel !== undefined) {
      hint.priceLabel = hit.priceLabel;
      hint.listPriceLabel = hit.priceLabel;
    }
    if (hit.currency !== undefined) hint.currency = hit.currency;
  }
  if (withPrice && hit.creditSale !== undefined) hint.creditSale = hit.creditSale;
  return hint;
}

/** An answer that found nothing. */
const NO_ANSWER: PurchaseHintAnswer = { hint: null, records: [] };

/** The answer when Libro.fm did not answer the search, so the host asks again. */
const UNANSWERED: PurchaseHintAnswer = { hint: null, records: [], incomplete: true };

/**
 * A Libro.fm product link for a title, with every for-sale listing a title
 * search found.
 *
 * 1. An ISBN (the query's, else an ISBN-shaped product id) is looked up
 *    exactly. An ISBN lookup (`lookup: "isbn"`) stops there: a miss answers
 *    nothing rather than another edition.
 * 2. Otherwise the title and author are searched, the first five rows read
 *    in full, and every row for sale returned as a priced record; the
 *    first is the store's pick.
 *
 * An edition the details call unsold is never offered.
 *
 * @param base - API origin.
 * @param params - The title and how the host asks.
 * @returns The answer.
 * @throws `rate_limited` when Libro.fm asks to slow down; any other failed
 *   lookup is answered as `incomplete`, so the host asks again.
 */
export async function purchaseAnswer(
  base: string,
  params: PurchaseHintParams,
): Promise<PurchaseHintAnswer> {
  const title = params.title === undefined ? undefined : text(params.title);
  const author = params.authors === undefined ? undefined : text(params.authors);
  // An ASIN leaked into the product id is never taken for an ISBN.
  const slug =
    (params.isbn === undefined ? undefined : isbnOrSlug(params.isbn)) ??
    (params.productId === undefined ? undefined : isbnOrSlug(params.productId));
  const isbn = slug === undefined ? undefined : isbnDigits(slug);
  let notForSale: string | undefined;
  let unanswered = false;
  if (isbn !== undefined) {
    const found = await detailsOrMiss(base, isbn);
    if (found !== undefined) {
      if (found.forSale && found.audiobook !== undefined) {
        return { hint: hintFromHit(found.audiobook, title, params.withPrice), records: [] };
      }
      if (!found.forSale) notForSale = comparableIsbn(isbn);
    } else {
      const hit = await isbnHit(base, isbn).catch((err: unknown) => {
        if (err instanceof PluginError && err.code === "rate_limited") throw err;
        unanswered = true;
        return undefined;
      });
      if (hit !== undefined) return { hint: hintFromHit(hit, title, false), records: [] };
    }
    if (params.lookup === "isbn") return unanswered ? UNANSWERED : NO_ANSWER;
  }
  if (title === undefined) return NO_ANSWER;
  const query = author === undefined ? title : `${title} ${author}`;
  let hits: CatalogHit[];
  try {
    hits = await searchHits(base, query, TITLE_HINT_ROWS, 1);
  } catch (err) {
    if (err instanceof PluginError && err.code === "rate_limited") throw err;
    return UNANSWERED;
  }
  const full = await ordered(hits, DETAIL_CONCURRENCY, (hit) => forSaleRow(base, hit, notForSale));
  const records: PricedRecord[] = full.flatMap((record) =>
    record === undefined
      ? []
      : [{ record, hint: hintFromHit(record, undefined, params.withPrice) }],
  );
  return { hint: records[0]?.hint ?? null, records };
}
