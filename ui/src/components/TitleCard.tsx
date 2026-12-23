import type { ReactNode } from "react";
import { Star } from "lucide-react";
import { CoverThumb } from "@/components/CoverThumb";
import { TasteMatch } from "@/components/TasteMatch";
import { PlayIconButton, SampleIconButton, WishIconButton } from "@/components/TitleActions";
import { availableThroughLabel, inLibraryLabel } from "@/lib/api";
import { formatShelfBestPrice, storeLabel, type CatalogTitle } from "@/lib/catalogTitle";
import { heldEdition, soldAtText, type TitlePrices } from "@/lib/storeSearch";
import { cn } from "@/lib/utils";

/** What pressing the parts of a result does. */
export type ResultHandlers = {
  /** Opens its details. */
  onOpen: (title: CatalogTitle) => void;
  /** Wishes for it. */
  onWishlist: (title: CatalogTitle) => void;
  /** Takes the wish back. */
  onRemoveWishlist: (title: CatalogTitle) => void;
  /** Plays the library's copy; absent for a viewer with nothing to play as. */
  onPlay?: (title: CatalogTitle) => void;
  /** Whether a wish is being saved. */
  busy: boolean;
};

/**
 * The stores' customer rating of a book: a star and the number.
 *
 * @param props - The result; nothing is drawn for one without a rating.
 */
export function CustomerRating({ title, className }: { title: CatalogTitle; className?: string }) {
  if (title.rating_overall == null) return null;
  const rating = title.rating_overall.toFixed(1);
  return (
    <span className={cn("inline-flex items-center gap-1.5 tabular-nums", className)}>
      <Star className="h-3.5 w-3.5 fill-current" aria-hidden />
      {rating}
      <span className="sr-only"> out of 5 stars</span>
    </span>
  );
}

/**
 * How well a book of the stores matches the viewer's taste. A book the
 * library holds has none: its store listing does not say whether the viewer
 * has heard it.
 *
 * @param props - The book, and whether to write the meaning out.
 */
export function ResultMatch({ title, words }: { title: CatalogTitle; words?: boolean }) {
  return heldEdition(title) ? null : <TasteMatch match={title.taste_match} words={words} />;
}

/**
 * That the library has the book, or that a branch can supply it.
 *
 * @param props - The result, and classes for each line.
 */
export function Availability({ title, className }: { title: CatalogTitle; className?: string }) {
  const lines = [
    inLibraryLabel(title.in_library, title.library_languages),
    availableThroughLabel(title.available_through),
  ].filter((line) => line !== null);
  return lines.map((line) => (
    <span key={line} className={cn("block truncate text-teal-text", className)} title={line}>
      {line}
    </span>
  ));
}

/**
 * A price that opens the store's page for the book, or plain text where
 * there is no page to open.
 *
 * @param props - The page's address, a name for screen readers, and the text.
 */
export function StoreLink({
  url,
  label,
  className,
  children,
}: {
  url: string | null | undefined;
  label: string;
  className?: string;
  children: ReactNode;
}) {
  if (!url) return <span className={className}>{children}</span>;
  return (
    <a
      href={url}
      target="_blank"
      rel="noreferrer"
      aria-label={`${label} (opens the store)`}
      className={cn(
        "rounded-sm hover:underline focus-visible:outline-2 focus-visible:outline-teal",
        className,
      )}
    >
      {children}
    </a>
  );
}

/**
 * The best price in one line: `$3.99 at Chirp`.
 *
 * @param props - The result, its prices, and classes for the line.
 */
export function PriceLine({
  title,
  prices,
  className,
}: {
  title: CatalogTitle;
  prices: TitlePrices;
  className?: string;
}) {
  const price = prices.best ? formatShelfBestPrice(prices.best) : null;
  if (price && prices.best) {
    const text = `${price} at ${storeLabel(prices.best.source)}`;
    return (
      <StoreLink url={prices.best.url} label={text} className={className}>
        {text}
      </StoreLink>
    );
  }
  return <span className={className}>{prices.loading ? "…" : soldAtText(title)}</span>;
}

/**
 * A result's name, which opens its details.
 *
 * @param props - The result, the press, whether a long name takes two
 *   lines, and the heading's level and classes.
 */
