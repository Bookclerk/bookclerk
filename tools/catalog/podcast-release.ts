/** Read a verified pair of immutable podcast manifests. A configured pin suspends podcast jobs. */
import { EPISODE_SETS_KEY, parseEpisodeSets, type EpisodeSets } from "./episode-sets.ts";
import {
  parsePodcastManifest,
  PODCAST_MANIFEST_KEY,
  type PodcastManifest,
} from "./podcast-files.ts";
import { SetCache } from "./episode-search.ts";
import type { Deps } from "./worker.ts";

/** One pair of manifests and its own isolate-local search caches. */
export interface PodcastPair {
  /** Immutable bucket prefix for a show's episode pages, including the trailing slash. */
  root: string;
  /** Matching show catalog, including the state fingerprint. */
  catalog: PodcastManifest;
  /** Matching episode, show and similarity search sets. */
  search: EpisodeSets;
  /** Loaded centers and tombstones for episode retrieval. */
  episodes: SetCache;
  /** Loaded centers for show retrieval. */
  shows: SetCache;
  /** Loaded centers for similarity. */
  alike: SetCache;
}

/** Resolved values only. An in-flight read cannot outlive its Worker request. */
let latest: { pin: string; pair: PodcastPair } | undefined;

/** Digest of an immutable manifest or of the ordered pair of digests. */
async function sha(bytes: Uint8Array): Promise<string> {
  const sum = await crypto.subtle.digest("SHA-256", new Uint8Array(bytes));
  return Array.from(new Uint8Array(sum), (x) => x.toString(16).padStart(2, "0")).join("");
}

/**
 * Preserve the association between searchable rows and the catalog used to create them.
 * @param deps - Readers for the unprefixed bucket.
 * @param pin - SHA-256 of the two manifest hex digests, show catalog first, separated by a colon.
 * @returns Request-local readers. A missing or invalid pin never falls back to older podcast files.
 */
export function pinPodcasts(deps: Deps, pin?: string): Deps {
  if (pin === undefined) return deps;
  const valid = /^[0-9a-f]{64}$/.test(pin);
  const root = "podcast-release/v2/" + (valid ? pin : "invalid") + "/";
  const pathOf = (path: string) =>
    path.startsWith("podcasts/") && !path.startsWith("podcasts/moments/") ? root + path : path;
  const get = async (key: string) => {
    const start = Date.now();
    const bytes = await deps.bucket.get(root + key);
    deps.times?.addBucketRead(Date.now() - start, bytes?.byteLength);
    return bytes;
  };
  const load = async (): Promise<PodcastPair | undefined> => {
    if (!valid) return undefined;
    if (latest?.pin === pin) return latest.pair;
    const [catalogBytes, searchBytes] = await Promise.all([
      get(PODCAST_MANIFEST_KEY),
      get(EPISODE_SETS_KEY),
    ]);
    if (!catalogBytes || !searchBytes) return undefined;
    const pairHash = await sha(
      new TextEncoder().encode((await sha(catalogBytes)) + ":" + (await sha(searchBytes))),
    );
    if (pairHash !== pin) return undefined;
    try {
      const catalog = parsePodcastManifest(JSON.parse(new TextDecoder().decode(catalogBytes)));
      const search = parseEpisodeSets(JSON.parse(new TextDecoder().decode(searchBytes)));
      if (!catalog || !search) return undefined;
      const pair = {
        root,
        catalog,
        search,
        episodes: new SetCache(),
        shows: new SetCache(),
        alike: new SetCache(),
      };
      latest = { pin, pair };
      return pair;
    } catch {
      return undefined;
    }
  };
  let pending: Promise<PodcastPair | undefined> | undefined;
  return {
    ...deps,
    podcastPair: () => (pending ??= load()),
    readRange: (path, offset, length, size) => deps.readRange(pathOf(path), offset, length, size),
    readBlock: (path, index, size, count) => deps.readBlock(pathOf(path), index, size, count),
  };
}
