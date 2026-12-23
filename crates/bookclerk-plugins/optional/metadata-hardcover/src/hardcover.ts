/**
 * Hardcover request building and response mapping, without I/O.
 *
 * Hardcover (<https://hardcover.app>) serves its catalog through one GraphQL
 * endpoint. Every function here is pure: the guest entrypoint and the unit
 * tests drive the same code, and the only network call lives in
 * `client.ts`. Responses are untrusted JSON, so each field is checked for its
 * type before it is copied into a `MetadataRecord`, and every list is capped.
 *
 * Hardcover rate-limits each token and counts the fields a query selects, so
 * one provider call makes exactly one request and selects only the fields
 * the record needs. The queries use only columns and relations Hardcover's
 * own TypeScript SDK (`@hardcover/sdk`) selects or filters on.
 */

import type {
  Credit,
  CreditRole,
  ExpressionKind,
  GenreLabel,
  Identifier,
  MediaKind,
  MetadataEditionGroup,
  MetadataEditionsParams,
  MetadataLookupParams,
  MetadataRecord,
  MetadataSearchParams,
  SeriesEntry,
} from "@bookclerk/plugin-sdk/workerd";

/** GraphQL endpoint every request goes to; `plugin.toml` grants only this host. */
export const GRAPHQL_URL = "https://api.hardcover.app/v1/graphql";

/** Origin of the book pages a record links to. */
export const SITE_ORIGIN = "https://hardcover.app";

/** Records a call returns when the caller sets no `limit`. */
export const DEFAULT_LIMIT = 5;

/** Most records one call returns, whatever `limit` asks for. */
export const MAX_LIMIT = 20;

/** Most genre tags copied into a record's `genres`. */
export const MAX_GENRES = 24;

/** Most credits copied into a record. */
export const MAX_CREDITS = 16;

/** Most series entries copied into a record. */
export const MAX_SERIES = 4;

/** Longest text kept from any one response field, in UTF-16 code units. */
export const MAX_TEXT = 4096;

/** Longest description kept, in UTF-16 code units. */
export const MAX_DESCRIPTION = 16_384;

/** Most identifiers of one scheme a lookup sends. */
export const MAX_LOOKUP_IDS = 10;

/** Most identifiers one `editions` call places; the ABI's `maxMetadataEditionIds`. */
export const MAX_EDITION_IDS = 50;

/** Most identifiers in one group list; the ABI's `maxMetadataGroupIdentifiers`. */
export const MAX_GROUP_IDENTIFIERS = 512;

/** Most editions in one group; the ABI's `maxMetadataGroupEditions`. */
export const MAX_GROUP_EDITIONS = 64;

/** Most sibling editions read per book in an `editions` call. */
export const MAX_SIBLINGS = 200;

/** Longest `Retry-After` honoured, in milliseconds (the ABI's cap, five minutes). */
export const MAX_RETRY_AFTER_MS = 300_000;

/** Hardcover's `reading_format_id` for a printed edition. */
export const FORMAT_PHYSICAL = 1;

/** Hardcover's `reading_format_id` for an audiobook edition. */
export const FORMAT_AUDIOBOOK = 2;

/** Hardcover's `reading_format_id` for an ebook edition. */
export const FORMAT_EBOOK = 4;

/** A failure the entrypoint turns into a `PluginError` with the same code. */
export class ProviderFailure extends Error {
  /** `PluginErrorCode` wire string. */
  readonly code: "invalid_params" | "unauthorized" | "unavailable" | "rate_limited";

  /** How long Hardcover asked to be left alone, for `rate_limited`. */
  readonly retryAfterMs: number | undefined;

  /**
   * Creates a failure.
   *
   * @param code - `PluginErrorCode` wire string the host receives.
   * @param message - Operator-facing explanation; never holds the API key.
   * @param retryAfterMs - For `rate_limited`, the wait Hardcover asked for.
   */
  constructor(
    code: "invalid_params" | "unauthorized" | "unavailable" | "rate_limited",
    message: string,
    retryAfterMs?: number,
  ) {
    super(message);
    this.name = "ProviderFailure";
    this.code = code;
    this.retryAfterMs = retryAfterMs;
  }
}

/**
 * Reads a `Retry-After` header: delay seconds or an HTTP date.
 *
 * @param value - The header value, when sent.
 * @param now - Current time in milliseconds since the epoch.
 * @returns The wait in milliseconds, capped at {@link MAX_RETRY_AFTER_MS},
 *   or `undefined` when the header is absent or unreadable.
 */
export function retryAfterMs(value: string | null, now: number): number | undefined {
  if (value === null) return undefined;
  const trimmed = value.trim();
  let wait: number;
  if (/^\d{1,10}$/.test(trimmed)) {
    wait = Number(trimmed) * 1000;
  } else {
    const at = Date.parse(trimmed);
    if (!Number.isFinite(at)) return undefined;
    wait = Math.max(0, at - now);
  }
  return Math.min(wait, MAX_RETRY_AFTER_MS);
}

/** What a lookup without a linked Hardcover account says. */
export const NOT_LINKED =
  "Hardcover needs a linked account: sign in to Hardcover from Accounts, then choose it in the plugin's Lookup account setting";

