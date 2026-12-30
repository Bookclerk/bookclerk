// The files podcasts are published in
// (docs/adr/global-catalog.md#podcast-index-import).
//
// Four sets of files under `podcasts/`: record entries by catalog id,
// identifier and title index rows, and titles by spelling and by sound for
// autocomplete. Records are cut into 4,096 shards by the first 12 bits of
// their keys, about 50 shows each, and rows into 256 by the first byte of
// theirs; titles are cut where an entry's id says so, so a title
// that comes or goes changes the one file it is in. A file is named by the
// hash of its bytes, so a run that makes the same file again finds it
// published and writes only what changed. The manifest is replaced last,
// and files it no longer names wait there to be deleted. Sans-IO: entries
// in, files and manifests out.

import { shardName, type RetiredFile } from "./claim-files.ts";
import { compareBytes } from "./identifiers.ts";
import { FEED_PARTS } from "./feed-state.ts";
import { NAME_FILE_ROWS, RECORD_LAYOUT, writeNameFile, type NameFile } from "./name-files.ts";
import { buildNameRun, decodeNameRun, type NameEntry, type NameSet } from "./name-runs.ts";
import { writeIndexFile, type IndexRow } from "./parquet-index.ts";
import type { HeldShow } from "./podcast-export.ts";
import { rowOrder, type ShowEntries } from "./podcast-records.ts";
import { recordKey } from "./records.ts";

/** Object key of the podcast manifest. */
export const PODCAST_MANIFEST_KEY = "podcasts/manifest.json";

/** Shards the records are cut into, so that one changed show rewrites about 50. */
export const RECORD_SHARDS = 4096;

/** Shards the index rows are cut into, as lookupIdentifiers reads them. */
export const INDEX_SHARDS = 256;

/** Most files of titles one set may have. */
export const MAX_TITLE_FILES = 4096;

/** Most replaced files the manifest lists while they wait to be deleted. */
export const MAX_RETIRED = 65_536;

/** Seconds a replaced file is kept: longer than any reader holds a manifest. */
export const RETIRE_SECONDS = 3600;

/**
 * One title in about this many ends its file; a power of two. A file is
 * then about 2,000 titles, one read of a row group or two.
 */
const TITLE_CUT = 2048;

/** A set of files: records, index rows, titles by spelling, titles by sound. */
export type PodcastPart = "r" | "i" | "n" | "s";

/**
 * The object key of a part's feed list.
 *
 * @param part - The part.
 * @param bytes - The list (feedListText as UTF-8).
 * @returns The key, which names its content.
 */
export async function feedListPath(part: number, bytes: Uint8Array): Promise<string> {
  return `podcasts/f-${shardName(part)}-${await contentName(bytes)}.txt`;
}

/** What the manifest says is live. */
export interface PodcastManifest {
  /** The day of the export it was made from, `YYYY-MM-DD`. */
  readonly export: string;
  /** Shows listed. */
  readonly shows: number;
  /** The record files, in shard order; `first` is the first key. */
  readonly records: readonly NameFile[];
  /** The index files, in shard order; `first` is the shard as two hex digits. */
  readonly index: readonly NameFile[];
  /** The titles' files, in key order. */
  readonly names: Readonly<Record<NameSet, readonly NameFile[]>>;
  /** Object keys of the listed shows' feeds, one file a part (feedListText). */
  readonly feeds: readonly string[];
  /** Object key of what the next run must know of the listed shows (stateText). */
  readonly state: string;
  /** Replaced files not deleted yet. */
  readonly retired: readonly RetiredFile[];
}

/** A file made from the listed shows. */
export interface BuiltFile extends NameFile {
  /** The set it is in. */
  readonly part: PodcastPart;
  /** Its bytes. */
  readonly bytes: Uint8Array;
}

/** UTF-8 encoder shared by this module. */
const encoder = new TextEncoder();

/**
 * The name a file has for its content.
 *
 * @param bytes - The file.
 * @returns The first 16 hex digits of its SHA-256.
 */
export async function contentName(bytes: Uint8Array): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return recordKey(new Uint8Array(digest, 0, 8));
}

/**
 * Names a file by its content.
 *
 * @param part - The set it is in.
 * @param shard - Its shard in hex digits, for records and index rows.
 * @param first - Its first key, or its shard.
 * @param bytes - The file.
 * @returns The file.
 */
