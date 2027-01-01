// Search transcript passages directly, without requiring the episode's title
// and notes to match first. Only an explicitly released snapshot is searched.
// The index contains no transcript, word list or link. Sans-IO.

import { ofEpisodes, type EpisodeSet } from "./episode-sets.ts";
import { centersBytes, closenessTo, readCenters, MAX_SEARCH_WORKS } from "./search-files.ts";
import { roundScore, wantedOf, type RangeReader, type SearchVector } from "./search.ts";
import { MAX_START_MS } from "./transcript.ts";
import { GENERATION_PATTERN, MIN_DIMS, REVISION_PATTERN } from "./vector-files.ts";

/** Written last to enable the optional search. Removing it withdraws the release. */
export const MOMENTS_KEY = "podcasts/moments/manifest.json";

/** Most groups to probe. */
export const MOMENT_GROUPS = 40;

/** Most rows to read across those groups, even if a group is unusually large. */
export const MOMENT_ROWS = MOMENT_GROUPS * 512;

/** Most simultaneous range requests. */
const PARALLEL = 4;

/** Bytes before the int8 vector, a 16-byte episode key and 4-byte offset. */
export const MOMENT_HEAD = 20;

/** Omit the offset when either the cue or permission to publish it is missing. */
export const NO_START = 0xffff_ffff;

/** Metadata for one immutable snapshot. */
export interface MomentManifest {
  /** Format of the rows and centers. */
  readonly version: 1;
  /** A unique folder for these files. */
  readonly generation: string;
  /** Model revision shared by passages and queries. */
  readonly revision: string;
  /** Bytes of an int8 vector. */
  readonly dims: number;
  /** Number of passages. */
  readonly works: number;
  /** Number of groups in vector order. */
  readonly clusters: number;
  /** No calibration sample is needed for direct cosine comparison. */
  readonly sample: 0;
  /** Episode sets, in order, against which release was approved. */
  readonly sources: readonly string[];
}

/**
 * Names every episode generation, including an empty set that removes episodes.
 *
 * @param sets - Live catalog sets.
 * @returns Their immutable names and generations, in publication order.
 */
export function momentSources(sets: readonly EpisodeSet[]): string[] {
  return sets
    .filter(({ name }) => ofEpisodes(name))
    .map(({ name, search }) => `${name}/${search.generation}`);
}

/**
 * Checks a release against current publication state. Newer or withdrawn
 * episodes invalidate it until a new snapshot is reviewed.
 *
 * @param value - Untrusted manifest.
 * @param sets - Live catalog sets.
 * @returns Validated counts and paths, or undefined for an unavailable index.
 */
export function parseMomentManifest(
  value: unknown,
  sets: readonly EpisodeSet[],
): MomentManifest | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { version, generation, revision, dims, works, clusters, sample, sources } = value as Record<
    string,
    unknown
  >;
  const whole = (x: unknown, min: number, max: number): x is number =>
    typeof x === "number" && Number.isInteger(x) && x >= min && x <= max;
  if (
    version !== 1 ||
    sample !== 0 ||
    typeof generation !== "string" ||
    !GENERATION_PATTERN.test(generation) ||
    typeof revision !== "string" ||
    !REVISION_PATTERN.test(revision) ||
    !whole(dims, MIN_DIMS, 512) ||
    !whole(works, 1, MAX_SEARCH_WORKS) ||
    !whole(clusters, 1, Math.min(8192, works))
  )
    return undefined;
  const expected = momentSources(sets);
  if (
    !Array.isArray(sources) ||
    expected.length === 0 ||
    sources.length !== expected.length ||
    expected.some((s, i) => sources[i] !== s)
  )
    return undefined;
  return { version, generation, revision, dims, works, clusters, sample, sources: expected };
}

/**
 * Names a file in a validated snapshot.
 *
 * @param manifest - The snapshot.
 * @param file - Which file.
 * @returns An immutable bucket key.
 */
export function momentPath({ generation }: MomentManifest, file: "centers" | "rows"): string {
  return `podcasts/moments/${generation}/${file}.bin`;
}

/** The best matching passage in one episode. */
export interface Moment {
  /** Podcast Index number. */
  readonly show: number;
  /** Public episode identifier. */
  readonly id: string;
  /** Cue start in milliseconds, if released. */
  readonly startMs?: number;
  /** Cosine similarity, positive matches only. */
  readonly score: number;
}

