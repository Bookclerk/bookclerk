/**
 * `env.LIBRARY` and `env.DISCOVER`: what the library has, asking it for a
 * download, and what the stores and a patron's recommendations hold.
 *
 * A plugin asks for each part under `[bindings]` in `plugin.toml`, and an
 * Administrator approves them apart. The host decides every call; what this
 * module installs on `env` only follows the approval.
 *
 * @module
 */

import type {
  BookLookup,
  BookMatch,
  BookMatches,
  BookPage,
  BookSearch,
  DownloadAsk,
  DownloadAskOutcome,
  DownloadAsked,
  DownloadPage,
  DownloadQuery,
  FingerprintBytes,
  FingerprintPage,
  FingerprintQuery,
  FingerprintRead,
  HoldingPage,
  HoldingQuery,
  LibraryBook,
  ListingPage,
  ListingQuery,
  MatchQuery,
  NamePage,
  NameQuery,
  ShelfInfo,
  ShelfList,
  ShelfQuery,
  StoreBookPage,
  StoreSearch,
} from "./generated.js";

/** `env.LIBRARY.books`: the books the library has. */
export interface LibraryBooks {
  /**
   * Finds books by words, the best first, or walks all of them by title.
   *
   * @param search - The words, whose view, and where to continue.
   * @returns One page.
   */
  search(search?: BookSearch): Promise<BookPage>;
  /**
   * Reads one book with its editions, series and people.
   *
   * @param lookup - The book, and whose view.
   * @returns The book; an episode answers its podcast.
   */
  get(lookup: BookLookup): Promise<LibraryBook>;
  /**
   * Lists the series, authors or narrators of the library's books by name.
   *
   * @param query - Which, whose view, and where to continue.
   * @returns One page.
   */
  names(query: NameQuery): Promise<NamePage>;
}

/** `env.LIBRARY.downloads`: how far downloads are, and asking for one. */
export interface LibraryDownloads {
  /**
   * Lists downloads (`library.downloads:read`).
   *
   * @param query - Which, and where to continue; without `state`, all of them.
   * @returns One page, in an order that does not say when they were asked for.
   */
  list(query?: Partial<DownloadQuery>): Promise<DownloadPage>;
  /**
   * Asks for a download of a book that a store account here holds
   * (`library.downloads:write`). It waits its turn like any other.
   *
   * @param ask - The book, and the patron it is for.
   * @returns `unchanged` when the library has the book, or was asked before.
   */
  request(ask: DownloadAsk): Promise<DownloadAskOutcome>;
}

/** `env.LIBRARY.holdings`: who bought or shared which editions. */
export interface LibraryHoldings {
  /**
   * Lists holdings. They name patrons only when
   * `library.holdings.identity:read` is approved too.
   *
   * @param query - Which, and where to continue.
   * @returns One page, in an order that says nothing about who they belong to.
   */
  list(query?: HoldingQuery): Promise<HoldingPage>;
}

/**
 * `env.LIBRARY.listings`: what the stores say about the editions the
 * library's store accounts hold. It names no account and no patron.
 */
export interface LibraryListings {
  /**
   * Lists what each store says about each edition.
   *
   * @param query - Where to continue.
   * @returns One page, in an order that says nothing about the editions.
   */
  list(query?: ListingQuery): Promise<ListingPage>;
}

/**
 * `env.LIBRARY.fingerprints`: what the stored audio sounds like. A
 * fingerprint identifies a recording and cannot be played.
 */
export interface LibraryFingerprints {
  /**
   * Lists the stored copies whose every audio file has a fingerprint.
   *
   * @param query - Where to continue.
   * @returns One page, by edition; it can hold fewer copies than asked for
   * while more follow.
   */
  list(query?: FingerprintQuery): Promise<FingerprintPage>;
  /**
   * Reads one fingerprint's bytes, at most `MAX_FINGERPRINT_READ_BYTES` at
   * a time. All of them together hash to its digest.
   *
   * @param read - Its digest, and the first byte wanted.
   * @returns The bytes, and the size of the whole fingerprint.
   */
  get(read: Pick<FingerprintRead, "digest"> & Partial<FingerprintRead>): Promise<FingerprintBytes>;
}

