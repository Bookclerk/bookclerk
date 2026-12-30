/**
 * Chirp's GraphQL API: one POST per operation, the Android app's
 * `User-Agent`, and typed readers for every answer the guest uses.
 */

import { PluginError } from "@bookclerk/plugin-sdk/workerd";

import {
  asObject,
  idText,
  optBool,
  optInt,
  optList,
  optString,
  pointer,
  reqString,
  shapeError,
  trim,
  type JsonObject,
} from "./parse.ts";
import * as Q from "./queries.ts";

/** The API endpoint, unless the instance's `graphql_url` setting overrides it. */
export const DEFAULT_GRAPHQL_URL = "https://api.chirpbooks.com/api/graphql";

/** The `User-Agent` Chirp's API expects (the Android app's HTTP client). */
export const USER_AGENT_VALUE = "okhttp/4.12.0 Chirp/Bookclerk";

/**
 * The API endpoint a settings document names: its `graphql_url` override
 * (trimmed, without trailing slashes) when set, else Chirp's own.
 *
 * @param config - The instance settings, or a fetch's `sourceConfig`.
 * @returns The endpoint URL.
 */
export function graphqlUrl(config: unknown): string {
  const raw =
    config !== null && typeof config === "object"
      ? (config as Record<string, unknown>)["graphql_url"]
      : undefined;
  if (typeof raw !== "string") return DEFAULT_GRAPHQL_URL;
  const url = trim(raw).replace(/\/+$/, "");
  return url === "" ? DEFAULT_GRAPHQL_URL : url;
}

/** The GraphQL error Chirp answers a detail query for an unknown id with. */
const AUDIOBOOK_NOT_FOUND = "Audiobook not found";

/** Characters of an error body kept in an error message. */
const ERROR_BODY_CHARS = 300;

/** The user `signIn` returns. */
export interface SignInUser {
  /** Chirp's user id. */
  id: string;
  /** API bearer token. */
  token: string;
  /** Token for the web player, when Chirp sends one. */
  webToken?: string;
  /** The account's email address. */
  email: string;
}

/** One library entry of the signed-in account. */
export interface LibraryItem {
  /** The entry's id. */
  id: string;
  /** Whether the person archived the title. */
  archived?: boolean;
  /** The title, when Chirp sends it. */
  audiobook?: Audiobook;
}

/** One chapter or part file of a title. */
export interface Track {
  /** The track's id. */
  id: string;
  /** Where its audio is, when Chirp sends it. */
  mediaUrl?: string;
  /** Chapter number, when known. */
  chapterNumber?: number;
  /** Length in milliseconds, when known. */
  durationMs?: number;
  /** Where the track starts in the whole title, in milliseconds. */
  offsetFromBookStartMs?: number;
  /** The track's display name. */
  displayName?: string;
}

/** A title as the library and the single-title queries return it. */
export interface Audiobook {
  /** Chirp's product id. */
  id: string;
  /** Title. */
  displayTitle?: string;
  /** Subtitle. */
  subTitle?: string;
  /** Authors as one display list. */
  displayAuthors?: string;
  /** Narrators as one display list. */
  displayNarrators?: string;
  /** Length in milliseconds. */
  durationMs?: number;
  /** Whether the edition is abridged. */
  abridged?: boolean;
  /** Publisher. */
  publisher?: string;
  /** Release date (`YYYY-MM-DD` or RFC 3339). */
  releasedOn?: string;
  /** Cover image. */
  coverUrl?: string;
  /** Description. */
  description?: string;
  /** The title's audio files, in order (single-title query only). */
  tracks: Track[];
}

/** A series a catalog title belongs to. */
export interface CatalogSeries {
  /** Series id. */
  id: string;
  /** Series name. */
  name: string;
  /** URL slug. */
  slug: string;
}

/** An author as typeahead and author pages return one. */
export interface CatalogAuthor {
  /** Author id. */
  id: string;
  /** Name. */
  name: string;
  /** URL slug. */
  slug: string;
}

/** A catalog title's place in its series. */
export interface SeriesAudiobookRef {
  /** Position as a number, when Chirp sends one. */
  number?: number;
  /** Position as printed ("1.5"), when Chirp sends one. */
  displayNumber?: string;
  /** The series. */
  series: CatalogSeries;
}

