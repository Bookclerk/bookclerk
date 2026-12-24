/**
 * What a book's page reads beyond the library's own record: the stores'
 * card of a book, every site's rating of it, and what other patrons wrote.
 *
 * @module
 */
import {
  fetchRetryingBusy,
  parseJson,
  type QueueWisher,
  type Recommendation,
  type TitleMetaQuery,
} from "@/lib/api";

/** A book as the stores sell it. */
export interface StoreBook {
  /** Whether the library holds the card's work. */
  held: boolean;
  /**
   * Whether it holds the kind of recording the address names: false for a
   * dramatised edition of a book held only as a narration.
   */
  recording_held: boolean;
  /** The book, with the prices the stores gave. */
  card: Recommendation;
}

/** How one store or book site rates a book. */
export interface SourceRating {
  /** The store's or site's plugin id, which also names its icon. */
  source: string;
  /** Its display name, when it is deployed here. */
  name?: string;
  /** Mean overall rating, above 0 and at most 5. */
  overall: number;
  /** Mean narration rating, when it splits its ratings. */
  performance?: number;
  /** Mean story rating, when it splits its ratings. */
  story?: number;
  /** How many people rated it. */
  rating_count: number;
  /** How many wrote a review, when it says. */
  review_count?: number;
}

/** One patron's review, as other patrons read it. */
export interface PatronReview {
  /** Who wrote it. */
  author: QueueWisher;
  /** Its headline. */
  title: string | null;
  /** Its text, plain. */
  text: string;
  /** The writer's overall rating, 0.5 to 5. */
  rating_overall: number | null;
  /** The writer's narration rating, 0.5 to 5. */
  rating_performance: number | null;
  /** The writer's story rating, 0.5 to 5. */
  rating_story: number | null;
  /** When the text last changed (RFC 3339). */
  written_at: string;
}

/** The mean of the stars the patrons' reviews gave, each once three gave one. */
export interface PatronRating {
  /** Mean overall rating; null when fewer than three writers gave one. */
  overall: number | null;
  /** Mean narration rating. */
  performance: number | null;
  /** Mean story rating. */
  story: number | null;
  /** How many writers `overall` averages; 0 while it is null. */
  rating_count: number;
  /** How many writers `performance` averages; 0 while it is null. */
  performance_count: number;
  /** How many writers `story` averages; 0 while it is null. */
  story_count: number;
}

/** One page of a book's patron reviews. */
export interface PatronReviewsPage {
  /** Whether the library shows patrons each other's reviews. */
  enabled: boolean;
  /** Whether the reader shows the others theirs, and so reads theirs. */
  sharing: boolean;
  /** This page's reviews, the newest first. */
  reviews: PatronReview[];
  /** All of the book's patron reviews but the caller's own. */
  total: number;
  /** The stars of all of them. */
  rating: PatronRating;
  /** The 1-based page this is. */
  page: number;
  /** Whether a further page has more. */
  has_more: boolean;
}

/**
 * Reads how the stores list a work.
 *
 * @param workId - The work.
 * @returns The card, and whether the library holds the work.
 */
export async function fetchWorkCard(workId: string): Promise<StoreBook> {
  return parseJson(
    await fetchRetryingBusy(`/api/works/${encodeURIComponent(workId)}/card`, {
      credentials: "include",
    }),
  );
}

/**
 * Reads one store's product as a book.
 *
 * @param store - The storefront's id.
 * @param product - The store's own id for the product.
 * @returns The card, and whether the library holds its work.
 */
export async function fetchStoreBook(store: string, product: string): Promise<StoreBook> {
  return parseJson(
    await fetchRetryingBusy(
      `/api/store-books/${encodeURIComponent(store)}/${encodeURIComponent(product)}`,
      { credentials: "include" },
    ),
  );
}

/**
 * Reads how each store and book site rates a title.
 *
 * @param query - The title and its identifiers.
 * @returns One rating per source, the most rated first.
 */
export async function fetchTitleRatings(query: TitleMetaQuery): Promise<SourceRating[]> {
  const res = await fetch("/api/discover/title-ratings", {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ region: "us", ...query }),
  });
  return (await parseJson<{ sources: SourceRating[] }>(res)).sources;
}

/**
 * Reads what the library's other patrons wrote about a book.
 *
 * @param workId - The work.
 * @param page - The 1-based page.
 * @returns A page of reviews and the totals of all of them.
 */
export async function fetchPatronReviews(workId: string, page = 1): Promise<PatronReviewsPage> {
  return parseJson(
    await fetchRetryingBusy(`/api/works/${encodeURIComponent(workId)}/reviews?page=${page}`, {
      credentials: "include",
    }),
  );
}

/**
 * Saves whether the patron's own reviews are shown to the other patrons.
 *
 * @param on - True to share them; false hides them, and the others' from
 *   the patron.
 */
export async function saveReviewSharing(on: boolean): Promise<void> {
  await parseJson(
    await fetch("/api/sharing/me", {
      method: "PATCH",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ reviews: on }),
    }),
  );
}
