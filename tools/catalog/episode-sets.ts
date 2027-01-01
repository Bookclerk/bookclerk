// The search sets of podcast episodes: where their files are, the manifest
// that puts them live, and what a newer set takes away from older ones
// (docs/adr/global-catalog.md#podcast-search).
//
// The shows have two sets of their own beside those of their episodes: one to
// search, and one whose vectors say what each show's episodes are like.
//
// A set is one that search-build.ts writes, its works being episodes. There
// are several: the seed's, then one a month, the running month's built again
// every day. Each file is kept in pieces small enough for a Worker to copy.
// A set also has `gone`: hashes of the keys that rows of older sets may not
// answer any more, since the episode was removed or has a newer row. A set
// may be left with no episode: it then has no search files, and what it takes
// from older sets still counts. And it has `about`, which no search reads: what
// its episodes and their feeds say of the shows, for the build of the shows'
// sets (show-about.ts).
//
// The manifest is this pipeline's own file but is checked like the others,
// and so are the counts of a set a Container built.

import {
  parseSearchManifest,
  SEARCH_FILES,
  type SearchFile,
  type SearchManifest,
} from "./search-files.ts";
import { termHash } from "./search-terms.ts";
import { GENERATION_PATTERN } from "./vector-files.ts";

/** Bucket key of the manifest of the episodes' sets. */
export const EPISODE_SETS_KEY = "podcasts/search/manifest.json";

/** Daily build time in UTC minutes since midnight, shared with the retry queue. */
export const EPISODE_MINUTE = 4 * 60 + 40;

/** Shared marker per source month and daily build for late episodes and transcripts. */
export const LATE_TRANSCRIPTS = "podcasts/late-transcripts/";

/** Bytes of a piece of a set's file; the last one of a file is shorter. */
export const SET_PIECE = 16 * 1024 * 1024;

/**
 * Most sets searched together: the seed's nine and more than two years of
 * months. A search holds all their centers.
 */
export const MAX_SETS = 40;

/** Most keys one set takes from older ones; eight bytes each stay in memory. */
export const MAX_GONE = 1_000_000;

/** Most replaced sets whose files are kept a while. */
const MAX_RETIRED_SETS = 100;

/** The set of the shows themselves; the others hold episodes. */
export const SHOWS_SET = "shows";

/** The set of the shows by what they are like, to find those like one of them. */
export const ALIKE_SET = "alike";

/** A set's name: one of the shows', a part of the seed or a month. */
const SET_NAME = /^(?:shows|alike|seed-\d{2}|\d{4}-(?:0[1-9]|1[0-2]))$/;

/** The files of an episodes' set. */
export type SetFile = SearchFile | "gone" | "about";

/** The files of a set, in the order they are copied. */
export const SET_FILES = [...SEARCH_FILES, "gone", "about"] as const satisfies readonly SetFile[];

/** Most bytes of an `about` file. */
export const MAX_ABOUT = 1024 * 1024 * 1024;

/** One set of episodes, or of the shows. */
export interface EpisodeSet {
  /** SHOWS_SET, ALIKE_SET, `seed-NN` or the month, `YYYY-MM`. */
  readonly name: string;
  /** Its counts and sizes; the generation names its folder. */
  readonly search: SearchManifest;
  /** How many keys it takes from older sets. */
  readonly gone: number;
  /** Bytes of what it says of the shows; 0 for the shows' own sets. */
  readonly about: number;
  /** Number of immutable show files read by a shows' set, when known. */
  readonly showFiles?: number;
}

/** What the manifest says. */
export interface EpisodeSets {
  /** The live sets, oldest first. */
  readonly sets: readonly EpisodeSet[];
  /** Sets replaced last time, whose files a search under way may still read. */
  readonly retired: readonly EpisodeSet[];
}

/**
 * The manifest's version. It changes when the sets' words, rows or files do,
 * so that a search never reads sets built for another one.
 */
const SETS_VERSION = 2;

/** What an empty set says of its vectors, since no model made any. */
const NO_MODEL = "none";

/**
 * The counts of a set without episodes, which has no search files.
 *
 * @param generation - The build's generation.
 * @returns The counts, all 0.
 */
