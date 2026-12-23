import { useState, type ReactNode } from "react";
import { ChoiceCount, choiceClass, FilterSection, ValueChoices } from "@/components/LibraryFilters";
import { StoreLogo } from "@/components/StoreLogo";
import { Button } from "@/components/ui/button";
import { RUNTIME_BUCKET_OPTIONS, storeLabel, type CatalogTitle } from "@/lib/catalogTitle";
import {
  countChoice,
  inRuntime,
  nameChoices,
  storeFilterCount,
  titleStores,
  type FilterPart,
} from "@/lib/storeSearch";
import {
  newStoreSearch,
  type MatchChoice,
  type NameFilter,
  type RatingChoice,
  type RuntimeChoice,
  type StoreSearchAddress,
} from "@/lib/storeSearchAddress";
import { TASTE_MATCH_FILTERS } from "@/lib/tasteMatch";

/** The parts open when the panel first shows: the short ones. */
const OPEN_AT_FIRST: readonly FilterPart[] = [
  "stores",
  "show",
  "match",
  "ratings",
  "runtimes",
  "genres",
];

/** The customer ratings offered. */
const RATINGS: readonly RatingChoice[] = [4, 3];

/** The runtimes offered, with their names. */
const RUNTIMES = RUNTIME_BUCKET_OPTIONS.flatMap(({ value, label }) =>
  value === "any" ? [] : [{ value, label }],
);

/** The filters by names the results carry, in the order the panel shows them. */
const NAME_PARTS: readonly { part: NameFilter; label: string }[] = [
  { part: "genres", label: "Genre" },
  { part: "authors", label: "Author" },
  { part: "narrators", label: "Narrator" },
  { part: "series", label: "Series" },
];

/**
 * A list with one value added, or taken off when it was there.
 *
 * @param list - The list.
 * @param value - The value.
 * @returns A new list.
 */
function toggled<T>(list: readonly T[], value: T): T[] {
  return list.includes(value) ? list.filter((v) => v !== value) : [...list, value];
}

/**
 * One checkbox of the filters.
 *
 * @param props - Whether it is ticked, what flips it, how many results it
 *   would show, and its name.
 */
function Choice({
  on,
  onToggle,
  works,
  children,
}: {
  on: boolean;
  onToggle: () => void;
  works?: number;
  children: ReactNode;
}) {
  return (
    <label className={choiceClass}>
      <input
        type="checkbox"
        checked={on}
        onChange={onToggle}
        className="h-4 w-4 shrink-0 accent-teal"
      />
      {children}
      <ChoiceCount works={works} />
    </label>
  );
}

/** What {@link StoreFilters} shows and changes. */
export type StoreFiltersProps = {
  /** The search with its filters. */
  search: StoreSearchAddress;
  /** Replaces it. */
  onChange: (next: StoreSearchAddress) => void;
  /** Every title seen for this search text, whatever the filters. */
  pool: readonly CatalogTitle[];
  /** The library's stores. */
  stores: readonly string[];
};

/**
 * Every way to narrow a store search, in the Library's list: stores, what
 * to leave out, customer reviews, length, and the names the results carry.
 * Choices of one part widen it; parts narrow each other. The numbers count
 * the results in so far.
 *
 * @param props - The search, what changes it, and what its choices come from.
 */