async function built(
  part: PodcastPart,
  shard: string | undefined,
  first: string,
  bytes: Uint8Array,
): Promise<BuiltFile> {
  const name = [part, ...(shard === undefined ? [] : [shard]), await contentName(bytes)].join("-");
  return { part, path: `podcasts/${name}.parquet`, first, size: bytes.length, bytes };
}

/**
 * Cuts one set of titles into files.
 *
 * @param entries - The titles, in any order.
 * @param cut - One title in about this many ends a file; a power of two.
 * @yields Each file's titles, in key order.
 */
function* titleFiles(entries: readonly NameEntry[], cut: number): Generator<NameEntry[]> {
  let open: NameEntry[] = [];
  for (const entry of decodeNameRun(buildNameRun(entries))) {
    open.push(entry);
    // Ids are hashes, so their last bytes pick a title at random but always the same way.
    const [high = 0, low = 0] = entry.cid.subarray(14);
    if (((high << 8) | low) % cut !== 0 && open.length < NAME_FILE_ROWS) continue;
    yield open;
    open = [];
  }
  if (open.length > 0) yield open;
}

/**
 * Makes every file of the listed shows. The same shows give the same
 * files, whatever order they come in.
 *
 * @param shows - Each show's entries.
 * @param cut - One title in about this many ends a file; TITLE_CUT unless a test needs less.
 * @yields The files: records, index, titles by spelling, titles by sound,
 *   each set in the order its manifest list has.
 */
export async function* podcastFiles(
  shows: readonly ShowEntries[],
  cut: number = TITLE_CUT,
): AsyncGenerator<BuiltFile> {
  const records = Array.from({ length: RECORD_SHARDS }, (): NameEntry[] => []);
  const index = Array.from({ length: INDEX_SHARDS }, (): IndexRow[] => []);
  for (const show of shows) {
    records[parseInt(show.key.slice(0, 3), 16)]?.push(...show.records);
    for (const row of show.index) index[row.key[0] ?? 0]?.push(row);
  }
  for (const [shard, entries] of records.entries()) {
    const sorted = decodeNameRun(buildNameRun(entries));
    const [first] = sorted;
    if (first === undefined) continue;
    const bytes = writeNameFile(sorted, RECORD_LAYOUT.rowGroup, RECORD_LAYOUT.statistics);
    yield await built("r", shard.toString(16).padStart(3, "0"), first.key, new Uint8Array(bytes));
  }
  for (const [shard, rows] of index.entries()) {
    if (rows.length === 0) continue;
    const bytes = new Uint8Array(writeIndexFile(rows.sort(rowOrder)));
    yield await built("i", shardName(shard), shardName(shard), bytes);
  }
  for (const [part, set] of [
    ["n", "names"],
    ["s", "sounds"],
  ] as const)
    for (const titles of titleFiles(
      shows.flatMap((show) => show[set]),
      cut,
    ))
      yield await built(
        part,
        undefined,
        titles[0]?.key ?? "",
        new Uint8Array(writeNameFile(titles)),
      );
}

/**
 * The manifest after a run.
 *
 * @param made - What the run made: the export's day, the shows, the state's
 *   and the feed lists' object keys and every file, in the order podcastFiles gives them.
 * @param before - The manifest it replaces, if any.
 * @param now - Current time, seconds since the Unix epoch.
 * @returns The manifest, and the files to delete once it is published:
 *   those no manifest has named for RETIRE_SECONDS.
 */
export function nextManifest(
  made: {
    readonly export: string;
    readonly shows: number;
    readonly state: string;
    readonly feeds: readonly string[];
    readonly files: readonly (NameFile & { readonly part: PodcastPart })[];
  },
  before: PodcastManifest | undefined,
  now: number,
): { manifest: PodcastManifest; expired: string[] } {
  const of = (part: PodcastPart): NameFile[] =>
    made.files
      .filter((file) => file.part === part)
      .map(({ path, first, size }) => ({ path, first, size }));
  const live = new Set([made.state, ...made.feeds, ...made.files.map((file) => file.path)]);
  const waiting = [
    ...(before?.retired ?? []),
    ...livePaths(before).map((path): RetiredFile => ({ path, at: now })),
  ].filter(({ path }) => !live.has(path));
  return {
    manifest: {
      export: made.export,
      shows: made.shows,
      records: of("r"),
      index: of("i"),
      names: { names: of("n"), sounds: of("s") },
      feeds: made.feeds,
      state: made.state,
      retired: waiting.filter(({ at }) => now - at < RETIRE_SECONDS),
    },
    expired: waiting.filter(({ at }) => now - at >= RETIRE_SECONDS).map(({ path }) => path),
  };
}

