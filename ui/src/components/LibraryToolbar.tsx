import type { ReactNode } from "react";
import {
  Download,
  GalleryHorizontalEnd,
  LayoutGrid,
  List,
  ListFilter,
  RefreshCw,
  ScanSearch,
  Search,
  type LucideIcon,
} from "lucide-react";
import { MAX_COVER_PX, MIN_COVER_PX } from "@/components/libraryLayoutState";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  LIBRARY_LAYOUTS,
  type LibraryLayout,
  type ListeningStage,
  type MeaningStatus,
  type WorkSearchMode,
  type WorkSort,
} from "@/lib/api";
import type { BrowseMode } from "@/lib/libraryAddress";
import { cn } from "@/lib/utils";

/** The Library's browse modes, in the order the tabs show them. */
const BROWSE_MODES: { value: BrowseMode; label: string }[] = [
  { value: "titles", label: "Titles" },
  { value: "series", label: "Series" },
  { value: "authors", label: "Authors" },
  { value: "narrators", label: "Narrators" },
];

/** The two ways a search reads its text. */
const SEARCH_MODES: { value: WorkSearchMode; label: string; hint: string }[] = [
  { value: "words", label: "Words", hint: "Find titles, authors, narrators and series" },
  { value: "meaning", label: "Meaning", hint: "Find books about what you describe" },
];

/** Page orders; a search orders by relevance instead. */
const SORT_OPTIONS: { value: WorkSort; label: string }[] = [
  { value: "title", label: "Title" },
  { value: "author", label: "Author" },
  { value: "series", label: "Series" },
  { value: "purchased", label: "Purchase date" },
  { value: "added", label: "Date added" },
  { value: "length", label: "Duration" },
];

/** The quick choices of the person's own progress. */
const STAGES: { value: ListeningStage | null; label: string }[] = [
  { value: null, label: "All" },
  { value: "listening", label: "Listening" },
  { value: "not_started", label: "Not started" },
  { value: "finished", label: "Finished" },
];

/** Each layout's name and icon. */
const LAYOUTS: Record<LibraryLayout, { label: string; icon: LucideIcon }> = {
  shelves: { label: "Shelves", icon: GalleryHorizontalEnd },
  covers: { label: "Covers", icon: LayoutGrid },
  list: { label: "List", icon: List },
};

/** The frame of a group of joined buttons. */
const segmentsClass = "flex shrink-0 gap-0.5 rounded-lg bg-ink/8 p-1 text-sm";

/** One button of such a group. */
const segmentClass =
  "flex items-center justify-center gap-2 rounded-md px-3 py-1.5 font-semibold transition-colors focus-visible:outline-2 focus-visible:outline-teal disabled:cursor-not-allowed disabled:text-ink/60";

/**
 * The Library's name, its tabs, what can be done to the whole library, and
 * the layout switch. A phone shows the buttons' icons alone and the tabs
 * on a row of their own.
 *
 * @param props - The tab and layout shown with what changes them, and the
 *   actions; `onScan` and `onAcquirePending` are for those who may acquire,
 *   everyone else gets Refresh.
 */