/** A title as the catalog queries return it. */
export interface CatalogAudiobook {
  /** Chirp's product id. */
  id: string;
  /** Title. */
  displayTitle?: string;
  /** Authors as one display list. */
  displayAuthors?: string;
  /** Narrators as one display list. */
  displayNarrators?: string;
  /** Store page path or URL. */
  url?: string;
  /** Cover image. */
  coverUrl?: string;
  /** Series position. */
  seriesAudiobook?: SeriesAudiobookRef;
  /** Subtitle. */
  subTitle?: string;
  /** Description. */
  description?: string;
  /** Publisher. */
  publisher?: string;
  /** Length in milliseconds. */
  durationMs?: number;
  /** Release date. */
  releasedOn?: string;
  /** Language as Chirp names it. */
  language?: string;
  /** Whether the edition is abridged. */
  abridged?: boolean;
  /** Genre chips' names (blank ones included). */
  promotedTags: (string | undefined)[];
  /** Audio sample link (detail query only). */
  sampleUrl?: string;
}

/** A product's current price. */
export interface ProductPricing {
  /** Price label ("$4.99", "FREE"), possibly empty. */
  discountPrice: string;
  /** What it costs now, in cents, when Chirp sends it. */
  salePriceCents?: number;
  /** What Chirp charges for it outside deals, in cents. */
  discountedPriceCents?: number;
  /** Whole days until the deal ends, when one runs. */
  timeLeftInDays?: number;
  /** Whether the listing is free. */
  isFreeListing: boolean;
  /** Where to buy it. */
  purchaseUrl?: string;
}

/** Related titles of one title, with its series. */
export interface RelatedCatalog {
  /** Related titles. */
  related: CatalogAudiobook[];
  /** The title's series, if any. */
  series?: CatalogSeries;
}

/** One series page. */
export interface SeriesCatalog {
  /** The series. */
  series: CatalogSeries;
  /** Its titles. */
  audiobooks: CatalogAudiobook[];
}

/** One author page. */
export interface AuthorCatalog {
  /** The author. */
  author: CatalogAuthor;
  /** Their titles. */
  audiobooks: CatalogAudiobook[];
}

/** What typeahead suggests for a search term. */
export interface TypeaheadCatalog {
  /** Matching titles. */
  audiobooks: CatalogAudiobook[];
  /** Matching authors. */
  authors: CatalogAuthor[];
}

/**
 * Reads a series.
 *
 * @param value - The JSON value.
 * @returns The series.
 * @throws `unavailable` when it is not one.
 */
function readSeries(value: unknown): CatalogSeries {
  const o = asObject(value);
  if (o === undefined) throw shapeError("series is not an object");
  return { id: idText(o["id"]), name: reqString(o, "name"), slug: reqString(o, "slug") };
}

/**
 * Reads an author.
 *
 * @param value - The JSON value.
 * @returns The author.
 * @throws `unavailable` when it is not one.
 */
function readAuthor(value: unknown): CatalogAuthor {
  return readSeries(value);
}

/**
 * Reads one track.
 *
 * @param value - The JSON value.
 * @returns The track.
 * @throws `unavailable` when it is not one.
 */
function readTrack(value: unknown): Track {
  const o = asObject(value);
  if (o === undefined) throw shapeError("track is not an object");
  return compact({
    id: reqString(o, "id"),
    mediaUrl: optString(o, "mediaUrl"),
    chapterNumber: optInt(o, "chapterNumber", Number.MIN_SAFE_INTEGER),
    durationMs: optInt(o, "durationMs", 0),
    offsetFromBookStartMs: optInt(o, "offsetFromBookStartMs", 0),
    displayName: optString(o, "displayName"),
  });
}

/**
 * Reads a library or single-title audiobook.
 *
 * @param value - The JSON value.
 * @returns The title.
 * @throws `unavailable` when it is not one.
 */
