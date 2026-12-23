import { useState } from "react";
import { Users } from "lucide-react";
import { BookOwnReview } from "@/components/BookOwnReview";
import { PatronReviewCard, StoreReviewCard } from "@/components/BookReviewCards";
import { StarRating } from "@/components/StarRating";
import { StoreLogo } from "@/components/StoreLogo";
import { Button } from "@/components/ui/button";
import type { AudibleReviews, PatronReviews } from "@/components/useBookRatings";
import type { OwnState } from "@/components/useOwnState";
import type { TitleReviewsSort } from "@/lib/api";
import {
  combineRatings,
  countsLine,
  formatCount,
  PATRONS,
  reviewReaders,
  type CombinedRating,
  type Rater,
} from "@/lib/bookRatings";
import { cn } from "@/lib/utils";

/** The store whose written reviews the page can show. */
const REVIEWS_FROM = "audible";

/** The big score with its stars, and the narration and story scores. */
function Score({ rating }: { rating: CombinedRating }) {
  if (rating.overall === null) return null;
  const parts = [
    ["Narration", rating.performance],
    ["Story", rating.story],
  ] as const;
  return (
    <div className="flex flex-wrap items-center gap-x-10 gap-y-4">
      <div className="flex items-center gap-4">
        <span className="font-display text-6xl font-semibold leading-none tracking-tight tabular-nums">
          {rating.overall.toFixed(1)}
        </span>
        <div className="space-y-1">
          <StarRating value={rating.overall} starClassName="h-5 w-5" />
          <p className="text-sm text-ink/70">{countsLine(rating)}</p>
        </div>
      </div>
      {parts.some(([, value]) => value !== null) ? (
        <dl className="grid grid-cols-[auto_auto] items-center gap-x-3 gap-y-1.5">
          {parts.map(([label, value]) =>
            value === null ? null : (
              <div key={label} className="contents">
                <dt className="text-ink/70">{label}</dt>
                <dd className="flex items-center gap-2">
                  <StarRating value={value} starClassName="h-4 w-4" />
                  <span className="font-semibold tabular-nums">{value.toFixed(1)}</span>
                </dd>
              </div>
            ),
          )}
        </dl>
      ) : null}
    </div>
  );
}

/** One choice of whose ratings count. */
function RaterChip({
  rater,
  chosen,
  onChoose,
}: {
  rater: Rater | null;
  chosen: boolean;
  onChoose: () => void;
}) {
  return (
    <button
      type="button"
      aria-pressed={chosen}
      onClick={onChoose}
      className={cn(
        "inline-flex min-h-11 shrink-0 items-center gap-2 rounded-xl px-3 py-1.5 ring-1 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal",
        chosen ? "bg-teal/15 ring-2 ring-teal" : "bg-card ring-ink/15 hover:ring-ink/35",
      )}
    >
      {rater === null ? null : rater.id === PATRONS ? (
        <span className="flex h-7 w-7 items-center justify-center rounded-md bg-teal/15 text-teal-text">
          <Users className="h-4 w-4" aria-hidden />
        </span>
      ) : (
        <StoreLogo source={rater.id} className="h-7 w-7 rounded-md" />
      )}
      <span>{rater?.name ?? "Everyone"}</span>
      {rater && rater.overall !== null ? (
        <span className="font-semibold tabular-nums">{rater.overall.toFixed(1)}</span>
      ) : null}
      {rater ? (
        <span className="text-sm tabular-nums text-ink/70">
          {formatCount(rater.overall === null ? (rater.reviews ?? 0) : rater.ratings)}
          <span className="sr-only">
            {rater.overall === null ? " reviews" : " ratings"}
          </span>
        </span>
      ) : null}
    </button>
  );
}

/** Classes of the columns reviews flow in: as many as fit. */
const COLUMNS = "columns-[19rem] gap-x-4";

/** Props of {@link BookRatings}. */
export interface BookRatingsProps {
  /** Everyone who rated the book. */
  raters: Rater[];
  /** The other patrons' reviews. */
  patrons: PatronReviews;
  /** Audible's reviews. */
  audible: AudibleReviews;
  /** The patron's own state, when they can keep one. */
  own: OwnState | null;
  /** The one store a ticked review is also posted on, when there is one. */
  store: string | null;
}