/**
 * `LIBRARY` binding, present when an Administrator approved any of the
 * plugin's `[bindings.library.*]` rows, or an event row that reads the same
 * area. A part is present when reading or changing it is approved.
 *
 * A lookup with `forPatron` answers only what that patron may see. Every
 * method throws a `PluginError`: `forbidden` for what was not approved,
 * `invalid_params` for a malformed call, `not_found` for a book or patron
 * the library does not know, `rate_limited` past
 * `LIBRARY_CALLS_PER_MINUTE`, `unavailable` when it is worth trying again.
 *
 * @example
 * ```ts
 * const page = await env.LIBRARY?.books?.search({ query: "wolf hall", forPatron: patronId });
 * ```
 */
export interface LibraryBinding {
  /** The books the library has. */
  books?: LibraryBooks;
  /** How far downloads are, and asking for one. */
  downloads?: LibraryDownloads;
  /** Who bought or shared which editions. */
  holdings?: LibraryHoldings;
  /** What the stored audio sounds like. */
  fingerprints?: LibraryFingerprints;
  /** What the stores say about the editions held. */
  listings?: LibraryListings;
}

/** `env.DISCOVER.shelves`: what the library recommends to a patron. */
export interface DiscoverShelves {
  /**
   * Lists a patron's shelves in the order they see them.
   *
   * @param patronId - Whose.
   * @returns The shelves; none while the library has not worked them out yet.
   */
  list(patronId: string): Promise<ShelfInfo[]>;
  /**
   * Lists the books on one shelf, the best first.
   *
   * @param query - Whose shelf, which one, and where to continue.
   * @returns One page.
   */
  get(query: ShelfQuery): Promise<StoreBookPage>;
}

/** An ask of `env.DISCOVER.matches`: where the books are sold is optional. */
export type MatchAsk = Omit<MatchQuery, "withOffers"> & Partial<Pick<MatchQuery, "withOffers">>;

/**
 * `DISCOVER` binding, present when an Administrator approved
 * `[bindings.discover.search]`, `[bindings.discover.shelves]` or
 * `[bindings.discover.matches]`. Only `matches` answers prices, to a patron
 * who may see them.
 *
 * Every method throws a `PluginError` as {@link LibraryBinding}'s do, with
 * `DISCOVER_CALLS_PER_MINUTE` as its budget.
 *
 * @example
 * ```ts
 * const found = await env.DISCOVER?.search?.({ query: "wolf hall" });
 * ```
 */
export interface DiscoverBinding {
  /**
   * Searches the stores the library is connected to.
   *
   * @param search - What to look for, whose view, and where to continue.
   * @returns One page, the best first. With `forPatron` it can hold fewer
   * books than asked for, or none, while more follow.
   */
  search?(search: StoreSearch): Promise<StoreBookPage>;
  /** What the library recommends to a patron. */
  shelves?: DiscoverShelves;
  /**
   * Says how well books from anywhere go with a patron's taste, and whether
   * the library has them where that patron can see it. Keep the answer
   * between you and that patron: it tells what they like.
   *
   * @param ask - Whose taste, and up to `MAX_MATCH_BOOKS` books. With
   * `withOffers`, up to `MAX_OFFER_BOOKS`, and the stores are asked too.
   * For a single book, `radarLimit` requests 1 to 6 private taste axes
   * when the score is known and the plugin has `library.books:read`.
   * @returns One match for each book, in the order asked.
   */
  matches?(ask: MatchAsk): Promise<BookMatch[]>;
}

/** Methods of the adapter's library grant that cross the RPC hop. */
export const LIBRARY_METHODS = [
  "books",
  "book",
  "names",
  "downloads",
  "requestDownload",
  "holdings",
  "stores",
  "shelves",
  "shelf",
  "fingerprints",
  "fingerprint",
  "listings",
  "matches",
] as const;

/** Runs one of {@link LIBRARY_METHODS} in the adapter. */
export type LibraryCall = (
  method: (typeof LIBRARY_METHODS)[number],
  argument: unknown,
) => Promise<unknown>;

/**
 * Decodes the base64 the granted channel carries bytes as.
 *
 * @param text - Standard base64.
 * @returns The bytes.
 */
function fromBase64(text: string): Uint8Array {
  return Uint8Array.from(atob(text), (character) => character.charCodeAt(0));
}

/**
 * The adapter's side of both bindings, over the host's granted channel.
 *
 * @param post - Sends one call: a path and its JSON body.
 * @returns The {@link LIBRARY_METHODS}, each with one argument.
 */
