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
import { FormatTabs } from "@/components/FormatTabs";
import { LayoutSwitch, type LayoutOption } from "@/components/LayoutSwitch";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { type LibraryLayout, type ListeningStage, type WorkFormat, type WorkSort } from "@/lib/api";
import { browseChoices, underwayLabel } from "@/lib/formats";
import type { BrowseMode } from "@/lib/libraryAddress";
import { cn } from "@/lib/utils";

/** Page orders; a search orders by relevance instead. */
const SORT_OPTIONS: { value: WorkSort; label: string }[] = [
  { value: "for_you", label: "For you" },
  { value: "title", label: "Title" },
  { value: "author", label: "Author" },
  { value: "series", label: "Series" },
  { value: "purchased", label: "Purchase date" },
  { value: "added", label: "Date added" },
  { value: "length", label: "Duration" },
];

/** The quick choices of the person's own progress, in order. */
const STAGES: readonly (ListeningStage | null)[] = [null, "listening", "not_started", "finished"];

/** What a quick choice is called in a tab. */
function stageLabel(stage: ListeningStage | null, format: WorkFormat | null): string {
  switch (stage) {
    case null:
      return "All";
    case "listening":
      return underwayLabel(format);
    case "not_started":
      return "Not started";
    case "finished":
      return "Finished";
    case "not_finished":
      return "Not finished";
  }
}

/** The Library's layouts, in the order the switch shows them. */
const LAYOUTS: readonly LayoutOption<LibraryLayout>[] = [
  { value: "shelves", label: "Shelves", icon: GalleryHorizontalEnd },
  { value: "covers", label: "Covers", icon: LayoutGrid },
  { value: "list", label: "List", icon: List },
];

/**
 * What a tab lists: its titles, or the series and people of them.
 *
 * @param props - The tab's format (`null` for every one), the list shown,
 *   what picks another, and classes for the row and for each choice: the
 *   one chosen and the others.
 */
export function BrowseTabs({
  format,
  browse,
  onBrowse,
  className,
  chosenClass,
  otherClass,
}: {
  format: WorkFormat | null;
  browse: BrowseMode;
  onBrowse: (mode: BrowseMode) => void;
  className: string;
  chosenClass: string;
  otherClass: string;
}) {
  return (
    <div role="group" aria-label="Show" className={className}>
      {browseChoices(format).map((choice) => (
        <button
          key={choice.value}
          type="button"
          aria-pressed={browse === choice.value}
          onClick={() => onBrowse(choice.value)}
          className={cn(
            "shrink-0 px-3 transition-colors focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal",
            browse === choice.value
              ? `font-semibold text-ink ${chosenClass}`
              : `text-ink/70 hover:text-ink ${otherClass}`,
          )}
        >
          {choice.label}
        </button>
      ))}
    </div>
  );
}

/** How a menu of the toolbar looks. */
const selectClass =
  "rounded-md border border-ink/15 bg-card-strong px-2 py-2 text-sm text-ink shadow-sm focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30";

/**
 * As {@link BrowseTabs}, as the menu of a phone whose row of tabs has the
 * formats.
 *
 * @param props - The tab's format (`null` for every one), the list shown,
 *   and what picks another.
 */
export function BrowseSelect({
  format,
  browse,
  onBrowse,
}: {
  format: WorkFormat | null;
  browse: BrowseMode;
  onBrowse: (mode: BrowseMode) => void;
}) {
  return (
    <select
      value={browse}
      onChange={(e) => onBrowse(e.target.value as BrowseMode)}
      className={cn(selectClass, "min-h-10 shrink-0 md:hidden")}
      aria-label="Show"
    >
      {browseChoices(format).map((choice) => (
        <option key={choice.value} value={choice.value}>
          {choice.label}
        </option>
      ))}
    </select>
  );
}

/**
 * The order of the titles.
 *
 * @param props - The order, what changes it, whether the viewer has a taste
 *   of their own to order by, whether a search orders the list instead, and
 *   classes for the label.
 */
export function SortSelect({
  sort,
  onSort,
  personal,
  searching,
  className,
}: {
  sort: WorkSort;
  onSort: (next: WorkSort) => void;
  personal: boolean;
  searching: boolean;
  className?: string;
}) {
  return (
    <label className={cn("flex shrink-0 items-center gap-2 text-sm text-ink/75", className)}>
      Sort
      <select
        value={searching ? "relevance" : sort}
        onChange={(e) => onSort(e.target.value as WorkSort)}
        className={selectClass}
        aria-label="Sort by"
        disabled={searching}
      >
        {searching ? <option value="relevance">Best match</option> : null}
        {SORT_OPTIONS.filter((opt) => personal || opt.value !== "for_you").map((opt) => (
          <option key={opt.value} value={opt.value}>
            {opt.label}
          </option>
        ))}
      </select>
    </label>
  );
}

/**
 * The Library's name, its tabs, what can be done to the whole library, and
 * the layout switch. The formats have a row of tabs when there are several,
 * with what a tab lists at its end; a phone has that in a menu
 * ({@link BrowseSelect}). A phone shows the buttons' icons alone.
 *
 * @param props - The formats with a tab and the one chosen (`null` for
 *   all), the list and layout shown with what changes them, and the
 *   actions. `canScan` is for those who may scan and acquire, everyone else
 *   gets Refresh; `canAcquire` also needs a library with storage.
 */
