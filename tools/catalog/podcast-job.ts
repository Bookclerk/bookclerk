// What the weekly Podcast Index job and the Worker object that runs it say
// to each other, and the object's steps over the job, sans-IO
// (docs/adr/global-catalog.md#the-weekly-run).
//
// The job reads an export anyone could have put on that server, so nothing
// it says is taken on trust. The object works out for itself which files to
// copy and which to delete, from the manifest the job made and the one that
// is live, and a file is copied only when its content has the hash its name
// states.

import type { CatalogBucket } from "./bucket.ts";
import {
  contentName,
  isPodcastFile,
  livePaths,
  parsePodcastManifest,
  PODCAST_MANIFEST_KEY,
  podcastManifestBytes,
  type PodcastManifest,
} from "./podcast-files.ts";
import {
  jsonOf,
  MAX_FILE_BYTES,
  pollJob,
  readBounded,
  type ImportState,
} from "./wikidata-job-protocol.ts";

/** Podcast Index's weekly export: one SQLite file in a gzipped tar. */
export const EXPORT_URL = "https://public.podcastindex.org/podcastindex_feeds.db.tgz";

/** Seconds between ticks while the job runs. */
export const PODCAST_POLL_SECONDS = 120;

/** Files copied per tick. */
export const PODCAST_BATCH = 64;

/** Files copied at a time within a tick. */
const AT_ONCE = 8;

/** Days a new export must be ahead of the live one: a week, and a day early is near enough. */
const DUE_DAYS = 6;

/** What the job leaves for embedding: the script's file, and the object's name for it. */
const CHANGES = [
  ["changes/texts.jsonl", "texts.jsonl"],
  ["changes/removed.txt", "removed.txt"],
] as const;

/** A day as text. */
const DAY = /^\d{4}-\d{2}-\d{2}$/;

/**
 * The day an export was made on.
 *
 * @param lastModified - The download's Last-Modified header, untrusted.
 * @returns The day as `YYYY-MM-DD` in UTC, or undefined unless the header
 *   is an HTTP date (`Sat, 26 Dec 2026 23:27:01 GMT`) of a day that exists.
 */
export function exportDay(lastModified: string | null): string | undefined {
  const at = new Date(lastModified ?? "");
  if (Number.isNaN(at.getTime()) || at.toUTCString() !== lastModified) return undefined;
  const day = at.toISOString().slice(0, 10);
  return DAY.test(day) ? day : undefined;
}

/**
 * A day's number.
 *
 * @param day - `YYYY-MM-DD`.
 * @returns Days since the Unix epoch, or undefined for a day that does not exist.
 */
export function daysOf(day: string): number | undefined {
  const at = DAY.test(day) ? Date.parse(`${day}T00:00:00Z`) : NaN;
  if (Number.isNaN(at) || new Date(at).toISOString().slice(0, 10) !== day) return undefined;
  return at / 86_400_000;
}

/**
 * Whether an export is new enough to run over.
 *
 * @param day - The export's day.
 * @param live - The day of the export the live list was made from.
 * @returns True when it is DUE_DAYS or more ahead.
 */
export function exportIsDue(day: string, live: string): boolean {
  return (daysOf(day) ?? 0) - (daysOf(live) ?? Infinity) >= DUE_DAYS;
}

/** A start the object posts to the job. */
export interface PodcastStart {
  /** The export's day, which names the run. */
  readonly generation: string;
}

/**
 * Parses a start body.
 *
 * @param text - The body.
 * @returns The start, or undefined unless it is exactly {generation} with a day.
 */
export function parsePodcastStart(text: string): PodcastStart | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { generation, ...rest } = value as Record<string, unknown>;
  if (Object.keys(rest).length > 0 || typeof generation !== "string") return undefined;
  return daysOf(generation) === undefined ? undefined : { generation };
}

/**
 * Whether the job serves a file to the object.
 *
 * @param key - The path under its output folder, untrusted.
 * @returns True for the manifest, a file it may name and what is left for embedding.
 */
export function isPodcastOutput(key: string): boolean {
  return (
    key === PODCAST_MANIFEST_KEY || CHANGES.some(([from]) => from === key) || isPodcastFile(key)
  );
}