export function LibraryHeading({
  browse,
  onBrowse,
  layout,
  onLayout,
  busy,
  pending,
  canAcquire,
  onScan,
  onAcquirePending,
  onRefresh,
}: {
  browse: BrowseMode;
  onBrowse: (mode: BrowseMode) => void;
  layout: LibraryLayout | null;
  onLayout: (next: LibraryLayout) => void;
  busy: boolean;
  pending: number;
  canAcquire: boolean;
  onScan: () => void;
  onAcquirePending: () => void;
  onRefresh: () => void;
}) {
  const acquireLabel = pending > 0 ? `Acquire ${pending} pending` : "Acquire pending";
  return (
    <div className="flex flex-wrap items-center gap-x-5 gap-y-2">
      <h1 className="font-display text-2xl font-semibold tracking-tight text-ink sm:text-3xl short:text-xl">
        Library
      </h1>
      <div
        role="group"
        aria-label="Show"
        className="order-last -mx-1 flex w-full overflow-x-auto border-b border-ink/10 lg:order-none lg:mx-0 lg:w-auto lg:border-0"
      >
        {BROWSE_MODES.map((mode) => (
          <button
            key={mode.value}
            type="button"
            aria-pressed={browse === mode.value}
            onClick={() => onBrowse(mode.value)}
            className={cn(
              "border-b-2 px-3 py-2 transition-colors focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal",
              browse === mode.value
                ? "border-teal font-semibold text-ink"
                : "border-transparent text-ink/70 hover:text-ink",
            )}
          >
            {mode.label}
          </button>
        ))}
      </div>
      <div className="ml-auto flex shrink-0 items-center gap-2">
        {canAcquire ? (
          <>
            <HeadingAction icon={ScanSearch} label="Scan stores" disabled={busy} onClick={onScan} />
            <HeadingAction
              icon={Download}
              label={acquireLabel}
              disabled={busy || pending === 0}
              onClick={onAcquirePending}
            />
          </>
        ) : (
          <HeadingAction icon={RefreshCw} label="Refresh" disabled={busy} onClick={onRefresh} />
        )}
        {browse === "titles" ? (
          <div role="group" aria-label="Layout" className={segmentsClass}>
            {LIBRARY_LAYOUTS.map((value) => {
              const { label, icon: Icon } = LAYOUTS[value];
              return (
                <button
                  key={value}
                  type="button"
                  aria-pressed={layout === value}
                  onClick={() => onLayout(value)}
                  title={label}
                  className={cn(
                    segmentClass,
                    layout === value
                      ? "bg-card-strong text-ink shadow-sm"
                      : "text-ink/75 hover:text-ink",
                  )}
                >
                  <Icon className="h-4 w-4" aria-hidden />
                  <span className="sr-only sm:not-sr-only">{label}</span>
                </button>
              );
            })}
          </div>
        ) : null}
      </div>
    </div>
  );
}

/**
 * A button for the whole library, its icon alone on a phone.
 *
 * @param props - Icon, name, and the button's state and press.
 */
function HeadingAction({
  icon: Icon,
  label,
  disabled,
  onClick,
}: {
  icon: LucideIcon;
  label: string;
  disabled: boolean;
  onClick: () => void;
}) {
  return (
    <Button
      variant="secondary"
      className="px-2.5 sm:px-3.5"
      onClick={onClick}
      disabled={disabled}
      aria-label={label}
      title={label}
    >
      <Icon className="h-4 w-4" aria-hidden />
      <span className="hidden sm:inline">{label}</span>
    </Button>
  );
}

/** What {@link LibraryToolbar} shows and changes. */
export type LibraryToolbarProps = {
  /** The search box's text. */
  q: string;
  /** Changes it. */
  onQ: (next: string) => void;
  /** Whether the search reads what the text means. */
  byMeaning: boolean;
  /** Whether a search by meaning can be offered; null while unknown. */
  meaning: MeaningStatus | null;
  /** Picks how the search reads its text. */
  onSearchMode: (mode: WorkSearchMode) => void;
  /** How many filters are on. */
  filtersOn: number;
  /** Whether the filters show. */
  filtersOpen: boolean;
  /** Shows or hides them. */
  onFilters: () => void;
  /** The order; null hides the choice (the shelves have their own). */
  sort: WorkSort | null;
  /** Changes it. */
  onSort: (next: WorkSort) => void;
  /** Whether a search orders the list instead. */
  searching: boolean;
  /** The progress choice in force; undefined when it is none of the quick ones. */
  stage: ListeningStage | null | undefined;
  /** Picks one; absent for a viewer without progress. */
  onStage?: (next: ListeningStage | null) => void;
  /** Whether one more filter value fits, so a stage can be picked. */
  stageFits: boolean;
  /** How many books there are, in words. */
  count: ReactNode;
  /** The covers' width and what changes it; null without a cover grid. */
  coverWidth: { px: number; onChange: (px: number) => void } | null;
};

