import {
  MAX_WORKS_FILTER_VALUES,
  type FacetValue,
  type FacetValuesPage,
  type FixedFacet,
  type GenreFacet,
  type WorkFacet,
  type WorkSummary,
  type WorksFilters,
  type WorksPage,
  type WorksQuery,
} from "@/lib/api";
import { TASTE_MATCH_FILTERS } from "@/lib/tasteMatch";

/** The kinds of names and genres a book page links (see `BookFacts`). */
export type MetaSearchKind = "authors" | "narrators" | "series" | "genres";

/**
 * The works search a click on a detail's author, narrator, series or
 * genre runs.
 *
 * Authors, narrators and series use their field (`author:"…"`); genres
 * have no field in the works index, so a genre is searched as a phrase.
 *
 * @param kind - What was clicked.
 * @param value - Its text.
 * @returns A works query (`q`).
 */
export function metaSearchQuery(kind: MetaSearchKind, value: string): string {
  const phrase = `"${value.replace(/["\\]/g, " ").trim()}"`;
  switch (kind) {
    case "authors":
      return `author:${phrase}`;
    case "narrators":
      return `narrator:${phrase}`;
    case "series":
      return `series:${phrase}`;
    case "genres":
      return phrase;
  }
}

/** Works read from the first page on, and where the next page starts. */
export interface WorksRead {
  /** Revision at the start of this read, when the server supplied one. */
  revision?: string;
  /** A continuation changed revisions and this result is a fresh first page. */
  replaced?: boolean;
  /** Revision observed on a live browse that cannot be conditionally cached. */
  livePageRevision?: string;
  /** The client's previous rows and cursor are still current. */
  unchanged?: boolean;
  /** The works array holds only rows changed since the supplied revision. */
  delta?: boolean;
  /** The works, in page order. */
  works: WorkSummary[];
  /** Cursor of the page after them; `null` when they are the last. */
  next: string | null;
  /** How many works pass the filters in all, when the server counted them. */
  total?: number;
}

/** The authorized list a continuation would extend. */
export interface WorksContinuation {
  /** Token for the next page of the displayed list. */
  cursor: string;
  /**
   * Revision of the displayed list. Each continuation reply must carry
   * exactly this revision: a reply with another one, or with one when this
   * is absent (or none when it is present), replaces the list. Ignored when
   * `livePageRevision` is set.
   */
  revision?: string;
  /**
   * Revision a live browse observed. Only replies that carry a revision are
   * compared with it; a reply without one is accepted.
   */
  livePageRevision?: string;
}

/** Most works one request asks for (the daemon's own cap). */
export const MAX_WORKS_PAGE = 200;

/**
 * Reads pages of works until at least `wanted` are in hand or none are
 * left, starting at the continuation (or the first page).
 *
 * A filtered search page can come back short and still carry a cursor, so
 * a read keeps going while pages answer with one; it stops after an empty
 * page that has no cursor.
 *
 * @param fetchPage - Reads one page (`fetchWorks`).
 * @param query - Filters and order, without `cursor` or `limit`.
 * @param wanted - How many works to read at least.
 * @param continuation - Prior cursor and revision when appending.
 * @param isCurrent - Checked between pages; a read for a stale query stops
 *   early, returning what it has.
 * @param invalidate - Clears the displayed rows before replacing a changed scope.
 * @param pageSize - How many works to ask for at a time: the size later
 *   pages will ask with, when the order has a revision.
 * @returns The works and the cursor after them.
 */
