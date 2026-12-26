/**
 * Chirp's public catalog: search, title detail, related titles for
 * Discover, purchase lookups with prices, and its deal feeds. None of these
 * need the account's token.
 */

import {
  PluginError,
  entityPageWindow,
  normalizeLanguage,
  type CatalogHit,
  type EntityListing,
  type ExpandCandidatesParams,
  type FeedDescriptor,
  type FeedList,
  type FeedPage,
  type ReadFeedParams,
  type PricedRecord,
  type PurchaseHint,
  type PurchaseHintAnswer,
  type ListSeriesParams,
  type PurchaseHintParams,
  type SearchCatalogParams,
} from "@bookclerk/plugin-sdk/workerd";

import {
  ChirpClient,
  RateLimited,
  asciiEqualIgnoreCase,
  readCatalogAudiobook,
  type CatalogAudiobook,
  type ProductPricing,
  type TypeaheadCatalog,
} from "./client.ts";
import { pointer, shapeError, trim } from "./parse.ts";
import {
  WEB_ORIGIN,
  applyPricing,
  catalogHit,
  languageMatches,
  listingHint,
  primaryAuthor,
  purchaseTitleMatches,
} from "./records.ts";

/** This store's plugin id, which seeds from Chirp itself carry as `source`. */
export const ID = "chirp";

/** Titles a search returns when the host asks for `0`. */
export const DEFAULT_SEARCH_LIMIT = 20;

/** Most top deals Chirp answers in one call. */
const TOP_DEALS_MAX = 40;

/** Most product ids priced in one aliased query. */
export const PRICE_BATCH_IDS = 50;

/** Most search matches a title lookup returns as priced records. */
export const TITLE_RECORDS = 10;

/** How long a batch of title lookups may spend searching, in milliseconds. */
export const RESOLVE_BUDGET_MS = 5_000;

/** How many title lookups of a batch run at once: a polite handful. */
const LOOKUP_CONCURRENCY = 4;

/** Longest product id the detail lookup asks Chirp about. */
const MAX_PRODUCT_ID_DIGITS = 20;

/**
 * How many titles to ask for when a language filter will drop some: a few
 * more, never fewer than the page, at most 40 unless the page is larger.
 *
 * @param limit - Titles wanted.
 * @param filtered - Whether a language filter applies.
 * @returns Titles to fetch.
 */
export function languageFetchLimit(limit: number, filtered: boolean): number {
  return filtered ? Math.min(limit + 8, Math.max(limit, 40)) : limit;
}

/**
 * Gives each hit of a relevance search its place in Chirp's own order, so
 * catalog search can put them among the other stores' instead of after
 * them. Chirp has no other order to ask for: for any other sort the hits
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
 * Lets a failed request count as no answer, unless Chirp asked to slow down.
 *
 * @param err - The failure.
 * @returns Nothing.
 * @throws {RateLimited} when Chirp asks to slow down, so the host pauses the store.
 */
function passRateLimit(err: unknown): undefined {
  if (err instanceof RateLimited) throw err;
  return undefined;
}

/**
 * Catalog search: a series page for a series search, else typeahead (first
 * page only) topped up with full search results, filtered by language.
 *
 * @param client - The API client.
 * @param params - The host's search.
 * @returns At most the asked-for number of hits.
 * @throws What the search throws when Chirp did not answer it.
 */
