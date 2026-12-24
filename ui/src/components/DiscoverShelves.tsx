import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, Loader2 } from "lucide-react";
import { TitleCard, type ResultHandlers } from "@/components/TitleCard";
import { useShelfTitle } from "@/components/shelfTitle";
import { Button } from "@/components/ui/button";
import { WisherAvatars } from "@/components/WisherAvatars";
import {
  ApiError,
  fetchDiscoverShelf,
  type DiscoverLayout,
  type DiscoverShelf,
  type Recommendation,
  type ShelfSort,
  type TitleRequest,
} from "@/lib/api";
import { formatSeriesLabel, preferCatalogLanguageOrder } from "@/lib/catalogTitle";
import {
  appendShelfPage,
  orderRowKeepingFirstScreen,
  shelfHasMore,
  shelfSorts,
} from "@/lib/discoverShelves";
import { useKeyChanged, useLoadOn } from "@/lib/hooks";
import { formatDuration } from "@/lib/libraryFilters";
import { CoversNearScreen, watchNearScreen } from "@/lib/nearScreen";
import { descriptionPlainText } from "@/lib/safeHtml";
import { cn } from "@/lib/utils";
import { wishlistUuidForRec } from "@/lib/wishMatch";

/**
 * Cards a shelf adds at a time as it scrolls sideways. A shelf on screen
 * prices every card it has added in one go, so this is also the size of
 * the lookup batch a sideways scroll sends.
 */
const SHELF_CHUNK = 8;

/** The width of a card on a shelf. */
const cardWidthClass = "w-35 shrink-0 sm:w-[calc(10.25rem+var(--cover-growth))]";

/** A shelf's cards in one line that runs to both edges of the page. */
const rowClass =
  "-mx-3 flex gap-3.5 scroll-px-3 px-3 pb-2 sm:-mx-5 sm:gap-5 sm:scroll-px-5 sm:px-5";

/** Cards drawn for each shelf while loading: more than the widest screen shows. */
const PLACEHOLDER_CARDS = 24;

/** Shelves drawn while loading, enough to reach the bottom of a tall window. */
const PLACEHOLDER_SHELVES = 6;

/**
 * What Discover shows until its shelves are in: their outline across the
 * whole window, with the book in front when the layout has one, so nothing
 * moves when they arrive.
 *
 * @param props - The layout, and what is being waited for.
 */
export function ShelvesPlaceholder({
  layout,
  children,
}: {
  layout: DiscoverLayout;
  children: string;
}) {
  const bar = "animate-pulse rounded-md bg-ink/6 motion-reduce:animate-none";
  return (
    <div aria-busy="true" className="space-y-8">
      <p className="text-sm text-ink/70" role="status">
        {children}
      </p>
      {layout === "spotlight" ? (
        <div className={cn(bar, "min-h-(--spotlight-height) w-full")} aria-hidden="true" />
      ) : null}
      {Array.from({ length: PLACEHOLDER_SHELVES }, (_, row) => (
        <div key={row} className="space-y-3" aria-hidden="true">
          <div className={cn(bar, "h-7 w-64 max-w-full")} />
          <div className={cn(rowClass, "overflow-hidden")}>
            {Array.from({ length: PLACEHOLDER_CARDS }, (_, card) => (
              <div key={card} className={cardWidthClass}>
                <div className={cn(bar, "aspect-square w-full rounded-lg")} />
                <div className={cn(bar, "mt-2 h-4 w-4/5")} />
                <div className={cn(bar, "mt-1.5 h-3.5 w-3/5")} />
                <div className={cn(bar, "mt-1.5 h-3.5 w-2/5")} />
              </div>
            ))}
          </div>
        </div>
      ))}
    </div>
  );
}

/**
 * One Discover row: the first titles of a shelf, scrolled sideways, and a
 * See all link when the shelf holds more.
 */