/**
 * Turns a linked account's access token into an `Authorization` header.
 *
 * @param token - The access token the host handed over, when any.
 * @returns The header value.
 * @throws {ProviderFailure} `unauthorized` when no usable token was handed.
 */
export function authorization(token: string | undefined): string {
  if (token === undefined || !/^[!-~]{8,4096}$/.test(token)) {
    throw new ProviderFailure("unauthorized", NOT_LINKED);
  }
  return `Bearer ${token}`;
}

/**
 * Builds the `User-Agent` Hardcover asks scripts to send.
 *
 * @param version - Plugin version from `plugin.toml`.
 * @returns The header value.
 */
export function userAgent(version: string): string {
  return `Bookclerk-Hardcover/${version} (https://bookclerk.app)`;
}

/**
 * Clamps a caller's `limit` to `1..=MAX_LIMIT`.
 *
 * @param limit - Requested record count; absent or 0 means the default.
 * @returns The record count to ask for.
 */
export function clampLimit(limit: number | undefined): number {
  if (limit === undefined || !Number.isFinite(limit) || limit <= 0) {
    return DEFAULT_LIMIT;
  }
  return Math.min(Math.floor(limit), MAX_LIMIT);
}

/**
 * Normalises an ISBN-10 or ISBN-13 to its bare digits (and a final `X`).
 *
 * @param raw - ISBN as the caller printed it.
 * @returns The bare ISBN, or `undefined` when it is not 10 or 13 characters
 *   of the right shape.
 */
export function normalizeIsbn(raw: string): string | undefined {
  const bare = raw.replace(/[\s‐-―-]/g, "").toUpperCase();
  if (/^\d{9}[\dX]$/.test(bare) || /^\d{13}$/.test(bare)) {
    return bare;
  }
  return undefined;
}

/**
 * Whether a bare ISBN-10 has the right check digit.
 *
 * @param bare - Ten characters, nine digits and a digit or `X`.
 * @returns `true` when the check digit matches.
 */
export function validIsbn10(bare: string): boolean {
  let sum = 0;
  for (let i = 0; i < 10; i++) {
    const c = bare[i];
    sum += (c === "X" ? 10 : Number(c)) * (10 - i);
  }
  return sum % 11 === 0;
}

/**
 * The ISBN-13 an edition column names: an ISBN-13 as is, a valid ISBN-10
 * converted.
 *
 * @param value - Untrusted `isbn_13` or `isbn_10` value.
 * @returns The ISBN-13, or `undefined` when the value is not an ISBN (an
 *   ISBN-10 with a wrong check digit converts to no real ISBN-13).
 */
export function columnIsbn13(value: unknown): string | undefined {
  const s = text(value, 32);
  const bare = s === undefined ? undefined : normalizeIsbn(s);
  if (bare === undefined || (bare.length === 10 && !validIsbn10(bare))) return undefined;
  return isbn13(bare);
}

/**
 * The ISBN-13 of a bare ISBN: an ISBN-13 as is, an ISBN-10 converted.
 *
 * @param bare - A value `normalizeIsbn` returned.
 * @returns The ISBN-13.
 */
export function isbn13(bare: string): string {
  if (bare.length === 13) return bare;
  const body = `978${bare.slice(0, 9)}`;
  let sum = 0;
  for (let i = 0; i < 12; i++) sum += Number(body[i]) * (i % 2 === 0 ? 1 : 3);
  return `${body}${(10 - (sum % 10)) % 10}`;
}

/**
 * Normalises an ASIN: ten letters or digits, upper-cased.
 *
 * @param raw - ASIN as the caller printed it.
 * @returns The ASIN, or `undefined` when it is not one.
 */
export function normalizeAsin(raw: string): string | undefined {
  const trimmed = raw.trim();
  // Checked before upper-casing: `toUpperCase` maps some non-ASCII letters
  // onto ASCII ones.
  return /^[A-Za-z0-9]{10}$/.test(trimmed) ? trimmed.toUpperCase() : undefined;
}

/** One GraphQL request: the document and its variables. */
export interface GraphqlRequest {
  /** The query document. */
  query: string;
  /** Its variables. */
  variables: Record<string, unknown>;
}

/** Edition columns every edition record reads. */
const EDITION_FIELDS = `id title subtitle isbn_10 isbn_13 asin audio_seconds release_date
  reading_format_id edition_format cached_image cached_contributors language { code2 } publisher { name }`;

/** Book columns a lookup reads for the edition's work. */
const BOOK_FIELDS = `id slug title subtitle description release_year rating ratings_count
  cached_image cached_contributors cached_tags
  book_series(where: { series: { canonical_id: { _is_null: true } } }, limit: ${MAX_SERIES}) {
    position details series { id name }
  }`;

/** What one `lookup` asks Hardcover for. */
export interface LookupRequest {
  /** The GraphQL request; `undefined` when no identifier is one Hardcover serves. */
  graphql: GraphqlRequest | undefined;
  /** Records to return at most. */
  limit: number;
  /** Marketplace of each asked ASIN, echoed on the records that carry it. */
  asinMarketplaces: ReadonlyMap<string, string>;
}

/**
 * Plans the single request a `lookup` makes: editions whose ASIN or ISBN is
 * among the asked identifiers, each with its book.
 *
 * Open Library ids are ignored, as the ABI asks of schemes a provider does
 * not serve.
 *
 * @param params - Lookup params from the host.
 * @returns The plan.
 * @throws {ProviderFailure} `invalid_params` when the identifier list is empty.
 */
