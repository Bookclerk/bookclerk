import { useContext, useMemo, useState, type ReactNode } from "react";
import { Star } from "lucide-react";
import { CoverThumb } from "@/components/CoverThumb";
import { TasteMatch } from "@/components/TasteMatch";
import { PreferencesContext } from "@/components/preferencesContext";
import { StoreLogo } from "@/components/StoreLogo";
import { PlayIconButton, SampleIconButton, WishIconButton } from "@/components/TitleActions";
import { useReached, useTitlePrices } from "@/components/titlePrices";
import { availableThroughLabel, inLibraryLabel, type StoreSearchLayout } from "@/lib/api";
import {
  formatSeriesLabel,
  formatShelfBestPrice,
  splitGenres,
  storeLabel,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import { formatDuration } from "@/lib/libraryFilters";
import { descriptionPlainText } from "@/lib/safeHtml";
import { soldAtText, storePrice, type TitlePrices } from "@/lib/storeSearch";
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

/** Genres a row names; the details have them all. */
const ROW_GENRES = 3;

/**
 * Whether the library holds this very edition, so its price at the stores
 * is of no use and it can be played instead of sampled.
 *
 * @param title - The result.
 * @returns True for a held edition.
 */
function held(title: CatalogTitle): boolean {
  return title.in_library === "this_edition";
}

/**
 * A result's own state: its prices, looked up once it comes near the
 * screen, and the title with them, for its details.
 *
 * @param title - The result.
 * @param near - Whether it has come near the screen.
 * @returns The prices and the title that carries them.
 */
function useResult(title: CatalogTitle, near: boolean): [TitlePrices, CatalogTitle] {
  // As the search found it: details that arrive later do not ask again.
  const [query] = useState(() => ({
    title: title.title,
    authors: title.authors,
    asin: title.asin,
    isbn: title.isbn,
    store_editions: title.store_editions,
  }));
  const [seeds] = useState(() => title.purchase_hints ?? []);
  const prices = useTitlePrices(held(title) ? null : query, seeds, near);
  const priced = useMemo(
    () => (prices.hints.length > 0 ? { ...title, purchase_hints: prices.hints } : title),
    [title, prices.hints],
  );
  return [prices, priced];
}

/**
 * The stores' customer rating of a book: a star and the number.
 *
 * @param props - The result; nothing is drawn for one without a rating.
 */
function CustomerRating({ title, className }: { title: CatalogTitle; className?: string }) {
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
 * How well a result matches the viewer's taste. A book the library holds
 * has none: the search does not say whether the viewer has heard it.
 *
 * @param props - The result.
 */
function ResultMatch({ title }: { title: CatalogTitle }) {
  return held(title) ? null : <TasteMatch match={title.taste_match} />;
}

/**
 * That the library has the book, or that a branch can supply it.
 *
 * @param props - The result, and classes for each line.
 */
function Availability({ title, className }: { title: CatalogTitle; className?: string }) {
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
function StoreLink({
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
function PriceLine({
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
 * @param props - The result, the press, and classes for the heading.
 */
function TitleButton({
  title,
  onOpen,
  wraps = false,
  className,
}: {
  title: CatalogTitle;
  onOpen: () => void;
  wraps?: boolean;
  className?: string;
}) {
  return (
    <h2 className={cn("text-ink", !wraps && "truncate", className)}>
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
    </h2>
  );
}

/**
 * A result's cover, which opens its details for a pointer; the keyboard
 * has the title beside it.
 *
 * @param props - The result, the press, the size to load, and the frame's
 *   classes.
 */
function CoverButton({
  title,
  onOpen,
  size,
  className,
}: {
  title: CatalogTitle;
  onOpen: () => void;
  size: 128 | 360;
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

/** One result, with what pressing it does. */
type ResultProps = ResultHandlers & { title: CatalogTitle };

/**
 * The sample and wishlist buttons, or play for a book the library holds.
 *
 * @param props - The result, its handlers, and classes for the buttons.
 */
function ResultActions({
  title,
  onWishlist,
  onRemoveWishlist,
  onPlay,
  busy,
  className,
}: ResultProps & { className?: string }) {
  if (held(title)) {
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

/**
 * One result as a cover: title, author, the best price or that the library
 * has it, and its rating. The buttons sit over the cover while it is
 * pointed at; a touch screen finds them in the details.
 *
 * @param props - The result and its handlers.
 */
function ResultCover({ title, ...handlers }: ResultProps) {
  const [ref, near] = useReached<HTMLLIElement>();
  const [prices, priced] = useResult(title, near);
  const open = () => handlers.onOpen(priced);
  return (
    <li ref={ref} className="group min-w-0">
      <div className="relative">
        <CoverButton title={title} onOpen={open} size={360} className="aspect-square w-full" />
        <div className="absolute right-2 bottom-2 flex gap-1.5 opacity-0 transition-opacity group-hover:opacity-100 has-focus-visible:opacity-100 [@media(hover:none)]:hidden">
          <ResultActions title={priced} {...handlers} className={overCoverClass} />
        </div>
      </div>
      <TitleButton title={title} onOpen={open} className="mt-2 font-semibold leading-snug" />
      <p className="truncate text-sm text-ink/70">{title.authors ?? "Unknown author"}</p>
      <div className="text-sm">
        <Availability title={title} />
        {held(title) ? null : (
          <div className="flex items-center justify-between gap-2">
            <PriceLine title={title} prices={prices} className="min-w-0 truncate text-ink/75" />
            <ResultMatch title={title} />
          </div>
        )}
        <CustomerRating title={title} className="text-ink" />
      </div>
    </li>
  );
}

/**
 * What a row says of a book beside its people: series, genres, publisher.
 *
 * @param title - The result.
 * @returns The facts in one line, empty without any.
 */
function factsLine(title: CatalogTitle): string {
  const genres = splitGenres(title.genres);
  const more = genres.length - ROW_GENRES;
  return [
    formatSeriesLabel(title.series, title.series_index),
    [...genres.slice(0, ROW_GENRES), ...(more > 0 ? [`+${more}`] : [])].join(", "),
    title.publisher,
  ]
    .filter(Boolean)
    .join(" · ");
}

/**
 * One result as a row: cover, title, who wrote and reads it, what it is
 * about, its rating, length, best price, and its buttons. A narrow list
 * says rating and price under the author.
 *
 * @param props - The result and its handlers.
 */
function ResultRow({ title, ...handlers }: ResultProps) {
  const [ref, near] = useReached<HTMLLIElement>();
  const [prices, priced] = useResult(title, near);
  const open = () => handlers.onOpen(priced);
  const about = descriptionPlainText(title.description);
  const facts = factsLine(title);
  const best = prices.best;
  const price = best ? formatShelfBestPrice(best) : null;
  const others = (title.sources.length || title.store_editions.length) - 1;
  return (
    <li
      ref={ref}
      className="grid grid-cols-[4.5rem_minmax(0,1fr)_auto] items-center gap-x-3 rounded-lg py-2 hover:bg-card-mid @3xl/results:grid-cols-[4.75rem_minmax(0,1fr)_5rem_6rem_8rem_auto] @3xl/results:gap-x-4"
    >
      <CoverButton
        title={title}
        onOpen={open}
        size={360}
        className="h-18 w-18 @3xl/results:h-19 @3xl/results:w-19"
      />
      <div className="min-w-0">
        <TitleButton
          title={title}
          onOpen={open}
          wraps
          className="font-display text-lg font-semibold leading-snug"
        />
        <p className="truncate text-sm text-ink/70">
          {title.authors ?? "Unknown author"}
          {title.narrators ? <span>, read by {title.narrators}</span> : null}
        </p>
        {about ? (
          <p className="hidden truncate text-sm text-ink @3xl/results:block">{about}</p>
        ) : null}
        {facts ? (
          <p className="hidden truncate text-xs text-ink/70 @3xl/results:block">{facts}</p>
        ) : null}
        <p className="flex flex-wrap items-center gap-x-3 text-sm empty:hidden @3xl/results:hidden">
          <CustomerRating title={title} />
          <ResultMatch title={title} />
          {title.length_minutes ? (
            <span className="whitespace-nowrap text-ink/70">
              {formatDuration(title.length_minutes)}
            </span>
          ) : null}
        </p>
        <div className="text-sm font-semibold">
          <Availability title={title} className={held(title) ? "@3xl/results:hidden" : undefined} />
          {held(title) ? null : (
            <PriceLine
              title={title}
              prices={prices}
              className="block truncate text-ink @3xl/results:hidden"
            />
          )}
        </div>
      </div>
      <div className="hidden flex-col items-end justify-self-end text-sm font-semibold text-ink @3xl/results:flex">
        <CustomerRating title={title} />
        <ResultMatch title={title} />
      </div>
      <p className="hidden justify-self-end text-sm text-ink/70 @3xl/results:block">
        {title.length_minutes ? formatDuration(title.length_minutes) : null}
      </p>
      <div className="hidden min-w-0 text-right text-sm @3xl/results:block">
        {held(title) ? (
          <Availability title={title} className="font-semibold" />
        ) : best && price ? (
          <>
            <StoreLink
              url={best.url}
              label={`${price} at ${storeLabel(best.source)}`}
              className="block truncate text-base font-semibold text-ink"
            >
              {price}
            </StoreLink>
            <span className="block truncate text-ink/70">
              {storeLabel(best.source)}
              {others > 0 ? ` and ${others} more` : ""}
            </span>
          </>
        ) : (
          <span className="text-ink/70">{prices.loading ? "…" : soldAtText(title)}</span>
        )}
      </div>
      <div className="flex shrink-0 items-center justify-end max-sm:flex-col @3xl/results:w-22 @3xl/results:pointer-coarse:w-24">
        <ResultActions title={priced} {...handlers} />
      </div>
    </li>
  );
}

/**
 * What one store asks for a book, in the table or beside the store's logo.
 *
 * @param props - The result, the store, and the prices known so far.
 */
function StoreCell({
  title,
  store,
  prices,
}: {
  title: CatalogTitle;
  store: string;
  prices: TitlePrices;
}) {
  const price = storePrice(title, store, prices);
  const name = storeLabel(store);
  switch (price.kind) {
    case "price":
      return (
        <StoreLink
          url={price.url}
          label={`${price.label} at ${name}${price.best ? ", the best price" : ""}`}
          className={cn(
            "inline-block rounded-md px-2 py-1 whitespace-nowrap text-ink tabular-nums",
            price.best && "bg-teal/20 font-semibold",
          )}
        >
          {price.label}
        </StoreLink>
      );
    case "listed":
      return (
        <StoreLink
          url={price.url}
          label={`See store: sold at ${name}`}
          className="inline-block px-2 py-1 whitespace-nowrap text-ink/75"
        >
          {price.url ? "See store" : "Sold"}
        </StoreLink>
      );
    case "waiting":
      return (
        <span className="px-2 text-ink/70">
          <span aria-hidden>…</span>
          <span className="sr-only">Asking {name}</span>
        </span>
      );
    case "absent":
      return <span className="px-2 whitespace-nowrap text-ink/70">Not sold</span>;
  }
}

/**
 * One result as a row of the price table.
 *
 * @param props - The result, the stores with a column, whether matches have
 *   one, and the handlers.
 */
function PriceRow({
  title,
  stores,
  matched,
  ...handlers
}: ResultProps & { stores: readonly string[]; matched: boolean }) {
  const [ref, near] = useReached<HTMLTableRowElement>();
  const [prices, priced] = useResult(title, near);
  const open = () => handlers.onOpen(priced);
  return (
    <tr ref={ref} className="border-b border-ink/10 hover:bg-card-mid">
      <th scope="row" className="w-full max-w-0 py-2 pr-3 text-left font-normal">
        <div className="flex items-center gap-3">
          <CoverButton title={title} onOpen={open} size={128} className="h-14 w-14" />
          <div className="min-w-0">
            <TitleButton title={title} onOpen={open} className="font-display font-semibold" />
            <p className="truncate text-sm text-ink/70">{title.authors ?? "Unknown author"}</p>
            {held(title) ? null : <Availability title={title} className="text-sm" />}
          </div>
        </div>
      </th>
      {matched ? (
        <td className="px-2 text-right">
          <ResultMatch title={title} />
        </td>
      ) : null}
      <td className="px-2 text-right">
        <CustomerRating title={title} />
      </td>
      <td className="px-2 text-right whitespace-nowrap text-ink/75">
        {title.length_minutes ? formatDuration(title.length_minutes) : null}
      </td>
      {held(title) ? (
        <td colSpan={stores.length} className="px-2 text-right text-sm font-semibold">
          <Availability title={title} />
        </td>
      ) : (
        stores.map((store) => (
          <td key={store} className="px-1 text-right">
            <StoreCell title={title} store={store} prices={prices} />
          </td>
        ))
      )}
      <td className="pl-2">
        <div className="flex items-center justify-end">
          <ResultActions title={priced} {...handlers} />
        </div>
      </td>
    </tr>
  );
}

/**
 * One result with every store's price under it, for a screen too narrow
 * for the table.
 *
 * @param props - The result, the stores, and the handlers.
 */
function PriceCard({ title, stores, ...handlers }: ResultProps & { stores: readonly string[] }) {
  const [ref, near] = useReached<HTMLLIElement>();
  const [prices, priced] = useResult(title, near);
  const open = () => handlers.onOpen(priced);
  return (
    <li ref={ref} className="border-b border-ink/10 py-3">
      <div className="flex items-center gap-3">
        <CoverButton title={title} onOpen={open} size={128} className="h-14 w-14" />
        <div className="min-w-0 flex-1">
          <TitleButton
            title={title}
            onOpen={open}
            wraps
            className="font-display text-lg leading-snug font-semibold"
          />
          <p className="truncate text-sm text-ink/70">{title.authors ?? "Unknown author"}</p>
          <p className="flex flex-wrap items-center gap-x-3 text-sm empty:hidden">
            <CustomerRating title={title} />
            <ResultMatch title={title} />
            {title.length_minutes ? (
              <span className="whitespace-nowrap text-ink/70">
                {formatDuration(title.length_minutes)}
              </span>
            ) : null}
          </p>
          <Availability title={title} className="text-sm font-semibold" />
        </div>
        <div className="flex shrink-0">
          <ResultActions title={priced} {...handlers} />
        </div>
      </div>
      {held(title) ? null : (
        <dl className="mt-2 grid grid-cols-[repeat(auto-fit,minmax(6.5rem,1fr))] gap-2 text-sm">
          {stores.map((store) => (
            <div key={store}>
              <dt className="flex items-center gap-1.5 text-xs text-ink/70">
                <StoreLogo source={store} className="h-4 w-4" />
                <span className="truncate">{storeLabel(store)}</span>
              </dt>
              <dd className="-ml-2 pt-0.5">
                <StoreCell title={title} store={store} prices={prices} />
              </dd>
            </div>
          ))}
        </dl>
      )}
    </li>
  );
}

/** What {@link StoreSearchResults} shows. */
export type StoreSearchResultsProps = ResultHandlers & {
  /** The results. */
  titles: readonly CatalogTitle[];
  /** How to show them. */
  layout: StoreSearchLayout;
  /** The stores the price layout compares. */
  stores: readonly string[];
  /** Whether the screen is wide enough for the price table. */
  roomForTable: boolean;
};

/**
 * The results of a store search in the layout the viewer picked.
 *
 * @param props - The results, the layout, and what pressing them does.
 */
export function StoreSearchResults({
  titles,
  layout,
  stores,
  roomForTable,
  ...handlers
}: StoreSearchResultsProps) {
  const hidden = useContext(PreferencesContext)?.tasteMatchShown === false;
  /** Whether any result shows a match: without one its column would be empty. */
  const matched = !hidden && titles.some((title) => !held(title) && title.taste_match != null);
  const each = (Item: (props: ResultProps) => ReactNode) =>
    titles.map((title) => <Item key={title.work_key} title={title} {...handlers} />);
  switch (layout) {
    case "covers":
      return (
        <ul className="grid grid-cols-[repeat(auto-fill,minmax(min(11.5rem,calc(50%-0.5rem)),1fr))] gap-x-4 gap-y-6 sm:gap-x-5">
          {each(ResultCover)}
        </ul>
      );
    case "list":
      return (
        <div className="@container/results">
          <ul className="grid gap-x-10 gap-y-1 @min-[100rem]/results:grid-cols-2">
            {each(ResultRow)}
          </ul>
        </div>
      );
    case "prices":
      return roomForTable ? (
        <div className="relative overflow-x-auto">
          <table className="w-full min-w-[38rem] border-collapse text-sm">
            <caption className="sr-only">What each store asks for each book</caption>
            <thead className="border-b border-ink/15 text-ink/70">
              <tr className="[&>th]:px-2 [&>th]:py-2 [&>th]:font-semibold">
                <th scope="col" className="pl-0! text-left">
                  Book
                </th>
                {matched ? (
                  <th scope="col" className="text-right whitespace-nowrap">
                    For you
                  </th>
                ) : null}
                <th scope="col" className="text-right">
                  Rating
                </th>
                <th scope="col" className="text-right">
                  Length
                </th>
                {stores.map((store) => (
                  <th key={store} scope="col" className="text-right whitespace-nowrap">
                    {storeLabel(store)}
                  </th>
                ))}
                <td />
              </tr>
            </thead>
            <tbody>
              {titles.map((title) => (
                <PriceRow
                  key={title.work_key}
                  title={title}
                  stores={stores}
                  matched={matched}
                  {...handlers}
                />
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <ul>
          {titles.map((title) => (
            <PriceCard key={title.work_key} title={title} stores={stores} {...handlers} />
          ))}
        </ul>
      );
  }
}
