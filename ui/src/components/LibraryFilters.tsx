import { useCallback, useEffect, useId, useRef, useState, type ReactNode } from "react";
import { ChevronDown } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { fetchFacetValues, type WorkFacet, type WorkFormat, type WorksFilters } from "@/lib/api";
import { storeLabel } from "@/lib/catalogTitle";
import { traitsOf, underwayLabel } from "@/lib/formats";
import { useLatest, useLoad, useNewestRead } from "@/lib/hooks";
import type { LibraryPlace } from "@/lib/libraryMerge";
import {
  FILTER_LISTS,
  PERSONAL_FACETS,
  filterCount,
  readFacetValues,
  toggleFilter,
  type FacetOption,
} from "@/lib/libraryWorks";
import { cn } from "@/lib/utils";

/** Values a list shows at once; more are found by typing. */
const SHOWN_VALUES = 100;

/** A list longer than this has a box to find a value in. */
const FIND_FROM = 12;

/** The lists open when the panel first shows: short ones with fixed values. */
const OPEN_AT_FIRST: ReadonlySet<WorkFacet> = new Set(["status", "genre", "match"]);

/**
 * One part of the filters that opens and closes under its name.
 *
 * @param props - The name, how many of its values are on, whether it is
 *   open, and its content, which is only made while open.
 */
export function FilterSection({
  label,
  count,
  open,
  onToggle,
  children,
}: {
  label: string;
  count: number;
  open: boolean;
  onToggle: () => void;
  children: ReactNode;
}) {
  const id = useId();
  return (
    <div className="border-t border-ink/10 py-1">
      <h3>
        <button
          type="button"
          aria-expanded={open}
          aria-controls={open ? id : undefined}
          onClick={onToggle}
          className="flex w-full items-center gap-2 rounded-md py-2 text-left font-semibold text-ink focus-visible:outline-2 focus-visible:outline-teal"
        >
          {label}
          {count > 0 ? (
            <span className="rounded-full bg-ink px-1.5 text-xs text-paper">
              {count}
              <span className="sr-only"> on</span>
            </span>
          ) : null}
          <ChevronDown
            className={cn("ml-auto h-4 w-4 transition-transform", open && "rotate-180")}
            aria-hidden
          />
        </button>
      </h3>
      {open ? (
        <div id={id} role="group" aria-label={label} className="pb-2">
          {children}
        </div>
      ) : null}
    </div>
  );
}

/** One checkbox or radio button's row. */
export const choiceClass =
  "flex min-h-9 cursor-pointer items-center gap-2.5 rounded-md px-1 text-sm text-ink hover:bg-ink/5 pointer-coarse:min-h-11";

/**
 * How many books a choice would show, at the end of its row.
 *
 * @param props - The number; nothing is drawn while it is unknown.
 */
export function ChoiceCount({ works }: { works: number | undefined }) {
  if (works === undefined) return null;
  return (
    <span className="shrink-0 text-xs tabular-nums text-ink/70">
      {works}
      <span className="sr-only"> {works === 1 ? "book" : "books"}</span>
    </span>
  );
}

/**
 * A filter's values as checkboxes, with how many books have each. A long
 * list gets a box to find a value in, and shows its first part until then.
 *
 * @param props - The filter's name; its values; the ones ticked; whether
 *   one can be ticked or cleared now; and what does it.
 */
export function ValueChoices({
  label,
  options,
  chosen,
  canToggle,
  onToggle,
}: {
  label: string;
  options: readonly FacetOption[];
  chosen: readonly string[];
  canToggle?: (value: string) => boolean;
  onToggle: (value: string) => void;
}) {
  const [find, setFind] = useState("");
  const wanted = find.trim().toLocaleLowerCase();
  const matches = wanted
    ? options.filter((option) => option.label.toLocaleLowerCase().includes(wanted))
    : options;
  // A chosen value shows wherever it is in the list, so it can be taken off.
  const shown = matches.filter((option, i) => i < SHOWN_VALUES || chosen.includes(option.value));
  return (
    <>
      {options.length > FIND_FROM ? (
        <Input
          type="search"
          value={find}
          onChange={(e) => setFind(e.target.value)}
          aria-label={`Find in ${label}`}
          placeholder="Find…"
          className="mb-1 py-1.5"
        />
      ) : null}
      <div className={cn(options.length > FIND_FROM && "max-h-72 overflow-y-auto")}>
        {shown.map((option, i) => (
          <div key={option.value}>
            {option.group && option.group !== shown[i - 1]?.group ? (
              <p className="px-1 pt-1.5 text-xs font-semibold text-ink/70">{option.group}</p>
            ) : null}
            <label
              className={choiceClass}
              style={wanted ? undefined : { paddingLeft: `${0.25 + (option.depth ?? 0) * 1.1}rem` }}
            >
              <input
                type="checkbox"
                checked={chosen.includes(option.value)}
                disabled={canToggle ? !canToggle(option.value) : false}
                onChange={() => onToggle(option.value)}
                className="h-4 w-4 shrink-0 accent-teal"
              />
              <span className="min-w-0 flex-1 truncate">{option.label}</span>
              <ChoiceCount works={option.works} />
            </label>
          </div>
        ))}
      </div>
      {shown.length === 0 ? <p className="px-1 text-sm text-ink/70">Nothing found.</p> : null}
      {matches.length > shown.length ? (
        <p className="px-1 pt-1 text-xs text-ink/70">
          {matches.length - shown.length} more. Type above to find one.
        </p>
      ) : null}
    </>
  );
}

