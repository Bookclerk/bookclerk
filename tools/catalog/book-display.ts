// Reader-facing labels only. Raw subjects, source attributions, series ids
// and positions remain available to clients and the search indexes.
import { COMBINED, CONCEPTS, EXCLUDED } from "./genre-data.ts";
import type { RecordAnswer, ResolvedSeries } from "./records.ts";

/** One series and the position the source gives this work in that series. */
type Part = Pick<ResolvedSeries, "name" | "place">;

/** Compact display values shared by the records route and book reads. */
export interface BookDisplay {
  /** The most specific matching library labels in first-matched order. */
  readonly genres: readonly string[];
  /** Equivalent spellings grouped for display. */
  readonly series: readonly Part[];
}

/** The store suffixes recognized by bookclerk-resolve's clean_series_name. */
const MARKER =
  /(?:\( ?(?:un)?abridged(?: edition| version)? ?\)|\[ ?(?:un)?abridged(?: edition| version)? ?\]|(?: [-–—] |[:,] )(?:un)?abridged(?: edition| version)?)$/iu;

/** Strip only trailing edition markers and a redundant “Series” after a name. */
function seriesName(value: string): string {
  let name = value.trim().replace(/\s+/gu, " ");
  for (;;) {
    const shorter = name.replace(MARKER, "").trimEnd();
    if (!shorter || shorter === name) break;
    name = shorter;
  }
  const stem = name.replace(/ series$/iu, "");
  return /^(?:the|an?)$/iu.test(stem) ? name : stem;
}