/**
 * Every file a manifest names as live.
 *
 * @param manifest - The manifest, if any.
 * @returns Their object keys, the state's and the feed lists' included.
 */
export function livePaths(manifest: PodcastManifest | undefined): string[] {
  if (manifest === undefined) return [];
  const { records, index, names, feeds, state } = manifest;
  const files = [...records, ...index, ...names.names, ...names.sounds];
  return [...files.map((f) => f.path), ...feeds, state];
}

/** What a file's object key looks like, by set. */
const PATHS: Readonly<Record<PodcastPart, RegExp>> = {
  r: /^podcasts\/r-([0-9a-f]{3})-[0-9a-f]{16}\.parquet$/,
  i: /^podcasts\/i-([0-9a-f]{2})-[0-9a-f]{16}\.parquet$/,
  n: /^podcasts\/n-[0-9a-f]{16}\.parquet$/,
  s: /^podcasts\/s-[0-9a-f]{16}\.parquet$/,
};

/** What the state's object key looks like. */
const STATE_PATH = /^podcasts\/state-[0-9a-f]{16}\.txt$/;

/** What a feed list's object key looks like: its part, then its content's name. */
const FEEDS_PATH = /^podcasts\/f-([0-9a-f]{2})-[0-9a-f]{16}\.txt$/;

/**
 * Whether an object key is a podcast file's, the state's or a feed list's.
 *
 * @param key - Untrusted text.
 * @returns True when it is one a manifest may name.
 */
export function isPodcastFile(key: string): boolean {
  return [STATE_PATH, FEEDS_PATH, ...Object.values(PATHS)].some((p) => p.test(key));
}

/**
 * Validates the feed lists.
 *
 * @param value - Untrusted value.
 * @returns Their object keys, or undefined unless there is one for each
 *   part, in order.
 */
function parseFeedPaths(value: unknown): string[] | undefined {
  if (!Array.isArray(value) || value.length !== FEED_PARTS) return undefined;
  const paths: string[] = [];
  for (const [part, path] of (value as unknown[]).entries()) {
    if (typeof path !== "string" || FEEDS_PATH.exec(path)?.[1] !== shardName(part))
      return undefined;
    paths.push(path);
  }
  return paths;
}

/** What a shard's `first` looks like. */
const FIRST: Readonly<Record<"r" | "i", RegExp>> = { r: /^[0-9a-f]{32}$/, i: /^[0-9a-f]{2}$/ };

/** Most files a set may have. */
const MOST_FILES: Readonly<Record<PodcastPart, number>> = {
  r: RECORD_SHARDS,
  i: INDEX_SHARDS,
  n: MAX_TITLE_FILES,
  s: MAX_TITLE_FILES,
};

/**
 * Whether a value is a whole number from 0.
 *
 * @param value - Untrusted value.
 * @returns True when it is.
 */