export function readAudiobook(value: unknown): Audiobook {
  const o = asObject(value);
  if (o === undefined) throw shapeError("audiobook is not an object");
  return compact({
    id: reqString(o, "id"),
    displayTitle: optString(o, "displayTitle"),
    subTitle: optString(o, "subTitle"),
    displayAuthors: optString(o, "displayAuthors"),
    displayNarrators: optString(o, "displayNarrators"),
    durationMs: optInt(o, "durationMs", 0),
    abridged: optBool(o, "abridged"),
    publisher: optString(o, "publisher"),
    releasedOn: optString(o, "releasedOn"),
    coverUrl: optString(o, "coverUrl"),
    description: optString(o, "description"),
    tracks: optList(o, "tracks", readTrack),
  });
}

/**
 * Reads one library entry.
 *
 * @param value - The JSON value.
 * @returns The entry.
 * @throws `unavailable` when it is not one.
 */
function readLibraryItem(value: unknown): LibraryItem {
  const o = asObject(value);
  if (o === undefined) throw shapeError("library entry is not an object");
  const book = o["audiobook"];
  return compact({
    id: reqString(o, "id"),
    archived: optBool(o, "archived"),
    audiobook: book === undefined || book === null ? undefined : readAudiobook(book),
  });
}

/**
 * Reads a catalog title.
 *
 * @param value - The JSON value.
 * @returns The title.
 * @throws `unavailable` when it is not one.
 */
export function readCatalogAudiobook(value: unknown): CatalogAudiobook {
  const o = asObject(value);
  if (o === undefined) throw shapeError("audiobook is not an object");
  const seriesRef = o["seriesAudiobook"];
  let seriesAudiobook: SeriesAudiobookRef | undefined;
  if (seriesRef !== undefined && seriesRef !== null) {
    const s = asObject(seriesRef);
    if (s === undefined) throw shapeError("seriesAudiobook is not an object");
    seriesAudiobook = compact({
      number: optInt(s, "number", Number.MIN_SAFE_INTEGER),
      displayNumber: optString(s, "displayNumber"),
      series: readSeries(s["series"]),
    });
  }
  return compact({
    id: reqString(o, "id"),
    displayTitle: optString(o, "displayTitle"),
    displayAuthors: optString(o, "displayAuthors"),
    displayNarrators: optString(o, "displayNarrators"),
    url: optString(o, "url"),
    coverUrl: optString(o, "coverUrl"),
    seriesAudiobook,
    subTitle: optString(o, "subTitle"),
    description: optString(o, "description"),
    publisher: optString(o, "publisher"),
    durationMs: optInt(o, "durationMs", 0),
    releasedOn: optString(o, "releasedOn"),
    language: optString(o, "language"),
    abridged: optBool(o, "abridged"),
    promotedTags: optList(o, "promotedTags", (tag) => {
      const t = asObject(tag);
      if (t === undefined) throw shapeError("promoted tag is not an object");
      return optString(t, "displayName");
    }),
    sampleUrl: optString(o, "sampleUrl"),
  });
}

/**
 * Reads a product's pricing.
 *
 * @param value - The JSON value.
 * @returns The pricing.
 * @throws `unavailable` when it is not one.
 */
export function readPricing(value: unknown): ProductPricing {
  const o = asObject(value);
  if (o === undefined) throw shapeError("pricing is not an object");
  return compact({
    discountPrice: optString(o, "discountPrice") ?? "",
    salePriceCents: optInt(o, "salePriceCents", Number.MIN_SAFE_INTEGER),
    discountedPriceCents: optInt(o, "discountedPriceCents", Number.MIN_SAFE_INTEGER),
    timeLeftInDays: optInt(o, "timeLeftInDays", Number.MIN_SAFE_INTEGER),
    isFreeListing: optBool(o, "isFreeListing") ?? false,
    purchaseUrl: optString(o, "purchaseUrl"),
  });
}

/**
 * A list of catalog titles, or none when any entry is not one (a list Chirp
 * changed the shape of is dropped whole, not read in part).
 *
 * @param value - The JSON value, if any.
 * @returns The titles.
 */
export function readCatalogList(value: unknown): CatalogAudiobook[] {
  if (!Array.isArray(value)) return [];
  try {
    return value.map(readCatalogAudiobook);
  } catch {
    return [];
  }
}