export async function readWorks(
  fetchPage: (query: WorksQuery) => Promise<WorksPage>,
  query: Omit<WorksQuery, "cursor" | "limit">,
  wanted: number,
  continuation?: WorksContinuation,
  isCurrent: () => boolean = () => true,
  invalidate: () => void = () => {},
  pageSize: number = wanted,
): Promise<WorksRead> {
  const works: WorkSummary[] = [];
  let next: string | null = continuation?.cursor ?? null;
  let first = true;
  let total: number | undefined;
  let revision = continuation?.revision;
  const pageLimit = Math.min(MAX_WORKS_PAGE, Math.max(1, pageSize));
  while (first || (next !== null && works.length < wanted && isCurrent())) {
    const page = await fetchPage({
      ...query,
      ...(next !== null ? { since: "" } : {}),
      cursor: next ?? undefined,
      // Page size is part of a browse revision. Short continuation pages
      // must ask with the same limit even when fewer rows are still wanted.
      limit:
        revision !== undefined || continuation?.livePageRevision !== undefined
          ? pageLimit
          : Math.min(pageLimit, Math.max(1, wanted - works.length)),
    });
    const changed =
      continuation?.livePageRevision !== undefined
        ? page.revision !== undefined && page.revision !== continuation.livePageRevision
        : page.revision !== revision;
    if (next !== null && changed) {
      // The cursor belongs to the previous scope or ordering. Discard the
      // continuation, even if the old scope becomes valid again on the retry.
      if (!isCurrent()) return { works: [], next: null };
      invalidate();
      const fresh = await fetchPage({
        ...query,
        since: "",
        limit: pageLimit,
      });
      // Some providers can pin the account set for the first page but hit a
      // limit with the extra cursor binds. Keep this whole browse live until
      // its next reload, so it can scroll beyond that cursor without caching.
      const mixed = (fresh.revision === undefined) !== (page.revision === undefined);
      return {
        works: fresh.works,
        next: fresh.next_cursor ?? null,
        ...(fresh.total === undefined ? {} : { total: fresh.total }),
        replaced: true,
        ...(mixed
          ? { livePageRevision: fresh.revision ?? page.revision }
          : { revision: fresh.revision }),
      };
    }
    if (first && continuation?.livePageRevision === undefined) {
      revision = page.revision;
      if (revision !== undefined && page.changed_ids?.length === 0) {
        return { works: [], next: null, revision, unchanged: true };
      }
      if (revision !== undefined && page.changed_ids) {
        return {
          works: page.works,
          next: null,
          revision,
          delta: true,
          ...(page.total === undefined ? {} : { total: page.total }),
        };
      }
    }
    if (first) total = page.total;
    works.push(...page.works);
    next = page.next_cursor ?? null;
    first = false;
  }
  return {
    works,
    next,
    ...(total === undefined ? {} : { total }),
    ...(continuation?.livePageRevision !== undefined
      ? { livePageRevision: continuation.livePageRevision }
      : revision === undefined
        ? {}
        : { revision }),
  };
}

/**
 * Replaces changed rows in place when each is present and its sort keys
 * are stable. A newly visible row or a changed order needs a fresh first page.
 *
 * @param loaded - The current list.
 * @param updated - Visible rows in the revision delta.
 * @returns The patched list, or null to restart the query.
 */
export function patchWorks(loaded: WorkSummary[], updated: WorkSummary[]): WorkSummary[] | null {
  const changes = new Map(updated.map((row) => [row.id, row]));
  const keys = [
    "title",
    "authors",
    "series",
    "series_position",
    "added_at",
    "length_minutes",
    "purchased_at",
  ] as const;
  const rows = [];
  for (const row of loaded) {
    const change = changes.get(row.id);
    if (change && keys.some((key) => change[key] !== row[key])) return null;
    rows.push(change ?? row);
    changes.delete(row.id);
  }
  return changes.size ? null : rows;
}

/**
 * A list read again, with the rows that say the same as before kept as the
 * objects they were, so what was looked up for them still holds.
 *
 * @param loaded - The list before.
 * @param read - The list now.
 * @returns The list now; `loaded` itself when nothing changed.
 */
export function keepUnchanged(loaded: WorkSummary[], read: WorkSummary[]): WorkSummary[] {
  const before = new Map(loaded.map((row) => [row.id, row]));
  const rows = read.map((row) => {
    const known = before.get(row.id);
    return known && JSON.stringify(known) === JSON.stringify(row) ? known : row;
  });
  const same = rows.length === loaded.length && rows.every((row, i) => row === loaded[i]);
  return same ? loaded : rows;
}