export function planLookup(params: MetadataLookupParams): LookupRequest {
  if (params.identifiers.length === 0) {
    throw new ProviderFailure("invalid_params", "lookup needs at least one identifier");
  }
  const limit = clampLimit(params.limit);
  const isbns = new Set<string>();
  const asins = new Set<string>();
  const asinMarketplaces = new Map<string, string>();
  for (const id of params.identifiers) {
    if (id.scheme === "isbn" && isbns.size < MAX_LOOKUP_IDS) {
      const bare = normalizeIsbn(id.value);
      if (bare !== undefined) {
        // Both forms, so an edition stored with only one of them matches.
        isbns.add(bare);
        isbns.add(isbn13(bare));
      }
    } else if (id.scheme === "asin" && asins.size < MAX_LOOKUP_IDS) {
      const asin = normalizeAsin(id.value);
      if (asin !== undefined) {
        asins.add(asin);
        const market = id.marketplace?.trim();
        if (market && !asinMarketplaces.has(asin)) asinMarketplaces.set(asin, market);
      }
    }
  }
  if (isbns.size === 0 && asins.size === 0) {
    return { graphql: undefined, limit, asinMarketplaces };
  }
  const fields: string[] = [];
  const declared: string[] = ["$limit: Int!"];
  const variables: Record<string, unknown> = { limit };
  if (asins.size > 0) {
    declared.push("$asins: [String!]!");
    variables["asins"] = [...asins];
    fields.push(`byAsin: editions(where: { asin: { _in: $asins } },
      order_by: { users_count: desc }, limit: $limit) { ...Edition }`);
  }
  if (isbns.size > 0) {
    declared.push("$isbns: [String!]!");
    variables["isbns"] = [...isbns];
    fields.push(`byIsbn: editions(where: { _or: [{ isbn_13: { _in: $isbns } }, { isbn_10: { _in: $isbns } }] },
      order_by: { users_count: desc }, limit: $limit) { ...Edition }`);
  }
  const query = `query BookclerkLookup(${declared.join(", ")}) {
  ${fields.join("\n  ")}
}
fragment Edition on editions { ${EDITION_FIELDS} book { ${BOOK_FIELDS} } }`;
  return { graphql: { query, variables }, limit, asinMarketplaces };
}

/** What one `search` asks Hardcover for. */
export interface SearchRequest {
  /** The GraphQL request. */
  graphql: GraphqlRequest;
  /** Records to return at most. */
  limit: number;
  /** Lower-cased title the hits must overlap. */
  titleFilter: string;
}

/**
 * Plans the single request a `search` makes: Hardcover's book search for the
 * title and, when known, the author.
 *
 * Hardcover ranks the hits; only hits whose title overlaps the asked title
 * are kept, so a loose author match cannot stand in for the book.
 *
 * @param params - Search params from the host.
 * @returns The request.
 * @throws {ProviderFailure} `invalid_params` when the title is blank.
 */
export function planSearch(params: MetadataSearchParams): SearchRequest {
  const title = params.title.trim().slice(0, 512);
  if (title === "") {
    throw new ProviderFailure("invalid_params", "search needs a title");
  }
  const author = params.author?.trim().slice(0, 256);
  const limit = clampLimit(params.limit);
  // A few spare hits, since the title filter drops some.
  const perPage = Math.min(limit * 2, 25);
  const query = `query BookclerkSearch($query: String!, $perPage: Int!) {
  search(query: $query, query_type: "book", per_page: $perPage, page: 1) { results }
}`;
  return {
    graphql: { query, variables: { query: author ? `${title} ${author}` : title, perPage } },
    limit,
    titleFilter: title.toLowerCase(),
  };
}

/** What one `editions` call asks Hardcover for. */
export interface EditionsPlan {
  /** The GraphQL request; `undefined` when no identifier is one Hardcover serves. */
  graphql: GraphqlRequest | undefined;
  /** Each asked ISBN-13 or ASIN, with the host identifiers that name it. */
  asked: ReadonlyMap<string, Identifier[]>;
  /** Carriers the host wants listed; empty means every carrier. */
  mediaKinds: readonly MediaKind[];
}

/**
 * Plans the single request an `editions` call makes: the editions the asked
 * ISBNs and ASINs name, each with its book's other editions.
 *
 * @param params - The identifiers to place and the wanted carriers.
 * @returns The plan.
 * @throws {ProviderFailure} `invalid_params` when there are no identifiers
 *   or more than {@link MAX_EDITION_IDS}.
 */