export function TitleButton({
  title,
  onOpen,
  wraps = false,
  level = 2,
  className,
}: {
  title: CatalogTitle;
  onOpen: () => void;
  wraps?: boolean;
  level?: 2 | 3;
  className?: string;
}) {
  const Heading = level === 2 ? "h2" : "h3";
  return (
    <Heading className={cn("text-ink", !wraps && "truncate", className)}>
      <button
        type="button"
        className={cn(
          wraps ? "line-clamp-2 @3xl/results:line-clamp-1" : "truncate",
          "max-w-full rounded-sm text-left hover:underline focus-visible:outline-2 focus-visible:outline-teal",
        )}
        onClick={onOpen}
        title={title.title}
      >
        {title.title}
      </button>
    </Heading>
  );
}

/**
 * A result's cover, which opens its details for a pointer; the keyboard
 * has the title beside it.
 *
 * @param props - The result, the press, the size to load, and the frame's
 *   classes.
 */
export function CoverButton({
  title,
  onOpen,
  size,
  className,
}: {
  title: CatalogTitle;
  onOpen: () => void;
  size: 128 | 360 | "full";
  className: string;
}) {
  return (
    <button
      type="button"
      tabIndex={-1}
      className={cn("block shrink-0 overflow-hidden rounded-lg", className)}
      onClick={onOpen}
      aria-label={`Open details for ${title.title}`}
    >
      <CoverThumb path={title.cover_path} size={size} className="h-full w-full" />
    </button>
  );
}

/**
 * The sample and wishlist buttons, or play for a book the library holds.
 *
 * @param props - The result, its handlers, and classes for the buttons.
 */
export function ResultActions({
  title,
  onWishlist,
  onRemoveWishlist,
  onPlay,
  busy,
  className,
}: ResultHandlers & { title: CatalogTitle; className?: string }) {
  if (heldEdition(title)) {
    return onPlay && title.library_work_id ? (
      <PlayIconButton title={title} onPlay={() => onPlay(title)} className={className} />
    ) : null;
  }
  return (
    <>
      <SampleIconButton title={title} className={className} />
      <WishIconButton
        title={title}
        busy={busy}
        onWishlist={onWishlist}
        onRemoveWishlist={onRemoveWishlist}
        className={className}
      />
    </>
  );
}

/** A round button over a cover, for a pointer or the keyboard only. */
const overCoverClass =
  "rounded-full bg-ink text-paper shadow-md hover:bg-ink-soft focus-visible:outline-offset-2 [&_svg]:text-paper";

/** What {@link TitleCard} shows. */
export type TitleCardProps = ResultHandlers & {
  /** The book. */
  title: CatalogTitle;
  /** What the stores ask for it. */
  prices: TitlePrices;
  /** The level of its heading, under the page's or a shelf's. */
  level: 2 | 3;
  /** Whether to show the stores' customer rating. */
  rating?: boolean;
  /** More lines under the price. */
  children?: ReactNode;
};

/**
 * A book from the stores as a cover with its title, author, and the best
 * price or that the library has it. The buttons sit over the cover while it
 * is pointed at; a touch screen finds them in the details.
 *
 * @param props - The book, its prices, and what pressing its parts does.
 */
export function TitleCard({
  title,
  prices,
  level,
  rating = false,
  children,
  ...handlers
}: TitleCardProps) {
  const open = () => handlers.onOpen(title);
  return (
    <>
      <div className="group relative">
        <CoverButton title={title} onOpen={open} size={360} className="aspect-square w-full" />
        <div className="absolute right-2 bottom-2 flex gap-1.5 opacity-0 transition-opacity group-hover:opacity-100 has-focus-visible:opacity-100 [@media(hover:none)]:hidden">
          <ResultActions title={title} {...handlers} className={overCoverClass} />
        </div>
      </div>
      <TitleButton
        title={title}
        onOpen={open}
        level={level}
        className="mt-2 font-semibold leading-snug"
      />
      <p className="truncate text-sm text-ink/70">{title.authors ?? "Unknown author"}</p>
      <div className="text-sm">
        <Availability title={title} />
        {heldEdition(title) ? null : (
          <div className="flex items-center justify-between gap-2">
            <PriceLine title={title} prices={prices} className="min-w-0 truncate text-ink/75" />
            <ResultMatch title={title} />
          </div>
        )}
        {rating ? <CustomerRating title={title} className="text-ink" /> : null}
        {children}
      </div>
    </>
  );
}