/** What a filter's value is called on the page. */
function optionLabel(facet: WorkFacet, option: FacetOption, shown: readonly WorkFormat[]): string {
  if (facet === "source") return storeLabel(option.label);
  if (facet === "progress" && option.value === "listening") return underwayLabel(shown);
  return option.label;
}

/**
 * The values of one facet as checkboxes, with how many books have each.
 * They are read when the list opens and again whenever `reads` changes.
 *
 * @param props - The facet, the filters in force, their setter, `reads`, and
 *   the formats of the titles, which name what being part of the way through is.
 */
function FacetChoices({
  facet,
  filters,
  onChange,
  reads,
  shown,
}: {
  facet: WorkFacet;
  filters: WorksFilters;
  onChange: (next: WorksFilters) => void;
  reads: number;
  shown: readonly WorkFormat[];
}) {
  const [options, setOptions] = useState<FacetOption[] | null>(null);
  const [failed, setFailed] = useState(false);
  const startRead = useNewestRead();
  const load = useCallback(async () => {
    void reads;
    const isNewest = startRead();
    try {
      const values = await readFacetValues(fetchFacetValues, facet);
      if (!isNewest()) return;
      setOptions(values);
      setFailed(false);
    } catch {
      if (isNewest()) setFailed(true);
    }
  }, [facet, reads, startRead]);
  useLoad(load);

  // Beside the values of an earlier read, which stay until one succeeds.
  const failure = failed ? (
    <div className="flex items-center gap-2 px-1 text-sm">
      <p className="text-brick-text" role="alert">
        {options === null ? "Couldn't load this list." : "Couldn't refresh this list."}
      </p>
      <Button variant="secondary" className="h-7 px-2 text-xs" onClick={() => void load()}>
        Try again
      </Button>
    </div>
  ) : null;
  if (options === null) return failure ?? <p className="px-1 text-sm text-ink/70">Loading…</p>;
  const chosen = filters[facet] ?? [];
  // A value filtered by from elsewhere (a book's genre) that no list has.
  const known = new Set(options.map((option) => option.value));
  const all = [
    ...chosen.filter((v) => !known.has(v)).map((value): FacetOption => ({ value, label: value })),
    ...options,
  ];
  if (all.length === 0) {
    return failure ?? <p className="px-1 text-sm text-ink/70">None in this library.</p>;
  }
  return (
    <>
      {failure}
      <ValueChoices
        label={FILTER_LISTS.find((list) => list.facet === facet)?.label ?? facet}
        options={all.map((o) => ({ ...o, label: optionLabel(facet, o, shown) }))}
        chosen={chosen}
        canToggle={(value) => toggleFilter(filters, facet, value) !== filters}
        onToggle={(value) => onChange(toggleFilter(filters, facet, value))}
      />
    </>
  );
}

/** What {@link LibraryFilters} shows and changes. */
export type LibraryFiltersProps = {
  /** The formats of the titles; empty while unknown. */
  shown: readonly WorkFormat[];
  /** The filters in force. */
  filters: WorksFilters;
  /** Replaces them. */
  onChange: (next: WorksFilters) => void;
  /** Which libraries' books show. */
  place: LibraryPlace;
  /** Changes that. */
  onPlace: (next: LibraryPlace) => void;
  /** Hosts of the libraries linked to this one; none hides that part. */
  hosts: readonly string[];
  /** Whether the viewer has tags, progress and a taste of their own. */
  personal: boolean;
  /** Changes when the values should be read again. */
  reads: number;
  /** Takes every filter off. */
  onClear: () => void;
};

