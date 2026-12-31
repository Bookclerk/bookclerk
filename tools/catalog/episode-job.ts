// What the daily build of the podcasts' search sets and the Worker
// object that runs it say to each other, and the object's steps over the
// job, sans-IO (docs/adr/global-catalog.md#podcast-search).
//
// The job reads texts that anyone may publish in a feed, so nothing it says
// is taken on trust: the object works out from the set's counts which
// pieces there are and how long each must be, and a set that does not fit
// them is not published.

import type { CatalogBucket } from "./bucket.ts";
import { isFoundFile, monthOf } from "./episode-embed.ts";
import {
  ALIKE_SET,
  EPISODE_SETS_KEY,
  episodeSetsBytes,
  MAX_SETS,
  parseEpisodeSet,
  parseEpisodeSets,
  SET_FILES,
  setPieces,
  SHOWS_SET,
  withSets,
  type EpisodeSet,
  type EpisodeSets,
} from "./episode-sets.ts";
import { pollJob, readBounded, type ImportState } from "./wikidata-job-protocol.ts";
import { daysOf, type PodcastDeps } from "./podcast-job.ts";

/** Most bytes read of the counts. */
const MAX_MADE = 65_536;

/** Where the job leaves the counts of the sets it made. */
export const MADE_KEY = "podcasts/search/made.json";

/** Seconds between ticks while the job runs. */
export const EPISODE_POLL_SECONDS = 60;

/** Pieces copied per tick. */
export const EPISODE_BATCH = 16;

/** Pieces copied at a time within a tick; each takes SET_PIECE bytes of memory. */
const AT_ONCE = 2;

/** A piece of a set, as the job serves it. */
const PIECE_FILE = new RegExp(
  `^podcasts/search/(?:\\d{4}-\\d{2}|${SHOWS_SET}|${ALIKE_SET})/\\d{4}-\\d{2}-\\d{2}/(?:${SET_FILES.join("|")})-\\d{3}\\.bin$`,
);

/**
 * The month a day's build is of: that of the day before, so the build on
 * the first of a month completes the one that ended.
 *
 * @param day - `YYYY-MM-DD`, a day that exists.
 * @returns The month, `YYYY-MM`.
 */
export function monthBuilt(day: string): string {
  return monthOf(((daysOf(day) ?? 0) - 1) * 24);
}

/** The last day of a month on which the month before may still be completed. */
const LATE_DAYS = 3;

/**
 * The months a day's run may build.
 *
 * @param day - `YYYY-MM-DD`, a day that exists.
 * @returns The month of its build (monthBuilt); on the second and third of
 *   a month also the one before, first, in case the build on the first failed.
 */
export function monthsBuilt(day: string): string[] {
  const month = monthBuilt(day);
  const date = Number(day.slice(8));
  return date > 1 && date <= LATE_DAYS ? [monthBuilt(`${month}-01`), month] : [month];
}

/**
 * Which sets a day's run builds.
 *
 * @param day - The day.
 * @param live - The live sets.
 * @param months - Those of the day's months (monthsBuilt) that have rows.
 * @param shows - Keys of all rows of shows.
 * @returns The month's while it has episodes and today's is not live yet,
 *   the month before's when it was not built after its end, and the shows' two
 *   when the episodes or the files of show rows change.
 */
export function setsDue(
  day: string,
  live: EpisodeSets | undefined,
  months: readonly string[],
  shows: readonly string[],
): string[] {
  const builtOn = (set: string): string | undefined =>
    live?.sets.find(({ name }) => name === set)?.search.generation;
  const month = monthBuilt(day);
  const due = months.filter((own) =>
    own === month ? builtOn(own) !== day : (builtOn(own) ?? "") < `${month}-01`,
  );
  // Files accumulate. A late retry can add an older export than the last build.
  const count = shows.filter(isFoundFile).length;
  if (count > 0) {
    const episodesChanged = due.length > 0;
    for (const name of [SHOWS_SET, ALIKE_SET]) {
      const set = live?.sets.find((row) => row.name === name);
      if (set?.search.generation !== day && (episodesChanged || set?.showFiles !== count))
        due.push(name);
    }
  }
  return due;
}

/** A start the object posts to the job. */
export interface EpisodeStart {
  /** The day, which names the run. */
  readonly generation: string;
  /** The sets to build: those of its months (monthsBuilt), the shows', or several. */
  readonly sets: readonly string[];
}

/**
 * Parses a start body.
 *
 * @param text - The body.
 * @returns The start, or undefined unless it is exactly {generation, sets}
 *   with a day and sets a run of that day may build.
 */
export function parseEpisodeStart(text: string): EpisodeStart | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { generation, sets, ...rest } = value as Record<string, unknown>;
  if (Object.keys(rest).length > 0 || typeof generation !== "string") return undefined;
  if (daysOf(generation) === undefined || !Array.isArray(sets)) return undefined;
  const names: readonly unknown[] = sets;
  return areBuildable(names, generation) ? { generation, sets: names } : undefined;
}

/**
 * Whether a day's run may build some sets.
 *
 * @param names - The sets' names, untrusted.
 * @param day - The day.
 * @returns True for one or more of the months' and the shows', once each.
 */