export function StoreFilters({ search, onChange, pool, stores }: StoreFiltersProps) {
  const counts: Record<FilterPart, number> = {
    stores: search.stores.length,
    show: Number(search.hideOwned) + Number(!search.hideVirtualVoice),
    match: search.matches.length,
    ratings: search.ratings.length,
    runtimes: search.runtimes.length,
    genres: search.genres.length,
    authors: search.authors.length,
    narrators: search.narrators.length,
    series: search.series.length,
  };
  // Parts that already filter open with the short ones.
  const [open, setOpen] = useState<ReadonlySet<FilterPart>>(
    () => new Set([...OPEN_AT_FIRST, ...NAME_PARTS.map((n) => n.part).filter((p) => counts[p])]),
  );
  const part = (key: FilterPart, label: string, children: () => ReactNode) => (
    <FilterSection
      key={key}
      label={label}
      count={counts[key]}
      open={open.has(key)}
      onToggle={() => setOpen((prev) => new Set(toggled([...prev], key)))}
    >
      {open.has(key) ? children() : null}
    </FilterSection>
  );
  // A store that was taken out of the library since can still have results.
  const shownStores = [
    ...new Set([
      ...stores.map((id) => id.toLowerCase()),
      ...pool.flatMap(titleStores),
      ...search.stores,
    ]),
  ];
  return (
    <>
      <div className="flex min-h-9 items-center justify-between gap-2 pb-2">
        <h2 className="font-display text-lg font-semibold text-ink">Filters</h2>
        {storeFilterCount(search) > 0 ? (
          <Button
            variant="ghost"
            className="px-2 py-1"
            onClick={() =>
              onChange({
                ...newStoreSearch(search.q),
                field: search.field,
                sort: search.sort,
                dir: search.dir,
                language: search.language,
              })
            }
          >
            Clear all
          </Button>
        ) : null}
      </div>
      {part("stores", "Stores", () =>
        shownStores.length === 0 ? (
          <p className="px-1 text-sm text-ink/70">No store is on.</p>
        ) : (
          shownStores.map((id) => (
            <Choice
              key={id}
              on={search.stores.includes(id)}
              onToggle={() => onChange({ ...search, stores: toggled(search.stores, id) })}
              works={countChoice(pool, search, "stores", (t) => titleStores(t).includes(id))}
            >
              <StoreLogo source={id} className="h-4 w-4" />
              <span className="min-w-0 flex-1 truncate">{storeLabel(id)}</span>
            </Choice>
          ))
        ),
      )}
      {part("show", "Show", () => (
        <>
          <Choice
            on={search.hideOwned}
            onToggle={() => onChange({ ...search, hideOwned: !search.hideOwned })}
            works={countChoice(pool, search, "show", (t) => Boolean(t.in_library))}
          >
            <span className="min-w-0 flex-1">Hide books I have</span>
          </Choice>
          <Choice
            on={search.hideVirtualVoice}
            onToggle={() => onChange({ ...search, hideVirtualVoice: !search.hideVirtualVoice })}
          >
            <span className="min-w-0 flex-1">Hide Virtual Voice</span>
          </Choice>
        </>
      ))}
      {part("match", "Match with your taste", () =>
        TASTE_MATCH_FILTERS.map(({ value, label }) => {
          const least = value as MatchChoice;
          return (
            <Choice
              key={value}
              on={search.matches.includes(least)}
              onToggle={() => onChange({ ...search, matches: toggled(search.matches, least) })}
              works={countChoice(
                pool,
                search,
                "match",
                (t) => (t.taste_match ?? -1) >= Number(value),
              )}
            >
              <span className="min-w-0 flex-1">{label}</span>
            </Choice>
          );
        }),
      )}
      {part("ratings", "Customer reviews", () =>
        RATINGS.map((stars) => (
          <Choice
            key={stars}
            on={search.ratings.includes(stars)}
            onToggle={() => onChange({ ...search, ratings: toggled(search.ratings, stars) })}
            works={countChoice(pool, search, "ratings", (t) => (t.rating_overall ?? 0) >= stars)}
          >
            <span className="min-w-0 flex-1">{stars} stars and up</span>
          </Choice>
        )),
      )}
      {part("runtimes", "Runtime", () =>
        RUNTIMES.map(({ value, label }: { value: RuntimeChoice; label: string }) => (
          <Choice
            key={value}
            on={search.runtimes.includes(value)}
            onToggle={() => onChange({ ...search, runtimes: toggled(search.runtimes, value) })}
            works={countChoice(pool, search, "runtimes", (t) => inRuntime(t, value))}
          >
            <span className="min-w-0 flex-1">{label}</span>
          </Choice>
        )),
      )}
      {NAME_PARTS.map(({ part: key, label }) =>
        part(key, label, () => {
          const options = nameChoices(pool, search, key);
          return options.length === 0 ? (
            <p className="px-1 text-sm text-ink/70">None in these results.</p>
          ) : (
            <ValueChoices
              label={label}
              options={options}
              chosen={search[key]}
              onToggle={(value) => onChange({ ...search, [key]: toggled(search[key], value) })}
            />
          );
        }),
      )}
    </>
  );
}
