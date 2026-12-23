import { Bookmark, Check } from "lucide-react";
import { SampleWideButton } from "@/components/TitleActions";
import { Availability, PriceLine, type ResultHandlers } from "@/components/TitleCard";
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
 * suggested, what it is, its best price, and a sample. Its cover stands at
 * the right and fades into a blurred copy of itself; on an upright phone it
 * stands on top.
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
  const cover = coverSrc(title.cover_path, "full");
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
      className="relative isolate -mx-3 -mt-5 flex items-end overflow-hidden sm:-mx-5 md:min-h-(--spotlight-height)"
    >
      <div
        className="absolute inset-x-0 top-0 -z-10 h-68 overflow-hidden md:h-full landscape:h-full"
        aria-hidden="true"
      >
        {backdrop ? (
          <img
            src={backdrop}
            alt=""
            className="absolute inset-0 h-full w-full scale-125 object-cover opacity-70 blur-3xl"
          />
        ) : null}
        {cover ? (
          <img
            src={cover}
            alt=""
            className="absolute inset-0 h-full w-full object-cover md:left-auto md:aspect-square md:w-auto md:mask-l-from-60% landscape:left-auto landscape:aspect-square landscape:w-auto landscape:mask-l-from-60%"
          />
        ) : null}
        <div className="absolute inset-0 bg-linear-to-t from-paper to-transparent to-60% md:bg-linear-to-r md:from-35% md:to-75% landscape:bg-linear-to-r landscape:from-35% landscape:to-75%" />
      </div>
      <div className="flex w-full max-w-160 flex-col gap-2.5 px-3 pt-52 pb-5 sm:px-5 md:max-w-[min(40rem,60%)] md:py-9 landscape:max-w-[min(40rem,60%)] landscape:pt-5 lg:landscape:py-9">
        <p className="font-semibold text-teal-text">{shelf.title}</p>
        <h2
          id="spotlight-title"
          className="line-clamp-3 font-display text-(length:--spotlight-title) leading-[1.08] font-bold tracking-tight text-balance text-ink"
        >
          {title.title}
        </h2>
        <p className="text-lg text-ink">{title.authors ?? "Unknown author"}</p>
        {about ? (
          <p className="line-clamp-4 text-pretty text-ink max-lg:landscape:line-clamp-2">{about}</p>
        ) : null}
        {facts.length > 0 ? (
          <p className="flex flex-wrap gap-x-4 gap-y-1 text-ink/70 max-lg:landscape:hidden">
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
    </section>
  );
}