/**
 * Every way to narrow the Library, in one list: which library, state,
 * genre, people, series and the person's own tags, progress and taste.
 * Values of one part widen it (one genre or another); parts narrow each other.
 *
 * @param props - The filters in force and what changes them.
 */
export function LibraryFilters({
  shown,
  filters,
  onChange,
  place,
  onPlace,
  hosts,
  personal,
  reads,
  onClear,
}: LibraryFiltersProps) {
  // Lists that already filter open with the short ones.
  const [open, setOpen] = useState<ReadonlySet<string>>(
    () => new Set([...OPEN_AT_FIRST, ...Object.keys(filters), "place"]),
  );
  const toggle = (key: string) =>
    setOpen((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  const places: { value: LibraryPlace; label: string }[] = [
    { value: "all", label: "Every library" },
    { value: "this", label: "This library" },
    { value: "other", label: "Other libraries" },
    { value: "yours", label: "Yours in other libraries" },
    ...(hosts.length > 1 || place.startsWith("host:")
      ? hosts.map((host) => ({ value: `host:${host}` as LibraryPlace, label: host }))
      : []),
  ];
  const { narrated, inSeries, maker } = traitsOf(shown);
  const isOffered = (facet: WorkFacet) => {
    if (PERSONAL_FACETS.includes(facet)) return personal;
    // Nobody reads an eBook aloud, and no podcast is part of a series. One
    // already chosen can be let go.
    if (filters[facet] !== undefined) return true;
    if (facet === "narrator") return narrated;
    return facet !== "series" || inSeries;
  };
  const any = filterCount(filters) > 0 || place !== "all";
  return (
    <>
      <div className="flex min-h-9 items-center justify-between gap-2 pb-2">
        <h2 className="font-display text-lg font-semibold text-ink">Filters</h2>
        {any ? (
          <Button variant="ghost" className="px-2 py-1" onClick={onClear}>
            Clear all
          </Button>
        ) : null}
      </div>
      {hosts.length > 0 ? (
        <FilterSection
          label="Library"
          count={place === "all" ? 0 : 1}
          open={open.has("place")}
          onToggle={() => toggle("place")}
        >
          {places.map(({ value, label }) => (
            <label key={value} className={choiceClass}>
              <input
                type="radio"
                name="library-place"
                value={value}
                checked={place === value}
                onChange={() => onPlace(value)}
                className="h-4 w-4 shrink-0 accent-teal"
              />
              <span className="min-w-0 flex-1 truncate">{label}</span>
            </label>
          ))}
        </FilterSection>
      ) : null}
      {FILTER_LISTS.filter(({ facet }) => isOffered(facet)).map(({ facet, label }) => (
        <FilterSection
          key={facet}
          label={facet === "author" ? maker : label}
          count={filters[facet]?.length ?? 0}
          open={open.has(facet)}
          onToggle={() => toggle(facet)}
        >
          <FacetChoices
            facet={facet}
            filters={filters}
            onChange={onChange}
            reads={reads}
            shown={shown}
          />
        </FilterSection>
      ))}
    </>
  );
}

/**
 * The filters over a phone's whole screen, with a button back to the books.
 *
 * @param props - `done` is that button's text, `onClose` closes the
 *   screen, and `children` are the filters.
 */
export function FiltersScreen({
  done,
  onClose,
  children,
}: {
  done: string;
  onClose: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const close = useLatest(onClose);
  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    // The browser keeps the keyboard inside, closes on Escape, and hands
    // focus back to the button that opened it.
    dialog.showModal();
    const closed = () => close.current();
    dialog.addEventListener("close", closed);
    return () => {
      dialog.removeEventListener("close", closed);
      dialog.close();
    };
  }, [close]);
  return (
    <dialog
      ref={ref}
      aria-label="Filters"
      className="m-0 h-dvh max-h-none w-screen max-w-none bg-paper p-0 text-ink"
    >
      <div className="flex h-full flex-col">
        <div className="min-h-0 flex-1 overflow-y-auto px-4 pt-3">{children}</div>
        <div className="border-t border-ink/15 bg-bar p-3 pb-[max(0.75rem,env(safe-area-inset-bottom))]">
          <Button
            className="w-full py-2.5"
            onClick={() => {
              // The dialog's own `close` event comes a task later; until then
              // the Filters button would still say it is open.
              ref.current?.close();
              close.current();
            }}
          >
            {done}
          </Button>
        </div>
      </div>
    </dialog>
  );
}
