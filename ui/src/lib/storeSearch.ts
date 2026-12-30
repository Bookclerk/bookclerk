/**
 * What a store search asks for, how its filters read the results that are
 * in, and what each store asks for a book.
 *
 * @module
 */
import type {
  CatalogSearchFilters,
  CatalogSearchHit,
  PurchaseHint,
  UserPreferences,
} from "@/lib/api";
import {
  buildCatalogSearchFilters,
  CATALOG_SORT_OPTIONS,
  catalogLanguageSearchOpts,
  catalogMatchesFilter,
  defaultSortDirFor,
  formatShelfBestPrice,
  preferredCatalogLanguage,
  runtimeBucketBounds,
  seriesChoices,
  seriesKey,
  splitGenres,
  splitMetaList,
  storeLabel,
  VIRTUAL_VOICE_EXCLUDE,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import type {
  NameFilter,
  RuntimeChoice,
  StoreSearchAddress,
  StoreSortKey,
} from "@/lib/storeSearchAddress";

/** The preferences a search follows where the viewer chose nothing. */
export type StoreSearchDefaults = Pick<
  UserPreferences,
  "discover_sort" | "discover_sort_dir" | "discover_language" | "discover_excluded_sources"
>;

/** What a search uses when the preferences cannot be read. */
export const USUAL_SEARCH_DEFAULTS: StoreSearchDefaults = {
  discover_sort: "relevance",
  discover_sort_dir: "desc",
  discover_language: null,
  discover_excluded_sources: [],
};

/** A search with every choice made, by the viewer or their preferences. */
export interface StoreSearchRequest {
  /** The search text. */
  q: string;
  /** The rest of what `searchCatalog` is asked. */
  options: {
    /** The one field searched, when it is not everything. */
    field?: "author" | "narrator" | "series" | "genre";
    /** The order. */
    sort: StoreSortKey;
    /** The order's direction. */
    sort_dir: "asc" | "desc";
    /** Whether books in every language are asked for. */
    allLanguages?: boolean;
    /** The filters the server applies. */
    filters: CatalogSearchFilters;
  };
}

/** The orders a store search offers. */
export const STORE_SORT_OPTIONS: readonly { value: StoreSortKey; label: string }[] =
  CATALOG_SORT_OPTIONS.flatMap((option) =>
    option.value === "relevance" ? [option, { value: "for_you", label: "For you" }] : [option],
  );

/**
 * Whether an order can be turned around: the best results for the text or
 * the viewer only ever come first.
 *
 * @param sort - The order.
 * @returns Whether it has a direction to pick.
 */
export function sortHasDirection(sort: StoreSortKey): boolean {
  return sort !== "relevance" && sort !== "for_you";
}

/**
 * The lowest match with the viewer's taste that passes.
 *
 * @param state - The search.
 * @returns The percentage, or `undefined` for any match.
 */
function leastMatch(state: StoreSearchAddress): "80" | "60" | undefined {
  return state.matches.includes("60") ? "60" : state.matches[0];
}

/**
 * The order, direction and language a search is made in.
 *
 * @param state - The search.
 * @param defaults - The viewer's preferences.
 * @returns The three, with the preference wherever nothing was chosen.
 */
export function resolvedChoices(
  state: StoreSearchAddress,
  defaults: StoreSearchDefaults,
): { sort: StoreSortKey; dir: "asc" | "desc"; language: string } {
  const sort = state.sort ?? defaults.discover_sort;
  const usual =
    sort === "for_you" ? "desc" : state.sort ? defaultSortDirFor(sort) : defaults.discover_sort_dir;
  return {
    sort,
    dir: state.dir ?? usual,
    language: state.language ?? defaults.discover_language ?? preferredCatalogLanguage(),
  };
}

/**
 * What the server is asked for a search. Hiding owned books, and runtimes
 * that are not one range, are left to {@link showsTitle}: the server has
 * no filter for the first and takes one range for the second.
 *
 * @param state - The search.
 * @param defaults - The viewer's preferences.
 * @returns The request.
 */
export function storeSearchRequest(
  state: StoreSearchAddress,
  defaults: StoreSearchDefaults,
): StoreSearchRequest {
  const { sort, dir, language } = resolvedChoices(state, defaults);
  const spoken = catalogLanguageSearchOpts(language);
  const ranges = state.runtimes.map(runtimeBucketBounds);
  const mins = ranges.map((range) => range.min_length_minutes ?? 0);
  const maxs = ranges.map((range) => range.max_length_minutes ?? Infinity);
  const min = ranges.length > 0 ? Math.min(...mins) : 0;
  const max = ranges.length > 0 ? Math.max(...maxs) : Infinity;
  return {
    q: state.q,
    options: {
      field: state.field,
      sort,
      sort_dir: dir,
      allLanguages: spoken.allLanguages,
      filters: {
        ...buildCatalogSearchFilters({
          authors: state.authors,
          narrators: state.narrators,
          series: state.series,
          genres: state.genres,
          // Stores the viewer picks here win over the ones they left out.
          sources: state.stores,
          excludeSources: state.stores.length > 0 ? [] : defaults.discover_excluded_sources,
          languages: spoken.languages,
          hideVirtualVoice: state.hideVirtualVoice,
          minRating: state.ratings.length > 0 ? Math.min(...state.ratings) : null,
        }),
        min_match: leastMatch(state),
        min_length_minutes: min > 0 ? min : undefined,
        max_length_minutes: Number.isFinite(max) ? max : undefined,
      },
    },
  };
}

/** One part of the filters; its values widen it, and parts narrow each other. */
export type FilterPart = "stores" | "show" | "match" | "ratings" | "runtimes" | NameFilter;

/**
 * The stores that list a title.
 *
 * @param title - The title.
 * @returns Their ids, lower case, each once.
 */
export function titleStores(title: CatalogTitle): string[] {
  const sources = title.sources.length > 0 ? title.sources : title.store_editions;
  const ids = sources.map((source) => (typeof source === "string" ? source : source.source));
  return [...new Set(ids.map((id) => id.trim().toLowerCase()).filter(Boolean))];
}

/** Every name filter; {@link catalogMatchesFilter} calls them the same. */
const NAME_FILTERS: readonly NameFilter[] = ["genres", "authors", "narrators", "series"];

/**
 * Whether a title's length is in a runtime.
 *
 * @param title - The title; one with no known length is in none.
 * @param runtime - The runtime.
 * @returns Whether it is.
 */
export function inRuntime(title: CatalogTitle, runtime: RuntimeChoice): boolean {
  const minutes = title.length_minutes;
  if (!minutes) return false;
  const range = runtimeBucketBounds(runtime);
  return (
    minutes >= (range.min_length_minutes ?? 0) && minutes <= (range.max_length_minutes ?? Infinity)
  );
}

/**
 * Whether a title is in one of the runtimes picked.
 *
 * @param title - The title.
 * @param state - The search.
 * @returns True when no runtime is picked, or the title's is.
 */
function inRuntimes(title: CatalogTitle, state: StoreSearchAddress): boolean {
  return state.runtimes.length === 0 || state.runtimes.some((runtime) => inRuntime(title, runtime));
}

/**
 * Whether a title of the answer shows: the filters the server leaves to
 * the page.
 *
 * @param title - A title the server answered with.
 * @param state - The search.
 * @returns False for an owned book when those are hidden, and for a length
 *   between two runtimes that were picked.
 */
export function showsTitle(title: CatalogTitle, state: StoreSearchAddress): boolean {
  return !(state.hideOwned && title.in_library) && inRuntimes(title, state);
}

/**
 * Whether a title has a customer rating of at least so many stars. One the
 * stores give no rating passes, as it does on the server.
 *
 * @param title - The title.
 * @param stars - The least rating.
 * @returns Whether a search for that rating shows the title.
 */
export function hasStars(title: CatalogTitle, stars: number): boolean {
  return title.rating_overall == null || title.rating_overall >= stars;
}

/**
 * Whether a title passes every filter but one part's own, for the counts
 * beside that part's choices.
 *
 * @param title - A title seen for this search text.
 * @param state - The search.
 * @param except - The part whose choices are being counted.
 * @returns Whether the title counts there.
 */
export function passesOtherParts(
  title: CatalogTitle,
  state: StoreSearchAddress,
  except: FilterPart,
): boolean {
  if (except !== "stores" && state.stores.length > 0) {
    const stores = titleStores(title);
    if (!state.stores.some((store) => stores.includes(store))) return false;
  }
  if (except !== "show") {
    if (state.hideOwned && title.in_library) return false;
    const voices = splitMetaList(title.narrators).map((name) => name.toLowerCase());
    if (state.hideVirtualVoice && voices.includes(VIRTUAL_VOICE_EXCLUDE.toLowerCase())) {
      return false;
    }
  }
  if (except !== "match" && state.matches.length > 0) {
    if ((title.taste_match ?? -1) < Number(leastMatch(state))) return false;
  }
  if (except !== "ratings" && state.ratings.length > 0) {
    if (!hasStars(title, Math.min(...state.ratings))) return false;
  }
  if (except !== "runtimes" && !inRuntimes(title, state)) return false;
  return NAME_FILTERS.every(
    (filter) =>
      filter === except ||
      state[filter].length === 0 ||
      state[filter].some((value) => catalogMatchesFilter(title, filter, value)),
  );
}

/** One choice of a store search filter. */
export interface StoreFilterChoice {
  /** What the search keeps. */
  value: string;
  /** What people read. */
  label: string;
  /** How many of the results in so far it would show. */
  works: number;
}

/**
 * The names a title gives one filter.
 *
 * @param title - The title.
 * @param filter - The filter.
 * @returns The names, as the store wrote them.
 */
function namesOf(title: CatalogTitle, filter: NameFilter): string[] {
  switch (filter) {
    case "genres":
      return splitGenres(title.genres);
    case "authors":
      return splitMetaList(title.authors);
    case "narrators":
      return splitMetaList(title.narrators);
    case "series":
      return title.series?.trim() ? [title.series.trim()] : [];
  }
}

/**
 * The choices of a name filter: every name among the results seen, the
 * commonest first so ticking one never moves the others, and the picked
 * ones that no result has.
 *
 * @param pool - The titles seen for this search text, whatever the filters.
 * @param state - The search.
 * @param filter - The filter.
 * @returns The choices.
 */
export function nameChoices(
  pool: readonly CatalogTitle[],
  state: StoreSearchAddress,
  filter: NameFilter,
): StoreFilterChoice[] {
  const keyOf = (name: string) =>
    filter === "series" ? seriesKey(name) : name.trim().toLowerCase();
  const counts = new Map<string, { label: string; all: number; works: number }>();
  // One spelling per series, however the stores write it.
  const spelled = new Map(
    filter === "series"
      ? seriesChoices(pool.map((title) => title.series ?? "")).map((name) => [keyOf(name), name])
      : [],
  );
  for (const title of pool) {
    const counted = passesOtherParts(title, state, filter);
    const seen = new Set<string>();
    for (const name of namesOf(title, filter)) {
      const key = keyOf(name);
      if (!key || seen.has(key)) continue;
      seen.add(key);
      const entry = counts.get(key) ?? { label: spelled.get(key) ?? name, all: 0, works: 0 };
      entry.all += 1;
      if (counted) entry.works += 1;
      counts.set(key, entry);
    }
  }
  const picked = new Map(state[filter].map((value) => [keyOf(value), value]));
  const found = [...counts.entries()]
    .sort(([, a], [, b]) => b.all - a.all || a.label.localeCompare(b.label))
    .map(([key, { label, works }]) => ({ value: picked.get(key) ?? label, label, works }));
  const missing = [...picked.entries()]
    .filter(([key]) => !counts.has(key))
    .map(([, value]) => ({ value, label: value, works: 0 }));
  return [...missing, ...found];
}

/**
 * How many of the results seen pass a test and every other filter.
 *
 * @param pool - The titles seen for this search text.
 * @param state - The search.
 * @param part - The part the test belongs to.
 * @param test - The choice being counted.
 * @returns The count.
 */
export function countChoice(
  pool: readonly CatalogTitle[],
  state: StoreSearchAddress,
  part: FilterPart,
  test: (title: CatalogTitle) => boolean,
): number {
  return pool.filter((title) => test(title) && passesOtherParts(title, state, part)).length;
}

/**
 * How many filters are on. Hiding Virtual Voice is as usual, so it does
 * not count; showing it does.
 *
 * @param state - The search.
 * @returns The count.
 */
export function storeFilterCount(state: StoreSearchAddress): number {
  return (
    state.stores.length +
    state.matches.length +
    state.ratings.length +
    state.runtimes.length +
    state.genres.length +
    state.authors.length +
    state.narrators.length +
    state.series.length +
    Number(state.hideOwned) +
    Number(!state.hideVirtualVoice)
  );
}

/**
 * How many results there are and at how many stores, in words.
 *
 * @param titles - The titles shown.
 * @param more - Whether the stores have more than those.
 * @returns A line such as `14 results at 3 stores` or `24+ results at 2 stores`.
 */
export function resultCountText(titles: readonly CatalogTitle[], more: boolean): string {
  const results = `${titles.length}${more ? "+" : ""} ${titles.length === 1 && !more ? "result" : "results"}`;
  const stores = new Set(titles.flatMap(titleStores)).size;
  if (stores === 0) return results;
  return `${results} at ${stores} ${stores === 1 ? "store" : "stores"}`;
}

/** What one store says of a book, for the price table. */
export type StorePrice =
  | { kind: "price"; label: string; url: string | null; best: boolean }
  | { kind: "listed"; url: string | null }
  | { kind: "waiting" }
  | { kind: "silent" }
  | { kind: "absent" };

/**
 * What a hint's store asks a viewer.
 *
 * @param hint - The store's price labels for a title.
 * @param member - Whether the viewer has an account there.
 * @returns The price, or `null` when the store names none they could pay:
 *   a member price is no offer to anyone else.
 */
function priceFor(hint: PurchaseHint, member: boolean): string | null {
  if (member) return formatShelfBestPrice(hint);
  const usual = hint.price_label?.trim();
  return (
    hint.list_price_label?.trim() ||
    (usual === hint.member_price_label?.trim() ? null : usual) ||
    null
  );
}

/**
 * What a store asks the viewer for a title: its member price only where
 * they have an account.
 *
 * @param title - The title.
 * @param store - The store's id.
 * @param prices - The hints in so far, the best of them, and whether the
 *   lookup is still running.
 * @returns The price, that the store lists it without one, that the answer
 *   is still awaited or never came, or that the store does not sell it.
 */
export function storePrice(title: CatalogTitle, store: string, prices: TitlePrices): StorePrice {
  const id = store.toLowerCase();
  const own = prices.hints.filter((hint) => hint.source.toLowerCase() === id);
  const member = prices.member_stores?.includes(id) ?? false;
  for (const hint of own) {
    const label = priceFor(hint, member);
    if (label === null) continue;
    const best = prices.best?.source.toLowerCase() === id;
    return { kind: "price", label, url: hint.url, best };
  }
  const silent = prices.unanswered?.includes(id);
  // A store that has answered has nothing more to add.
  if (prices.loading && silent !== false) return { kind: "waiting" };
  if (own.length > 0 || titleStores(title).includes(id)) {
    return { kind: "listed", url: own.find((hint) => hint.url)?.url ?? null };
  }
  return { kind: silent ? "silent" : "absent" };
}

/**
 * The stores the price table has a column for: the ones of the results and
 * the ones their price lookups found, in the order the library lists its
 * stores.
 *
 * @param titles - The titles shown.
 * @param enabled - The library's stores.
 * @param state - The search; stores picked in it are the only columns.
 * @param offered - The stores whose offers came in, by the title's
 *   `work_key`; ones of titles no longer shown do not count.
 * @returns Store ids.
 */
export function priceColumns(
  titles: readonly CatalogTitle[],
  enabled: readonly string[],
  state: StoreSearchAddress,
  offered: ReadonlyMap<string, readonly string[]> = new Map(),
): string[] {
  const listed = new Set(
    titles.flatMap((title) => [...titleStores(title), ...(offered.get(title.work_key) ?? [])]),
  );
  const known = enabled.map((id) => id.toLowerCase());
  const all = [
    ...known.filter((id) => listed.has(id)),
    ...[...listed].filter((id) => !known.includes(id)).sort(),
  ];
  return state.stores.length > 0 ? all.filter((id) => state.stores.includes(id)) : all;
}

/**
 * Where a book is sold, for one with no known price: `At Audible and Chirp`.
 *
 * @param title - The title.
 * @returns The line, or `null` when no store is known.
 */
export function soldAtText(title: CatalogTitle): string | null {
  const names = titleStores(title).map(storeLabel);
  if (names.length === 0) return null;
  if (names.length === 1) return `At ${names[0]}`;
  return `At ${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

/** A series or author the results lead to the page of. */
export interface NamedPage {
  /** Which kind of page. */
  kind: "series" | "people";
  /** The page's id. */
  id: string;
  /** The series' or author's name. */
  name: string;
}

/** Held books whose series and authors are read for the links. */
const NAMED_FROM = 4;

/** Most links beside the count. */
const NAMED_PAGES = 3;

/**
 * The first library works among the results.
 *
 * @param titles - The results.
 * @returns A few work ids, each once.
 */
export function heldWorks(titles: readonly CatalogTitle[]): string[] {
  const ids = titles.map((title) => title.library_work_id?.trim() ?? "").filter(Boolean);
  return [...new Set(ids)].slice(0, NAMED_FROM);
}

/**
 * Orders the pages the results lead to: ones the search text names first,
 * then the ones most results belong to.
 *
 * @param pages - The pages of some of the results, with repeats.
 * @param titles - The results.
 * @param q - The search text.
 * @returns The first few, each once.
 */
export function rankNamedPages(
  pages: readonly NamedPage[],
  titles: readonly CatalogTitle[],
  q: string,
): NamedPage[] {
  const unique = new Map(pages.map((page) => [`${page.kind}:${page.id}`, page]));
  const wanted = q.trim().toLowerCase();
  const results = (page: NamedPage) =>
    titles.filter((title) =>
      catalogMatchesFilter(title, page.kind === "series" ? "series" : "authors", page.name),
    ).length;
  return [...unique.values()]
    .map((page) => ({
      page,
      named: page.name.toLowerCase().includes(wanted) ? 1 : 0,
      results: results(page),
    }))
    .sort((a, b) => b.named - a.named || b.results - a.results)
    .slice(0, NAMED_PAGES)
    .map(({ page }) => page);
}

/**
 * Adds hits to a list, leaving out ones it has.
 *
 * @param list - The list.
 * @param hits - More hits.
 * @returns The joined list; the same one when nothing is new.
 */
export function joinHits(
  list: readonly CatalogSearchHit[],
  hits: readonly CatalogSearchHit[],
): CatalogSearchHit[] {
  const known = new Set(list.map((hit) => hit.work_key));
  const added: CatalogSearchHit[] = [];
  for (const hit of hits) {
    if (known.has(hit.work_key)) continue;
    known.add(hit.work_key);
    added.push(hit);
  }
  return [...list, ...added];
}

/** What the stores ask for a title, as far as it is known. */
export type TitlePrices = {
  /** One hint per store that answered. */
  hints: PurchaseHint[];
  /** The best offer; null when no store has one. */
  best: PurchaseHint | null;
  /** The stores among them the viewer has an account at. */
  member_stores?: string[];
  /**
   * The stores that have not answered, in lower case. Absent until an
   * answer says which ones they are.
   */
  unanswered?: string[];
  /** Whether more may still come in. */
  loading: boolean;
};

/** What a price lookup answers. */
export type PriceAnswer = Omit<TitlePrices, "loading">;

/** A price lookup's answer as the server gives it. */
export type LookupAnswer = PriceAnswer & {
  /** Whether some store is still to answer. */
  incomplete?: boolean;
};

/**
 * A hint as someone without an account at its store sees it: what it asks
 * of anyone, and no member price.
 *
 * @param hint - The hint.
 * @returns The hint without the member price.
 */
function withoutMemberPrice(hint: PurchaseHint): PurchaseHint {
  if (hint.member_price_cents == null && !hint.member_price_label) return hint;
  const label = priceFor(hint, false);
  const usual = hint.price_cents === hint.member_price_cents ? null : hint.price_cents;
  return {
    ...hint,
    price_label: label,
    price_cents: label === null ? null : (hint.list_price_cents ?? usual ?? null),
    member_price_label: null,
    member_price_cents: null,
  };
}

/**
 * What an offer asks, to compare it with others.
 *
 * @param hint - The offer, with only the prices the viewer could pay.
 * @returns Minor units; `Infinity` for one without a price.
 */
function askedCents(hint: PurchaseHint): number {
  return hint.member_price_cents ?? hint.price_cents ?? hint.list_price_cents ?? Infinity;
}

/**
 * The offer that asks least.
 *
 * @param hints - The offers, with only the prices the viewer could pay.
 * @returns The cheapest, else the first; null without any.
 */
export function cheapestHint(hints: readonly PurchaseHint[]): PurchaseHint | null {
  return hints.reduce<PurchaseHint | null>(
    (best, hint) => (best === null || askedCents(hint) < askedCents(best) ? hint : best),
    null,
  );
}

/**
 * Joins a new answer to what a title already shows, store by store. A store
 * that answered replaces what was known of it, so a cheaper offer becomes
 * the best one at once; a store that has not answered yet keeps the price
 * or link it had. The viewer's accounts go the same way: an answer with a
 * store says whether they have one there, and a member price is not kept
 * without one.
 *
 * @param prev - What is shown.
 * @param next - The answer.
 * @returns What to show.
 */
export function mergePrices(prev: PriceAnswer, next: LookupAnswer): PriceAnswer {
  const answered = new Map(next.hints.map((hint) => [hint.source.toLowerCase(), hint]));
  const silent = next.unanswered?.map((store) => store.toLowerCase());
  // An unfinished answer that names no store has every store's answer.
  const open = (store: string) => silent?.includes(store) === true;
  const kept = prev.hints.filter((hint) => {
    const store = hint.source.toLowerCase();
    const instead = answered.get(store);
    return open(store) && (!instead || (instead.price_cents == null && hint.price_cents != null));
  });
  if (kept.length === 0) {
    return {
      hints: next.hints,
      best: next.best,
      member_stores: next.member_stores,
      unanswered: silent,
    };
  }
  const keptStores = new Set(kept.map((hint) => hint.source.toLowerCase()));
  const members = new Set([
    ...(prev.member_stores ?? []).filter((store) => keptStores.has(store) && !answered.has(store)),
    ...(next.member_stores ?? []),
  ]);
  const lost = (store: string) =>
    prev.member_stores?.includes(store) === true && !members.has(store);
  const hints = [
    ...next.hints.filter((hint) => !keptStores.has(hint.source.toLowerCase())),
    ...kept.map((hint) => (lost(hint.source.toLowerCase()) ? withoutMemberPrice(hint) : hint)),
  ].sort((a, b) => askedCents(a) - askedCents(b) || 0);
  // The best offer is one the viewer could pay. The one shown stands for its
  // store while that store is awaited: it came with the right price.
  const offers = hints.map((hint) => {
    const store = hint.source.toLowerCase();
    if (prev.best?.source.toLowerCase() === store && keptStores.has(store) && !lost(store)) {
      return prev.best;
    }
    return members.has(store) ? hint : withoutMemberPrice(hint);
  });
  return {
    hints,
    best: cheapestHint(offers),
    member_stores: members.size > 0 ? [...members] : undefined,
    unanswered: silent,
  };
}

/**
 * Says which stores a search is missing.
 *
 * @param stores - The ids of the stores that did not answer.
 * @returns A sentence such as "GraphicAudio did not answer.", or `null`
 *   when every store did.
 */
export function unansweredText(stores: readonly string[]): string | null {
  if (stores.length === 0) return null;
  const names = new Intl.ListFormat(undefined, { type: "conjunction" }).format(
    stores.map(storeLabel),
  );
  return `${names} did not answer.`;
}

/**
 * Whether the library holds this very edition, so its price at the stores
 * is of no use and it can be played instead of sampled.
 *
 * @param title - The result.
 * @returns True for a held edition.
 */
export function heldEdition(title: CatalogTitle): boolean {
  return title.in_library === "this_edition";
}