/** What a step needs from outside. */
export interface PodcastDeps {
  /** A GET of a path on the job. */
  readonly get: (path: string) => Promise<Response>;
  /** The catalog bucket. */
  readonly bucket: CatalogBucket;
}

/** A run of the Podcast Index import; it keeps nothing more while it copies. */
export type PodcastState = ImportState<unknown>;

/**
 * The manifest that is live.
 *
 * @param bucket - The catalog bucket.
 * @returns The manifest; undefined before the list is first published.
 * @throws Error when it is malformed.
 */
export async function publishedPodcasts(
  bucket: Pick<CatalogBucket, "get">,
): Promise<PodcastManifest | undefined> {
  const bytes = await bucket.get(PODCAST_MANIFEST_KEY);
  if (bytes === undefined) return undefined;
  const manifest = parsePodcastManifest(JSON.parse(new TextDecoder().decode(bytes)));
  if (manifest === undefined) throw new Error("the podcast manifest is malformed");
  return manifest;
}

/**
 * One step of a run: polls a running job, or copies the next files, or
 * deletes what is no longer needed and publishes the manifest.
 *
 * A step that is done again after a failure copies the same bytes again.
 *
 * @param state - Where the run is.
 * @param deps - The job and the bucket.
 * @returns Where it is after this step; "published" and "failed" are final.
 */
export async function podcastTick(state: PodcastState, deps: PodcastDeps): Promise<PodcastState> {
  if (state.phase === "published" || state.phase === "failed") return state;
  const { generation } = state;
  const { bucket, get } = deps;
  const fail = (error: string): PodcastState => ({ phase: "failed", generation, error });
  if (state.phase === "running") {
    const polled = await pollJob(generation, deps);
    if (polled === "running") return state;
    if (polled !== "done") return fail(polled.error);
    return { phase: "copying", generation, next: 0 };
  }
  const made = parsePodcastManifest(await jsonOf(await get(`/out/${PODCAST_MANIFEST_KEY}`)));
  if (made?.export !== generation) return fail("the job wrote a malformed manifest");
  const before = await publishedPodcasts(bucket);
  if (before === undefined) return fail("no list is published to update");
  // The manifest was written, but the step's end was not saved.
  const published: PodcastState = { phase: "published", generation, files: state.next };
  if (before.export === generation) return published;
  if (before.export > generation) return fail("a newer list was published meanwhile");

  const old = new Set(livePaths(before));
  const live = livePaths(made);
  const files = live.filter((path) => !old.has(path));
  const batch = files.slice(state.next, state.next + PODCAST_BATCH);
  for (let at = 0; at < batch.length; at += AT_ONCE) {
    const problems = await Promise.all(
      batch.slice(at, at + AT_ONCE).map(async (path) => {
        const response = await get(`/out/${path}`);
        if (!response.ok) return `the job did not serve ${path}`;
        const bytes = await readBounded(response, MAX_FILE_BYTES);
        if (bytes === undefined) return `${path} is larger than any podcast file`;
        if (!path.includes(`-${await contentName(bytes)}.`)) return `${path} is not what it names`;
        await bucket.put(path, bytes);
        return undefined;
      }),
    );
    const problem = problems.find((p) => p !== undefined);
    if (problem !== undefined) return fail(problem);
  }
  const next = state.next + batch.length;
  if (next < files.length) return { ...state, next };

  // The state that is about to go live says these texts are known, so they are kept first.
  for (const [from, name] of CHANGES) {
    const response = await get(`/out/${from}`);
    const bytes = response.ok ? await readBounded(response, MAX_FILE_BYTES) : undefined;
    if (bytes === undefined) return fail(`the job did not serve ${from}, or it is too large`);
    if (bytes.length > 0) await bucket.put(`podcasts/show-changes/${generation}/${name}`, bytes);
  }
  // Only what the live manifest already gave up may go, so no reader misses a file.
  const kept = new Set([...live, ...made.retired.map(({ path }) => path)]);
  const expired = before.retired.map(({ path }) => path).filter((path) => !kept.has(path));
  if (expired.length > 0) await bucket.delete(expired);
  await bucket.put(PODCAST_MANIFEST_KEY, podcastManifestBytes(made));
  return { ...published, files: files.length };
}