export function planEditions(params: MetadataEditionsParams): EditionsPlan {
  if (params.identifiers.length === 0 || params.identifiers.length > MAX_EDITION_IDS) {
    throw new ProviderFailure(
      "invalid_params",
      `editions needs 1 to ${MAX_EDITION_IDS} identifiers`,
    );
  }
  const asked = new Map<string, Identifier[]>();
  const isbns = new Set<string>();
  const asins = new Set<string>();
  for (const id of params.identifiers) {
    let key: string | undefined;
    if (id.scheme === "isbn") {
      const bare = normalizeIsbn(id.value);
      if (bare !== undefined) {
        key = isbn13(bare);
        isbns.add(bare);
        isbns.add(key);
      }
    } else if (id.scheme === "asin") {
      key = normalizeAsin(id.value);
      if (key !== undefined) asins.add(key);
    }
    if (key === undefined) continue;
    const list = asked.get(key) ?? [];
    list.push(id);
    asked.set(key, list);
  }
  if (asked.size === 0) return { graphql: undefined, asked, mediaKinds: params.mediaKinds };
  const query = `query BookclerkEditions($isbns: [String!]!, $asins: [String!]!) {
  editions(where: { _or: [{ isbn_13: { _in: $isbns } }, { isbn_10: { _in: $isbns } }, { asin: { _in: $asins } }] },
    limit: ${MAX_EDITION_IDS * 2}) {
    isbn_10 isbn_13 asin
    book {
      id
      editions(order_by: { users_count: desc }, limit: ${MAX_SIBLINGS}) {
        id title isbn_10 isbn_13 asin audio_seconds release_date reading_format_id edition_format
        language { code2 }
      }
    }
  }
}`;
  return {
    graphql: { query, variables: { isbns: [...isbns], asins: [...asins] } },
    asked,
    mediaKinds: params.mediaKinds,
  };
}

/** A UTF-16 surrogate with no partner. */
const LONE_SURROGATE = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g;

/** Encodes text as UTF-8, to measure it against the ABI's byte limits. */
const UTF8 = new TextEncoder();

/**
 * Returns `value` when it is a non-blank string, trimmed, well-formed and
 * capped.
 *
 * A lone surrogate becomes U+FFFD, and the cap counts UTF-8 bytes, as the
 * ABI's limits do, and never splits a character, so the text always
 * encodes to UTF-8 unchanged and within `max` bytes.
 *
 * @param value - Untrusted JSON value.
 * @param max - Most UTF-8 bytes kept.
 * @returns The text, or `undefined`.
 */
export function text(value: unknown, max: number = MAX_TEXT): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.replace(LONE_SURROGATE, "\uFFFD").trim();
  if (trimmed === "") return undefined;
  // A UTF-16 code unit is at most three UTF-8 bytes, so short text fits.
  if (trimmed.length * 3 <= max) return trimmed;
  const bytes = UTF8.encode(trimmed);
  if (bytes.byteLength <= max) return trimmed;
  // Step back from the cap to the start of a character (not 10xxxxxx).
  let end = max;
  while (end > 0 && ((bytes[end] ?? 0) & 0xc0) === 0x80) end -= 1;
  return new TextDecoder().decode(bytes.subarray(0, end));
}

/**
 * Returns `value` when it is a JSON object.
 *
 * @param value - Untrusted JSON value.
 * @returns The object, or `undefined`.
 */
export function object(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

/**
 * Returns `value` when it is a finite number in `min..=max`.
 *
 * @param value - Untrusted JSON value.
 * @param min - Lowest accepted value.
 * @param max - Highest accepted value.
 * @returns The number, or `undefined`.
 */
function numberIn(value: unknown, min: number, max: number): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value >= min && value <= max
    ? value
    : undefined;
}

/**
 * A Hardcover numeric id (a JSON number or a string of digits) as text.
 *
 * @param value - Untrusted JSON value.
 * @returns The id, or `undefined` when it is not a positive safe integer.
 */
export function hardcoverId(value: unknown): string | undefined {
  if (typeof value === "string" && /^[1-9]\d{0,15}$/.test(value)) {
    return Number.isSafeInteger(Number(value)) ? value : undefined;
  }
  const n = numberIn(value, 1, Number.MAX_SAFE_INTEGER);
  return n !== undefined && Number.isInteger(n) ? String(n) : undefined;
}

/**
 * An `https://` URL from an untrusted value.
 *
 * @param value - Untrusted JSON value.
 * @returns The URL as text, or `undefined` when it is not an `https` URL.
 */
function httpsUrl(value: unknown): string | undefined {
  const s = text(value, 2048);
  if (s === undefined || !/^https:\/\/[^\s]+$/i.test(s)) return undefined;
  try {
    const url = new URL(s);
    const out = url.toString();
    // Escaping can make the text longer than it came.
    return url.protocol === "https:" &&
      url.username === "" &&
      url.password === "" &&
      out.length <= 2048
      ? out
      : undefined;
  } catch {
    return undefined;
  }
}

/**
 * The cover URL a `cached_image` (or a search hit's `image`) column names.
 *
 * @param value - Untrusted JSON value.
 * @returns The URL, or `undefined`.
 */
export function imageUrl(value: unknown): string | undefined {
  return httpsUrl(object(value)?.url);
}

/**
 * The book page URL for a slug.
 *
 * @param value - Untrusted `slug` value.
 * @returns The URL, or `undefined` when the slug is not one.
 */
function bookUrl(value: unknown): string | undefined {
  const slug = text(value, 256);
  return slug !== undefined && /^[a-z0-9][a-z0-9-]*$/i.test(slug)
    ? `${SITE_ORIGIN}/books/${slug}`
    : undefined;
}

/**
 * The Bookclerk role for a Hardcover contribution name.
 *
 * @param value - Untrusted `contribution` value; empty or `null` means the
 *   author, as on hardcover.app.
 * @returns The role, or `undefined` for a contribution Bookclerk has no
 *   role for (a foreword, a cover artist).
 */
