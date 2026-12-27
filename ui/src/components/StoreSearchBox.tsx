import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { ChevronRight, Loader2, Search } from "lucide-react";
import { CoverThumb } from "@/components/CoverThumb";
import { WishIconButton } from "@/components/TitleActions";
import { TasteMatch } from "@/components/TasteMatch";
import { useTitlePrices } from "@/components/titlePrices";
import { Input } from "@/components/ui/input";
import { inLibraryLabel, searchCatalog, type CatalogSearchHit, type TitleRequest } from "@/lib/api";
import { catalogTitleFromHit, formatShelfBestPrice, type CatalogTitle } from "@/lib/catalogTitle";
import { useKeyChanged } from "@/lib/hooks";
import { storeSearchRequest, type StoreSearchDefaults } from "@/lib/storeSearch";
import { MIN_SEARCH_LENGTH, newStoreSearch, queryText } from "@/lib/storeSearchAddress";
import { followTasteMatches } from "@/lib/tasteMatches";
import { wishlistUuidForHit } from "@/lib/wishMatch";

/** How many books the quick results show. */
const QUICK_RESULTS = 6;

/** How long typing pauses before the quick results are asked for, in milliseconds. */
const QUICK_PAUSE_MS = 280;

/** Space above and below the quick results together, in pixels. */
const QUICK_GAP = 14;

/** Least height worth opening the quick results in, in pixels. */
const QUICK_ROOM = 240;

/** What the quick results under the search box need. */
export type QuickResults = {
  /** The viewer's preferences, for the language and stores of a search. */
  defaults: StoreSearchDefaults;
  /** The viewer's wishes, for the ones among the results. */
  wishlist: TitleRequest[];
  /** Whether a wish is being saved. */
  busy: boolean;
  /** Opens a book's page. */
  onOpen: (title: CatalogTitle) => void;
  /** Wishes for a book. */
  onWishlist: (title: CatalogTitle) => void;
  /** Takes a wish back. */
  onRemoveWishlist: (title: CatalogTitle) => void;
};

/**
 * One quick result: cover, title, author, price or that the library has
 * it, and a wishlist button.
 *
 * @param props - The result and what the parts do.
 */
function QuickRow({
  title,
  quick,
  onOpen,
}: {
  title: CatalogTitle;
  quick: QuickResults;
  onOpen: (title: CatalogTitle) => void;
}) {
  const [query] = useState(() => ({
    title: title.title,
    authors: title.authors,
    asin: title.asin,
    isbn: title.isbn,
    store_editions: title.store_editions,
  }));
  const owned = inLibraryLabel(title.in_library, title.library_languages);
  const here = title.in_library === "this_edition";
  const prices = useTitlePrices(here ? null : query, title.purchase_hints ?? [], true);
  const price = prices.best ? formatShelfBestPrice(prices.best) : null;
  return (
    <li className="flex items-center gap-1 rounded-md pr-1 hover:bg-ink/5">
      <button
        type="button"
        data-quick-result
        className="flex min-w-0 flex-1 items-center gap-3 rounded-md p-1.5 text-left focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal"
        onClick={() => onOpen(title)}
      >
        <CoverThumb path={title.cover_path} />
        <span className="min-w-0 flex-1">
          <span className="block truncate font-semibold text-ink">{title.title}</span>
          <span className="block truncate text-sm text-ink/70">
            {title.authors ?? "Unknown author"}
          </span>
          {owned && !here ? (
            <span className="block truncate text-sm text-teal-text">{owned}</span>
          ) : null}
        </span>
        <span className="flex max-w-[45%] shrink-0 flex-col items-end text-right text-sm font-semibold text-ink">
          {(here ? owned : price) ?? (prices.loading ? <span aria-hidden>…</span> : null)}
          {here ? null : <TasteMatch match={title.taste_match} />}
        </span>
      </button>
      {here ? null : (
        <WishIconButton
          title={title}
          busy={quick.busy}
          onWishlist={quick.onWishlist}
          onRemoveWishlist={quick.onRemoveWishlist}
        />
      )}
    </li>
  );
}

/**
 * The search box for the stores. On Discover it shows the first few books
 * under it while someone types; on the results page the results themselves
 * follow the text, so there it shows none.
 *
 * Down moves from the box into the quick results and Escape comes back.
 *
 * @param props - The text and its setter, the press of Enter (or of "See
 *   all results"), whether results are awaited, and the quick results, or
 *   null for none.
 */
