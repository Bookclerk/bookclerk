import { Bookmark, Check } from "lucide-react";
import { SampleWideButton } from "@/components/TitleActions";
import { Availability, CoverButton, PriceLine, type ResultHandlers } from "@/components/TitleCard";
import { useShelfTitle } from "@/components/shelfTitle";
import { Button } from "@/components/ui/button";
import { coverSrc, type TitleRequest } from "@/lib/api";
import { formatSeriesLabel, splitGenres } from "@/lib/catalogTitle";
import type { SpotlightPick } from "@/lib/discoverShelves";
import { formatDuration } from "@/lib/libraryFilters";
import { descriptionPlainText } from "@/lib/safeHtml";
import { wishlistUuidForRec } from "@/lib/wishMatch";

/**
 * The book Discover puts in front, across the whole page: why it is
 * suggested, what it is, its best price, and a sample. Its whole cover
 * stands on an enlarged, blurred copy of itself that fades into the page:
 * at the right, or on top on an upright phone. Covers carry their title,
 * so the sharp one is never cropped or faded.
 *
 * @param props - The book with its shelf, the viewer's wishes, and what
 *   pressing its parts does.
 */
export function DiscoverSpotlight({
  pick,
  wishlist,
  onOpen,
  onWishlist,
  onRemoveWishlist,
  busy,
}: ResultHandlers & {
  pick: SpotlightPick;
  wishlist: TitleRequest[];
}) {
  const { shelf, rec } = pick;
  const [title, prices] = useShelfTitle(rec, wishlistUuidForRec(wishlist, rec), true);
  const backdrop = coverSrc(title.cover_path, 128);
  const about = descriptionPlainText(title.description);
  const wished = Boolean(title.wishlist_uuid);
  const facts = [
    title.narrators ? `Read by ${title.narrators}` : null,
    title.length_minutes ? formatDuration(title.length_minutes) : null,
    formatSeriesLabel(title.series, title.series_index),
    splitGenres(title.genres)[0],
    title.published_at?.slice(0, 4),
  ].filter(Boolean);
  return (
    <section
      aria-labelledby="spotlight-title"
      className="relative isolate -mx-3 -mt-5 flex min-h-(--spotlight-height) items-center justify-between gap-8 px-3 py-9 sm:-mx-5 sm:px-5 max-md:portrait:min-h-0 max-md:portrait:flex-col max-md:portrait:items-stretch max-md:portrait:gap-5 max-md:portrait:py-5 [@media(height<32.5rem)]:min-h-0 [@media(height<32.5rem)]:py-5"
    >
      {backdrop ? (
        <div
          className="absolute inset-y-0 right-0 -z-10 w-3/4 overflow-hidden mask-b-from-60% max-md:portrait:bottom-auto max-md:portrait:h-68 max-md:portrait:w-full max-md:portrait:mask-b-from-40% md:mask-l-from-10% md:mask-l-to-70% landscape:mask-l-from-10% landscape:mask-l-to-70%"
          aria-hidden="true"
        >
          <img
            src={backdrop}
            alt=""
            className="h-full w-full scale-125 object-cover blur-[clamp(30px,5vw,130px)] saturate-125"
          />
        </div>
      ) : null}
      <div className="flex min-w-0 max-w-[min(40rem,58%)] flex-col gap-2.5 max-md:portrait:max-w-none [@media(height<32.5rem)]:gap-1.5">
        <p className="font-semibold text-teal-text">{shelf.title}</p>
        <h2
          id="spotlight-title"
          className="line-clamp-3 font-display text-(length:--spotlight-title) leading-[1.08] font-bold tracking-tight text-balance text-ink"
        >
          {title.title}
        </h2>
        <p className="text-lg text-ink">{title.authors ?? "Unknown author"}</p>
        {about ? (
          <p className="line-clamp-4 text-pretty text-ink [@media(height<32.5rem)]:line-clamp-2">
            {about}
          </p>
        ) : null}
        {facts.length > 0 ? (
          <p className="flex flex-wrap gap-x-4 gap-y-1 text-ink/70 [@media(height<32.5rem)]:hidden">
            {facts.map((fact) => (
              <span key={fact}>{fact}</span>
            ))}
          </p>
        ) : null}
        <div className="font-semibold">
          <Availability title={title} />
          <PriceLine title={title} prices={prices} className="text-ink" />
        </div>
        <div className="flex flex-wrap gap-2.5 pt-1">
          <SampleWideButton title={title} className="min-h-11 px-4.5" />
          <Button
            variant="secondary"
            className="min-h-11 border-ink/20 bg-card-strong px-4.5 hover:bg-card-mid"
            aria-pressed={wished}
            disabled={busy}
            onClick={() => (wished ? onRemoveWishlist(title) : onWishlist(title))}
          >
            {wished ? (
              <Check className="h-4.5 w-4.5 text-teal-text" aria-hidden />
            ) : (
              <Bookmark className="h-4.5 w-4.5" aria-hidden />
            )}
            {wished ? "On your wishlist" : "Wishlist"}
          </Button>
          <Button variant="ghost" className="min-h-11" onClick={() => onOpen(title)}>
            Open book
          </Button>
        </div>
      </div>
      {title.cover_path ? (
        <CoverButton
          title={title}
          onOpen={() => onOpen(title)}
          size="full"
          className="aspect-square w-(--spotlight-cover) rounded-xl shadow-2xl max-md:portrait:order-first max-md:portrait:w-49 max-md:portrait:self-center [@media(height<32.5rem)]:w-47"
        />
      ) : null}
    </section>
  );
}