export function creditRole(value: unknown): CreditRole | undefined {
  if (value === null || value === undefined) return "author";
  const name = text(value, 64)?.toLowerCase();
  switch (name) {
    case undefined:
    case "author":
      return "author";
    case "narrator":
    case "reader":
      return "narrator";
    case "translator":
      return "translator";
    case "editor":
      return "editor";
    case "illustrator":
    case "illustrations":
      return "illustrator";
    case "adapter":
    case "adaptor":
      return "adaptor";
    default:
      return undefined;
  }
}

/**
 * Appends the credits a contributors list names to `out`.
 *
 * Each entry is `{ author: { id, name }, contribution }`, as the
 * `cached_contributors` column and a search hit's `contributions` hold.
 * Unnamed and repeated (name, role) pairs are skipped, and `out` never grows
 * past {@link MAX_CREDITS}.
 *
 * @param out - Credits collected so far.
 * @param value - Untrusted contributors list.
 * @param roles - Roles to keep.
 */
export function addCredits(out: Credit[], value: unknown, roles: ReadonlySet<CreditRole>): void {
  if (!Array.isArray(value)) return;
  for (const entry of value) {
    if (out.length >= MAX_CREDITS) return;
    const e = object(entry);
    const author = object(e?.author);
    const name = text(author?.name, 256);
    const role = creditRole(e?.contribution);
    if (name === undefined || role === undefined || !roles.has(role)) continue;
    if (out.some((c) => c.name === name && c.role === role)) continue;
    const credit: Credit = { name, role, level: "roleDefault" };
    const id = hardcoverId(author?.id);
    if (id !== undefined) credit.storeContributorId = id;
    out.push(credit);
  }
}

/** Every role a credit may carry. */
const ALL_ROLES: ReadonlySet<CreditRole> = new Set<CreditRole>([
  "author",
  "narrator",
  "translator",
  "editor",
  "illustrator",
  "adaptor",
]);

/** Roles an edition adds to its book's credits. */
const EDITION_ROLES: ReadonlySet<CreditRole> = new Set<CreditRole>([
  "narrator",
  "translator",
  "editor",
  "illustrator",
  "adaptor",
]);

/**
 * Genre labels from a `cached_tags` column: its `Genre` tags, most used
 * first as Hardcover orders them.
 *
 * @param value - Untrusted `cached_tags` value.
 * @returns The labels, each a one-piece path carrying the tag's slug.
 */
function genresFromTags(value: unknown): GenreLabel[] {
  const tags = object(value)?.["Genre"];
  if (!Array.isArray(tags)) return [];
  const out: GenreLabel[] = [];
  for (const raw of tags) {
    const tag = object(raw);
    const name = text(tag?.tag, 128);
    if (name === undefined || out.some((g) => g.path[0]?.name === name)) continue;
    const slug = text(tag?.tagSlug, 128);
    out.push({ path: [slug === undefined ? { name } : { name, sourceId: slug }] });
    if (out.length >= MAX_GENRES) break;
  }
  return out;
}

/**
 * Genre labels from a search hit's `genres` list of names.
 *
 * @param value - Untrusted `genres` value.
 * @returns The labels.
 */
function genresFromNames(value: unknown): GenreLabel[] {
  if (!Array.isArray(value)) return [];
  const out: GenreLabel[] = [];
  for (const raw of value) {
    const name = text(raw, 128);
    if (name === undefined || out.some((g) => g.path[0]?.name === name)) continue;
    out.push({ path: [{ name }] });
    if (out.length >= MAX_GENRES) break;
  }
  return out;
}

/**
 * A series position as text: Hardcover's written `details` when set, else
 * its number.
 *
 * @param position - Untrusted numeric position.
 * @param details - Untrusted written position ("1", "1-3").
 * @returns The position, or `undefined`.
 */
function seriesPosition(position: unknown, details: unknown): string | undefined {
  const written = text(details, 32);
  if (written !== undefined) return written;
  const n = numberIn(position, 0, 1e6);
  return n === undefined ? undefined : String(n);
}

/**
 * Series entries from a book's `book_series` rows.
 *
 * @param value - Untrusted `book_series` value.
 * @returns The entries, distinct by name, at most {@link MAX_SERIES}.
 */
function seriesFromRows(value: unknown): SeriesEntry[] {
  if (!Array.isArray(value)) return [];
  const out: SeriesEntry[] = [];
  for (const raw of value) {
    const row = object(raw);
    const series = object(row?.series);
    const name = text(series?.name, 512);
    if (name === undefined || out.some((s) => s.name === name)) continue;
    const entry: SeriesEntry = { name };
    const position = seriesPosition(row?.position, row?.details);
    if (position !== undefined) entry.position = position;
    const id = hardcoverId(series?.id);
    if (id !== undefined) entry.storeSeriesId = id;
    out.push(entry);
    if (out.length >= MAX_SERIES) break;
  }
  return out;
}

/** Carriers by kind, with the realisation each implies. */
const KINDS = {
  audio: { media: "audio", expression: "narration" },
  ebook: { media: "ebook", expression: "text" },
  print: { media: "print", expression: "text" },
} as const satisfies Record<string, { media: MediaKind; expression: ExpressionKind }>;