/**
 * A list of catalog titles read strictly, for a ranked list read whole: a
 * genuine empty array is an empty list, and anything else that is not a
 * list of titles is an error, so a list Chirp changed the shape of never
 * reads as an empty one.
 *
 * @param value - The JSON value, if any.
 * @returns The titles.
 * @throws PluginError `unavailable` when `value` is not an array or an entry is
 *   not a catalog title.
 */
export function readCatalogListStrict(value: unknown): CatalogAudiobook[] {
  if (!Array.isArray(value)) throw shapeError("the list is not an array");
  return value.map(readCatalogAudiobook);
}

/**
 * `value` without its `undefined` fields, so optional fields are absent
 * rather than present and undefined.
 *
 * @param value - The object.
 * @returns The same object, its `undefined` fields deleted.
 */
function compact<T extends object>(value: { [K in keyof T]: T[K] | undefined }): T {
  for (const key of Object.keys(value) as (keyof T)[]) {
    if (value[key] === undefined) delete value[key];
  }
  return value as T;
}

/** The store's "slow down", with its `Retry-After` in seconds when it sent one. */
export class RateLimited extends PluginError {
  /** Seconds the store asked to wait, if it said. */
  readonly retryAfterSeconds: number | undefined;

  /**
   * Builds the error the host reads as a rate limit (`details.retryAfterMs`
   * carries the wait when the store gave one).
   *
   * @param retryAfterSeconds - Seconds the store asked to wait, if it said.
   */
  constructor(retryAfterSeconds?: number) {
    super(
      "rate_limited",
      "rate limited by Chirp",
      retryAfterSeconds === undefined ? undefined : { retryAfterMs: retryAfterSeconds * 1000 },
    );
    this.retryAfterSeconds = retryAfterSeconds;
  }
}

/** A GraphQL error answer (with no usable data). */
export class GraphqlError extends PluginError {
  /** The `errors[].message` texts, joined. */
  readonly messages: string;

  /**
   * Builds the error from Chirp's messages.
   *
   * @param messages - The `errors[].message` texts, joined.
   */
  constructor(messages: string) {
    super("unavailable", `Chirp: ${messages}`);
    this.messages = messages;
  }
}

/** One Chirp API client: an endpoint and, once signed in, a token. */
export class ChirpClient {
  /** The endpoint. */
  readonly graphqlUrl: string;
  /** Bearer token for the account's own queries, once known. */
  private token: string | undefined;
  /** How requests are made (the global `fetch` in the isolate). */
  private readonly fetcher: typeof fetch;

  /**
   * A client for one endpoint.
   *
   * @param graphqlUrl - The endpoint.
   * @param token - Bearer token for the account's own queries.
   * @param fetcher - How to make requests (the global `fetch` in the isolate).
   */
  constructor(
    graphqlUrl: string,
    token?: string,
    fetcher: typeof fetch = (input, init) => fetch(input, init),
  ) {
    this.graphqlUrl = graphqlUrl;
    this.token = token;
    this.fetcher = fetcher;
  }

