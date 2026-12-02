import type {
  FacetValue,
  FacetValuesPage,
  GenreFacet,
  WorkFacet,
  WorkSummary,
  WorksPage,
  WorksQuery,
} from "@/lib/api";

/** The detail dialog's clickable metadata kinds (see `TitleDetailModal`). */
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
 * @returns The works and the cursor after them.
 */
export async function readWorks(
  fetchPage: (query: WorksQuery) => Promise<WorksPage>,
  query: Omit<WorksQuery, "cursor" | "limit">,
  wanted: number,
  continuation?: WorksContinuation,
  isCurrent: () => boolean = () => true,
  invalidate: () => void = () => {},
): Promise<WorksRead> {
  const works: WorkSummary[] = [];
  let next: string | null = continuation?.cursor ?? null;
  let first = true;
  let revision = continuation?.revision;
  const pageLimit = Math.min(MAX_WORKS_PAGE, Math.max(1, wanted));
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
        return { works: page.works, next: null, revision, delta: true };
      }
    }
    works.push(...page.works);
    next = page.next_cursor ?? null;
    first = false;
  }
  return {
    works,
    next,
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

/** The library page's facet filter choices (`all` filters by none). */
export const FACET_OPTIONS: { value: WorkFacet | "all"; label: string }[] = [
  { value: "all", label: "No filter" },
  { value: "author", label: "Author" },
  { value: "series", label: "Series" },
  { value: "genre", label: "Genre" },
  { value: "narrator", label: "Narrator" },
  { value: "publisher", label: "Publisher" },
  { value: "source", label: "Store" },
  { value: "library_tag", label: "Library tags" },
  { value: "collection", label: "Collection" },
  { value: "tag", label: "My tags" },
  { value: "progress", label: "My progress" },
];

/** The select value standing for "in no series" (sent as an empty value). */
export const NO_SERIES = "__none__";

/** Most values {@link readFacetValues} reads for one menu. */
export const MAX_FACET_VALUES = 5000;

/** One choice of a facet filter's menu. */
export interface FacetOption {
  /** What the works query sends. */
  value: string;
  /** What the menu shows. */
  label: string;
  /** For genres: the vocabulary facet heading the choice is listed under. */
  group?: string;
}

/** Headings of the genre vocabulary's facets, in menu order. */
const GENRE_GROUPS: { facet: GenreFacet; label: string }[] = [
  { facet: "genre", label: "Genre" },
  { facet: "audience", label: "Audience" },
  { facet: "form", label: "Form" },
  { facet: "theme", label: "Theme" },
];

/**
 * Arranges genre values as the vocabulary's tree: grouped by facet, each
 * root followed by its children (indented), alphabetical at each level.
 * Values without a concept id are listed last as they came.
 *
 * @param values - The genre facet's values.
 * @returns Menu choices; each value is the concept id.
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
    const indent = "\u00a0\u00a0\u00a0".repeat(depth);
    out.push({ value: v.id ?? v.value, label: `${indent}${v.value} (${v.works})`, group });
    for (const child of byParent.get(v.id ?? "") ?? []) walk(child, depth + 1, group);
  };
  for (const { facet, label } of GENRE_GROUPS) {
    for (const root of byParent.get("") ?? []) {
      if ((root.group ?? "genre") === facet) walk(root, 0, label);
    }
  }
  for (const v of values) {
    if (!v.id) out.push({ value: v.value, label: `${v.value} (${v.works})` });
  }
  return out;
}

/**
 * Splits menu choices into runs that share a group heading, in order, so a
 * menu can render each run under one `optgroup`.
 *
 * @param options - Menu choices.
 * @returns The runs; a run of ungrouped choices has no `group`.
 */
export function facetOptionGroups(
  options: FacetOption[],
): { group?: string; options: FacetOption[] }[] {
  const runs: { group?: string; options: FacetOption[] }[] = [];
  for (const opt of options) {
    const last = runs[runs.length - 1];
    if (last && last.group === opt.group) last.options.push(opt);
    else runs.push({ group: opt.group, options: [opt] });
  }
  return runs;
}

/**
 * The value choices of a facet filter's menu.
 *
 * Progress has fixed choices; series adds "No series" first; every other
 * facet lists the values the library's works have, read page by page (up
 * to {@link MAX_FACET_VALUES}). Genres come back as the vocabulary tree
 * (see {@link genreMenu}).
 *
 * @param fetchPage - Reads one page of values (`fetchFacetValues`).
 * @param facet - The facet.
 * @returns Menu choices, in menu order.
 */
export async function readFacetValues(
  fetchPage: (facet: Exclude<WorkFacet, "progress">, cursor?: string) => Promise<FacetValuesPage>,
  facet: WorkFacet,
): Promise<FacetOption[]> {
  if (facet === "progress") {
    return [
      { value: "finished", label: "Finished" },
      { value: "not_finished", label: "Not finished" },
    ];
  }
  const out: FacetOption[] = facet === "series" ? [{ value: NO_SERIES, label: "No series" }] : [];
  const genres: FacetValue[] = [];
  let cursor: string | undefined;
  let read = 0;
  do {
    const page = await fetchPage(facet, cursor);
    for (const v of page.values) {
      if (facet === "genre") genres.push(v);
      else out.push({ value: v.value, label: `${v.value} (${v.works})` });
    }
    read += page.values.length;
    cursor = page.next_cursor ?? undefined;
  } while (cursor && read < MAX_FACET_VALUES);
  return facet === "genre" ? genreMenu(genres) : out;
}

/**
 * The `facet` and `value` a works query sends for the menus' choice.
 *
 * @param facet - The chosen facet, or `all`.
 * @param value - The chosen value; `null` while none is chosen.
 * @returns The query fields; empty when no filter applies.
 */
export function facetQuery(
  facet: WorkFacet | "all",
  value: string | null,
): Pick<WorksQuery, "facet" | "value"> {
  if (facet === "all" || value === null) return {};
  return { facet, value: value === NO_SERIES ? "" : value };
}
