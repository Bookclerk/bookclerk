// Offline release of passage vectors. No queue or contribution writes this
// index. The operator supplies separate approvals for public episodes and
// cue times, tied to exact catalog rows. No transcript text is needed.

import { GoneKeys, ofEpisodes, readSetFile, type EpisodeSet } from "./episode-sets.ts";
import {
  MOMENT_HEAD,
  NO_START,
  momentSources,
  parseMomentManifest,
  type MomentManifest,
} from "./moment-search.ts";
import { groupVectors } from "./search-build.ts";
import { MAX_SEARCH_WORKS, rowBytes, writeCenters } from "./search-files.ts";
import type { RangeReader } from "./search.ts";
import { MAX_START_MS } from "./transcript.ts";

/** The operator's independent release decision for one public episode. */
export interface MomentGrant {
  /** Live set name. */
  readonly set: string;
  /** Exact generation against which publication was approved. */
  readonly generation: string;
  /** Public row within that set. */
  readonly row: number;
  /** Whether the release covers the playback offsets too. */
  readonly positions: boolean;
}

/** One locally prepared passage, without its text. */
export interface PassageVector {
  /** Public episode key, 32 hex digits. */
  readonly key: string;
  /** Quantized document vector. */
  readonly vector: Int8Array;
  /** Real start of the source cue, when known. */
  readonly startMs?: number;
}

/** An offline build. The caller controls whether any file is published. */
export interface MomentBuild {
  /** Unique folder for this release. */
  readonly generation: string;
  /** Revision of the model used to embed every passage. */
  readonly revision: string;
  /** Current catalog sets in publication order. */
  readonly sets: readonly EpisodeSet[];
  /** Local access to those sets. */
  readonly read: RangeReader;
  /** Independent authorization by episode key. No grant means no release. */
  readonly grants: ReadonlyMap<string, MomentGrant>;
  /** Passage vectors prepared locally. */
  readonly passages: readonly PassageVector[];
}

/**
 * Verifies that every grant still names its exact live episode and that
 * no later set has superseded it or removed its show.
 *
 * @param build - The release under review.
 * @throws Error for a missing, damaged, superseded or mismatched source.
 */
async function checkSources({ grants, sets, read }: MomentBuild): Promise<void> {
  const episodes = sets.filter(({ name }) => ofEpisodes(name));
  const later = new Map<EpisodeSet, GoneKeys>();
  for (const [key, grant] of grants) {
    if (
      !/^[0-9a-f]{32}$/.test(key) ||
      !Number.isSafeInteger(Number.parseInt(key.slice(0, 16), 16)) ||
      key.startsWith("0".repeat(16)) ||
      key.endsWith("0".repeat(16)) ||
      typeof grant.positions !== "boolean"
    )
      throw new Error("invalid episode release");
    const index = episodes.findIndex(({ name }) => name === grant.set);
    const set = episodes[index];
    if (
      set === undefined ||
      set.search.generation !== grant.generation ||
      !Number.isSafeInteger(grant.row) ||
      grant.row < 0 ||
      grant.row >= set.search.works
    )
      throw new Error("stale episode release");
    const bytes = await readSetFile(set, read, "works", grant.row * rowBytes(set.search.dims), 16);
    const actual = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
    if (actual !== key) throw new Error("different episode at the released row");
    for (const newer of episodes.slice(index + 1)) {
      if (newer.gone === 0) continue;
      let gone = later.get(newer);
      if (gone === undefined) {
        const data = await readSetFile(newer, read, "gone", 0, newer.gone * 8);
        if (data.length !== newer.gone * 8) throw new Error("short episode removals file");
        // GoneKeys uses binary search. Never authorize an episode on the
        // basis of a file that cannot be searched reliably.
        const hashes = new DataView(data.buffer, data.byteOffset, data.length);
        for (let i = 8; i < data.length; i += 8)
          if (hashes.getBigUint64(i - 8, true) >= hashes.getBigUint64(i, true))
            throw new Error("unsorted episode removals file");
        gone = new GoneKeys(data);
        later.set(newer, gone);
      }
      if (gone.has(key)) throw new Error("episode is no longer live");
    }
  }
}

/**
 * Makes immutable files for the optional passage search. Build entirely
 * offline. Releasing the manifest is a separate operation.
 *
 * @param build - A locally reviewed snapshot.
 * @returns The two binary files and their matching manifest.
 * @throws Error when the inputs exceed the reader's limits or lack permission.
 */
export async function buildMoments(
  build: MomentBuild,
): Promise<{ manifest: MomentManifest; centers: Uint8Array; rows: Uint8Array }> {
  const { generation, revision, sets, passages } = build;
  const grants = new Map(Array.from(build.grants, ([key, grant]) => [key, { ...grant }]));
  const dims = passages[0]?.vector.length;
  const works = passages.length;
  const fields = {
    version: 1,
    generation,
    revision,
    dims,
    works,
    sample: 0,
    sources: momentSources(sets),
  };
  if (
    dims === undefined ||
    works > MAX_SEARCH_WORKS ||
    grants.size > works ||
    parseMomentManifest({ ...fields, clusters: 1 }, sets) === undefined
  )
    throw new Error("unsupported passage snapshot");
  await checkSources({ ...build, grants });
  for (const { key, vector, startMs } of passages) {
    if (!grants.has(key)) throw new Error("episode has no release");
    if (vector.length !== dims || !vector.some((n) => n !== 0))
      throw new Error("bad passage vector");
    if (
      startMs !== undefined &&
      (!Number.isInteger(startMs) || startMs < 0 || startMs > MAX_START_MS)
    )
      throw new Error("bad cue start");
  }
  const bytes = new Int8Array(works * dims);
  passages.forEach(({ vector }, i) => bytes.set(vector, i * dims));
  const { order, centers } = groupVectors({ bytes, dims }, { sample: 0 });
  const manifest = parseMomentManifest({ ...fields, clusters: centers.starts.length - 1 }, sets);
  if (manifest === undefined) throw new Error("too many groups of passages");
  const size = MOMENT_HEAD + dims;
  const rows = new Uint8Array(works * size);
  const view = new DataView(rows.buffer);
  order.forEach((index, n) => {
    const { key, vector, startMs } = passages[index] as PassageVector;
    const from = n * size;
    view.setBigUint64(from, BigInt("0x" + key.slice(0, 16)));
    view.setBigUint64(from + 8, BigInt("0x" + key.slice(16)));
    view.setUint32(
      from + 16,
      grants.get(key)?.positions === true ? (startMs ?? NO_START) : NO_START,
      true,
    );
    rows.set(vector, from + MOMENT_HEAD);
  });
  return { manifest, centers: writeCenters(centers), rows };
}
