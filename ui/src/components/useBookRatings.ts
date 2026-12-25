import { useCallback, useEffect, useRef, useState } from "react";
import {
  fetchTitleReviews,
  type StoreEdition,
  type TitleReview,
  type TitleReviewsSort,
} from "@/lib/api";
import {
  fetchPatronReviews,
  fetchTitleRatings,
  saveReviewSharing,
  type PatronReviewsPage,
  type SourceRating,
} from "@/lib/bookPage";
import { useKeyChanged, useLoad, useNewestRead } from "@/lib/hooks";
import type { TitleDetail } from "@/lib/titleDetail";

/** Reviews one read of a store's reviews asks for. */
const PAGE = 20;

/**
 * Reads how each store and book site rates a book.
 *
 * @param detail - The book; null while nothing is known of it.
 * @returns Each site's rating; null until they answered.
 */
export function useSourceRatings(detail: TitleDetail | null): SourceRating[] | null {
  const key = detail
    ? JSON.stringify({
        title: detail.title,
        authors: detail.authors ?? null,
        asin: detail.asin?.trim() || null,
        isbn: detail.isbn?.trim() || null,
        store_editions: (detail.store_editions ?? []) as StoreEdition[],
      })
    : "";
  const [read, setRead] = useState<SourceRating[] | null>(null);
  useEffect(() => {
    if (!key) return;
    let cancelled = false;
    void fetchTitleRatings(JSON.parse(key) as Parameters<typeof fetchTitleRatings>[0])
      .then((sources) => {
        // The answer for fewer identifiers stands until the fuller one is in.
        if (!cancelled) setRead(sources);
      })
      .catch(() => {
        if (!cancelled) setRead((was) => was ?? []);
      });
    return () => {
      cancelled = true;
    };
  }, [key]);
  return read;
}

/** What a patron who hides their reviews reads of the others'. */
const NOBODYS: Pick<PatronReviewsPage, "reviews" | "total" | "rating" | "has_more"> = {
  reviews: [],
  total: 0,
  rating: {
    overall: null,
    performance: null,
    story: null,
    rating_count: 0,
    performance_count: 0,
    story_count: 0,
  },
  has_more: false,
};

/** The other patrons' reviews of a book, a page at a time. */
export interface PatronReviews {
  /** What was read so far, every page's reviews together; null until read. */
  read: PatronReviewsPage | null;
  /** Whether a page is being read. */
  loading: boolean;
  /** Reads the next page. */
  more: () => Promise<void>;
  /** Shares the patron's own reviews with the others, or stops sharing them. */
  share: (on: boolean) => Promise<void>;
}

/**
 * Reads what the library's other patrons wrote about a book.
 *
 * @param workId - The work, or null for a book that has none.
 * @returns Their reviews.
 */
export function usePatronReviews(workId: string | null): PatronReviews {
  const [read, setRead] = useState<{ workId: string; page: PatronReviewsPage } | null>(null);
  const [loading, setLoading] = useState(false);
  // Any first page read later makes the pages asked for before it stale.
  const newest = useNewestRead();
  const readFirst = useCallback(async () => {
    const current = newest();
    if (!workId) return;
    try {
      const page = await fetchPatronReviews(workId);
      if (current()) setRead({ workId, page });
    } catch {
      // The stores' reviews still show.
    }
  }, [workId, newest]);
  useLoad(readFirst);
  const page = read && read.workId === workId ? read.page : null;
  return {
    read: page,
    loading,
    more: async () => {
      if (!workId || !page?.has_more || loading) return;
      setLoading(true);
      const current = newest();
      try {
        const next = await fetchPatronReviews(workId, page.page + 1);
        if (!current()) return;
        setRead((was) =>
          was?.workId === workId
            ? { workId, page: { ...next, reviews: [...was.page.reviews, ...next.reviews] } }
            : was,
        );
      } catch {
        // The button stays, to try again.
      } finally {
        setLoading(false);
      }
    },
    share: async (on) => {
      await saveReviewSharing(on);
      // The choice stands even if the list cannot be read again. Who hides
      // theirs reads nobody's.
      setRead(
        (was) => was && { ...was, page: { ...was.page, sharing: on, ...(on ? {} : NOBODYS) } },
      );
      await readFirst();
    },
  };
}

/** Audible's reviews of a book, a page at a time. */
export interface AudibleReviews {
  /** The reviews read so far. */
  reviews: TitleReview[];
  /** Which come first. */
  sort: TitleReviewsSort;
  /** Changes which come first, and starts again. */
  setSort: (sort: TitleReviewsSort) => void;
  /** Whether a page is being read. */
  loading: boolean;
  /** Whether there may be more. */
  hasMore: boolean;
  /** Reads the next page. */
  more: () => void;
}

/** Which review this is, for leaving out one read twice. */
function reviewKey(review: TitleReview): string {
  return review.id?.trim() || `${review.author_name}|${review.title}|${review.body}`;
}

/**
 * Reads Audible's reviews of a book. Sorted by most helpful, the first page
 * is the helpful ones and the rest are the most recent: reviews that answer
 * Audible's questions are only in that list.
 *
 * @param asin - The book's ASIN; empty for none.
 * @returns The reviews.
 */
export function useAudibleReviews(asin: string): AudibleReviews {
  const [sort, setSort] = useState<TitleReviewsSort>("MostHelpful");
  const [reviews, setReviews] = useState<TitleReview[]>([]);
  const [loading, setLoading] = useState(asin !== "");
  const [hasMore, setHasMore] = useState(false);
  // The next page to read from the recent list.
  const recent = useRef(1);
  // Bumped when the list starts again, so an older read adds nothing.
  const run = useRef(0);
  if (useKeyChanged(`${asin}|${sort}`)) {
    setReviews([]);
    setHasMore(false);
    setLoading(asin !== "");
  }

  const read = useCallback(
    async (mine: number, sort_by: TitleReviewsSort, page: number) => {
      try {
        let list = sort_by;
        let next = await fetchTitleReviews({ asin, page, page_size: PAGE, sort_by: list });
        if (list === "MostHelpful" && next.reviews.length === 0 && mine === run.current) {
          // Nobody found one helpful yet: the recent ones are all there is.
          list = "MostRecent";
          next = await fetchTitleReviews({ asin, page: 1, page_size: PAGE, sort_by: list });
        }
        if (mine !== run.current) return;
        setReviews((was) => {
          const seen = new Set(was.map(reviewKey));
          return [...was, ...next.reviews.filter((r) => !seen.has(reviewKey(r)))];
        });
        if (list === "MostRecent") recent.current = page + 1;
        setHasMore(list === "MostHelpful" || next.has_more);
      } catch {
        if (mine === run.current) setHasMore(false);
      } finally {
        if (mine === run.current) setLoading(false);
      }
    },
    [asin],
  );
  useEffect(() => {
    run.current += 1;
    recent.current = 1;
    if (asin) void read(run.current, sort, 1);
    return () => {
      run.current += 1;
    };
  }, [asin, sort, read]);

  return {
    reviews,
    sort,
    setSort,
    loading,
    hasMore,
    more: () => {
      if (loading || !hasMore) return;
      setLoading(true);
      void read(run.current, "MostRecent", recent.current);
    },
  };
}