export function emptySearch(generation: string): SearchManifest {
  return {
    generation,
    model: NO_MODEL,
    revision: NO_MODEL,
    dims: 0,
    works: 0,
    clusters: 0,
    sample: 0,
    sizes: { works: 0, centers: 0, terms: 0, postings: 0 },
  };
}

/**
 * Validates the counts of an empty set.
 *
 * @param value - Untrusted value.
 * @returns The counts, or undefined unless they are those of emptySearch.
 */
function parseEmptySearch(value: unknown): SearchManifest | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { version, sizes, ...own } = value as Record<string, unknown>;
  const { generation } = own;
  if (version !== 1 || typeof generation !== "string") return undefined;
  if (typeof sizes !== "object" || sizes === null || Array.isArray(sizes)) return undefined;
  const { sizes: noSizes, ...empty } = emptySearch(generation);
  const same = (got: object, wanted: object): boolean =>
    Object.entries(wanted).every(([key, at]) => (got as Record<string, unknown>)[key] === at);
  return same(own, empty) && same(sizes, noSizes) ? emptySearch(generation) : undefined;
}

/**
 * Whether a text names a set.
 *
 * @param name - Any text.
 * @returns True for SHOWS_SET, ALIKE_SET, `seed-NN` and `YYYY-MM`.
 */
export function isSetName(name: string): boolean {
  return SET_NAME.test(name);
}

/**
 * Whether a set holds episodes.
 *
 * @param name - Its name.
 * @returns False for the shows' own sets.
 */
export function ofEpisodes(name: string): boolean {
  return name !== SHOWS_SET && name !== ALIKE_SET;
}

/**
 * Size of one of a set's files.
 *
 * @param set - The set.
 * @param file - Which file.
 * @returns The size in bytes.
 */
export function setFileSize({ search, gone, about }: EpisodeSet, file: SetFile): number {
  switch (file) {
    case "gone":
      return 8 * gone;
    case "about":
      return about;
    case "works":
    case "centers":
    case "terms":
    case "postings":
      return search.sizes[file];
  }
}

/**
 * Bucket key of a piece of a set's file.
 *
 * @param set - The set.
 * @param file - Which file.
 * @param piece - The piece, from 0.
 * @returns The key.
 */
export function setPiecePath({ name, search }: EpisodeSet, file: SetFile, piece: number): string {
  const number = String(piece).padStart(3, "0");
  return `podcasts/search/${name}/${search.generation}/${file}-${number}.bin`;
}

/**
 * Every piece of a set, in a fixed order.
 *
 * @param set - The set.
 * @returns Each piece's key and exact size.
 */
export function setPieces(set: EpisodeSet): { path: string; size: number }[] {
  return SET_FILES.flatMap((file) => {
    const size = setFileSize(set, file);
    return Array.from({ length: Math.ceil(size / SET_PIECE) }, (_, i) => ({
      path: setPiecePath(set, file, i),
      size: Math.min(SET_PIECE, size - i * SET_PIECE),
    }));
  });
}

/**
 * Reads bytes of a set's file from its pieces.
 *
 * @param set - The set.
 * @param read - Reads a range of an object.
 * @param file - Which file.
 * @param offset - Where to start.
 * @param length - How many bytes.
 * @returns The bytes.
 */
export async function readSetFile(
  set: EpisodeSet,
  read: (path: string, offset: number, length: number, objectSize?: number) => Promise<Uint8Array>,
  file: SetFile,
  offset: number,
  length: number,
): Promise<Uint8Array> {
  const parts: Promise<Uint8Array>[] = [];
  for (let at = offset; at < offset + length;) {
    const inPiece = at % SET_PIECE;
    const own = Math.min(SET_PIECE - inPiece, offset + length - at);
    const objectSize = Math.min(SET_PIECE, setFileSize(set, file) - (at - inPiece));
    parts.push(read(setPiecePath(set, file, Math.floor(at / SET_PIECE)), inPiece, own, objectSize));
    at += own;
  }
  const [first, ...rest] = await Promise.all(parts);
  if (first === undefined) return new Uint8Array(0);
  if (rest.length === 0) return first;
  const whole = new Uint8Array(length);
  let at = 0;
  for (const part of [first, ...rest]) {
    whole.set(part, at);
    at += part.length;
  }
  return whole;
}

