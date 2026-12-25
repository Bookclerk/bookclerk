import type { DiscoverFeed, DiscoverShelf, Recommendation, ShelfSort } from "@/lib/api";

/**
 * Why the Discover page read its stored feed.
 *
 * - `load`: the page opened, or the viewer changed which shelves they see.
 * - `refresh`: the viewer pressed Refresh or chose another preferred language.
 * - `live`: a live update or a poll, which the viewer did not ask for.
 */
export type FeedRead = "load" | "refresh" | "live";

/** The shelves the Discover page shows, and whether newer ones may replace them. */
export interface ShownFeed {
  /** The feed on screen. */
  feed: DiscoverFeed;
  /**
   * True after Refresh or a new preferred language while the daemon is still
   * ranking: the next shelves it stores replace the ones on screen.
   */
  awaitingRefresh: boolean;
  /**
   * True when newer shelves are stored than the ones on screen, which
   * Refresh or a reload shows.
   */
  newerReady: boolean;
}

/** What the page shows before its first read answers. */
export const EMPTY_SHOWN_FEED: ShownFeed = {
  feed: { shelves: [] },
  awaitingRefresh: false,
  newerReady: false,
};

/**
 * Whether a feed state means the daemon is still building shelves.
 *
 * @param feed - A feed read from the daemon.
 * @returns True while it is `preparing` or `refreshing`.
 */
function unfinished(feed: DiscoverFeed): boolean {
  return feed.state === "preparing" || feed.state === "refreshing";
}

/**
 * Applies a feed read to what the page shows.
 *
 * Shelves on screen never change under the viewer: a live update or poll
 * replaces them only while there are none yet, after the viewer pressed
 * Refresh and the ranking it started is still landing, or when what the
 * viewer may see changed, so shelves they may no longer see go: the daemon
 * withholds the feed (`preparing` with no shelves) until it is ranked
 * again, or, when that ranking landed before this read, names another
 * `visibility` than the shelves on screen were read under. Otherwise the read only records that a newer
 * ranking is stored (even an empty one), and moves the shown feed to
 * `ready` once the daemon finished, so the page stops polling.
 *
 * @param shown - What the page shows now.
 * @param next - The feed the read returned.
 * @param read - Why the page read it.
 * @returns What the page shows next.
 */
export function applyFeedRead(shown: ShownFeed, next: DiscoverFeed, read: FeedRead): ShownFeed {
  switch (read) {
    case "load":
      // Showing or hiding a shelf does not take back an earlier Refresh.
      return {
        feed: next,
        awaitingRefresh: shown.awaitingRefresh && unfinished(next),
        newerReady: false,
      };
    case "refresh":
      return { feed: next, awaitingRefresh: unfinished(next), newerReady: false };
    case "live": {
      const withheld = next.state === "preparing" && next.shelves.length === 0;
      const reseen =
        shown.feed.visibility !== undefined &&
        next.visibility !== undefined &&
        next.visibility !== shown.feed.visibility;
      if (shown.feed.shelves.length === 0 || shown.awaitingRefresh || withheld || reseen) {
        return {
          feed: next,
          awaitingRefresh: shown.awaitingRefresh && unfinished(next),
          newerReady: false,
        };
      }
      const newer = next.computed_at !== undefined && next.computed_at !== shown.feed.computed_at;
      return {
        feed: { ...shown.feed, state: next.state === "ready" ? "ready" : shown.feed.state },
        awaitingRefresh: false,
        newerReady: shown.newerReady || newer,
      };
    }
  }
}

/**
 * The reason to apply a read with when it wins over a Refresh or load the
 * viewer asked for that has not been applied yet: a later read that answers
 * first carries the viewer's intent, so they need not ask again. A load never
 * weakens a pending Refresh.
 *
 * @param read - Why this read was made.
 * @param asked - The pending Refresh or load the read wins over.
 * @returns `asked` for a live read or a pending Refresh, otherwise `read`.
 */
export function readWithIntent(read: FeedRead, asked: FeedRead): FeedRead {
  return read === "live" || asked === "refresh" ? asked : read;
}

/**
 * The newest Refresh or load the viewer asked for whose answer has not been
 * applied yet. Feed reads race (a Refresh, a live update, a poll), and only
 * the read with the newest ticket is applied; a live read or poll that
 * started after the viewer's Refresh and wins the race carries its intent,
 * so the viewer need not press Refresh again.
 */
