/**
 * A store search as the page address holds it, so a reload, a shared link
 * and Back from a book's series or author page show the same results.
 *
 * What the viewer has not chosen (the order, the language, the stores) is
 * left out of the address and follows their preferences.
 *
 * @module
 */
import type { CatalogSearchField, CatalogSortKey, RuntimeBucket } from "@/lib/catalogTitle";
import type { DiscoverSearchHandoff } from "@/lib/routes";
import { utf8Start } from "@/lib/utf8";

/** Fewest characters the stores are searched for. */
export const MIN_SEARCH_LENGTH = 2;

/** A runtime the filters offer; "any length" is none of them ticked. */
export type RuntimeChoice = Exclude<RuntimeBucket, "any">;

/** A customer rating the filters offer: that many stars and up. */
export type RatingChoice = 3 | 4;

/** A match with the viewer's taste the filters offer: that percentage and up. */
export type MatchChoice = "80" | "60";

/** An order of the results; `for_you` is by the match with the viewer's taste. */
export type StoreSortKey = CatalogSortKey | "for_you";

/** A store search: its text, order and filters. */
export interface StoreSearchAddress {
  /** The search text, trimmed, of at least {@link MIN_SEARCH_LENGTH} characters. */
  q: string;
  /** Search one field of the stores' catalogs instead of everything. */
  field?: CatalogSearchField;
  /** The order; absent for the viewer's preferred one. */
  sort?: StoreSortKey;
  /** The order's direction; absent for the usual one of the order. */
  dir?: "asc" | "desc";
  /** A language code or `__all__`; absent for the preferred language. */
  language?: string;
  /** The only stores to show; empty for all the viewer has not left out. */
  stores: string[];
  /** Matches with the viewer's taste; the lowest one counts, and none is any. */
  matches: MatchChoice[];
  /** Customer ratings; the lowest one counts, and none is any rating. */
  ratings: RatingChoice[];
  /** Runtimes to show; none is any length. */
  runtimes: RuntimeChoice[];
  /** Authors to show; none is every author. */
  authors: string[];
  /** Narrators to show; none is every narrator. */
  narrators: string[];
  /** Series to show; none is every series and the books of none. */
  series: string[];
  /** Genres to show; none is every genre. */
  genres: string[];
  /** Whether books the library holds, in any edition, are left out. */
  hideOwned: boolean;
  /** Whether books read by a synthetic "Virtual Voice" are left out. */
  hideVirtualVoice: boolean;
}

/** The filters whose values are names the results carry. */
export type NameFilter = "genres" | "authors" | "narrators" | "series";

/** The address parameter of each name filter. */
const NAME_PARAMS: Record<NameFilter, string> = {
  genres: "genre",
  authors: "author",
  narrators: "narrator",
  series: "series",
};

/** Search orders by the name the address gives them. */
const SORTS: Record<StoreSortKey, true> = {
  relevance: true,
  for_you: true,
  popularity: true,
  rating: true,
  title: true,
  author: true,
  price: true,
  length: true,
};

/** Fields by the name the address gives them. */
const FIELDS: Record<CatalogSearchField, true> = {
  author: true,
  narrator: true,
  series: true,
  genre: true,
};

/** Runtimes by the name the address gives them. */
const RUNTIMES: Record<RuntimeChoice, true> = {
  under6: true,
  "6to12": true,
  "12to20": true,
  over20: true,
};

/** Longest filter value an address may carry, in characters. */
const MAX_VALUE_LENGTH = 200;

/** Longest search text the server takes, in bytes of UTF-8. */
const MAX_QUERY_BYTES = 256;

/** The address parameters a store search owns. */
export const STORE_SEARCH_PARAMS: readonly string[] = [
  "q",
  "field",
  "sort",
  "dir",
  "lang",
  "store",
  "match",
  "rating",
  "length",
  "owned",
  "voice",
  ...Object.values(NAME_PARAMS),
];

/**
 * Finds a value among a record's own keys.
 *
 * @param known - The record.
 * @param value - The value an address carries.
 * @returns The key, or `undefined` for anything else.
 */
function knownKey<K extends string>(known: Record<K, true>, value: string | null): K | undefined {
  return value !== null && Object.hasOwn(known, value) ? (value as K) : undefined;
}

/**
 * Reads every value of a repeated parameter.
 *
 * @param params - The address's parameters.
 * @param name - The parameter.
 * @returns Its distinct values, trimmed, without blank and overlong ones.
 */
function readValues(params: URLSearchParams, name: string): string[] {
  const values = params.getAll(name).map((value) => value.trim());
  return [...new Set(values)].filter((value) => value !== "" && value.length <= MAX_VALUE_LENGTH);
}

/**
 * Text as the stores are searched for it, wherever it comes from.
 *
 * @param text - What was typed, or what an address carries.
 * @returns The text, trimmed and cut to the length the server takes.
 */
export function queryText(text: string): string {
  return utf8Start(text.trim(), MAX_QUERY_BYTES).trimEnd();
}

/**
 * A search with nothing chosen but its text.
 *
 * @param q - The search text.
 * @returns The search.
 */