  /**
   * Sends one operation and reads its answer.
   *
   * @param operationName - The operation's name.
   * @param query - The operation document.
   * @param variables - Its variables.
   * @param withAuth - Whether to send the account's token.
   * @returns The parsed answer.
   * @throws {RateLimited} on a 429; `unauthorized` without a token when one is
   * needed or when Chirp refuses the token; `unavailable` for another failed
   * status, a body that is not JSON, or GraphQL errors with no data.
   */
  async graphql(
    operationName: string,
    query: string,
    variables: Record<string, unknown>,
    withAuth: boolean,
  ): Promise<JsonObject> {
    const headers: Record<string, string> = {
      "content-type": "application/json",
      accept: "application/json",
      "user-agent": USER_AGENT_VALUE,
    };
    if (withAuth) {
      if (this.token === undefined) throw new PluginError("unauthorized", "not logged in");
      headers["authorization"] = `Bearer ${this.token}`;
    }
    const resp = await this.fetcher(this.graphqlUrl, {
      method: "POST",
      headers,
      body: JSON.stringify({ operationName, query, variables }),
    });
    if (resp.status === 429) {
      const raw = trim(resp.headers.get("retry-after") ?? "");
      const seconds = /^[0-9]+$/.test(raw) ? Number(raw) : undefined;
      await resp.body?.cancel();
      throw new RateLimited(
        seconds !== undefined && Number.isSafeInteger(seconds) ? seconds : undefined,
      );
    }
    const text = await resp.text();
    if (!resp.ok) {
      throw new PluginError(
        "unavailable",
        `Chirp GraphQL HTTP ${resp.status}: ${Array.from(text).slice(0, ERROR_BODY_CHARS).join("")}`,
      );
    }
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      throw shapeError("body is not JSON");
    }
    const answer = asObject(parsed);
    if (answer === undefined) throw shapeError("body is not an object");
    const errors = answer["errors"];
    if (Array.isArray(errors) && errors.length > 0) {
      const messages = errors
        .map((e) => asObject(e)?.["message"])
        .filter((m): m is string => typeof m === "string")
        .join("; ");
      // Some operations answer data:null with errors (a wrong password).
      const data = asObject(answer["data"]);
      if (data === undefined || Object.values(data).every((v) => v === null)) {
        // A signed-in operation without a valid token answers only a code.
        if (withAuth && errors.some((e) => asObject(e)?.["code"] === "unauthorized")) {
          throw new PluginError("unauthorized", "Chirp refused the account's token");
        }
        throw new GraphqlError(messages);
      }
    }
    return answer;
  }

  /**
   * Signs in and keeps the token.
   *
   * @param email - The account's email.
   * @param password - Its password.
   * @returns The signed-in user.
   * @throws `unauthorized` for a refused sign-in or an answer without a token.
   */
  async login(email: string, password: string): Promise<SignInUser> {
    let answer: JsonObject;
    try {
      answer = await this.graphql("signIn", Q.SIGN_IN, { email, password }, false);
    } catch (err) {
      if (err instanceof GraphqlError && err.messages.toLowerCase().includes("invalid")) {
        throw new PluginError("unauthorized", err.messages);
      }
      throw err;
    }
    const user = asObject(pointer(answer, "data", "signIn", "user"));
    if (user === undefined) throw new PluginError("unauthorized", "signIn response missing user");
    const signed: SignInUser = compact({
      id: reqString(user, "id"),
      token: reqString(user, "token"),
      webToken: optString(user, "webToken"),
      email: reqString(user, "email"),
    });
    if (signed.token === "") throw new PluginError("unauthorized", "signIn response missing token");
    this.token = signed.token;
    return signed;
  }

  /**
   * One page of the signed-in account's library.
   *
   * @param page - Page number, from 1.
   * @param pageSize - Entries per page.
   * @returns The entries.
   */
  async libraryPage(page: number, pageSize: number): Promise<LibraryItem[]> {
    const answer = await this.graphql(
      "AndroidCurrentUserAudiobooks",
      Q.LIBRARY_PAGE,
      { page, pageSize },
      true,
    );
    const items = pointer(answer, "data", "currentUserAudiobooks");
    if (items === undefined || items === null) return [];
    if (!Array.isArray(items)) throw shapeError("currentUserAudiobooks is not a list");
    return items.map(readLibraryItem);
  }

  /**
   * One title with its tracks, as the signed-in account may play it.
   *
   * @param id - Product id.
   * @returns The title.
   * @throws `not_found` when Chirp answers no title.
   */
  async audiobook(id: string): Promise<Audiobook> {
    const answer = await this.graphql("AndroidSingleAudiobook", Q.SINGLE_AUDIOBOOK, { id }, true);
    const book = pointer(answer, "data", "audiobook");
    if (book === undefined || book === null) {
      throw new PluginError("not_found", `audiobook ${id} not found`);
    }
    return readAudiobook(book);
  }

  /**
   * Current prices of several titles in one aliased query.
   *
   * @param ids - Product ids; blank ones are skipped.
   * @returns Pricing by product id, for the titles Chirp priced.
   */
  async audiobookPricings(ids: readonly string[]): Promise<Map<string, ProductPricing>> {
    const wanted = ids.map(trim).filter((id) => id !== "");
    const out = new Map<string, ProductPricing>();
    if (wanted.length === 0) return out;
    const params = wanted.map((_, i) => `$id${i}: ID!`).join(", ");
    const fields = wanted
      .map(
        (_, i) => `  a${i}: audiobook(id: $id${i}) { id currentProduct { ${Q.PRICING_FIELDS} } }\n`,
      )
      .join("");
    const query = `query BookclerkAudiobookPricings(${params}) {\n${fields}}`;
    const variables = Object.fromEntries(wanted.map((id, i) => [`id${i}`, id]));
    const answer = await this.graphql("BookclerkAudiobookPricings", query, variables, false);
    wanted.forEach((id, i) => {
      const product = pointer(answer, "data", `a${i}`, "currentProduct");
      if (product === undefined || product === null) return;
      try {
        out.set(id, readPricing(product));
      } catch {
        // A product Chirp answered in another shape stays unpriced.
      }
    });
    return out;
  }

  /**
   * One page of catalog search.
   *
   * @param query - Search text; blank searches return nothing.
   * @param page - Page number, from 1.
   * @param pageSize - Titles per page.
   * @returns The titles.
   */
  async searchCatalog(query: string, page: number, pageSize: number): Promise<CatalogAudiobook[]> {
    const q = trim(query);
    if (q === "") return [];
    const answer = await this.graphql(
      "BookclerkCatalogSearch",
      Q.CATALOG_SEARCH,
      { query: q, page, pageSize },
      false,
    );
    return readCatalogList(pointer(answer, "data", "audiobooks", "objects"));
  }

  /**
   * One title's catalog detail answer.
   *
   * @param id - Product id.
   * @returns The whole answer, or `undefined` when Chirp knows no such title.
   */
  async audiobookDetail(id: string): Promise<JsonObject | undefined> {
    try {
      return await this.graphql("BookclerkAudiobookDetail", Q.AUDIOBOOK_DETAIL, { id }, false);
    } catch (err) {
      if (err instanceof GraphqlError && err.messages === AUDIOBOOK_NOT_FOUND) return undefined;
      throw err;
    }
  }

  /**
   * Titles Chirp relates to one title, and its series.
   *
   * @param id - Product id.
   * @returns The related titles and series.
   */
  async relatedAudiobooks(id: string): Promise<RelatedCatalog> {
    const answer = await this.graphql(
      "BookclerkRelatedAudiobooks",
      Q.RELATED_AUDIOBOOKS,
      { id },
      false,
    );
    const related = readCatalogList(pointer(answer, "data", "audiobook", "relatedAudiobooks"));
    let series: CatalogSeries | undefined;
    try {
      const raw = pointer(answer, "data", "audiobook", "seriesAudiobook", "series");
      if (raw !== undefined && raw !== null) series = readSeries(raw);
    } catch {
      series = undefined;
    }
    return series === undefined ? { related } : { related, series };
  }

  /**
   * One series page by slug.
   *
   * @param slug - URL slug.
   * @returns The series, or `undefined` for a blank slug or none found.
   */
  async seriesCatalog(slug: string): Promise<SeriesCatalog | undefined> {
    const s = trim(slug);
    if (s === "") return undefined;
    const answer = await this.graphql(
      "BookclerkSeriesAudiobooks",
      Q.SERIES_AUDIOBOOKS,
      { slug: s },
      false,
    );
    const raw = pointer(answer, "data", "series");
    if (raw === undefined || raw === null) return undefined;
    return {
      series: readSeries(raw),
      audiobooks: readCatalogList(pointer(raw, "paginatedAudiobooks", "objects")),
    };
  }

  /**
   * One author page by slug.
   *
   * @param slug - URL slug.
   * @returns The author, or `undefined` for a blank slug or none found.
   */
  async authorSummary(slug: string): Promise<AuthorCatalog | undefined> {
    const s = trim(slug);
    if (s === "") return undefined;
    const answer = await this.graphql(
      "BookclerkAuthorSummary",
      Q.AUTHOR_SUMMARY,
      { slug: s },
      false,
    );
    const raw = pointer(answer, "data", "author");
    if (raw === undefined || raw === null) return undefined;
    return {
      author: readAuthor(raw),
      audiobooks: readCatalogList(pointer(raw, "summaryAudiobooks")),
    };
  }

  /**
   * Typeahead suggestions.
   *
   * @param searchTerm - What was typed; blank terms suggest nothing.
   * @returns Matching titles and authors.
   */
  async typeahead(searchTerm: string): Promise<TypeaheadCatalog> {
    const term = trim(searchTerm);
    if (term === "") return { audiobooks: [], authors: [] };
    const answer = await this.graphql(
      "BookclerkTypeahead",
      Q.TYPEAHEAD,
      { searchTerm: term },
      false,
    );
    const audiobooks = readCatalogList(pointer(answer, "data", "typeahead", "audiobooks"));
    let authors: CatalogAuthor[] = [];
    const rawAuthors = pointer(answer, "data", "typeahead", "authors");
    if (Array.isArray(rawAuthors)) {
      try {
        authors = rawAuthors.map(readAuthor);
      } catch {
        authors = [];
      }
    }
    return { audiobooks, authors };
  }

  /**
   * The slug of the author typeahead names exactly (ASCII case aside).
   *
   * @param authorName - The author's name.
   * @returns The slug, or `undefined`.
   */
  async resolveAuthorSlug(authorName: string): Promise<string | undefined> {
    const tip = await this.typeahead(authorName);
    const want = trim(authorName);
    if (want === "") return undefined;
    return tip.authors.find((a) => asciiEqualIgnoreCase(a.name, want))?.slug;
  }

  /**
   * The first series page one of a name's slug guesses finds.
   *
   * @param seriesName - The series name.
   * @returns The series, or `undefined` when no guess finds one.
   */
  async resolveSeriesCatalog(seriesName: string): Promise<SeriesCatalog | undefined> {
    for (const slug of slugCandidates(seriesName)) {
      try {
        const catalog = await this.seriesCatalog(slug);
        if (catalog !== undefined) return catalog;
      } catch {
        // A missing series answers GraphQL errors: a miss.
      }
    }
    return undefined;
  }

  /**
   * Chirp's top deals.
   *
   * @param count - How many, held to 1..40.
   * @returns The titles.
   * @throws PluginError `unavailable` when the answer is not a list of titles.
   */
  async topDeals(count: number): Promise<CatalogAudiobook[]> {
    const n = Math.min(40, Math.max(1, count));
    const answer = await this.graphql("BookclerkTopDeals", Q.TOP_DEALS, { count: n }, false);
    return readCatalogListStrict(pointer(answer, "data", "topDealsAudiobooks"));
  }

  /**
   * Chirp's free titles.
   *
   * @returns The titles.
   * @throws PluginError `unavailable` when the answer is not a list of titles.
   */
  async freeDeals(): Promise<CatalogAudiobook[]> {
    const answer = await this.graphql("BookclerkFreeDeals", Q.FREE_DEALS, {}, false);
    return readCatalogListStrict(pointer(answer, "data", "freeDeals"));
  }
}