export class FeedReadIntent {
  /** The pending Refresh or load, with the ticket its read took. */
  private asked: { read: FeedRead; ticket: number } | null = null;

  /**
   * Records a Refresh or load the viewer asked for. A load made while a
   * Refresh is pending keeps the Refresh.
   *
   * @param read - `refresh` or `load`.
   * @param ticket - The ticket its read took.
   */
  ask(read: FeedRead, ticket: number): void {
    this.asked = { read: this.asked ? readWithIntent(read, this.asked.read) : read, ticket };
  }

  /**
   * Forgets the pending intent when its own read failed and nothing retries
   * it. A read that will be retried keeps the intent for the retry instead.
   *
   * @param ticket - The failed read's ticket.
   */
  failed(ticket: number): void {
    if (this.asked?.ticket === ticket) this.asked = null;
  }

  /**
   * The reason to apply an accepted read with, consuming the pending
   * intent when the read started at or after it.
   *
   * @param ticket - The accepted read's ticket.
   * @param read - Why that read was made.
   * @returns The reason for {@link applyFeedRead}.
   */
  accepted(ticket: number, read: FeedRead): FeedRead {
    const asked = this.asked;
    if (asked === null || asked.ticket > ticket) return read;
    this.asked = null;
    return readWithIntent(read, asked.read);
  }
}

/** Query parameter that names the shelf a See all view shows. */
export const SEE_ALL_PARAM = "shelf";

/**
 * The shelf id a Discover URL opens in See all, if any.
 *
 * @param search - The document's `location.search`.
 * @returns The shelf id, or `null` for the shelves view.
 */
export function seeAllShelfFromSearch(search: string): string | null {
  const id = new URLSearchParams(search).get(SEE_ALL_PARAM);
  return id && id.trim() ? id : null;
}

/** Query parameter with the order of a See all view. */
const SEE_ALL_SORT_PARAM = "sort";

/** The orders a See all view offers, in menu order. */
export const SHELF_SORTS: readonly { value: ShelfSort; label: string }[] = [
  { value: "best", label: "For you" },
  { value: "newest", label: "Newest" },
  { value: "price", label: "Lowest price" },
  { value: "shortest", label: "Shortest" },
  { value: "longest", label: "Longest" },
];

/**
 * The orders to offer for one shelf. A list a store publishes comes in the
 * store's own order, which is not one for the viewer.
 *
 * @param shelfId - The shelf.
 * @returns The orders with their names.
 */
export function shelfSorts(shelfId: string): readonly { value: ShelfSort; label: string }[] {
  if (!shelfId.startsWith("feed:")) return SHELF_SORTS;
  return SHELF_SORTS.map((sort) =>
    sort.value === "best" ? { ...sort, label: "The store's order" } : sort,
  );
}

/**
 * The order a Discover URL gives a See all view.
 *
 * @param search - The document's `location.search`.
 * @returns The order; the shelf's own when there is none it knows.
 */
export function seeAllSortFromSearch(search: string): ShelfSort {
  const asked = new URLSearchParams(search).get(SEE_ALL_SORT_PARAM);
  return SHELF_SORTS.find((sort) => sort.value === asked)?.value ?? "best";
}

/**
 * The query string for a Discover URL with `shelfId` open in See all.
 *
 * @param search - The current `location.search`, whose other parameters are kept.
 * @param shelfId - The shelf to open, or `null` to go back to the shelves.
 * @param sort - Its order; the shelf's own is left out of the address.
 * @returns The new query string, with its leading `?` when not empty.
 */
export function searchWithSeeAll(
  search: string,
  shelfId: string | null,
  sort: ShelfSort = "best",
): string {
  const params = new URLSearchParams(search);
  if (shelfId) params.set(SEE_ALL_PARAM, shelfId);
  else params.delete(SEE_ALL_PARAM);
  if (shelfId && sort !== "best") params.set(SEE_ALL_SORT_PARAM, sort);
  else params.delete(SEE_ALL_SORT_PARAM);
  const next = params.toString();
  return next ? `?${next}` : "";
}

/**
 * Whether a row shows fewer titles than its shelf holds, so it links to See all.
 *
 * @param shelf - A shelf as the feed returned it.
 * @returns True when the shelf holds more than the row.
 */