export function newStoreSearch(q: string): StoreSearchAddress {
  return {
    q: queryText(q),
    stores: [],
    matches: [],
    ratings: [],
    runtimes: [],
    authors: [],
    narrators: [],
    series: [],
    genres: [],
    hideOwned: false,
    hideVirtualVoice: true,
  };
}

/**
 * Reads the store search an address holds. What it does not know is left
 * out, so an old or mistyped link still searches.
 *
 * @param search - The address's query, such as `?q=voyage&sort=price`.
 * @returns The search, or `null` when the address has no text to search.
 */
export function readStoreSearchAddress(search: string): StoreSearchAddress | null {
  const params = new URLSearchParams(search);
  const q = queryText(params.get("q") ?? "");
  if (q.length < MIN_SEARCH_LENGTH) return null;
  const dir = params.get("dir");
  const language = params.get("lang")?.trim() ?? "";
  const names = (filter: NameFilter) => readValues(params, NAME_PARAMS[filter]);
  return {
    q,
    field: knownKey(FIELDS, params.get("field")),
    sort: knownKey(SORTS, params.get("sort")),
    dir: dir === "asc" || dir === "desc" ? dir : undefined,
    language: /^(?:[a-z]{2,3}|__all__)$/.test(language) ? language : undefined,
    stores: readValues(params, "store").map((store) => store.toLowerCase()),
    matches: (["80", "60"] as const).filter((least) => params.getAll("match").includes(least)),
    ratings: ([4, 3] as const).filter((stars) => params.getAll("rating").includes(String(stars))),
    runtimes: (Object.keys(RUNTIMES) as RuntimeChoice[]).filter((runtime) =>
      params.getAll("length").includes(runtime),
    ),
    authors: names("authors"),
    narrators: names("narrators"),
    series: names("series"),
    genres: names("genres"),
    hideOwned: params.get("owned") === "hide",
    hideVirtualVoice: params.get("voice") !== "show",
  };
}

/**
 * Writes a store search into an address's query. What is as usual is left
 * out, and parameters of other parts of the app stay.
 *
 * @param search - The query now.
 * @param state - The search, or `null` to take it out of the address.
 * @returns The new query, with its `?`, or an empty string.
 */
export function writeStoreSearchAddress(search: string, state: StoreSearchAddress | null): string {
  const params = new URLSearchParams(search);
  for (const name of STORE_SEARCH_PARAMS) params.delete(name);
  if (state) {
    params.set("q", state.q);
    if (state.field) params.set("field", state.field);
    if (state.sort) params.set("sort", state.sort);
    if (state.dir) params.set("dir", state.dir);
    if (state.language) params.set("lang", state.language);
    for (const store of state.stores) params.append("store", store);
    for (const least of state.matches) params.append("match", least);
    for (const stars of state.ratings) params.append("rating", String(stars));
    for (const runtime of state.runtimes) params.append("length", runtime);
    for (const filter of Object.keys(NAME_PARAMS) as NameFilter[]) {
      for (const value of state[filter]) params.append(NAME_PARAMS[filter], value);
    }
    if (state.hideOwned) params.set("owned", "hide");
    if (!state.hideVirtualVoice) params.set("voice", "show");
  }
  const text = params.toString();
  return text ? `?${text}` : "";
}

/**
 * The search another page asked Discover for, such as an author's name
 * pressed in a book's details on the wishlist.
 *
 * @param handoff - What the page queued.
 * @returns The search, or `null` when its text is too short.
 */
export function storeSearchFromHandoff(handoff: DiscoverSearchHandoff): StoreSearchAddress | null {
  const base = newStoreSearch(handoff.q);
  if (base.q.length < MIN_SEARCH_LENGTH) return null;
  return {
    ...base,
    field: handoff.field,
    sort: handoff.sort,
    dir: handoff.sortDir,
    language: handoff.language,
    authors: handoff.authors ?? [],
    narrators: handoff.narrators ?? [],
    series: handoff.series ?? [],
    genres: handoff.genres ?? [],
    hideVirtualVoice: handoff.hideVirtualVoice ?? true,
  };
}

/**
 * A search of the stores for one person's books. Their page lists only the
 * books already known here, and few stores list a person's books whole.
 *
 * @param kind - Whether they are looked for as an author or a narrator.
 * @param name - Their name.
 * @returns The search, kept to the books that credit them.
 */
export function personSearch(kind: "authors" | "narrators", name: string): StoreSearchAddress {
  return {
    ...newStoreSearch(name),
    field: kind === "authors" ? "author" : "narrator",
    [kind]: [name],
  };
}

/**
 * The same search for other text: the order, language, stores and other
 * general filters stay, and the names picked from the last results go.
 *
 * @param state - The search now.
 * @param q - The new text.
 * @returns The new search.
 */
export function searchForText(state: StoreSearchAddress | null, q: string): StoreSearchAddress {
  const next = newStoreSearch(q);
  if (!state) return next;
  if (state.q === next.q) return state;
  return {
    ...state,
    q: next.q,
    field: undefined,
    authors: [],
    narrators: [],
    series: [],
    genres: [],
  };
}