/** The spelling comparison in ui/src/lib/catalogTitle.ts, after store cleanup. */
function seriesKey(name: string): string {
  return name
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .replace(/\([^)]*\)/gu, " ")
    .replace(/&/gu, " and ")
    .replace(/['’]/gu, "")
    .toLowerCase()
    .trim()
    .replace(/\s+/gu, " ");
}

/**
 * Keep competing positions distinct. Two numbered views of the same opening
 * books (“Red Rising Saga”, “Red Rising Trilogy”) may share a line only when
 * the positions agree. This shortcut never transfers a number between them.
 */
function displaySeries(parts: readonly Part[]): Part[] {
  const groups = new Map<string, { spellings: Map<string, number>; places: Set<string> }>();
  for (const part of parts) {
    const name = seriesName(part.name);
    const key = seriesKey(name);
    if (!key) continue;
    const group = groups.get(key) ?? {
      spellings: new Map<string, number>(),
      places: new Set<string>(),
    };
    group.spellings.set(name, (group.spellings.get(name) ?? 0) + 1);
    if (part.place?.trim()) group.places.add(part.place.trim());
    groups.set(key, group);
  }
  const visible = new Map<string, Part>();
  for (const [key, { spellings, places }] of groups) {
    const [name] = [...spellings].sort((a, b) => b[1] - a[1])[0]!;
    for (const place of places.size ? places : [""]) {
      const stem = place ? key.replace(/ trilogy$/u, " saga") : key;
      const id = JSON.stringify([stem, place]);
      if (visible.has(id)) continue;
      visible.set(id, place ? { name, place } : { name });
    }
  }
  return [...visible.values()];
}

/** The punctuation, apostrophe and ampersand fold in bookclerk-genres. */
function genreKey(label: string): string {
  return label
    .replace(/['’‘ʼ]/gu, "")
    .replace(/&/gu, " and ")
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .trim()
    .toLowerCase();
}

/** Exact names and store aliases, including categories naming several concepts. */
const aliases = new Map<string, string[]>();
/** Local names such as “Epic”, meaningful only below an ancestor. */
const local = new Map<string, string[]>();
/** Only exact Thema codes listed in the curated vocabulary are bundled. */
const codes = new Map<string, string[]>();
/** Each concept's immediate parent in its own facet. */
const parents = new Map<string, string>();
for (const [label, parent, names, contextual, thema] of CONCEPTS) {
  if (parent) parents.set(label, parent);
  for (const name of [label, ...names]) aliases.set(genreKey(name), [label]);
  for (const name of contextual) {
    const key = genreKey(name);
    local.set(key, [...(local.get(key) ?? []), label]);
  }
  for (const code of thema) codes.set(code, [...(codes.get(code) ?? []), label]);
}
for (const [name, labels] of COMBINED) aliases.set(genreKey(name), labels);

/** Whether a more specific label falls under a broader one. */
function below(label: string, ancestor: string): boolean {
  for (let at = parents.get(label); at; at = parents.get(at)) if (at === ancestor) return true;
  return false;
}

/**
 * Match one store ladder broadest first. Context can narrow a local name,
 * and a later piece can settle a combined category such as “Sci-Fi & Fantasy”.
 */
function matchPath(path: string[], found: Set<string>, retry: Set<string>) {
  const matched: string[] = [];
  const composite: { group: string[]; end: number }[] = [];
  for (const piece of path) {
    const key = genreKey(piece);
    const names = local.get(key)?.filter((label) => matched.some((m) => below(label, m)));
    const hits = names?.length ? names : (aliases.get(key) ?? codes.get(piece));
    if (!hits) {
      if (path.length === 1 && local.has(key)) retry.add(key);
      continue;
    }
    matched.push(...hits);
    if (hits.length > 1 && aliases.get(key) === hits)
      composite.push({ group: hits, end: matched.length });
  }
  const pruned = new Set<string>();
  for (const { group, end } of composite) {
    const later = matched.slice(end);
    const kept = group.filter((parent) => later.some((c) => c === parent || below(c, parent)));
    if (kept.length) for (const label of group) if (!kept.includes(label)) pruned.add(label);
  }
  for (const label of matched) if (!pruned.has(label)) found.add(label);
}

/** Source namespaces apply to the entire label, including any commas. */
function genrePiece(text: string): string {
  const label = text.trim();
  const lower = label.toLowerCase();
  if (EXCLUDED.some((prefix) => lower.startsWith(prefix))) return "";
  return label.replace(/^genre:\s*/iu, "");
}

/**
 * A catalog field can be one store label without the trailing semicolon
 * that the library's genre_labels_text uses to protect its commas. Try the
 * whole label before falling back to the older comma-list convention.
 */
function genreLabels(text: string): string[] {
  if (/[;|>]/u.test(text)) return text.split(/[;|]/u, 64);
  if (!text.includes(",")) return [text];
  const label = genrePiece(text);
  if (!label) return [];
  return aliases.has(genreKey(label)) ? [text] : text.split(",", 64);
}

/**
 * Preserve whole labels and context from structured paths.
 * As in the library, a flat “Epic” may be disambiguated by another “Fantasy”
 * tag. Unmatched subject text stays in the raw source fields.
 */
function displayGenres(genres: readonly string[]): string[] {
  const found = new Set<string>();
  const retry = new Set<string>();
  for (const text of genres) {
    for (const label of genreLabels(text)) {
      const path = label.split(">", 8).map(genrePiece).filter(Boolean);
      matchPath(path, found, retry);
    }
  }
  const context = [...found];
  for (const key of retry)
    for (const label of local.get(key) ?? [])
      if (context.some((parent) => below(label, parent))) found.add(label);
  const labels = [...found];
  return labels.filter((parent) => !labels.some((label) => below(label, parent)));
}

/** Map the caller's own resolved values, including any confirmed edition supplements. */
export function bookDisplay(genres: readonly string[], series: readonly Part[]): BookDisplay {
  return { genres: displayGenres(genres), series: displaySeries(series) };
}

/** Enrich public responses only, keeping imports, indexes and bulk exports unchanged. */
export function displayRecord(record: RecordAnswer): RecordAnswer {
  const { genres, series } = record.resolved ?? {};
  if (!genres?.length && !series?.length) return record;
  const display = bookDisplay(genres?.map((g) => g.value) ?? [], series?.map((s) => s.value) ?? []);
  return { ...record, display };
}