export async function searchCatalog(
  client: ChirpClient,
  params: SearchCatalogParams,
): Promise<CatalogHit[]> {
  const q = trim(params.query);
  if (q === "") return [];
  const limit = params.limit === 0 ? DEFAULT_SEARCH_LIMIT : params.limit;
  const preferred = params.language === undefined ? undefined : normalizeLanguage(params.language);
  const fetchLimit = languageFetchLimit(limit, preferred !== undefined);
  const keep = (hits: CatalogHit[]): CatalogHit[] =>
    ranked(
      params,
      limit,
      hits.filter((hit) => languageMatches(hit.language, preferred)).slice(0, limit),
    );
  if (params.field === "series") {
    const catalog = await client.resolveSeriesCatalog(q).catch(() => undefined);
    if (catalog !== undefined) {
      const origin = `chirp series (“${catalog.series.name}”)`;
      return keep(catalog.audiobooks.map((book) => catalogHit(book, origin)));
    }
    // A missed slug falls through to typeahead and search.
  }
  const page = Math.max(1, params.page);
  let books: CatalogAudiobook[] = [];
  // Typeahead answers the first page only; deeper pages use full search.
  if (page <= 1) {
    books = (await client.typeahead(q).catch(passRateLimit))?.audiobooks ?? [];
  }
  if (books.length < fetchLimit) {
    const more = await client.searchCatalog(q, page, fetchLimit).catch((err: unknown) => {
      // With nothing from typeahead either, the store did not answer, which
      // is not the same as an empty answer.
      if (books.length === 0) throw err;
      return passRateLimit(err);
    });
    for (const book of more ?? []) {
      // The search row carries the description typeahead leaves out, so it
      // replaces the typeahead row in place (keeping typeahead's order).
      const at = books.findIndex((row) => row.id === book.id);
      if (at >= 0) books[at] = book;
      else books.push(book);
    }
  }
  return keep(books.map((book) => catalogHit(book, "search")));
}

/**
 * One title's catalog record from a detail answer.
 *
 * @param answer - Chirp's whole answer to the detail query.
 * @returns The record, or `null` when the answer names no audiobook.
 * @throws `unavailable` when the audiobook is not the documented shape or
 * has a blank id.
 */
export function audiobookDetailRecord(answer: unknown): CatalogHit | null {
  const book = pointer(answer, "data", "audiobook");
  if (book === undefined || book === null) return null;
  const parsed = readCatalogAudiobook(book);
  // A blank id names no product, and the title falls back to it.
  if (trim(parsed.id) === "") throw shapeError("blank audiobook id");
  return catalogHit(parsed, "details");
}

/**
 * One title's catalog record by product id.
 *
 * @param client - The API client.
 * @param productId - Chirp's numeric product id.
 * @returns The record, or `null` for an id that is not one or Chirp does not know.
 */
export async function catalogDetail(
  client: ChirpClient,
  productId: string,
): Promise<CatalogHit | null> {
  const id = trim(productId);
  if (id === "" || id.length > MAX_PRODUCT_ID_DIGITS || !/^[0-9]+$/.test(id)) return null;
  const answer = await client.audiobookDetail(id);
  return answer === undefined ? null : audiobookDetailRecord(answer);
}

/**
 * One page of a series' titles by its slug (the `storeSeriesId` this store's
 * hits carry), in the order Chirp's series page lists them.
 *
 * Chirp answers the whole series page at once, so the page is a slice of it.
 *
 * @param client - The API client.
 * @param params - The series and page the host asked for.
 * @returns The page; `found` is false for a slug Chirp does not know.
 */
export async function listSeries(
  client: ChirpClient,
  params: ListSeriesParams,
): Promise<EntityListing> {
  const catalog = await client.seriesCatalog(params.storeSeriesId);
  if (catalog === undefined) return { found: false, profile: {}, hits: [] };
  const books = catalog.audiobooks;
  const window = entityPageWindow(books.length, params.page, params.limit);
  const origin = `chirp series (“${catalog.series.name}”)`;
  const listing: EntityListing = {
    found: true,
    profile: { name: catalog.series.name },
    hits: books.slice(window.start, window.end).map((book) => catalogHit(book, origin)),
    total: books.length,
  };
  if (window.nextPage !== undefined) listing.nextPage = window.nextPage;
  return listing;
}

/**
 * Titles to suggest beside a seed title: Chirp's related titles and series
 * for its own titles, then the seed's series, its first author's page, and
 * for other stores' seeds a catalog search.
 *
 * @param client - The API client.
 * @param seed - The seed title and how many hits to return.
 * @returns At most `seed.limit` hits, each product once.
 */