export function LibraryHeading({
  formats,
  format,
  onFormat,
  browse,
  onBrowse,
  layout,
  onLayout,
  busy,
  pending,
  canScan,
  canAcquire,
  onScan,
  onAcquirePending,
  onRefresh,
}: {
  formats: readonly WorkFormat[];
  format: WorkFormat | null;
  onFormat: (next: WorkFormat | null) => void;
  browse: BrowseMode;
  onBrowse: (mode: BrowseMode) => void;
  layout: LibraryLayout | null;
  onLayout: (next: LibraryLayout) => void;
  busy: boolean;
  pending: number;
  canScan: boolean;
  canAcquire: boolean;
  onScan: () => void;
  onAcquirePending: () => void;
  onRefresh: () => void;
}) {
  const acquireLabel = pending > 0 ? `Acquire ${pending} pending` : "Acquire pending";
  const tabs = { format, browse, onBrowse };
  const heading = (
    <div className="flex flex-wrap items-center gap-x-5 gap-y-2">
      <h1 className="font-display text-2xl font-semibold tracking-tight text-ink sm:text-3xl short:text-xl">
        Library
      </h1>
      {formats.length === 0 ? (
        <BrowseTabs
          {...tabs}
          className="order-last -mx-1 flex w-full overflow-x-auto border-b border-ink/10 lg:order-none lg:mx-0 lg:w-auto lg:border-0"
          chosenClass="border-b-2 border-teal py-2"
          otherClass="border-b-2 border-transparent py-2"
        />
      ) : null}
      <div className="ml-auto flex shrink-0 items-center gap-2">
        {canScan ? (
          <>
            <HeadingAction icon={ScanSearch} label="Scan stores" disabled={busy} onClick={onScan} />
            {canAcquire ? (
              <HeadingAction
                icon={Download}
                label={acquireLabel}
                disabled={busy || pending === 0}
                onClick={onAcquirePending}
              />
            ) : null}
          </>
        ) : (
          <HeadingAction icon={RefreshCw} label="Refresh" disabled={busy} onClick={onRefresh} />
        )}
        {browse === "titles" ? (
          <LayoutSwitch options={LAYOUTS} layout={layout} onLayout={onLayout} />
        ) : null}
      </div>
    </div>
  );
  if (formats.length === 0) return heading;
  return (
    <>
      {heading}
      <div className="-mx-3 flex flex-wrap items-center justify-between gap-x-6 border-b border-ink/10 px-1 sm:mx-0 sm:px-0">
        <FormatTabs formats={formats} format={format} onFormat={onFormat} />
        <BrowseTabs
          {...tabs}
          className="hidden gap-1 py-1.5 text-sm md:flex"
          chosenClass="rounded-full bg-ink/10 py-1"
          otherClass="rounded-full py-1"
        />
      </div>
    </>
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
  /** The format of the tab; `null` for every one. */
  format: WorkFormat | null;
  /** Whether the formats have tabs, which take a phone's room for others. */
  tabbed: boolean;
  /** Lists the series or people instead of the titles. */
  onBrowse: (mode: BrowseMode) => void;
  /** The search box's text. */
  q: string;
  /** Changes it. */
  onQ: (next: string) => void;
  /** Whether a search also finds books by what they are about. */
  findsByMeaning: boolean;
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
  /** Whether the viewer has a taste of their own to order by. */
  personal: boolean;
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
 * progress choices, the count, and how large covers are. Under the tabs of
 * several formats a phone has what the tab lists, the filters and the count
 * here, and finds the order and the progress among the filters.
 *
 * @param props - What it shows and changes.
 */
export function LibraryToolbar({
  format,
  tabbed,
  onBrowse,
  q,
  onQ,
  findsByMeaning,
  filtersOn,
  filtersOpen,
  onFilters,
  sort,
  onSort,
  personal,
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
              findsByMeaning
                ? "Title, author, or what it is about…"
                : "Title, author, narrator or series…"
            }
          />
        </div>
      </div>
      <div
        className={cn(
          "flex min-w-0 items-center gap-2",
          !tabbed && "-mx-3 overflow-x-auto px-3 py-0.5 sm:-mx-5 sm:px-5 md:mx-0 md:px-0.5",
        )}
      >
        {tabbed ? <BrowseSelect format={format} browse="titles" onBrowse={onBrowse} /> : null}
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
          <SortSelect
            sort={sort}
            onSort={onSort}
            personal={personal}
            searching={searching}
            className={tabbed ? "hidden md:flex" : undefined}
          />
        ) : null}
        {onStage ? (
          <div
            role="group"
            aria-label="My progress"
            className={cn("shrink-0 gap-1.5", tabbed ? "hidden md:flex" : "flex")}
          >
            {STAGES.map((value) => (
              <button
                key={value ?? "all"}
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
                {stageLabel(value, format)}
              </button>
            ))}
          </div>
        ) : null}
      </div>
      <p className={cn("text-sm text-ink/70", tabbed && "min-w-0 max-md:flex-1 max-md:text-right")}>
        {count}
      </p>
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