function isWhole(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

/**
 * Validates one set's file list.
 *
 * @param value - Untrusted value.
 * @param part - The set.
 * @returns The files, or undefined when malformed: each needs a path of the
 *   set and a positive size; a shard's file a first key in that shard, with
 *   shards rising; a file of titles a first key not below the one before.
 */
function parseFiles(value: unknown, part: PodcastPart): NameFile[] | undefined {
  const sharded = part === "r" || part === "i";
  if (!Array.isArray(value) || value.length > MOST_FILES[part]) return undefined;
  const files: NameFile[] = [];
  let shard = "";
  for (const item of value as unknown[]) {
    if (typeof item !== "object" || item === null) return undefined;
    const { path, first, size } = item as Record<string, unknown>;
    if (typeof path !== "string" || typeof first !== "string" || !isWhole(size) || size === 0)
      return undefined;
    const found = PATHS[part].exec(path);
    if (found === null) return undefined;
    if (sharded) {
      const [, own = ""] = found;
      if (!FIRST[part].test(first) || !first.startsWith(own) || own <= shard) return undefined;
      shard = own;
    } else {
      const last = files.at(-1);
      if (first.length > 4096) return undefined;
      if (last !== undefined && compareBytes(encoder.encode(last.first), encoder.encode(first)) > 0)
        return undefined;
    }
    files.push({ path, first, size });
  }
  return files;
}

/**
 * Validates a manifest read from the bucket.
 *
 * @param value - Untrusted value.
 * @returns The manifest, or undefined when malformed.
 */
export function parsePodcastManifest(value: unknown): PodcastManifest | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const from = value as Record<string, unknown>;
  const { version, shows, state, retired } = from;
  const day = from["export"];
  if (version !== 1 || !isWhole(shows)) return undefined;
  if (typeof day !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(day)) return undefined;
  if (typeof state !== "string" || !STATE_PATH.test(state)) return undefined;
  const records = parseFiles(from["records"], "r");
  const index = parseFiles(from["index"], "i");
  const names = parseFiles(from["names"], "n");
  const sounds = parseFiles(from["sounds"], "s");
  const feeds = parseFeedPaths(from["feeds"]);
  if (records === undefined || index === undefined || names === undefined || sounds === undefined)
    return undefined;
  if (feeds === undefined) return undefined;
  if (!Array.isArray(retired) || retired.length > MAX_RETIRED) return undefined;
  const manifest = { export: day, shows, records, index, names: { names, sounds }, feeds, state };
  const live = new Set(livePaths({ ...manifest, retired: [] }));
  const waiting: RetiredFile[] = [];
  for (const item of retired as unknown[]) {
    if (typeof item !== "object" || item === null) return undefined;
    const { path, at } = item as Record<string, unknown>;
    if (typeof path !== "string" || !isWhole(at)) return undefined;
    if (!isPodcastFile(path)) return undefined;
    // A file in use is never deleted, whatever the list says.
    if (live.has(path)) return undefined;
    waiting.push({ path, at });
  }
  return { ...manifest, retired: waiting };
}

/**
 * A manifest's bytes.
 *
 * @param manifest - The manifest.
 * @returns Its JSON as UTF-8.
 */
export function podcastManifestBytes({ names, ...rest }: PodcastManifest): Uint8Array {
  return encoder.encode(JSON.stringify({ version: 1, ...rest, ...names }));
}

/** What a run leaves for the next of one listed show. */
export interface ShowState extends HeldShow {
  /** Hash of the text it is embedded from (contentName). */
  readonly text: string;
}

/** One line of a state file: number, text hash and, for a failing show, the day it began. */
const STATE_LINE = /^([1-9]\d{0,14}) ([0-9a-f]{16})(?: ([1-9]\d{0,6}))?$/;

/**
 * The state of the listed shows as a file: a line a show, by rising number.
 *
 * @param shows - The state, by Podcast Index number.
 * @returns The file's text.
 */
export function stateText(shows: ReadonlyMap<number, ShowState>): string {
  return [...shows]
    .sort(([a], [b]) => a - b)
    .map(
      ([id, { text, failing }]) => `${id} ${text}${failing === undefined ? "" : ` ${failing}`}\n`,
    )
    .join("");
}

/**
 * Reads a state file.
 *
 * @param text - Untrusted text.
 * @returns The state, or undefined when a line is malformed or the numbers
 *   do not rise: a run that took half a list for the whole would take the
 *   other half off the catalog.
 */
export function parseState(text: string): Map<number, ShowState> | undefined {
  const shows = new Map<number, ShowState>();
  if (text === "") return shows;
  if (!text.endsWith("\n")) return undefined;
  let last = 0;
  for (const line of text.slice(0, -1).split("\n")) {
    const [, id = "", hash = "", failing] = STATE_LINE.exec(line) ?? [];
    const number = Number(id);
    if (number <= last) return undefined;
    last = number;
    shows.set(number, {
      text: hash,
      ...(failing === undefined ? {} : { failing: Number(failing) }),
    });
  }
  return shows;
}

/** Largest share of the list one run may add or take off before it stops for a person to look. */
export const MAX_LIST_CHANGE = 0.1;

/**
 * Why a run must not publish: the list grew or shrank more than a normal
 * week's worth, as it would when the export is cut short or its scores
 * change meaning.
 *
 * @param before - Shows listed before; 0 before the first run.
 * @param after - Shows listed now.
 * @returns The reason, or undefined when it may publish.
 */
export function listChangeProblem(before: number, after: number): string | undefined {
  if (after === 0) return "no show passes the checks";
  if (before === 0 || Math.abs(after - before) <= MAX_LIST_CHANGE * before) return undefined;
  return `the list went from ${before} shows to ${after}, more than ${100 * MAX_LIST_CHANGE}% in one run`;
}