/**
 * Validates a set.
 *
 * @param value - Untrusted value.
 * @returns The set, or undefined when malformed.
 */
export function parseEpisodeSet(value: unknown): EpisodeSet | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { name, gone, about, search, showFiles } = value as Record<string, unknown>;
  if (typeof name !== "string" || !isSetName(name)) return undefined;
  if (typeof gone !== "number" || !Number.isInteger(gone) || gone < 0 || gone > MAX_GONE)
    return undefined;
  if (typeof about !== "number" || !Number.isInteger(about) || about < 0 || about > MAX_ABOUT)
    return undefined;
  if (about > 0 && !ofEpisodes(name)) return undefined;
  if (
    showFiles !== undefined &&
    (ofEpisodes(name) ||
      typeof showFiles !== "number" ||
      !Number.isSafeInteger(showFiles) ||
      showFiles < 1)
  )
    return undefined;
  const counts = parseSearchManifest(search) ?? parseEmptySearch(search);
  return counts === undefined || !GENERATION_PATTERN.test(counts.generation)
    ? undefined
    : { name, gone, about, search: counts, ...(showFiles === undefined ? {} : { showFiles }) };
}

/**
 * Validates the manifest of the episodes' sets.
 *
 * @param value - Untrusted value.
 * @returns What it says, or undefined when malformed: a set twice, or more
 *   sets than a search can hold.
 */
export function parseEpisodeSets(value: unknown): EpisodeSets | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { version, sets, retired } = value as Record<string, unknown>;
  if (version !== SETS_VERSION || !Array.isArray(sets) || !Array.isArray(retired)) return undefined;
  if (sets.length > MAX_SETS || retired.length > MAX_RETIRED_SETS) return undefined;
  const live = sets.map(parseEpisodeSet);
  const old = retired.map(parseEpisodeSet);
  const whole = (set: EpisodeSet | undefined): set is EpisodeSet => set !== undefined;
  if (!live.every(whole) || !old.every(whole)) return undefined;
  if (new Set(live.map(({ name }) => name)).size !== live.length) return undefined;
  return { sets: live, retired: old };
}

/**
 * Reads a version 1 manifest solely to plan an offline rebuild from rows.
 * No old set or file reference can reach a version 2 search this way.
 *
 * @param value - Untrusted legacy manifest.
 * @param generation - New folder, distinct even from retired generations.
 * @returns Live names in order plus the shows' second set, or undefined
 *   for a bad manifest, an unsafe generation or too many sets to publish.
 */
export function rebuildNames(value: unknown, generation: string): string[] | undefined {
  if (!GENERATION_PATTERN.test(generation) || typeof value !== "object" || value === null)
    return undefined;
  const { version, sets, retired } = value as Record<string, unknown>;
  if (version !== 1 || !Array.isArray(sets) || !Array.isArray(retired)) return undefined;
  if (sets.length > MAX_SETS || retired.length > MAX_RETIRED_SETS) return undefined;
  const legacy = (set: unknown): unknown => {
    if (typeof set !== "object" || set === null || Array.isArray(set)) return undefined;
    const { name, gone, search } = set as Record<string, unknown>;
    return name === ALIKE_SET ? undefined : { name, gone, search, about: 0 };
  };
  const parsed = parseEpisodeSets({
    version: SETS_VERSION,
    sets: sets.map(legacy),
    retired: retired.map(legacy),
  });
  if (
    parsed === undefined ||
    [...parsed.sets, ...parsed.retired].some(({ search }) => search.generation === generation)
  )
    return undefined;
  const names = parsed.sets.map(({ name }) => name);
  if (names.includes(SHOWS_SET)) names.push(ALIKE_SET);
  return names.length <= MAX_SETS ? names : undefined;
}

/**
 * A set as JSON has it.
 *
 * @param set - The set.
 * @returns What parseEpisodeSet reads.
 */
export function versioned(set: EpisodeSet): unknown {
  return { ...set, search: { version: 1, ...set.search } };
}

/**
 * Writes the manifest.
 *
 * @param sets - What it says.
 * @returns Its bytes; parseEpisodeSets reads them.
 */