export async function expandCandidates(
  client: ChirpClient,
  seed: ExpandCandidatesParams,
): Promise<CatalogHit[]> {
  const limit = seed.limit;
  if (limit === 0) return [];
  const hits: CatalogHit[] = [];
  const seen = new Set<string>();
  const push = (books: CatalogAudiobook[], origin: string): void => {
    for (const book of books) {
      if (hits.length >= limit || seen.has(book.id)) continue;
      seen.add(book.id);
      hits.push(catalogHit(book, origin));
    }
  };
  const ours = asciiEqualIgnoreCase(seed.source, ID);
  // A seed naming only a product asks for its related list and nothing
  // else (the host's catalog fill stores the answer as that list).
  const bare =
    trim(seed.title) === "" &&
    (seed.authors === undefined || trim(seed.authors) === "") &&
    (seed.series === undefined || trim(seed.series) === "");
  if (ours && seed.productId !== "") {
    try {
      const related = await client.relatedAudiobooks(seed.productId);
      push(related.related, `chirp related to “${seed.title}”`);
      if (!bare && related.series !== undefined && hits.length < limit) {
        const catalog = await client.seriesCatalog(related.series.slug).catch(() => undefined);
        if (catalog !== undefined)
          push(catalog.audiobooks, `chirp series (“${catalog.series.name}”)`);
      }
    } catch {
      // No related titles: the other routes still run.
    }
  }
  const series = seed.series === undefined ? "" : trim(seed.series);
  if (hits.length < limit && series !== "") {
    const catalog = await client.resolveSeriesCatalog(series).catch(() => undefined);
    if (catalog !== undefined) push(catalog.audiobooks, `chirp series (“${catalog.series.name}”)`);
  }
  const author = primaryAuthor(seed.authors);
  if (hits.length < limit && author !== undefined) {
    const slug = await client.resolveAuthorSlug(author).catch(() => undefined);
    if (slug !== undefined) {
      const catalog = await client.authorSummary(slug).catch(() => undefined);
      if (catalog !== undefined) push(catalog.audiobooks, `chirp author (${catalog.author.name})`);
    }
  }
  if (hits.length < limit && !ours) {
    const q = author === undefined ? seed.title : `${seed.title} ${author}`;
    const books = await client.searchCatalog(q, 1, 8).catch(() => undefined);
    if (books !== undefined) push(books, `chirp catalog search (“${seed.title}”)`);
  }
  return hits.slice(0, limit);
}

/** What one title lookup found before pricing. */
interface Found {
  /** The store's pick, if any. */
  hint: PurchaseHint | null;
  /** Every match, as records. */
  records: CatalogHit[];
  /** The title was not looked up, or Chirp did not answer the lookup. */
  incomplete: boolean;
}

/**
 * The product a query names, when it names one.
 *
 * @param query - The lookup.
 * @returns The trimmed product id, or `undefined`.
 */
function knownProduct(query: PurchaseHintParams): string | undefined {
  const id = query.productId === undefined ? "" : trim(query.productId);
  return id === "" ? undefined : id;
}

/**
 * Finds the listings for one lookup: the named product, or typeahead matches
 * for the title and authors, the first whose title matches as the pick.
 *
 * @param client - The API client.
 * @param query - The lookup.
 * @returns The pick and the records.
 * @throws {RateLimited} when Chirp asks to slow down, so the host pauses the store.
 */
async function findListings(client: ChirpClient, query: PurchaseHintParams): Promise<Found> {
  const pid = knownProduct(query);
  if (pid !== undefined) {
    const hint: PurchaseHint = { productId: pid, url: `${WEB_ORIGIN}/audiobooks/${pid}` };
    if (query.title !== undefined) hint.title = query.title;
    return { hint, records: [], incomplete: false };
  }
  const title = trim(query.title ?? "");
  if (title === "") return { hint: null, records: [], incomplete: false };
  const authors = query.authors === undefined ? "" : trim(query.authors);
  const q = authors === "" ? title : `${title} ${authors}`;
  let tip: TypeaheadCatalog;
  try {
    tip = await client.typeahead(q);
  } catch (err) {
    if (err instanceof RateLimited) throw err;
    return { hint: null, records: [], incomplete: true };
  }
  const records: CatalogHit[] = [];
  let hint: PurchaseHint | null = null;
  for (const book of tip.audiobooks) {
    if (records.length >= TITLE_RECORDS) break;
    if (trim(book.id) === "" || records.some((r) => r.productId === book.id)) continue;
    const record = catalogHit(book, "purchase search");
    if (hint === null && purchaseTitleMatches(title, book.displayTitle ?? "")) {
      hint = listingHint(record);
    }
    records.push(record);
  }
  return { hint, records, incomplete: false };
}