export function ShelfSection({
  shelf,
  wishlist,
  handlers,
  onSeeAll,
}: {
  shelf: DiscoverShelf;
  /** The viewer's wishes, for the ones among the cards. */
  wishlist: TitleRequest[];
  /** What pressing a card's parts does. */
  handlers: ResultHandlers;
  /** Opens the shelf's See all view. */
  onSeeAll: () => void;
}) {
  const more = shelfHasMore(shelf);
  const [visible, setVisible] = useState(SHELF_CHUNK);
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const sectionRef = useRef<HTMLElement | null>(null);
  // Once the shelf comes near the screen, every card it has added looks up
  // its prices and details at the same moment, so they share one batch
  // instead of one request per card as each slides into view.
  // (Without IntersectionObserver every shelf is active from the start.)
  const [active, setActive] = useState(() => typeof IntersectionObserver === "undefined");

  useEffect(() => {
    const el = sectionRef.current;
    if (!el || active) return;
    // Half a screen below the fold: the next shelf down is priced before
    // the viewer reaches it.
    return watchNearScreen(el, 0.5, (near) => {
      if (near) setActive(true);
    });
  }, [active]);

  // The preferred language first, without moving a title across the row's
  // first screen, which the server kept unique across rows.
  const orderedItems = useMemo(
    () => orderRowKeepingFirstScreen(shelf.items, (items) => preferCatalogLanguageOrder(items)),
    [shelf.items],
  );

  // Another shelf, or one that grew or shrank, shows its first chunk again.
  const chunkReset = useKeyChanged(`${shelf.id}|${orderedItems.length}`);
  if (chunkReset) setVisible(SHELF_CHUNK);

  useEffect(() => {
    const el = scrollerRef.current;
    if (!el) return;
    // Keep at least a screen's width of cards past the visible ones: add the
    // next chunk (and so send its lookup batch) once less than that is left,
    // so its prices are in before it slides into view.
    const onScroll = () => {
      if (el.scrollLeft + 2 * el.clientWidth >= el.scrollWidth) {
        setVisible((n) => Math.min(n + SHELF_CHUNK, orderedItems.length));
      }
    };
    // A wide screen may show the whole first chunk; top the buffer up now.
    onScroll();
    el.addEventListener("scroll", onScroll, { passive: true });
    return () => el.removeEventListener("scroll", onScroll);
  }, [orderedItems.length, visible]);

  const items = orderedItems.slice(0, visible);

  return (
    <section ref={sectionRef} className="space-y-3">
      <div className="flex items-end justify-between gap-4">
        <div className="min-w-0">
          <h2 className="font-display text-xl font-semibold text-ink">{shelf.title}</h2>
          {shelf.subtitle ? <p className="text-sm text-ink/70">{shelf.subtitle}</p> : null}
        </div>
        {more ? (
          <button
            type="button"
            onClick={onSeeAll}
            className="-mr-2 inline-flex shrink-0 items-center gap-1 rounded-md px-2 py-1.5 text-sm font-semibold text-ink hover:bg-ink/5 focus-visible:outline-2 focus-visible:outline-teal"
            aria-label={`See all ${shelf.total ?? ""} in ${shelf.title}`}
          >
            See all
            <ChevronRight className="h-4 w-4" aria-hidden />
          </button>
        ) : null}
      </div>
      <div ref={scrollerRef} className={cn(rowClass, "relative snap-x overflow-x-auto")}>
        {items.map((rec, i) => (
          <ShelfCard
            key={`${shelf.id}-${rec.asin ?? rec.isbn ?? rec.title}-${i}`}
            rec={rec}
            wishlistUuid={wishlistUuidForRec(wishlist, rec)}
            active={active}
            level={3}
            className={cn(cardWidthClass, "snap-start")}
            {...handlers}
          />
        ))}
        {visible < orderedItems.length ? (
          <div className="flex w-8 shrink-0 items-center justify-center text-xs text-ink/35">…</div>
        ) : more ? (
          <button
            type="button"
            onClick={onSeeAll}
            className={cn(
              cardWidthClass,
              "flex aspect-square snap-start flex-col items-center justify-center gap-1 rounded-lg border border-dashed border-ink/20 text-sm font-semibold text-teal-text hover:bg-teal/5 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal",
            )}
          >
            <ChevronRight className="h-5 w-5" aria-hidden />
            See all {shelf.total}
          </button>
        ) : null}
      </div>
    </section>
  );
}

/** Titles a See all view loads at a time. */
const SEE_ALL_PAGE = 48;

/**
 * A shelf's See all view: every title it holds as a grid, in pages, in the
 * order the viewer picks.
 */
