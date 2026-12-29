/**
 * What the players show besides the book itself: the other patrons in it,
 * what is up next, the next book of its series, and where the listener
 * stopped before. The views take it as one object, so a story can give
 * them a fixed one.
 *
 * @module
 */
import type {
  EntityKind,
  createWishlistItem,
  EntityLink,
  PurchaseHint,
  Recommendation,
  SeriesEntry,
  SeriesPage,
  WorkSummary,
} from "@/lib/api";
import type { BookRoute, BookSeed } from "@/lib/bookRoute";
import { formatShelfBestPrice } from "@/lib/catalogTitle";
import type { EditionPatrons, HeardPlace } from "@/lib/playback";
import type { EarlierPlace } from "@/lib/player";
import { whenText } from "@/lib/playerNow";
import { rowOffersPlay } from "@/lib/playTarget";
import type { SampleOffer } from "@/lib/samplePlayer";
import type { TitleDetail } from "@/lib/titleDetail";

/** The book after the one playing in its series. */
export interface NextInSeries {
  /** The series. */
  series: EntityLink;
  /** The entry's work. */
  workId: string;
  /** Its title. */
  title: string;
  /** Its cover's same-origin path. */
  coverPath: string | null;
  /** The book, when the library holds it, its audio downloaded or not. */
  held: WorkSummary | null;
  /** The store's card, when the library does not hold it. */
  card: Recommendation | null;
  /** Whether the listener already wished for it. */
  wished: boolean;
}

/** Everything the players load around the book. */
export interface PlayerExtras {
  /** The other patrons in the book; `null` until read or when unreadable. */
  patrons: EditionPatrons | null;
  /** The books up next; `null` until read. */
  upNext: WorkSummary[] | null;
  /** The next book of the series; `null` with none. */
  nextInSeries: NextInSeries | null;
  /** Where the listener stopped in earlier sittings, the latest first. */
  heard: HeardPlace[];
  /** The book's series, for the link to its page. */
  series: EntityLink | null;
  /** The book's first author, for the link to their page. */
  author: EntityLink | null;
  /** The time the page shows days against, in milliseconds since 1970. */
  today: number;
}

/** Nothing loaded. */
export const NO_EXTRAS: PlayerExtras = {
  patrons: null,
  upNext: null,
  nextInSeries: null,
  heard: [],
  series: null,
  author: null,
  today: 0,
};

/** What the players can ask for beyond the engine's own commands. */
export interface PlayerActions {
  /**
   * Plays a book now.
   *
   * @param workId - The book.
   */
  playNow(workId: string): Promise<void>;
  /**
   * Puts a book at the front of Up next.
   *
   * @param workId - The book.
   */
  playNext(workId: string): Promise<void>;
  /**
   * Moves a book in Up next.
   *
   * @param workId - The book.
   * @param to - Its new place, from 0.
   */
  move(workId: string, to: number): Promise<void>;
  /**
   * Takes a book out of Up next.
   *
   * @param workId - The book.
   */
  remove(workId: string): Promise<void>;
  /**
   * Plays the next book's sample.
   *
   * @param next - The book.
   */
  sample(next: NextInSeries): Promise<void>;
  /**
   * Adds the next book to the wishlist.
   *
   * @param next - The book.
   */
  wish(next: NextInSeries): Promise<void>;
  /**
   * Shows or hides the listener's place to the others.
   *
   * @param on - True to show it.
   */
  shareMyPlace(on: boolean): Promise<void>;
  /**
   * Opens a series' or a person's page.
   *
   * @param kind - Which.
   * @param id - Its id.
   */
  openEntity(kind: EntityKind, id: string): void;
  /**
   * Opens a book's page.
   *
   * @param book - The book.
   * @param seed - What is known of it already.
   */
  openBook(book: BookRoute, seed?: BookSeed): void;
}

/**
 * The series entry after a book.
 *
 * @param page - The series page.
 * @param workId - The book playing.
 * @returns The next one that is held or offered; `null` with none.
 */
export function nextInSeries(page: SeriesPage, workId: string): NextInSeries | null {
  const at = page.entries.findIndex((entry) => entry.work_id === workId);
  if (at < 0) return null;
  // A book split over several entries is not next to itself.
  const next = page.entries
    .slice(at + 1)
    .find((entry: SeriesEntry) => entry.work_id !== workId && (entry.held ?? entry.card));
  if (!next) return null;
  return {
    series: { id: page.id, name: page.name },
    workId: next.work_id,
    title: next.held?.title ?? next.card?.title ?? "",
    coverPath: next.held?.cover_path ?? next.card?.cover_path ?? null,
    held: next.held ?? null,
    card: next.card ?? null,
    wished: next.wished,
  };
}