/**
 * Prices what the lookups found that asked for prices, in batches of
 * {@link PRICE_BATCH_IDS} ids per query.
 *
 * @param client - The API client.
 * @param found - What each lookup found.
 * @param queries - The lookups, in the same order.
 * @returns One answer per lookup.
 * @throws {RateLimited} when Chirp asks to slow down.
 */
async function priceFound(
  client: ChirpClient,
  found: Found[],
  queries: readonly PurchaseHintParams[],
): Promise<PurchaseHintAnswer[]> {
  const ids: string[] = [];
  found.forEach((f, i) => {
    if (!queries[i]?.withPrice) return;
    for (const id of [
      ...(f.hint ? [f.hint.productId] : []),
      ...f.records.map((r) => r.productId),
    ]) {
      if (!ids.includes(id)) ids.push(id);
    }
  });
  const prices = new Map<string, ProductPricing>();
  // Products whose price Chirp did not answer for.
  const unanswered = new Set<string>();
  for (let at = 0; at < ids.length; at += PRICE_BATCH_IDS) {
    try {
      for (const [id, pricing] of await client.audiobookPricings(
        ids.slice(at, at + PRICE_BATCH_IDS),
      )) {
        prices.set(id, pricing);
      }
    } catch (err) {
      if (err instanceof RateLimited) throw err;
      // A failed pricing query leaves the rest unpriced, to be asked again.
      for (const id of ids.slice(at)) unanswered.add(id);
      break;
    }
  }
  return found.map((f, i) => {
    const withPrice = queries[i]?.withPrice ?? false;
    const priced = (hint: PurchaseHint): PurchaseHint => {
      const pricing = withPrice ? prices.get(hint.productId) : undefined;
      if (pricing !== undefined) applyPricing(hint, pricing);
      return hint;
    };
    const records: PricedRecord[] = f.records.map((record) => ({
      record,
      hint: priced(listingHint(record)),
    }));
    const unpriced =
      withPrice &&
      [...(f.hint ? [f.hint.productId] : []), ...f.records.map((r) => r.productId)].some((id) =>
        unanswered.has(id),
      );
    return {
      hint: f.hint === null ? null : priced(f.hint),
      records,
      incomplete: f.incomplete || unpriced,
    };
  });
}

/**
 * Answers a batch of purchase lookups: lookups naming a product first, then
 * title searches, {@link LOOKUP_CONCURRENCY} at a time, while the
 * {@link RESOLVE_BUDGET_MS} budget lasts, then one pricing pass over
 * everything found.
 *
 * @param client - The API client.
 * @param queries - The lookups.
 * @param budgetMs - How long title searches may take, in milliseconds.
 * @returns One answer per lookup; lookups past the budget are `incomplete`,
 *   so the host asks for them again.
 * @throws {RateLimited} when Chirp asks to slow down.
 */