export function shelfHasMore(shelf: DiscoverShelf): boolean {
  return (shelf.total ?? shelf.items.length) > shelf.items.length;
}

/**
 * Appends a page of a See all view to the titles already shown, dropping
 * any the earlier pages already showed.
 *
 * @param shown - Titles already on screen.
 * @param page - The next page's titles.
 * @param key - The identity of a title.
 * @returns The titles to show.
 */
export function appendShelfPage<T>(shown: T[], page: T[], key: (item: T) => string): T[] {
  const seen = new Set(shown.map(key));
  return [...shown, ...page.filter((item) => !seen.has(key(item)))];
}

/**
 * Titles at the start of a row that no other row opens with; the server
 * picks them, so client-side reordering keeps them in front.
 */
export const FIRST_SCREEN = 6;

/**
 * Orders a row for display without moving a title into or out of its
 * first screen: the first {@link FIRST_SCREEN} titles and the rest are
 * each ordered by `order` on their own.
 *
 * @param items - The row's titles, in the server's order.
 * @param order - The client-side ordering, such as the preferred language first.
 * @returns The titles to show.
 */
export function orderRowKeepingFirstScreen<T>(items: T[], order: (items: T[]) => T[]): T[] {
  return [...order(items.slice(0, FIRST_SCREEN)), ...order(items.slice(FIRST_SCREEN))];
}

/** The book Discover puts in front, and the shelf it comes from. */
export interface SpotlightPick {
  /** The shelf, whose heading says why the book is suggested. */
  shelf: DiscoverShelf;
  /** The book. */
  rec: Recommendation;
}

/** Shelves of books the viewer knows already: wishes, and books they started. */
const KNOWN_SHELVES: ReadonlySet<string> = new Set(["requests", "keep_listening"]);

/**
 * Picks the book Discover puts in front: the first of the first shelf that
 * suggests something new and has a cover to show. It depends on the stored
 * shelves alone, so wishing for the book does not swap it for another.
 *
 * @param shelves - The shelves, in order.
 * @returns The pick, or `null` when no shelf has a book with a cover.
 */
export function spotlightPick(shelves: readonly DiscoverShelf[]): SpotlightPick | null {
  const covered = (from: readonly DiscoverShelf[], fresh: boolean): SpotlightPick | null => {
    for (const shelf of from) {
      const rec = shelf.items.find((item) => item.cover_path && !(fresh && item.from_request));
      if (rec) return { shelf, rec };
    }
    return null;
  };
  return (
    covered(
      shelves.filter((shelf) => !KNOWN_SHELVES.has(shelf.id)),
      true,
    ) ?? covered(shelves, false)
  );
}

/**
 * What tells a suggestion apart from the others, whichever shelf it is on.
 *
 * @param rec - The suggestion.
 * @returns Its work, or its title and authors.
 */
function bookKey(rec: Recommendation): string {
  return rec.work_id || rec.work_key || `${rec.title}\n${rec.authors ?? ""}`.toLowerCase();
}

/**
 * The shelves under the book in front, without that book at the head of
 * its own shelf. The book that moves up into the shelf's first screen is
 * the next one no other shelf opens with; where the shelf holds no such
 * book, its next one, as leaving a book out would be worse.
 *
 * @param shelves - The shelves, in order.
 * @param pick - The book in front, if any.
 * @returns The shelves to show; one the book was alone on is left out.
 */
export function shelvesUnder(
  shelves: readonly DiscoverShelf[],
  pick: SpotlightPick | null,
): DiscoverShelf[] {
  return shelves.flatMap((shelf) => {
    if (shelf !== pick?.shelf) return [shelf];
    const items = shelf.items.filter((rec) => rec !== pick.rec);
    const openings = new Set(
      shelves
        .filter((other) => other !== shelf)
        .flatMap((other) => other.items.slice(0, FIRST_SCREEN).map(bookKey)),
    );
    const last = FIRST_SCREEN - 1;
    const free = items.findIndex((rec, i) => i >= last && !openings.has(bookKey(rec)));
    if (free > last) items.splice(last, 0, ...items.splice(free, 1));
    return items.length > 0 || shelfHasMore(shelf) ? [{ ...shelf, items }] : [];
  });
}