/**
 * The carrier and realisation of an edition: its `reading_format_id`, or,
 * when Hardcover records none, what its written `edition_format` names
 * ("Audible Audio", "Kindle Edition", "Paperback").
 *
 * @param format - Untrusted `reading_format_id` value.
 * @param written - Untrusted `edition_format` value.
 * @returns The media and expression kinds, or `undefined` when neither
 *   names a carrier.
 */
export function formatKinds(
  format: unknown,
  written?: unknown,
): { media: MediaKind; expression: ExpressionKind } | undefined {
  switch (format) {
    case FORMAT_AUDIOBOOK:
      return KINDS.audio;
    case FORMAT_EBOOK:
      return KINDS.ebook;
    case FORMAT_PHYSICAL:
      return KINDS.print;
    default:
      break;
  }
  const name = text(written, 128)?.toLowerCase() ?? "";
  if (/\b(audio|audiobook|audible|mp3|cd)\b/.test(name)) return KINDS.audio;
  if (/\b(kindle|ebook|e-book|epub|digital)\b/.test(name)) return KINDS.ebook;
  if (
    /\b(hardcover|hardback|paperback|mass market|print|board book|library binding)\b/.test(name)
  ) {
    return KINDS.print;
  }
  return undefined;
}

/**
 * The identifiers an edition row names: its ISBN (as ISBN-13 when it has
 * one) and its ASIN.
 *
 * @param edition - One edition row.
 * @param asinMarketplaces - Marketplace of each asked ASIN, set on the ASIN
 *   identifier when this edition's ASIN was asked for.
 * @returns The identifiers.
 */
export function editionIdentifiers(
  edition: Record<string, unknown>,
  asinMarketplaces: ReadonlyMap<string, string> = new Map(),
): Identifier[] {
  const out: Identifier[] = [];
  const isbn = columnIsbn13(edition.isbn_13) ?? columnIsbn13(edition.isbn_10);
  if (isbn !== undefined) out.push({ scheme: "isbn", value: isbn });
  const rawAsin = text(edition.asin, 32);
  const asin = rawAsin === undefined ? undefined : normalizeAsin(rawAsin);
  if (asin !== undefined) {
    const market = asinMarketplaces.get(asin);
    out.push(
      market === undefined
        ? { scheme: "asin", value: asin }
        : { scheme: "asin", value: asin, marketplace: market },
    );
  }
  return out;
}

/**
 * Maps one edition row (with its `book`) to a record.
 *
 * The record describes the edition: its identifiers, title, cover,
 * language, publisher, date, length and carrier. The description, genres,
 * series, rating and author credits are its book's (Hardcover's work).
 * Narrators and other edition credits come from the edition.
 *
 * @param value - One edition row.
 * @param asinMarketplaces - Marketplace of each asked ASIN.
 * @returns The record, or `undefined` when the row has neither a title nor
 *   a book title, names no identifier, or records no carrier (the host
 *   drops records whose carrier is unspecified).
 */
export function recordFromEdition(
  value: unknown,
  asinMarketplaces: ReadonlyMap<string, string> = new Map(),
): MetadataRecord | undefined {
  const edition = object(value);
  if (edition === undefined) return undefined;
  const book = object(edition.book);
  const title = text(edition.title, 1024) ?? text(book?.title, 1024);
  const identifiers = editionIdentifiers(edition, asinMarketplaces);
  if (title === undefined || identifiers.length === 0) return undefined;
  const kinds = formatKinds(edition.reading_format_id, edition.edition_format);
  if (kinds === undefined) return undefined;
  const credits: Credit[] = [];
  addCredits(credits, book?.cached_contributors, new Set<CreditRole>(["author"]));
  if (credits.length === 0) addCredits(credits, edition.cached_contributors, new Set(["author"]));
  addCredits(credits, edition.cached_contributors, EDITION_ROLES);
  const record: MetadataRecord = {
    title,
    abridgement: "unknown",
    workKind: "book",
    expressionKind: kinds.expression,
    mediaKind: kinds.media,
    identifiers,
    credits,
    seriesEntries: seriesFromRows(book?.book_series),
    genres: genresFromTags(book?.cached_tags),
  };
  const subtitle = text(edition.subtitle, 1024) ?? text(book?.subtitle, 1024);
  if (subtitle !== undefined && subtitle !== title) record.subtitle = subtitle;
  const description = text(book?.description, MAX_DESCRIPTION);
  if (description !== undefined) record.description = description;
  const cover = imageUrl(edition.cached_image) ?? imageUrl(book?.cached_image);
  if (cover !== undefined) record.coverUrl = cover;
  const url = bookUrl(book?.slug);
  if (url !== undefined) record.url = url;
  const publisher = text(object(edition.publisher)?.name, 512);
  if (publisher !== undefined) record.publisher = publisher;
  const seconds = numberIn(edition.audio_seconds, 60, 0xffff_ffff * 60);
  if (seconds !== undefined && kinds.media === "audio") {
    record.lengthMinutes = Math.round(seconds / 60);
  }
  const date = text(edition.release_date, 32);
  const year = numberIn(book?.release_year, 1000, 9999);
  if (date !== undefined && /^\d{4}(-\d{2}(-\d{2})?)?$/.test(date)) {
    record.publishedAt = date;
  } else if (year !== undefined && Number.isInteger(year)) {
    record.publishedAt = String(year);
  }
  const language = text(object(edition.language)?.code2, 8);
  if (language !== undefined && /^[a-z]{2,3}$/i.test(language)) {
    record.language = language.toLowerCase();
  }
  const rating = numberIn(book?.rating, 0, 5);
  if (rating !== undefined && rating > 0) record.ratingOverall = rating;
  const count = numberIn(book?.ratings_count, 1, 0xffff_ffff);
  if (count !== undefined && Number.isInteger(count)) record.ratingCount = count;
  return record;
}