export async function purchaseAnswers(
  client: ChirpClient,
  queries: readonly PurchaseHintParams[],
  budgetMs: number = RESOLVE_BUDGET_MS,
): Promise<PurchaseHintAnswer[]> {
  const deadline = Date.now() + budgetMs;
  const found: Found[] = queries.map(() => ({ hint: null, records: [], incomplete: true }));
  // Known products first, so a slow lookup never costs them a price.
  const order = queries
    .map((query, i) => ({ i, known: knownProduct(query) !== undefined }))
    .sort((a, b) => Number(b.known) - Number(a.known));
  let next = 0;
  // Set by the first failure, so the other lanes take on no new lookup (a
  // rate limit must not be followed by more requests).
  let failed = false;
  const lane = async (): Promise<void> => {
    while (!failed) {
      const at = order[next++];
      const query = at === undefined ? undefined : queries[at.i];
      if (at === undefined || query === undefined) return;
      const left = deadline - Date.now();
      // Out of lookup time: the rest stay untried.
      if (!at.known && left <= 0) return;
      let timer: ReturnType<typeof setTimeout> | undefined;
      const timeout = new Promise<undefined>((resolve) => {
        if (!at.known) timer = setTimeout(() => resolve(undefined), left);
      });
      try {
        const result = await Promise.race([findListings(client, query), timeout]);
        if (result === undefined) return;
        found[at.i] = result;
      } catch (err) {
        failed = true;
        throw err;
      } finally {
        clearTimeout(timer);
      }
    }
  };
  await Promise.all(Array.from({ length: Math.min(LOOKUP_CONCURRENCY, order.length) }, lane));
  return priceFound(client, found, queries);
}

/** Chirp's feeds: its top deals and its free titles. */
export const FEEDS: readonly FeedDescriptor[] = [
  {
    feedId: "top-deals",
    title: "Chirp deals right now",
    subtitle: "Limited-time audiobook deals",
    kind: "deals",
    regions: [],
    languages: [],
    attribution: { label: "Chirp" },
    mediaKinds: ["audio"],
  },
  {
    feedId: "free-deals",
    title: "Free on Chirp",
    subtitle: "Audiobooks Chirp gives away",
    kind: "deals",
    regions: [],
    languages: [],
    attribution: { label: "Chirp" },
    mediaKinds: ["audio"],
  },
];

/**
 * The feeds Chirp publishes.
 *
 * @returns Its two deal feeds.
 */
export function listFeeds(): FeedList {
  return { feeds: FEEDS.map((feed) => ({ ...feed })) };
}

/** Most entries one feed page holds: the host's `MAX_FEED_PAGE`. */
export const FEED_PAGE_MAX = 200;

/**
 * One page of a feed, in Chirp's order: each product once, ranked from 1
 * across pages. Chirp answers the whole list in one call; a page that
 * stops before its end names the next one by a cursor holding how many
 * products came before it.
 *
 * @param client - The API client.
 * @param params - Which feed, the cursor from the last page (`""` for the
 *   first), and how many entries at most (`0` for the default,
 *   {@link FEED_PAGE_MAX}; a larger limit is cut to it).
 * @returns The page, with `nextCursor` while products remain.
 * @throws PluginError `not_found` for a feed Chirp does not publish, and
 *   `invalid_cursor` for a cursor this function did not give.
 */
export async function readFeed(client: ChirpClient, params: ReadFeedParams): Promise<FeedPage> {
  let books: CatalogAudiobook[];
  let origin: string;
  switch (params.feedId) {
    case "top-deals":
      books = await client.topDeals(TOP_DEALS_MAX);
      origin = "chirp top deals";
      break;
    case "free-deals":
      books = await client.freeDeals();
      origin = "chirp free deals";
      break;
    default:
      throw PluginError.fromWire("not_found", `no feed ${params.feedId}`);
  }
  let skip = 0;
  if (params.cursor !== "") {
    if (!/^[1-9][0-9]{0,8}$/.test(params.cursor)) {
      throw PluginError.fromWire("invalid_cursor", "not a Chirp feed cursor");
    }
    skip = Number(params.cursor);
  }
  const limit = params.limit > 0 ? Math.min(params.limit, FEED_PAGE_MAX) : FEED_PAGE_MAX;
  const seen = new Set<string>();
  const entries: FeedPage["entries"] = [];
  for (const book of books) {
    if (seen.has(book.id)) continue;
    seen.add(book.id);
    // `seen.size` is this product's rank in the whole list.
    if (seen.size <= skip) continue;
    if (entries.length >= limit) {
      return { entries, nextCursor: String(skip + entries.length) };
    }
    entries.push({ rank: seen.size, hit: catalogHit(book, origin) });
  }
  return { entries };
}