export function ShelfSeeAll({
  shelfId,
  fallbackTitle,
  wishlist,
  sort,
  onSort,
  onBack,
  wantedBook,
  onWantedBook,
  handlers,
}: {
  shelfId: string;
  /** The row's heading, shown until the first page answers. */
  fallbackTitle: string | undefined;
  /** The viewer's wishes, for the ones among the cards. */
  wishlist: TitleRequest[];
  /** The order, which the address keeps. */
  sort: ShelfSort;
  /** Changes it. */
  onSort: (next: ShelfSort) => void;
  onBack: () => void;
  /** The `work_key` of a book the address has open; null for none. */
  wantedBook: string | null;
  /** Opens its details once it is on the shelf; null when it is not. */
  onWantedBook: (rec: Recommendation | null) => void;
  /** What pressing a card's parts does. */
  handlers: ResultHandlers;
}) {
  const [shelf, setShelf] = useState<DiscoverShelf | null>(null);
  const [items, setItems] = useState<Recommendation[]>([]);
  const [nextOffset, setNextOffset] = useState<number | null>(0);
  // Page zero is read as the view opens.
  const [loading, setLoading] = useState(true);
  const [failure, setFailure] = useState<"missing" | "error" | "changed" | null>(null);
  // Each start from page zero (opening, a new sort, "Show the new shelf")
  // is a new view; an answer for an older view changes nothing, not even
  // `loading`, so a page of an old sort never lands in a new one.
  const view = useRef(0);
  // The view a page is being read for, so the sentinel never asks twice.
  const reading = useRef<number | null>(null);
  // The shelf order page zero came from; a later page in another order
  // stops the list rather than skipping or repeating titles.
  const revision = useRef<string | undefined>(undefined);
  const sentinelRef = useRef<HTMLDivElement | null>(null);
  const recKey = (r: Recommendation) => r.work_key ?? r.asin ?? r.isbn ?? r.title;

  async function loadPage(offset: number, order: ShelfSort, at: number) {
    if (reading.current === at) return;
    reading.current = at;
    setLoading(true);
    try {
      const page = await fetchDiscoverShelf(shelfId, { offset, limit: SEE_ALL_PAGE, sort: order });
      if (at !== view.current) return;
      const pageRevision = page.revision ?? page.computed_at;
      if (offset === 0) {
        revision.current = pageRevision;
      } else if (pageRevision !== revision.current) {
        setFailure("changed");
        setNextOffset(null);
        return;
      }
      setShelf(page.shelf);
      setItems((prev) =>
        offset === 0 ? page.shelf.items : appendShelfPage(prev, page.shelf.items, recKey),
      );
      setNextOffset(page.next_offset ?? null);
      setFailure(null);
    } catch (err) {
      if (at !== view.current) return;
      setFailure(err instanceof ApiError && err.status === 404 ? "missing" : "error");
      setNextOffset(null);
    } finally {
      if (at === view.current) {
        reading.current = null;
        setLoading(false);
      }
    }
  }

  /** Starts the list again from page zero in `order`, as a new view. */
  function startView(order: ShelfSort) {
    view.current += 1;
    reading.current = null;
    revision.current = undefined;
    setItems([]);
    setNextOffset(null);
    setFailure(null);
    void loadPage(0, order, view.current);
  }

  // The opening view, and another for each new order (Back can bring one).
  useLoadOn(sort, async () => startView(sort));

  useEffect(() => {
    const el = sentinelRef.current;
    if (!el || nextOffset === null || loading) return;
    const at = view.current;
    const obs = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) void loadPage(nextOffset, sort, at);
      },
      { rootMargin: "240px" },
    );
    obs.observe(el);
    return () => obs.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- re-armed per page
  }, [nextOffset, loading, sort]);

  // A book the address names can be on a later page.
  const wanted = wantedBook ? items.find((rec) => rec.work_key === wantedBook) : undefined;
  useLoadOn(`${wantedBook}|${wanted !== undefined}|${nextOffset}|${loading}`, async () => {
    if (!wantedBook || loading) return;
    if (wanted) onWantedBook(wanted);
    else if (nextOffset !== null) await loadPage(nextOffset, sort, view.current);
    else onWantedBook(null);
  });

  const heading = shelf?.title ?? fallbackTitle ?? "Shelf";
  return (
    <section className="space-y-4" aria-busy={loading}>
      <Button variant="secondary" className="pl-2.5" onClick={onBack}>
        <ChevronLeft className="h-4 w-4" aria-hidden />
        Back
      </Button>
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div className="min-w-0">
          <h1 className="font-display text-2xl font-semibold tracking-tight text-ink sm:text-3xl short:text-xl">
            {heading}
          </h1>
          {shelf ? (
            <p className="mt-1 text-sm text-ink/70">
              {[
                shelf.subtitle,
                `${shelf.total ?? items.length} ${(shelf.total ?? items.length) === 1 ? "book" : "books"}`,
              ]
                .filter(Boolean)
                .join(" · ")}
            </p>
          ) : null}
        </div>
        <label className="flex items-center gap-2 text-sm text-ink/70">
          Sort
          <select
            className="rounded-md border border-ink/15 bg-card-strong px-3 py-2 text-sm text-ink shadow-sm focus:border-teal focus:ring-2 focus:ring-teal/30 focus:outline-none"
            value={sort}
            onChange={(event) => onSort(event.target.value as ShelfSort)}
          >
            {shelfSorts(shelfId).map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
        </label>
      </div>
      {failure === "missing" ? (
        <p className="text-sm text-ink/70">
          This shelf is no longer in your Discover feed. Go back to see your current shelves.
        </p>
      ) : failure === "changed" ? (
        <p className="flex flex-wrap items-center gap-2 text-sm text-ink/70" role="status">
          This shelf was updated while you browsed.
          <button
            type="button"
            className="font-medium text-teal-text hover:underline"
            onClick={() => startView(sort)}
          >
            Show the new shelf
          </button>
        </p>
      ) : failure === "error" ? (
        <p
          className="rounded-md border border-brick/25 bg-brick/5 px-3 py-2 text-sm text-brick-text"
          role="alert"
        >
          Couldn't load this shelf. Try again.
        </p>
      ) : null}
      <CoversNearScreen value={true}>
        <ul className="grid grid-cols-[repeat(auto-fill,minmax(min(10.25rem+var(--cover-growth),calc(50%-0.5rem)),1fr))] gap-x-4 gap-y-6 sm:gap-x-5">
          {items.map((rec, i) => (
            <li key={`${shelfId}-${recKey(rec)}-${i}`} className="min-w-0">
              <ShelfCard
                rec={rec}
                wishlistUuid={wishlistUuidForRec(wishlist, rec)}
                active
                level={2}
                roomy
                {...handlers}
              />
            </li>
          ))}
        </ul>
      </CoversNearScreen>
      {loading ? (
        <p className="flex items-center gap-2 text-sm text-ink/70" role="status">
          <Loader2 className="h-4 w-4 animate-spin text-teal-text" aria-hidden />
          Loading…
        </p>
      ) : null}
      {nextOffset !== null && !loading ? (
        <div ref={sentinelRef} className="h-6" aria-hidden />
      ) : null}
    </section>
  );
}