/**
 * The row over the Library's books: search, filters, order, the quick
 * progress choices, the count, and how large covers are.
 *
 * @param props - What it shows and changes.
 */
export function LibraryToolbar({
  q,
  onQ,
  byMeaning,
  meaning,
  onSearchMode,
  filtersOn,
  filtersOpen,
  onFilters,
  sort,
  onSort,
  searching,
  stage,
  onStage,
  stageFits,
  count,
  coverWidth,
}: LibraryToolbarProps) {
  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
      <div className="flex w-full gap-2 md:w-auto md:min-w-[26rem] md:flex-1 xl:max-w-md">
        <div className="relative min-w-0 flex-1">
          <Search
            className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-ink/70"
            aria-hidden
          />
          <Input
            type="search"
            value={q}
            onChange={(e) => onQ(e.target.value)}
            aria-label="Search the library"
            className="pl-9"
            placeholder={
              byMeaning
                ? "Describe what you are looking for…"
                : "Search title, author:, narrator:, series:, asin:…"
            }
          />
        </div>
        {meaning && meaning.search !== "no_model" ? (
          <div role="group" aria-label="Search by" className={segmentsClass}>
            {SEARCH_MODES.map((mode) => {
              const preparing = mode.value === "meaning" && meaning.search !== "ready";
              const on = mode.value === (byMeaning ? "meaning" : "words");
              return (
                <button
                  key={mode.value}
                  type="button"
                  aria-pressed={on}
                  disabled={preparing}
                  title={
                    preparing
                      ? "The library is still being prepared for search by meaning"
                      : mode.hint
                  }
                  onClick={() => onSearchMode(mode.value)}
                  className={cn(
                    segmentClass,
                    "px-2 sm:px-3",
                    on ? "bg-card-strong text-ink shadow-sm" : "text-ink/75 hover:text-ink",
                  )}
                >
                  {mode.label}
                </button>
              );
            })}
          </div>
        ) : null}
      </div>
      <div className="-mx-3 flex min-w-0 items-center gap-2 overflow-x-auto px-3 py-0.5 sm:-mx-5 sm:px-5 md:mx-0 md:px-0.5">
        <Button
          variant="secondary"
          className="shrink-0"
          aria-expanded={filtersOpen}
          onClick={onFilters}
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
        {sort ? (
          <label className="flex shrink-0 items-center gap-2 text-sm text-ink/75">
            Sort
            <select
              value={searching ? "relevance" : sort}
              onChange={(e) => onSort(e.target.value as WorkSort)}
              className="rounded-md border border-ink/15 bg-card-strong px-2 py-2 text-sm text-ink shadow-sm focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30"
              aria-label="Sort by"
              disabled={searching}
            >
              {searching ? <option value="relevance">Best match</option> : null}
              {SORT_OPTIONS.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {opt.label}
                </option>
              ))}
            </select>
          </label>
        ) : null}
        {onStage ? (
          <div role="group" aria-label="My progress" className="flex shrink-0 gap-1.5">
            {STAGES.map(({ value, label }) => (
              <button
                key={label}
                type="button"
                aria-pressed={stage === value}
                disabled={value !== null && !stageFits}
                onClick={() => onStage(value)}
                className={cn(
                  "shrink-0 rounded-full border px-3 py-1.5 text-sm font-semibold transition-colors focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal disabled:opacity-50",
                  stage === value
                    ? "border-ink bg-ink text-paper"
                    : "border-ink/20 text-ink hover:bg-ink/5",
                )}
              >
                {label}
              </button>
            ))}
          </div>
        ) : null}
      </div>
      <p className="text-sm text-ink/70">{count}</p>
      {coverWidth ? (
        <input
          type="range"
          min={MIN_COVER_PX}
          max={MAX_COVER_PX}
          step={10}
          value={coverWidth.px}
          onChange={(e) => coverWidth.onChange(Number(e.target.value))}
          aria-label="Cover size"
          title="Cover size"
          className="ml-auto hidden w-28 accent-teal sm:block"
        />
      ) : null}
    </div>
  );
}