/**
 * Throws for a GraphQL response that carries errors and no data.
 *
 * A response with `data` is read even when it also carries `errors`: a
 * field that failed is then `null` and simply finds nothing.
 *
 * @param body - Parsed JSON body.
 * @returns The response's `data` object.
 * @throws {ProviderFailure} `unavailable` when the body is not a GraphQL
 *   response or carries only errors; `unauthorized` when an error names a
 *   missing permission.
 */
export function graphqlData(body: unknown): Record<string, unknown> {
  const response = object(body);
  if (response === undefined) {
    throw new ProviderFailure("unavailable", "Hardcover sent a response that is not GraphQL");
  }
  const data = object(response.data);
  if (data !== undefined) return data;
  const errors = Array.isArray(response.errors) ? response.errors : [];
  const first = object(errors[0]);
  // Only the first error's message, capped and printable: it is shown to
  // the operator and must stay short.
  const message = (text(first?.message, 200) ?? "no data").replace(/[^ -~]/g, "?");
  const code = text(object(first?.extensions)?.code, 64) ?? "";
  if (/access|permission|scope|unauthori[sz]ed|invalid-jwt|jwt/i.test(`${code} ${message}`)) {
    throw new ProviderFailure("unauthorized", `Hardcover refused the API key: ${message}`);
  }
  throw new ProviderFailure("unavailable", `Hardcover answered with an error: ${message}`);
}

/**
 * Maps a `lookup` response to records: ASIN matches first, then ISBN
 * matches, each edition once.
 *
 * @param body - Parsed JSON body.
 * @param request - The plan the request came from.
 * @returns The records, at most `request.limit`.
 * @throws {ProviderFailure} As {@link graphqlData}.
 */
export function recordsFromLookup(body: unknown, request: LookupRequest): MetadataRecord[] {
  const data = graphqlData(body);
  const out: MetadataRecord[] = [];
  const seen = new Set<string>();
  for (const field of ["byAsin", "byIsbn"]) {
    const rows = data[field];
    if (!Array.isArray(rows)) continue;
    for (const row of rows) {
      if (out.length >= request.limit) return out;
      const id = hardcoverId(object(row)?.id);
      if (id !== undefined && seen.has(id)) continue;
      const record = recordFromEdition(row, request.asinMarketplaces);
      if (record === undefined) continue;
      if (id !== undefined) seen.add(id);
      out.push(record);
    }
  }
  return out;
}

/**
 * Whether two titles overlap: either contains the other, ignoring case.
 *
 * @param wanted - Lower-cased title the caller asked for.
 * @param title - A hit's title.
 * @returns `true` when the hit plausibly names the asked book.
 */
export function titlesOverlap(wanted: string, title: string): boolean {
  const have = title.toLowerCase();
  return have.includes(wanted) || wanted.includes(have);
}

/**
 * Maps one search hit (a Hardcover book, which is a work) to a record.
 *
 * The record describes the work, so it carries no edition identifiers: a
 * hit's ISBN list mixes every edition's. Like Open Library's work records it
 * is described as a print text, since the host keeps only records in a
 * declared carrier.
 *
 * @param value - One hit's `document`.
 * @returns The record, or `undefined` when the hit has no title.
 */
export function recordFromHit(value: unknown): MetadataRecord | undefined {
  const hit = object(value);
  const title = text(hit?.title, 1024);
  if (hit === undefined || title === undefined) return undefined;
  const credits: Credit[] = [];
  addCredits(credits, hit.contributions, ALL_ROLES);
  if (credits.length === 0 && Array.isArray(hit.author_names)) {
    for (const raw of hit.author_names) {
      const name = text(raw, 256);
      if (name === undefined || credits.some((c) => c.name === name)) continue;
      credits.push({ name, role: "author", level: "roleDefault" });
      if (credits.length >= MAX_CREDITS) break;
    }
  }
  const series: SeriesEntry[] = [];
  const featured = object(hit.featured_series);
  const featuredName = text(object(featured?.series)?.name, 512);
  if (featuredName !== undefined) {
    const entry: SeriesEntry = { name: featuredName };
    const position = seriesPosition(featured?.position, featured?.details);
    if (position !== undefined) entry.position = position;
    const id = hardcoverId(object(featured?.series)?.id);
    if (id !== undefined) entry.storeSeriesId = id;
    series.push(entry);
  }
  const record: MetadataRecord = {
    title,
    abridgement: "unknown",
    workKind: "book",
    expressionKind: "text",
    mediaKind: "print",
    identifiers: [],
    credits,
    seriesEntries: series,
    genres: genresFromNames(hit.genres),
  };
  const subtitle = text(hit.subtitle, 1024);
  if (subtitle !== undefined && subtitle !== title) record.subtitle = subtitle;
  const description = text(hit.description, MAX_DESCRIPTION);
  if (description !== undefined) record.description = description;
  const cover = imageUrl(hit.image);
  if (cover !== undefined) record.coverUrl = cover;
  const url = bookUrl(hit.slug);
  if (url !== undefined) record.url = url;
  const year = numberIn(hit.release_year, 1000, 9999);
  if (year !== undefined && Number.isInteger(year)) record.publishedAt = String(year);
  const rating = numberIn(hit.rating, 0, 5);
  if (rating !== undefined && rating > 0) record.ratingOverall = rating;
  const count = numberIn(hit.ratings_count, 1, 0xffff_ffff);
  if (count !== undefined && Number.isInteger(count)) record.ratingCount = count;
  return record;
}