/**
 * One suggestion: its cover card, with who wishes for it, and why it is
 * suggested when there is no cover to say what it is.
 *
 * @param props - The suggestion, the viewer's wish for it, whether to look
 *   up its prices and details yet, and what pressing its parts does.
 */
function ShelfCard({
  rec,
  wishlistUuid,
  active,
  level,
  roomy,
  className,
  ...handlers
}: ResultHandlers & {
  rec: Recommendation;
  wishlistUuid: string | null;
  /** True once the card's shelf is near the screen: look up prices and details. */
  active: boolean;
  /** The level of the card's heading. */
  level: 2 | 3;
  /** Whether there is room for its rating, series and length. */
  roomy?: boolean;
  className?: string;
}) {
  const [title, prices] = useShelfTitle(rec, wishlistUuid, active);
  const why = title.cover_path ? null : descriptionPlainText(title.description) || rec.reasons[0];
  const wishers = title.wishers ?? [];
  const facts = roomy
    ? [
        formatSeriesLabel(title.series, title.series_index),
        title.length_minutes ? formatDuration(title.length_minutes) : null,
      ].filter((fact) => fact !== null)
    : [];
  return (
    <article className={cn("min-w-0", className)}>
      <TitleCard title={title} prices={prices} level={level} rating={roomy} {...handlers}>
        {facts.length > 0 ? <p className="line-clamp-2 text-ink/70">{facts.join(" · ")}</p> : null}
        {why ? <p className="line-clamp-2 text-ink/70">{why}</p> : null}
        {wishers.length > 0 ? (
          <div className="mt-1">
            <WisherAvatars
              wishers={wishers}
              wishCount={title.wish_count}
              max={4}
              avatarClassName="h-5 w-5 text-[0.5625rem]"
            />
          </div>
        ) : null}
      </TitleCard>
    </article>
  );
}
