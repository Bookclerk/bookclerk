import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowDownAZ, ArrowUpAZ, ListFilter, Loader2 } from "lucide-react";
import { FiltersScreen } from "@/components/LibraryFilters";
import { StoreFilters } from "@/components/StoreFilters";
import { StoreSearchResults } from "@/components/StoreSearchResults";
import { useStoreResults } from "@/components/storeSearchState";
import type { ResultHandlers } from "@/components/TitleCard";
import { Button } from "@/components/ui/button";
import { WaveformThrobber } from "@/components/WaveformThrobber";
import { fetchWorkEntities, type StoreSearchLayout, type TitleRequest } from "@/lib/api";
import {
  CATALOG_LANGUAGE_ALL,
  catalogLanguageSelectOptions,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import { useOpenEntity } from "@/lib/entityNav";
import { useLatest } from "@/lib/hooks";
import { inAppClick } from "@/lib/links";
import { CoversNearScreen } from "@/lib/nearScreen";
import { pathForEntity } from "@/lib/routes";
import {
  heldWorks,
  priceColumns,
  rankNamedPages,
  resolvedChoices,
  resultCountText,
  showsTitle,
  sortHasDirection,
  STORE_SORT_OPTIONS,
  storeFilterCount,
  type NamedPage,
  type StoreSearchDefaults,
} from "@/lib/storeSearch";
import type { StoreSearchAddress, StoreSortKey } from "@/lib/storeSearchAddress";
import { useMedia } from "@/lib/useMedia";
import { cn } from "@/lib/utils";

/** How many results are read to find the book an opened address names. */
const WANTED_WITHIN = 96;

/** The look of the row's choices. */
const selectClass =
  "shrink-0 rounded-md border border-ink/15 bg-card-strong px-2 py-2 text-sm text-ink shadow-sm focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30";

/**
 * The series and author pages that the results lead to. Only books the
 * library holds say which pages those are, so they are read from the first
 * few of them.
 *
 * @param titles - The results.
 * @param q - The search text; pages it names come first.
 * @returns At most three pages.
 */
function useNamedPages(titles: readonly CatalogTitle[], q: string): NamedPage[] {
  const works = heldWorks(titles).join("\n");
  const [read, setRead] = useState<{ works: string; pages: NamedPage[] }>({ works: "", pages: [] });
  useEffect(() => {
    if (!works) return;
    let current = true;
    void Promise.allSettled(works.split("\n").map(fetchWorkEntities)).then((answers) => {
      if (!current) return;
      const pages = answers.flatMap((answer) =>
        answer.status === "fulfilled"
          ? [
              ...answer.value.authors.map((link) => ({ kind: "authors" as const, ...link })),
              ...answer.value.series.map((link) => ({ kind: "series" as const, ...link })),
            ]
          : [],
      );
      setRead({ works, pages });
    });
    return () => {
      current = false;
    };
  }, [works]);
  return useMemo(
    () => (read.works === works ? rankNamedPages(read.pages, titles, q) : []),
    [read, works, titles, q],
  );
}

/** What {@link StoreSearch} shows and changes. */
export type StoreSearchProps = {
  /** The search. */
  search: StoreSearchAddress;
  /** Replaces its order or filters. */
  onSearch: (next: StoreSearchAddress) => void;
  /** The viewer's preferences, for what the search leaves open. */
  defaults: StoreSearchDefaults | null;
  /** The viewer's wishes, for the ones among the results. */
  wishlist: TitleRequest[];
  /** The layout; null until it is known. */
  layout: StoreSearchLayout | null;
  /** The library's stores. */
  stores: readonly string[];
  /** The `work_key` of a book the address has open; null for none. */
  wantedBook: string | null;
  /** Opens its details once it is among the results; null when it is not. */
  onWantedBook: (title: CatalogTitle | null) => void;
  /** What pressing a result does. */
  handlers: ResultHandlers;
};

/**
 * A store search under its search box: order, language and filters, how
 * many results there are and the pages they lead to, and the results.
 *
 * @param props - The search, its results, and what changes them.
 */
export function StoreSearch({
  search,
  onSearch,
  defaults,
  wishlist,
  layout,
  stores,
  wantedBook,
  onWantedBook,
  handlers,
}: StoreSearchProps) {
  const results = useStoreResults(search, defaults, wishlist);
  const wide = useMedia("(min-width: 64rem)");
  const roomForTable = useMedia("(min-width: 46rem)");
  // A wide window has room for the filters beside the results from the start.
  const [filtersPicked, setFiltersOpen] = useState<boolean | null>(null);
  const filtersOpen = filtersPicked ?? wide;
  const openEntity = useOpenEntity();
  const titles = useMemo(
    () => results.titles.filter((title) => showsTitle(title, search)),
    [results.titles, search],
  );
  const wanted = wantedBook ? titles.find((title) => title.work_key === wantedBook) : undefined;
  const openWanted = useLatest(onWantedBook);
  const pages = useNamedPages(titles, search.q);
  const choices = defaults ? resolvedChoices(search, defaults) : null;
  const filtersOn = storeFilterCount(search);

  // A book the address names is looked for in the first few pages, then given
  // up, so its details never open by themselves later on.
  const { answered, failure, more, next, searching, loadMore } = results;
  const seen = results.titles.length;
  useEffect(() => {
    if (!wantedBook || searching || !answered || failure || next === "loading") return;
    if (wanted) openWanted.current(wanted);
    else if (more && next === "idle" && seen < WANTED_WITHIN) loadMore();
    else openWanted.current(null);
  }, [wantedBook, wanted, openWanted, searching, answered, failure, more, next, seen, loadMore]);

  // The next page is read when the end of the list comes near, and again
  // while it stays there: hiding owned books can leave a page empty.
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = end.current;
    if (!el || !more || next !== "idle" || searching) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) loadMore();
      },
      { rootMargin: "240px" },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [more, next, searching, loadMore]);

  const panel = (
    <StoreFilters search={search} onChange={onSearch} pool={results.pool} stores={stores} />
  );
  const count = resultCountText(titles, more);
  return (
    <>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <div className="-mx-3 flex min-w-0 items-center gap-2 overflow-x-auto px-3 py-0.5 sm:-mx-5 sm:px-5 md:mx-0 md:px-0.5">
          <Button
            variant="secondary"
            className="shrink-0"
            aria-expanded={filtersOpen}
            onClick={() => setFiltersOpen(!filtersOpen)}
          >
            <ListFilter className="h-4 w-4" aria-hidden />
            Filters
            {filtersOn > 0 ? (
              <span className="rounded-full bg-ink px-1.5 text-xs text-paper">
                {filtersOn}
                <span className="sr-only"> on</span>
              </span>
            ) : null}
          </Button>
          <label className="flex shrink-0 items-center gap-2 text-sm text-ink/75">
            Sort
            <select
              value={choices?.sort ?? "relevance"}
              onChange={(event) =>
                onSearch({
                  ...search,
                  sort: event.target.value as StoreSortKey,
                  dir: undefined,
                })
              }
              className={selectClass}
              aria-label="Sort by"
            >
              {STORE_SORT_OPTIONS.map((option) => (
                <option key={option.value} value={option.value}>
                  {option.label}
                </option>
              ))}
            </select>
          </label>
          {choices && sortHasDirection(choices.sort) ? (
            <Button
              variant="ghost"
              className="shrink-0 px-2.5"
              onClick={() =>
                onSearch({
                  ...search,
                  sort: choices.sort,
                  dir: choices.dir === "asc" ? "desc" : "asc",
                })
              }
              aria-label={choices.dir === "asc" ? "Sort ascending" : "Sort descending"}
              title={
                choices.dir === "asc"
                  ? "Ascending; press for descending"
                  : "Descending; press for ascending"
              }
            >
              {choices.dir === "asc" ? (
                <ArrowUpAZ className="h-4 w-4" aria-hidden />
              ) : (
                <ArrowDownAZ className="h-4 w-4" aria-hidden />
              )}
            </Button>
          ) : null}
          <select
            value={choices?.language ?? CATALOG_LANGUAGE_ALL}
            onChange={(event) => onSearch({ ...search, language: event.target.value })}
            className={selectClass}
            aria-label="Language"
          >
            {catalogLanguageSelectOptions(choices?.language).map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
        </div>
        <p className="text-sm text-ink/70" role="status">
          {searching ? "Searching the stores…" : results.failure ? null : count}
        </p>
        {pages.length > 0 ? (
          <nav aria-label="Series and authors in these results" className="flex flex-wrap gap-x-4">
            {pages.map((page) => (
              <a
                key={`${page.kind}:${page.id}`}
                href={pathForEntity(page)}
                onClick={inAppClick(() => openEntity({ kind: page.kind, id: page.id }))}
                className="rounded-sm text-sm font-semibold text-teal-text underline underline-offset-4 focus-visible:outline-2 focus-visible:outline-teal"
              >
                {page.name}
              </a>
            ))}
          </nav>
        ) : null}
      </div>
      <div className="flex items-start gap-8">
        {filtersOpen && wide ? (
          <aside
            aria-label="Filters"
            className="sticky top-0 max-h-[calc(100dvh-7rem)] w-60 shrink-0 overflow-y-auto pb-4 pr-1"
          >
            {panel}
          </aside>
        ) : null}
        <div className="min-w-0 flex-1">
          {results.failure ? (
            <div className="flex flex-wrap items-center gap-3">
              <p className="text-sm font-medium text-brick-text" role="alert">
                {results.failure}
              </p>
              <Button variant="secondary" onClick={results.retry}>
                Try again
              </Button>
            </div>
          ) : layout === null || !results.answered ? (
            <div className="flex justify-center py-16">
              <WaveformThrobber size="lg" />
            </div>
          ) : titles.length === 0 && !more && !searching ? (
            <p className="py-16 text-center text-sm text-ink/70">
              {filtersOn > 0
                ? "Nothing at the stores matches these filters."
                : `Nothing at the stores matches “${search.q}”.`}
            </p>
          ) : (
            <div
              aria-busy={searching}
              className={cn("transition-opacity", searching && "opacity-60")}
            >
              <CoversNearScreen value={true}>
                <StoreSearchResults
                  titles={titles}
                  layout={layout}
                  stores={priceColumns(titles, stores, search)}
                  roomForTable={roomForTable}
                  {...handlers}
                />
              </CoversNearScreen>
            </div>
          )}
          {more && !results.failure ? (
            <div
              ref={end}
              className="flex min-h-12 items-center justify-center gap-2 py-4 text-sm text-ink/70"
            >
              {next === "loading" ? (
                <>
                  <Loader2 className="h-4 w-4 animate-spin text-teal-text" aria-hidden />
                  Loading more…
                </>
              ) : next === "failed" ? (
                <>
                  <span role="alert">Couldn&apos;t load more results.</span>
                  <Button variant="secondary" onClick={loadMore}>
                    Try again
                  </Button>
                </>
              ) : null}
            </div>
          ) : null}
        </div>
      </div>
      {filtersOpen && !wide ? (
        <FiltersScreen done={`Show ${count}`} onClose={() => setFiltersOpen(false)}>
          {panel}
        </FiltersScreen>
      ) : null}
    </>
  );
}