function areBuildable(names: readonly unknown[], day: string): names is readonly string[] {
  const allowed: readonly unknown[] = [...monthsBuilt(day), SHOWS_SET, ALIKE_SET];
  return (
    names.length > 0 &&
    names.every((name, i) => allowed.includes(name) && names.indexOf(name) === i)
  );
}

/**
 * Reads the counts of the sets a job made.
 *
 * @param text - MADE_KEY's content, untrusted.
 * @returns The sets, or undefined when malformed: none, one that is no set,
 *   or not all of one day's run.
 */
export function parseMade(text: string): EpisodeSet[] | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (!Array.isArray(value) || value.length > 4) return undefined;
  const sets = value.map(parseEpisodeSet).filter((set) => set !== undefined);
  const day = sets[0]?.search.generation ?? "";
  return sets.length === value.length &&
    sets.every(({ search }) => search.generation === day) &&
    daysOf(day) !== undefined &&
    areBuildable(
      sets.map(({ name }) => name),
      day,
    )
    ? sets
    : undefined;
}

/**
 * Whether the job serves a file to the object.
 *
 * @param key - The path under its output folder, untrusted.
 * @returns True for the counts and for a piece of a set.
 */
export function isEpisodeOutput(key: string): boolean {
  return key === MADE_KEY || PIECE_FILE.test(key);
}

/** A run of the build; it keeps nothing more while it copies. */
export type EpisodeState = ImportState<unknown>;

/** The live manifest of the episodes' sets is not one. */
export class MalformedSets extends Error {
  /** Says so. */
  constructor() {
    super("the manifest of the episodes' sets is malformed");
  }
}

/**
 * The manifest of the episodes' sets that is live.
 *
 * @param bucket - The catalog bucket.
 * @returns The manifest; undefined before the first set is published.
 * @throws MalformedSets when it is JSON but no such manifest; SyntaxError when it is no JSON.
 */
export async function publishedSets(
  bucket: Pick<CatalogBucket, "get">,
): Promise<EpisodeSets | undefined> {
  const bytes = await bucket.get(EPISODE_SETS_KEY);
  if (bytes === undefined) return undefined;
  const sets = parseEpisodeSets(JSON.parse(new TextDecoder().decode(bytes)));
  if (sets === undefined) throw new MalformedSets();
  return sets;
}

/**
 * One step of a run: polls a running job, or copies the next pieces, or
 * publishes the sets and deletes what nothing reads any more.
 *
 * A step that is done again after a failure copies the same bytes again.
 *
 * @param state - Where the run is.
 * @param deps - The job and the bucket.
 * @returns Where it is after this step; "published" and "failed" are final.
 */
export async function episodeTick(state: EpisodeState, deps: PodcastDeps): Promise<EpisodeState> {
  if (state.phase === "published" || state.phase === "failed") return state;
  const { generation } = state;
  const { bucket, get } = deps;
  const fail = (error: string): EpisodeState => ({ phase: "failed", generation, error });
  if (state.phase === "running") {
    const polled = await pollJob(generation, deps);
    if (polled === "running") return state;
    if (polled !== "done") return fail(polled.error);
    return { phase: "copying", generation, next: 0 };
  }
  const response = await get(`/out/${MADE_KEY}`);
  const text = response.ok ? await readBounded(response, MAX_MADE) : undefined;
  const made = text === undefined ? undefined : parseMade(new TextDecoder().decode(text));
  if (made?.[0]?.search.generation !== generation) return fail("the job wrote malformed sets");
  const pieces = made.flatMap(setPieces);
  const published: EpisodeState = { phase: "published", generation, files: pieces.length };
  const before = await publishedSets(bucket);
  const live = made.map(
    ({ name }) => before?.sets.find((set) => set.name === name)?.search.generation ?? "",
  );
  // The manifest was written, but the step's end was not saved.
  if (live.every((own) => own === generation)) return published;
  if (live.some((own) => own >= generation)) return fail("a newer set was published meanwhile");
  const next = withSets(before, made);
  if (next.sets.sets.length > MAX_SETS) return fail("too many sets; fold them into a new seed");

  const batch = pieces.slice(state.next, state.next + EPISODE_BATCH);
  for (let at = 0; at < batch.length; at += AT_ONCE) {
    const problems = await Promise.all(
      batch.slice(at, at + AT_ONCE).map(async ({ path, size }) => {
        const response = await get(`/out/${path}`);
        if (!response.ok) return `the job did not serve ${path}`;
        const bytes = await readBounded(response, size);
        if (bytes?.length !== size) return `${path} has another size than its set says`;
        await bucket.put(path, bytes);
        return undefined;
      }),
    );
    const problem = problems.find((p) => p !== undefined);
    if (problem !== undefined) return fail(problem);
  }
  const copied = state.next + batch.length;
  if (copied < pieces.length) return { ...state, next: copied };
  await bucket.put(EPISODE_SETS_KEY, episodeSetsBytes(next.sets));
  if (next.expired.length > 0) await bucket.delete(next.expired);
  return published;
}