/** The Library's filter lists, in the order the Filters panel shows them. */
export const FILTER_LISTS: readonly { facet: WorkFacet; label: string }[] = [
  { facet: "status", label: "Status" },
  { facet: "media_kind", label: "Format" },
  { facet: "kind", label: "Type" },
  { facet: "genre", label: "Genre" },
  { facet: "author", label: "Author" },
  { facet: "narrator", label: "Narrator" },
  { facet: "series", label: "Series" },
  { facet: "publisher", label: "Publisher" },
  { facet: "source", label: "Store" },
  { facet: "library_tag", label: "Library tags" },
  { facet: "collection", label: "Collection" },
  { facet: "tag", label: "My tags" },
  { facet: "progress", label: "My progress" },
  { facet: "match", label: "Match with your taste" },
];

/** The filters that read something of the person's own. */
export const PERSONAL_FACETS: readonly WorkFacet[] = ["tag", "progress", "match"];

/** Most values {@link readFacetValues} reads for one list. */
export const MAX_FACET_VALUES = 5000;

/** One choice of a filter list. */
export interface FacetOption {
  /** What the works query sends. */
  value: string;
  /** What the list shows. */
  label: string;
  /** How many of the library's works have it, when known. */
  works?: number;
  /** For genres: the vocabulary facet heading the choice is listed under. */
  group?: string;
  /** For genres: how many concepts it sits under. */
  depth?: number;
}

/** A filter value with a fixed name. */
interface NamedValue {
  /** The value the server knows. */
  value: string;
  /** What people read. */
  label: string;
}

/** The facets whose values are fixed names, with their labels in list order. */
export const NAMED_VALUES: Partial<Record<WorkFacet, readonly NamedValue[]>> = {
  status: [
    { value: "not_acquired", label: "Not acquired" },
    { value: "queued", label: "Queued" },
    { value: "downloading", label: "Downloading" },
    { value: "acquired", label: "Acquired" },
    { value: "error", label: "Did not download" },
  ],
  media_kind: [
    { value: "audio", label: "Audio" },
    { value: "ebook", label: "Ebook" },
    { value: "print", label: "Print" },
  ],
  kind: [
    { value: "book", label: "Books" },
    { value: "podcast", label: "Podcasts" },
  ],
  progress: [
    { value: "listening", label: "Listening" },
    { value: "not_started", label: "Not started" },
    { value: "finished", label: "Finished" },
    { value: "not_finished", label: "Not finished" },
  ],
  match: TASTE_MATCH_FILTERS,
};

/** Headings of the genre vocabulary's facets, in list order. */
const GENRE_GROUPS: { facet: GenreFacet; label: string }[] = [
  { facet: "genre", label: "Genre" },
  { facet: "audience", label: "Audience" },
  { facet: "form", label: "Form" },
  { facet: "theme", label: "Theme" },
];

/**
 * Arranges genre values as the vocabulary's tree: grouped by facet, each
 * root followed by its children, alphabetical at each level. Values without
 * a concept id are listed last as they came.
 *
 * @param values - The genre facet's values.
 * @returns List choices; each value is the concept id.
 */
export function genreMenu(values: FacetValue[]): FacetOption[] {
  const byParent = new Map<string, FacetValue[]>();
  const ids = new Set(values.flatMap((v) => (v.id ? [v.id] : [])));
  for (const v of values) {
    if (!v.id) continue;
    // A concept whose parent the library has no work under shows as a root.
    const parent = v.parent && ids.has(v.parent) ? v.parent : "";
    const list = byParent.get(parent) ?? [];
    list.push(v);
    byParent.set(parent, list);
  }
  for (const list of byParent.values()) list.sort((a, b) => a.value.localeCompare(b.value));
  const out: FacetOption[] = [];
  const walk = (v: FacetValue, depth: number, group: string) => {
    out.push({ value: v.id ?? v.value, label: v.value, works: v.works, group, depth });
    for (const child of byParent.get(v.id ?? "") ?? []) walk(child, depth + 1, group);
  };
  for (const { facet, label } of GENRE_GROUPS) {
    for (const root of byParent.get("") ?? []) {
      if ((root.group ?? "genre") === facet) walk(root, 0, label);
    }
  }
  for (const v of values) {
    if (!v.id) out.push({ value: v.value, label: v.value, works: v.works });
  }
  return out;
}