export function StoreSearchBox({
  text,
  onText,
  onSearch,
  busy,
  quick,
}: {
  text: string;
  onText: (next: string) => void;
  onSearch: () => void;
  busy: boolean;
  quick: QuickResults | null;
}) {
  const popupId = useId();
  const wrap = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const [found, setFound] = useState<{ q: string; hits: CatalogSearchHit[] } | null>(null);
  const q = queryText(text);
  const defaults = quick?.defaults ?? null;
  const asks = quick !== null && open && q.length >= MIN_SEARCH_LENGTH;

  // Nothing of an older text stays once the box is too short to search.
  const tooShort = useKeyChanged(q.length < MIN_SEARCH_LENGTH);
  if (tooShort) setFound(null);

  useEffect(() => {
    if (!asks || !defaults) return;
    let current = true;
    const timer = window.setTimeout(() => {
      const { options } = storeSearchRequest(newStoreSearch(q), defaults);
      searchCatalog(q, {
        ...options,
        sort: "relevance",
        sort_dir: "desc",
        page_size: QUICK_RESULTS,
        rank: "store",
      })
        .then((page) => {
          if (!current) return;
          const hits = page.items.slice(0, QUICK_RESULTS);
          setFound({ q, hits });
          void followTasteMatches(
            hits,
            () => current,
            (matches) => {
              const marked = (hit: CatalogSearchHit) => ({
                ...hit,
                taste_match: matches[hit.work_key] ?? hit.taste_match,
              });
              setFound((prev) => (prev?.q === q ? { q, hits: prev.hits.map(marked) } : prev));
            },
          );
        })
        .catch(() => {
          if (current) setFound({ q, hits: [] });
        });
    }, QUICK_PAUSE_MS);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [asks, defaults, q]);

  useEffect(() => {
    if (!open) return;
    const onOutside = (event: MouseEvent) => {
      if (!wrap.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", onOutside);
    return () => document.removeEventListener("mousedown", onOutside);
  }, [open]);

  const waiting = asks && found?.q !== q;
  const shown = asks && quick !== null;

  // The results end where the page does: over the bottom menu or an
  // on-screen keyboard their last lines could not be reached.
  const [room, setRoom] = useState<number | null>(null);
  useLayoutEffect(() => {
    if (!shown) return;
    const measure = () => {
      const box = wrap.current;
      if (!box) return;
      const page = box.closest("[data-page-scroll]")?.getBoundingClientRect().bottom ?? Infinity;
      const seen = window.visualViewport?.height ?? window.innerHeight;
      const left = () => Math.min(page, seen) - box.getBoundingClientRect().bottom - QUICK_GAP;
      // A box near the end of the screen moves up to make room for them.
      if (left() < QUICK_ROOM) box.scrollIntoView({ block: "start" });
      setRoom(left());
    };
    measure();
    const view: EventTarget = window.visualViewport ?? window;
    view.addEventListener("resize", measure);
    return () => view.removeEventListener("resize", measure);
  }, [shown]);

  /** Moves the keyboard among the box and the rows under it. */
  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key === "Escape" && open) {
      event.preventDefault();
      setOpen(false);
      input.current?.focus();
      return;
    }
    // Closed with Escape, the results come back as they were.
    if (!shown && found && event.key === "ArrowDown") {
      event.preventDefault();
      setOpen(true);
      return;
    }
    if (!shown || (event.key !== "ArrowDown" && event.key !== "ArrowUp")) return;
    const rows = [...(wrap.current?.querySelectorAll<HTMLElement>("[data-quick-result]") ?? [])];
    const at = rows.findIndex((row) => row.parentElement?.contains(document.activeElement));
    const next = event.key === "ArrowDown" ? at + 1 : at - 1;
    if (at < 0 && event.key === "ArrowUp") return;
    event.preventDefault();
    if (next < 0) input.current?.focus();
    else rows[Math.min(next, rows.length - 1)]?.focus();
  }

  return (
    <div
      ref={wrap}
      className="relative scroll-mt-4"
      onKeyDown={onKeyDown}
      onBlur={(event) => {
        // Focus that leaves for the rest of the page closes the results.
        if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) {
          setOpen(false);
        }
      }}
    >
      <Search
        className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-ink/70"
        aria-hidden
      />
      <Input
        ref={input}
        value={text}
        onChange={(event) => {
          onText(event.target.value);
          setOpen(true);
        }}
        onClick={() => {
          if (found !== null || q.length >= MIN_SEARCH_LENGTH) setOpen(true);
        }}
        onKeyDown={(event) => {
          if (event.key !== "Enter") return;
          event.preventDefault();
          setOpen(false);
          onSearch();
        }}
        placeholder="Search the stores…"
        enterKeyHint="search"
        className="h-11 pl-9 pr-10"
        role="combobox"
        aria-label="Search store catalogs"
        aria-autocomplete={quick ? "list" : "none"}
        aria-haspopup="dialog"
        aria-controls={shown ? popupId : undefined}
        aria-expanded={shown}
      />
      {busy || waiting ? (
        <Loader2
          className="pointer-events-none absolute right-3 top-1/2 h-4 w-4 -translate-y-1/2 animate-spin text-teal-text"
          aria-hidden
        />
      ) : null}
      {shown ? (
        <div
          id={popupId}
          role="dialog"
          aria-label="Quick results"
          className="absolute inset-x-0 z-20 mt-1.5 max-h-128 min-h-36 overflow-y-auto rounded-xl border border-ink/10 bg-card-strong p-2 shadow-xl"
          style={
            room === null
              ? undefined
              : { maxHeight: `min(32rem, ${room}px)`, minHeight: `clamp(4rem, ${room}px, 9rem)` }
          }
        >
          <p className="sr-only" role="status">
            {found?.q === q
              ? `${found.hits.length} quick ${found.hits.length === 1 ? "result" : "results"}`
              : "Searching the stores"}
          </p>
          {found && found.hits.length > 0 ? (
            <ul className={waiting ? "opacity-60" : undefined}>
              {found.hits.map((hit) => (
                <QuickRow
                  key={hit.work_key}
                  title={catalogTitleFromHit(hit, wishlistUuidForHit(quick.wishlist, hit))}
                  quick={quick}
                  onOpen={(title) => {
                    setOpen(false);
                    quick.onOpen(title);
                  }}
                />
              ))}
            </ul>
          ) : (
            <p className="px-1.5 py-2 text-sm text-ink/70" aria-hidden={waiting}>
              {waiting ? "Searching the stores…" : "No quick results."}
            </p>
          )}
          <button
            type="button"
            data-quick-result
            className="mt-1 flex w-full items-center justify-between gap-2 border-t border-ink/10 px-2 py-2.5 text-left text-sm font-semibold text-ink hover:underline focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal"
            onClick={() => {
              setOpen(false);
              onSearch();
            }}
          >
            <span className="truncate">See all results for {q}</span>
            <ChevronRight className="h-4 w-4 shrink-0" aria-hidden />
          </button>
        </div>
      ) : null}
    </div>
  );
}