/**
 * Maps a `search` response to records.
 *
 * @param body - Parsed JSON body.
 * @param request - The plan the request came from.
 * @returns Records in Hardcover's order whose title overlaps the asked
 *   one, at most `request.limit`.
 * @throws {ProviderFailure} As {@link graphqlData}, and `unavailable` when
 *   the search result is not an object.
 */
export function recordsFromSearch(body: unknown, request: SearchRequest): MetadataRecord[] {
  const data = graphqlData(body);
  const search = data["search"];
  if (search === null || search === undefined) return [];
  const results = object(object(search)?.results);
  if (object(search) === undefined) {
    throw new ProviderFailure(
      "unavailable",
      "Hardcover sent a search result that is not an object",
    );
  }
  const hits = results?.hits;
  if (!Array.isArray(hits)) return [];
  const out: MetadataRecord[] = [];
  for (const hit of hits) {
    const document = object(hit)?.document;
    const record = recordFromHit(document);
    if (record === undefined || !titlesOverlap(request.titleFilter, record.title)) continue;
    out.push(record);
    if (out.length >= request.limit) break;
  }
  return out;
}

/**
 * The keys (ISBN-13, ASIN) one placement row matches among the asked ones.
 *
 * @param row - One placement row.
 * @param asked - The plan's asked keys.
 * @returns The matched keys.
 */
function askedKeys(row: Record<string, unknown>, asked: ReadonlyMap<string, unknown>): string[] {
  const out: string[] = [];
  for (const raw of [row.isbn_13, row.isbn_10]) {
    const key = columnIsbn13(raw);
    if (key !== undefined && asked.has(key) && !out.includes(key)) out.push(key);
  }
  const s = text(row.asin, 32);
  const asin = s === undefined ? undefined : normalizeAsin(s);
  if (asin !== undefined && asked.has(asin) && !out.includes(asin)) out.push(asin);
  return out;
}

/**
 * Maps an `editions` response to groups: for each asked identifier
 * Hardcover knows, its book's editions in the wanted carriers and the ISBNs
 * of the book's editions whose carrier Hardcover does not record.
 *
 * Hardcover's book id is not an identifier scheme Bookclerk has, so the
 * groups name no work identifier; the host still learns the work's other
 * editions.
 *
 * @param body - Parsed JSON body.
 * @param plan - The plan the request came from.
 * @returns One group per asked host identifier, at most once each.
 * @throws {ProviderFailure} As {@link graphqlData}.
 */
export function groupsFromPlacement(body: unknown, plan: EditionsPlan): MetadataEditionGroup[] {
  const data = graphqlData(body);
  const rows = data["editions"];
  if (!Array.isArray(rows)) return [];
  const placed = new Set<string>();
  const groups: MetadataEditionGroup[] = [];
  for (const raw of rows) {
    const row = object(raw);
    if (row === undefined) continue;
    const keys = askedKeys(row, plan.asked).filter((k) => !placed.has(k));
    if (keys.length === 0) continue;
    const siblings = object(row.book)?.editions;
    const editions: MetadataRecord[] = [];
    const others: Identifier[] = [];
    const otherIsbns = new Set<string>();
    const seenEditions = new Set<string>();
    for (const sibling of Array.isArray(siblings) ? siblings : []) {
      const s = object(sibling);
      if (s === undefined) continue;
      const kinds = formatKinds(s.reading_format_id, s.edition_format);
      if (kinds === undefined) {
        for (const id of editionIdentifiers(s)) {
          if (id.scheme !== "isbn" || keys.includes(id.value) || otherIsbns.has(id.value)) continue;
          if (otherIsbns.size >= MAX_GROUP_IDENTIFIERS) break;
          otherIsbns.add(id.value);
          others.push(id);
        }
        continue;
      }
      const wanted = plan.mediaKinds.length === 0 || plan.mediaKinds.includes(kinds.media);
      if (!wanted || editions.length >= MAX_GROUP_EDITIONS) continue;
      const id = hardcoverId(s.id);
      if (id !== undefined && seenEditions.has(id)) continue;
      const record = recordFromEdition(s);
      if (record === undefined) continue;
      if (id !== undefined) seenEditions.add(id);
      editions.push(record);
    }
    for (const key of keys) {
      placed.add(key);
      for (const identifier of plan.asked.get(key) ?? []) {
        groups.push({ identifier, workIdentifiers: [], editions, otherIdentifiers: others });
      }
    }
  }
  return groups;
}