export function libraryTransport(
  post: (path: string, body: unknown) => Promise<unknown>,
): Record<(typeof LIBRARY_METHODS)[number], (argument: unknown) => Promise<unknown>> {
  return {
    books: (search) => post("/library/search", search),
    book: (lookup) => post("/library/get", lookup),
    names: (query) => post("/library/names", query),
    downloads: (query) => post("/library/downloads", query),
    requestDownload: (ask) => post("/library/request", ask),
    holdings: (query) => post("/library/holdings", query),
    stores: (search) => post("/discover/search", search),
    shelves: (patronId) => post("/discover/shelves", { patronId }),
    shelf: (query) => post("/discover/shelf", query),
    fingerprints: (query) => post("/library/fingerprints", query),
    listings: (query) => post("/library/listings", query),
    matches: (query) => post("/discover/matches", query),
    fingerprint: async (read) => {
      const answer = (await post("/library/fingerprint", read)) as { bytes?: string; size: number };
      return { bytes: fromBase64(answer.bytes ?? ""), size: answer.size };
    },
  };
}

/**
 * Builds `env.LIBRARY` with the parts the Administrator approved.
 *
 * @param call - Runs a method in the adapter.
 * @param scopes - Approved consent scopes.
 * @returns The binding, or `undefined` when no part is approved.
 */
export function libraryBinding(
  call: LibraryCall,
  scopes: readonly string[],
): LibraryBinding | undefined {
  const binding: LibraryBinding = {};
  if (scopes.includes("library.books:read")) {
    binding.books = Object.freeze<LibraryBooks>({
      search: async (search = {}) => (await call("books", search)) as BookPage,
      get: async (lookup) => (await call("book", lookup)) as LibraryBook,
      names: async (query) => (await call("names", query)) as NamePage,
    });
  }
  if (scopes.includes("library.downloads:read") || scopes.includes("library.downloads:write")) {
    binding.downloads = Object.freeze<LibraryDownloads>({
      list: async (query = {}) =>
        (await call("downloads", { ...query, state: query.state ?? "all" })) as DownloadPage,
      request: async (ask) => ((await call("requestDownload", ask)) as DownloadAsked).outcome,
    });
  }
  if (scopes.includes("library.holdings:read")) {
    binding.holdings = Object.freeze<LibraryHoldings>({
      list: async (query = {}) => (await call("holdings", query)) as HoldingPage,
    });
  }
  if (scopes.includes("library.fingerprints:read")) {
    binding.fingerprints = Object.freeze<LibraryFingerprints>({
      list: async (query = {}) => (await call("fingerprints", query)) as FingerprintPage,
      get: async (read) =>
        (await call("fingerprint", { ...read, offset: read.offset ?? 0 })) as FingerprintBytes,
    });
  }
  if (scopes.includes("library.listings:read")) {
    binding.listings = Object.freeze<LibraryListings>({
      list: async (query = {}) => (await call("listings", query)) as ListingPage,
    });
  }
  return Object.keys(binding).length > 0 ? Object.freeze(binding) : undefined;
}

/**
 * Builds `env.DISCOVER` with the parts the Administrator approved.
 *
 * @param call - Runs a method in the adapter.
 * @param scopes - Approved consent scopes.
 * @returns The binding, or `undefined` when no part is approved.
 */
export function discoverBinding(
  call: LibraryCall,
  scopes: readonly string[],
): DiscoverBinding | undefined {
  const binding: DiscoverBinding = {};
  if (scopes.includes("discover.search:read")) {
    binding.search = async (search) => (await call("stores", search)) as StoreBookPage;
  }
  if (scopes.includes("discover.shelves:read")) {
    binding.shelves = Object.freeze<DiscoverShelves>({
      list: async (patronId) => ((await call("shelves", patronId)) as ShelfList).shelves,
      get: async (query) => (await call("shelf", query)) as StoreBookPage,
    });
  }
  if (scopes.includes("discover.matches:read")) {
    binding.matches = async (ask) => {
      const query: MatchQuery = { ...ask, withOffers: ask.withOffers ?? false };
      return ((await call("matches", query)) as BookMatches).books;
    };
  }
  return Object.keys(binding).length > 0 ? Object.freeze(binding) : undefined;
}