/**
 * The line under the next book of a series.
 *
 * @param next - The book.
 * @returns Whether it is here and can be played, else its lowest price,
 *   else that it is not here.
 */
export function nextLine(next: NextInSeries): string {
  if (next.held) {
    return rowOffersPlay(next.held) ? "In the library" : "In the library, no audio here yet";
  }
  const price = bestOffer(next.card?.purchase_hints ?? [])?.label;
  return price ? `Not in the library, ${price}` : "Not in the library";
}

/** An earlier place as the History list shows it. */
export interface HistoryRow {
  /** A key for the list. */
  key: string;
  /** The place, on the timeline that plays. */
  positionMs: number;
  /** When and how the listener left it. */
  words: string;
}

/** Why a place in this visit was left, after its time. */
const LEFT: Record<EarlierPlace["because"], string> = {
  chapter: "before you changed chapter",
  bookmark: "before you went to a bookmark",
  timeline: "before you moved on the timeline",
  history: "before you went to an earlier place",
  sleep: "when the sleep timer stopped it",
};

/**
 * What a player in the history is called after "on".
 *
 * @param place - The place.
 * @returns The words; empty when it does not say.
 */
function onPlayer(place: HeardPlace): string {
  if (place.player === "desktop") return ", on the desktop app";
  const name = place.player_name.trim();
  if (place.player === "web") {
    const browser = /^Web \((.+)\)$/.exec(name)?.[1];
    return browser ? `, in ${browser}` : ", in a browser";
  }
  return name ? `, on ${name}` : ", in a player app";
}

/**
 * The places the listener can go back to: those left in this visit, then
 * where earlier sittings stopped, the latest first.
 *
 * @param earlier - The places left in this visit.
 * @param heard - Where earlier sittings stopped.
 * @param today - The time now, in milliseconds since 1970.
 * @param locale - The words' language; left out, the browser's.
 * @returns The rows.
 */
export function historyRows(
  earlier: readonly EarlierPlace[],
  heard: readonly HeardPlace[],
  today: number,
  locale?: string,
): HistoryRow[] {
  return [
    ...earlier.map((place, index) => ({
      key: `here-${place.at}-${index}`,
      positionMs: place.positionMs,
      words: `${whenText(place.at, today, locale)}, ${LEFT[place.because]}`,
      at: place.at,
    })),
    ...heard.map((place) => ({
      key: place.session_id,
      positionMs: place.position_ms,
      words: `${whenText(Date.parse(place.at), today, locale)}${onPlayer(place)}`,
      at: Date.parse(place.at),
    })),
  ]
    .sort((a, b) => b.at - a.at)
    .map(({ key, positionMs, words }) => ({ key, positionMs, words }));
}

/** What a wish is made from: a store card, or a title's details. */
export type Wishable = Pick<TitleDetail, "title"> &
  Partial<
    Pick<
      TitleDetail,
      | "authors"
      | "asin"
      | "isbn"
      | "store_editions"
      | "purchase_hints"
      | "cover_url"
      | "description"
      | "subtitle"
      | "narrators"
      | "series"
      | "series_index"
      | "publisher"
      | "length_minutes"
      | "published_at"
      | "language"
    >
  > & {
    /** The genres, comma separated. */
    genres?: string | null;
  };

/**
 * The wish for a book the library lacks.
 *
 * @param card - What is known of it.
 * @returns The body {@link createWishlistItem} takes.
 */
export function wishFrom(card: Wishable): Parameters<typeof createWishlistItem>[0] {
  return {
    title: card.title,
    authors: card.authors ?? undefined,
    asin: card.asin ?? undefined,
    isbn: card.isbn ?? undefined,
    store_editions: card.store_editions,
    purchase_hints: card.purchase_hints,
    cover_url: card.cover_url,
    description: card.description,
    subtitle: card.subtitle,
    narrators: card.narrators,
    series: card.series,
    series_index: card.series_index,
    publisher: card.publisher,
    length_minutes: card.length_minutes,
    published_at: card.published_at,
    genres: card.genres,
    language: card.language,
    notes: "Wishlisted from the player",
  };
}

/**
 * The best price among a title's store links, with the page that has it.
 *
 * @param hints - The store links.
 * @returns The price as written and its page; `null` when none has both.
 */
export function bestOffer(hints: readonly PurchaseHint[]): SampleOffer["price"] {
  const offers = hints.flatMap((hint) => {
    const label = formatShelfBestPrice(hint);
    if (!label || !hint.url) return [];
    const cents = hint.member_price_cents ?? hint.price_cents ?? Number.POSITIVE_INFINITY;
    return [{ label, url: hint.url, cents }];
  });
  offers.sort((a, b) => (a.cents === b.cents ? 0 : a.cents - b.cents));
  const best = offers[0];
  return best ? { label: best.label, url: best.url } : null;
}