/**
 * The choices of one filter list.
 *
 * Progress and the taste match have fixed choices; series adds "No series" first; every other
 * facet lists the values the library's works have, read page by page (up
 * to {@link MAX_FACET_VALUES}), with how many have each. Genres come back
 * as the vocabulary tree (see {@link genreMenu}).
 *
 * @param fetchPage - Reads one page of values (`fetchFacetValues`).
 * @param facet - The facet.
 * @returns The choices, in list order.
 */
export async function readFacetValues(
  fetchPage: (facet: Exclude<WorkFacet, FixedFacet>, cursor?: string) => Promise<FacetValuesPage>,
  facet: WorkFacet,
): Promise<FacetOption[]> {
  const named = NAMED_VALUES[facet];
  if (facet === "progress" || facet === "match") return [...(named ?? [])];
  const values: FacetValue[] = [];
  let cursor: string | undefined;
  do {
    const page = await fetchPage(facet, cursor);
    values.push(...page.values);
    cursor = page.next_cursor ?? undefined;
  } while (cursor && values.length < MAX_FACET_VALUES);
  if (facet === "genre") return genreMenu(values);
  if (named) {
    const works = new Map(values.map((v) => [v.value, v.works]));
    return named.map((option) => ({ ...option, works: works.get(option.value) ?? 0 }));
  }
  const options = values.map((v) => ({
    value: v.value,
    label: v.store ?? v.value,
    works: v.works,
  }));
  return facet === "series" ? [{ value: "", label: "No series" }, ...options] : options;
}

/**
 * How many values the filters name, over all facets.
 *
 * @param filters - The filters.
 * @returns The count.
 */
export function filterCount(filters: WorksFilters): number {
  return Object.values(filters).reduce((sum, values) => sum + values.length, 0);
}

/**
 * How much of a page's limit one value takes: a genre counts once for each
 * label it lists, by the separators store labels are split at.
 *
 * @param facet - The value's facet.
 * @param value - The value.
 * @returns How many values the server counts it as.
 */
export function filterCost(facet: WorkFacet, value: string): number {
  return facet === "genre" ? value.split(/[,;|>]/).length : 1;
}

/**
 * Whether the server takes the filters on one page.
 *
 * @param filters - The filters.
 * @returns False when they name more values than a page can take.
 */
export function filtersFit(filters: WorksFilters): boolean {
  const more = (filters.genre ?? []).reduce((sum, v) => sum + filterCost("genre", v) - 1, 0);
  return filterCount(filters) + more <= MAX_WORKS_FILTER_VALUES;
}

/**
 * The filters with one value turned on or off.
 *
 * @param filters - The filters in force.
 * @param facet - The value's facet.
 * @param value - The value.
 * @returns New filters without empty facets, or `filters` itself when
 *   another value would be more than a page can take.
 */
export function toggleFilter(filters: WorksFilters, facet: WorkFacet, value: string): WorksFilters {
  const current = filters[facet] ?? [];
  const on = current.includes(value);
  const next = withFilter(
    filters,
    facet,
    on ? current.filter((other) => other !== value) : [...current, value],
  );
  return on || filtersFit(next) ? next : filters;
}

/**
 * The filters with one facet's values replaced.
 *
 * @param filters - The filters in force.
 * @param facet - The facet.
 * @param values - Its values; none removes the facet.
 * @returns New filters without empty facets.
 */
export function withFilter(
  filters: WorksFilters,
  facet: WorkFacet,
  values: readonly string[],
): WorksFilters {
  const { [facet]: _, ...rest } = filters;
  return values.length > 0 ? { ...rest, [facet]: values } : rest;
}

/**
 * Whether the filters read the person's own tags, progress or taste, which
 * change without a new revision of the works list.
 *
 * @param filters - The filters.
 * @returns True when a reload must read the loaded range again.
 */
export function isPersonalFilter(filters: WorksFilters): boolean {
  return Boolean(PERSONAL_FACETS.some((facet) => filters[facet]?.length));
}

/**
 * The filters without those that read the person's own tags, progress or taste.
 *
 * @param filters - The filters.
 * @returns The rest, or `filters` itself when there are none to take off.
 */
export function withoutPersonal(filters: WorksFilters): WorksFilters {
  return isPersonalFilter(filters)
    ? PERSONAL_FACETS.reduce((rest, facet) => withFilter(rest, facet, []), filters)
    : filters;
}