export function episodeSetsBytes({ sets, retired }: EpisodeSets): Uint8Array {
  return new TextEncoder().encode(
    JSON.stringify({
      version: SETS_VERSION,
      sets: sets.map(versioned),
      retired: retired.map(versioned),
    }),
  );
}

/**
 * The manifest once some sets are live.
 *
 * @param before - The live manifest, if any.
 * @param made - The new sets. Each takes the place of one with its name, or
 *   is inserted in month order when a late file first creates a closed month.
 * @returns The manifest, and the keys of files nothing reads any more:
 *   those of sets replaced the time before.
 */
export function withSets(
  before: EpisodeSets | undefined,
  made: readonly EpisodeSet[],
): { sets: EpisodeSets; expired: string[] } {
  const { sets, retired } = before ?? { sets: [], retired: [] };
  const byName = new Map(made.map((set) => [set.name, set]));
  const replaced = sets.filter(({ name }) => byName.has(name));
  const next = sets.map((own) => byName.get(own.name) ?? own);
  for (const set of made) {
    if (sets.some((own) => own.name === set.name)) continue;
    // A delayed first row for a previously empty month has lower precedence
    // than any later month that has already been published.
    const later = /^\d/.test(set.name)
      ? next.findIndex(({ name }) => /^\d/.test(name) && name > set.name)
      : -1;
    if (later < 0) next.push(set);
    else next.splice(later, 0, set);
  }
  // One replaced by itself, as when a run is repeated, keeps its files.
  const kept = new Set([...next, ...replaced].flatMap(setPieces).map(({ path }) => path));
  const expired = retired.flatMap(setPieces).map(({ path }) => path);
  return {
    sets: { sets: next, retired: replaced },
    expired: expired.filter((path) => !kept.has(path)),
  };
}

/**
 * A key's hash, as `gone` holds it.
 *
 * @param key - An episode's key, or a show's 16 digits for all it had before.
 * @returns 64 bits.
 */
function goneHash(key: string): bigint {
  const [high, low] = termHash(key);
  return (BigInt(high) << 32n) | BigInt(low);
}

/**
 * Writes a set's `gone` file.
 *
 * @param keys - The keys, in any order.
 * @returns The hashes, rising, eight bytes each.
 */
export function writeGone(keys: Iterable<string>): Uint8Array {
  const hashes = BigUint64Array.from(new Set([...keys].map(goneHash))).sort();
  const out = new Uint8Array(hashes.length * 8);
  const view = new DataView(out.buffer);
  hashes.forEach((hash, i) => view.setBigUint64(i * 8, hash, true));
  return out;
}

/** What one set takes from older ones. */
export class GoneKeys {
  /** The hashes. */
  private readonly view: DataView;
  /** How many there are. */
  private readonly count: number;

  /**
   * Holds a `gone` file.
   *
   * @param bytes - The file.
   */
  constructor(bytes: Uint8Array) {
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
    this.count = Math.floor(bytes.length / 8);
  }

  /**
   * Whether an older set's row is gone.
   *
   * @param key - The episode's key, 32 hex digits.
   * @returns True when the set names the episode, or its whole show.
   */
  has(key: string): boolean {
    return this.holds(goneHash(key)) || this.holds(goneHash(key.slice(0, 16)));
  }

  /**
   * Checks a row once against all later sets when rebuilding show vectors.
   *
   * @param lists - The newer sets' files.
   * @param key - The episode's key.
   * @returns Whether any set names this episode or its entire show.
   */
  static any(lists: readonly GoneKeys[], key: string): boolean {
    const episode = goneHash(key);
    const show = goneHash(key.slice(0, 16));
    return lists.some((list) => list.holds(episode) || list.holds(show));
  }

  /**
   * Finds a hash.
   *
   * @param hash - The hash.
   * @returns Whether it is there.
   */
  private holds(hash: bigint): boolean {
    let low = 0;
    let high = this.count;
    while (low < high) {
      const middle = (low + high) >>> 1;
      const at = this.view.getBigUint64(middle * 8, true);
      if (at === hash) return true;
      if (at < hash) low = middle + 1;
      else high = middle;
    }
    return false;
  }
}