/**
 * Reads one packed row. Damaged identifiers, offsets and zero vectors
 * cannot produce an answer.
 *
 * @param bytes - One complete row.
 * @param query - A normalized query vector.
 * @returns Its positive match, if any.
 */
export function readMoment(bytes: Uint8Array, query: Float32Array): Moment | undefined {
  if (bytes.length !== MOMENT_HEAD + query.length) return undefined;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  const show = Number(view.getBigUint64(0));
  const id = view.getBigUint64(8);
  const startMs = view.getUint32(16, true);
  if (
    !Number.isSafeInteger(show) ||
    show < 1 ||
    id === 0n ||
    (startMs !== NO_START && startMs > MAX_START_MS)
  )
    return undefined;
  let dot = 0;
  let norm = 0;
  for (let i = 0; i < query.length; i++) {
    const n = view.getInt8(MOMENT_HEAD + i);
    dot += (query[i] as number) * n;
    norm += n * n;
  }
  const score = dot / Math.sqrt(norm);
  if (!Number.isFinite(score) || score <= 0) return undefined;
  return {
    show,
    id: id.toString(16).padStart(16, "0"),
    ...(startMs === NO_START ? {} : { startMs }),
    score: Math.min(score, 1),
  };
}

/**
 * Ranks passages from the nearest groups and keeps one result per episode.
 * At most 4.3 MB of centers and 10.94 MB of rows are read per request.
 *
 * @param manifest - Approved snapshot matching the current catalog.
 * @param vector - Search words embedded by the same model.
 * @param limit - Number of episodes requested.
 * @param read - Reads ranges of immutable objects.
 * @returns Matches or undefined if this search is unavailable.
 */
export async function searchMoments(
  manifest: MomentManifest,
  vector: SearchVector | undefined,
  limit: number,
  read: RangeReader,
): Promise<Moment[] | undefined> {
  if (
    vector === undefined ||
    vector.revision !== manifest.revision ||
    vector.vector.length !== manifest.dims
  )
    return undefined;
  const norm = Math.hypot(...vector.vector);
  if (!Number.isFinite(norm) || norm === 0) return undefined;
  const query = vector.vector.map((v) => v / norm);
  const bytes = centersBytes(manifest);
  const held = readCenters(await read(momentPath(manifest, "centers"), 0, bytes, bytes), manifest);
  if (held === undefined) return undefined;
  const { starts, centers, centerUnits } = held;
  const near = closenessTo(query, centers, centerUnits);
  const groups = Array.from(near.keys())
    .filter((i) => starts[i] !== starts[i + 1])
    .sort((i, j) => (near[j] as number) - (near[i] as number));
  const size = MOMENT_HEAD + manifest.dims;
  const ranges: { offset: number; length: number }[] = [];
  let left = MOMENT_ROWS;
  for (const i of groups.slice(0, MOMENT_GROUPS)) {
    if (left === 0) break;
    const from = starts[i] as number;
    const n = Math.min((starts[i + 1] as number) - from, left);
    ranges.push({ offset: from * size, length: n * size });
    left -= n;
  }
  const best: Moment[] = [];
  const wanted = wantedOf(limit);
  for (let at = 0; at < ranges.length; at += PARALLEL) {
    const batch = ranges.slice(at, at + PARALLEL);
    const pages = await Promise.all(
      batch.map(({ offset, length }) =>
        read(momentPath(manifest, "rows"), offset, length, manifest.works * size),
      ),
    );
    for (const [i, page] of pages.entries()) {
      if (page.length !== batch[i]?.length) return undefined;
      for (let p = 0; p < page.length; p += size) {
        const match = readMoment(page.subarray(p, p + size), query);
        if (
          match === undefined ||
          (best.length === wanted && match.score <= (best[wanted - 1] as Moment).score)
        )
          continue;
        const same = best.findIndex(({ show, id }) => match.show === show && match.id === id);
        if (same >= 0) {
          if ((best[same] as Moment).score >= match.score) continue;
          best.splice(same, 1);
        }
        best.push(match);
        best.sort((a, b) => b.score - a.score);
        if (best.length > wanted) best.pop();
      }
    }
  }
  return best.map((row) => ({ ...row, score: roundScore(row.score) }));
}
