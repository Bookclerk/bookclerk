/**
 * One rating out of many: a book's ratings from every store, book site and
 * the library's patrons, each weighed by how many people gave it.
 *
 * @module
 */
import type { PatronRating, PatronReviewsPage, SourceRating } from "@/lib/bookPage";
import { storeLabel } from "@/lib/catalogTitle";

/** The filter's name for the library's own patrons, which no plugin can have. */
export const PATRONS = "@patrons";

/** Who rated a book, as the ratings filter offers them. */
export interface Rater {
  /** The plugin's id, or {@link PATRONS}. */
  id: string;
  /** The name shown. */
  name: string;
  /** Mean overall rating; null when it has too few stars to average. */
  overall: number | null;
  /** Mean narration rating, when split. */
  performance: number | null;
  /** Mean story rating, when split. */
  story: number | null;
  /** How many people rated. */
  ratings: number;
  /** How many rated the narration; a site that splits its ratings gives one count for all. */
  performanceRatings: number;
  /** How many rated the story, as for the narration. */
  storyRatings: number;
  /** How many wrote a review, when known. */
  reviews: number | null;
}

/** The score of some raters together. */
export interface CombinedRating {
  /** Mean overall rating; null when nobody rated. */
  overall: number | null;
  /** Mean narration rating over the raters that split theirs. */
  performance: number | null;
  /** Mean story rating over the raters that split theirs. */
  story: number | null;
  /** How many people rated. */
  ratings: number;
  /** How many wrote a review, over the raters that say. */
  reviews: number;
}

/**
 * Everyone who rated the book: the library's patrons first, then the
 * stores and book sites in the order given.
 *
 * @param sources - Each site's rating.
 * @param patrons - The patrons' rating and how many reviews they wrote.
 * @returns The raters, without a patrons entry when no patron wrote.
 */
export function ratersOf(
  sources: readonly SourceRating[],
  patrons: { rating: PatronRating; total: number } | null,
): Rater[] {
  const out: Rater[] = [];
  if (patrons && patrons.total > 0) {
    out.push({
      id: PATRONS,
      name: "Patrons",
      overall: patrons.rating.overall,
      performance: patrons.rating.performance,
      story: patrons.rating.story,
      ratings: patrons.rating.rating_count,
      performanceRatings: patrons.rating.performance_count,
      storyRatings: patrons.rating.story_count,
      reviews: patrons.total,
    });
  }
  for (const s of sources) {
    out.push({
      id: s.source,
      name: s.name?.trim() || storeLabel(s.source),
      overall: s.overall,
      performance: s.performance ?? null,
      story: s.story ?? null,
      ratings: s.rating_count,
      performanceRatings: s.rating_count,
      storyRatings: s.rating_count,
      reviews: s.review_count ?? null,
    });
  }
  return out;
}

/**
 * The mean of one score over the raters that have it, weighed by how many
 * people gave each.
 *
 * @param raters - The raters.
 * @param score - Reads the score.
 * @param count - Reads how many gave it.
 * @returns The mean, or null when none has it.
 */
function weighed(
  raters: readonly Rater[],
  score: (r: Rater) => number | null,
  count: (r: Rater) => number,
): number | null {
  let sum = 0;
  let people = 0;
  for (const rater of raters) {
    const value = score(rater);
    const gave = count(rater);
    if (value === null || gave <= 0) continue;
    sum += value * gave;
    people += gave;
  }
  return people > 0 ? sum / people : null;
}

/**
 * The score of some raters together.
 *
 * @param raters - The raters to count.
 * @returns Their combined score.
 */
export function combineRatings(raters: readonly Rater[]): CombinedRating {
  return {
    overall: weighed(
      raters,
      (r) => r.overall,
      (r) => r.ratings,
    ),
    performance: weighed(
      raters,
      (r) => r.performance,
      (r) => r.performanceRatings,
    ),
    story: weighed(
      raters,
      (r) => r.story,
      (r) => r.storyRatings,
    ),
    ratings: raters.reduce((n, r) => n + (r.overall === null ? 0 : r.ratings), 0),
    reviews: raters.reduce((n, r) => n + (r.reviews ?? 0), 0),
  };
}

/**
 * A count as the page writes it, such as `12,840`.
 *
 * @param n - The count.
 * @returns The text.
 */
export function formatCount(n: number): string {
  return new Intl.NumberFormat(undefined, { maximumFractionDigits: 0 }).format(n);
}

/**
 * "12,840 ratings · 1,932 reviews", with what is not known left out.
 *
 * @param rating - The combined score.
 * @returns The line, empty when nobody rated or wrote.
 */
export function countsLine(rating: CombinedRating): string {
  const count = (n: number, one: string, many: string) =>
    `${formatCount(n)} ${n === 1 ? one : many}`;
  return [
    rating.ratings > 0 ? count(rating.ratings, "rating", "ratings") : null,
    rating.reviews > 0 ? count(rating.reviews, "review", "reviews") : null,
  ]
    .filter(Boolean)
    .join(" · ");
}

/**
 * Who else reads a review the patron writes, as its form says it.
 *
 * @param page - The answer that says who shares; null until it is read.
 * @returns The sentences, or null while it is not known.
 */
export function reviewReaders(
  page: Pick<PatronReviewsPage, "enabled" | "sharing"> | null,
): string | null {
  if (!page) return null;
  if (!page.enabled) {
    return "Only you can read what you write: this library does not show patrons each other's reviews.";
  }
  if (!page.sharing) {
    return "Only you can read what you write: you chose not to share your reviews.";
  }
  return "Patrons of this library can read what you write, with your name and your stars. They do not see stars without words.";
}