/**
 * Whether two strings are equal ignoring ASCII case, like Rust's
 * `eq_ignore_ascii_case`.
 *
 * @param a - One string.
 * @param b - The other.
 * @returns True when they match.
 */
export function asciiEqualIgnoreCase(a: string, b: string): boolean {
  const lower = (s: string): string => s.replace(/[A-Z]/g, (c) => c.toLowerCase());
  return lower(a) === lower(b);
}

/**
 * Slugs Chirp might give a series name, sorted and without repeats.
 *
 * @param name - The series name.
 * @returns The guesses (`<slug>-audiobooks`, `<slug>`, `the-<slug>…`).
 */
export function slugCandidates(name: string): string[] {
  const base = slugify(name);
  if (base === "") return [];
  const out = [`${base}-audiobooks`, base, `the-${base}-audiobooks`, `the-${base}`];
  return [...new Set(out)].sort();
}

/**
 * A name as a URL slug: ASCII letters and digits lowercased, every other
 * run of characters one dash, no dash at either end.
 *
 * @param name - The name.
 * @returns The slug.
 */
function slugify(name: string): string {
  let out = "";
  let prevDash = false;
  for (const c of trim(name)) {
    if (/^[A-Za-z0-9]$/.test(c)) {
      out += c.toLowerCase();
      prevDash = false;
    } else if (!prevDash && out !== "") {
      out += "-";
      prevDash = true;
    }
  }
  return out.replace(/-+$/, "");
}