/**
 * "Ratings and reviews": one score out of every store's, book site's and
 * the patrons' ratings, which can be narrowed to one of them; then the
 * patron's own, the other patrons' reviews, and the stores'.
 *
 * @param props - See {@link BookRatingsProps}.
 */
export function BookRatings({ raters, patrons, audible, own, store }: BookRatingsProps) {
  const [picked, setPicked] = useState<string | null>(null);
  // One that is gone since (a fuller answer left it out) counts everyone.
  const only = raters.find((r) => r.id === picked) ?? null;
  const rating = combineRatings(only ? [only] : raters);
  const showPatrons = !only || only.id === PATRONS;
  const showStore = !only || only.id === REVIEWS_FROM;
  const written = patrons.read?.reviews ?? [];
  const nothing =
    raters.length === 0 && written.length === 0 && audible.reviews.length === 0 && !audible.loading;
  if (nothing && !own) return null;
  return (
    <section
      id="ratings"
      tabIndex={-1}
      className="scroll-mt-4 space-y-5 outline-none"
      aria-labelledby="book-ratings"
    >
      <h2 id="book-ratings" className="font-display text-2xl font-semibold">
        Ratings and reviews
      </h2>
      <Score rating={rating} />
      {raters.length > 1 ? (
        <div role="group" aria-label="Whose ratings count" className="flex flex-wrap gap-2">
          <RaterChip rater={null} chosen={!only} onChoose={() => setPicked(null)} />
          {raters.map((r) => (
            <RaterChip
              key={r.id}
              rater={r}
              chosen={only?.id === r.id}
              onChoose={() => setPicked(only?.id === r.id ? null : r.id)}
            />
          ))}
        </div>
      ) : null}
      {own ? <BookOwnReview own={own} store={store} readers={reviewReaders(patrons.read)} /> : null}
      {showPatrons && written.length > 0 ? (
        <div className="space-y-3">
          <h3 className="font-display text-lg font-semibold">From patrons of this library</h3>
          <div className={COLUMNS}>
            {written.map((review, i) => (
              <PatronReviewCard
                key={`${review.author.user_id ?? review.author.identity_id ?? i}`}
                review={review}
              />
            ))}
          </div>
          {patrons.read?.has_more ? (
            <Button
              variant="secondary"
              disabled={patrons.loading}
              onClick={() => void patrons.more()}
            >
              {patrons.loading ? "Loading…" : "More from patrons"}
            </Button>
          ) : null}
        </div>
      ) : null}
      {showStore && (audible.reviews.length > 0 || audible.loading) ? (
        <div className="space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
            <h3 className="font-display text-lg font-semibold">From Audible listeners</h3>
            <select
              aria-label="Sort Audible's reviews"
              value={audible.sort}
              onChange={(e) => audible.setSort(e.target.value as TitleReviewsSort)}
              className="min-h-10 rounded-md border border-ink/20 bg-card px-2.5 text-sm focus:outline-none focus-visible:ring-2 focus-visible:ring-teal/40"
            >
              <option value="MostHelpful">Most helpful</option>
              <option value="MostRecent">Most recent</option>
            </select>
          </div>
          <div className={COLUMNS}>
            {audible.reviews.map((review, i) => (
              <StoreReviewCard
                key={review.id ?? `${review.author_name ?? "review"}-${i}`}
                review={review}
                store="Audible"
              />
            ))}
          </div>
          {audible.loading && audible.reviews.length === 0 ? (
            <p role="status" className="text-sm text-ink/70">
              Loading reviews…
            </p>
          ) : null}
          {audible.reviews.length > 0 && audible.hasMore ? (
            <Button variant="secondary" disabled={audible.loading} onClick={audible.more}>
              {audible.loading ? "Loading…" : "More reviews"}
            </Button>
          ) : null}
        </div>
      ) : null}
      {only && !showPatrons && !showStore ? (
        <p className="text-sm text-ink/70">
          {only.name} shares its ratings here, not what people wrote.
        </p>
      ) : null}
    </section>
  );
}
