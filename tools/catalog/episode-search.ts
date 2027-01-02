// Search over podcasts and their episodes, by words and by meaning
// (docs/adr/global-catalog.md#podcast-search).
//
// The scoring is search.ts's, over all the episodes' sets at once. A row of
// an older set is left out when a newer set says its episode is gone. Which
// bytes to read is decided here and the reads are passed in, so this module
// is sans-IO; what was searched for is never logged.

import { episodeOf } from "./episode-embed.ts";
import { GoneKeys, readSetFile, setFileSize, type EpisodeSet } from "./episode-sets.ts";
import {
  BOOK_READS,
  readTerm,
  roundScore,
  wantedOf,
  weighSets,
  type RangeReader,
  type SearchReads,
  type SearchVector,
  type Weighing,
} from "./search.ts";
import { readCenters, rowBytes, SearchRows, type Centers } from "./search-files.ts";
import { guessLanguages, tellingPairs } from "./search-languages.ts";
import { podcastTerms, wordPairs } from "./search-terms.ts";

/**
 * What a search for episodes reads. There are far more episodes than books,
 * so more groups near in meaning are looked at.
 */
export const EPISODE_READS: SearchReads = {
  postingBytes: 8 * 1024 * 1024,
  nearWorks: 20_480,
  nearClusters: 40,
  wordWorks: 40,
};

/** Shared across all episode sets for a normal ten-result page. */
const EPISODE_PAGE: SearchReads = {
  ...EPISODE_READS,
  nearWorks: 6144,
  nearClusters: 12,
  wordWorks: 24,
};

/** Show search uses fewer rows. Similar-show recommendations retain their own wider search. */
const SHOW_PAGE: SearchReads = {
  ...BOOK_READS,
  nearWorks: 2048,
  nearClusters: 10,
  wordWorks: 20,
};

/** Terms from which a search is a description of what is wanted, and no longer a name. */
const LONG_SEARCH = 6;

/** How episodes are weighed: a few words mostly by those words, a long text mostly by its meaning. */
const EPISODE_WEIGHING: Weighing = {
  terms: podcastTerms,
  pairs: tellingPairs,
  wordShare: (terms) => (terms >= LONG_SEARCH ? 0.4 : 0.65),
  languages: guessLanguages,
};

/** How shows are weighed: like episodes, those that others recommend a little ahead. */
const SHOW_WEIGHING: Weighing = { ...EPISODE_WEIGHING, pairs: wordPairs, recommended: 0.05 };

/** How shows are compared with a vector: by meaning alone. */
const ALIKE_WEIGHING: Weighing = { terms: podcastTerms, wordShare: () => 0 };

/** An episode a search found. */
export interface FoundEpisode {
  /** Its show's Podcast Index number. */
  readonly show: number;
  /** Its id, 16 hex digits, as the episodes route names it. */
  readonly id: string;
  /** Its title; a very long one is cut. */
  readonly title: string;
  /** Its show's title; a very long one is cut. */
  readonly podcast: string;
  /** When it was published, seconds since the Unix epoch. */
  readonly at?: number;
  /** How well it fits, from 0 to 1. */
  readonly score: number;
}

/** What a search answers. */
export interface FoundEpisodes {
  /** The episodes, best first. */
  readonly episodes: readonly FoundEpisode[];
  /** False when only words were compared. */
  readonly meaning: boolean;
}

/** A show a search found. */
export interface FoundPodcast {
  /** Its Podcast Index number. */
  readonly show: number;
  /** Its title; a very long one is cut. */
  readonly title: string;
  /** How well it fits, from 0 to 1. */
  readonly score: number;
}

/** What a search for shows answers. */
export interface FoundPodcasts {
  /** The shows, best first. */
  readonly podcasts: readonly FoundPodcast[];
  /** False when only words were compared. */
  readonly meaning: boolean;
}

/** Completed data only. Pending reads belong to their originating request. */
interface CachedSet {
  /** A matching model revision has requested centers. */
  centers?: Centers;
  /** IDs shadowed by this generation. */
  gone?: GoneKeys;
}

/** Lazy reads scoped to one request. */
interface Kept {
  /** Cluster centers needed only by semantic queries. */
  centers: () => Promise<Centers | undefined>;
  /** Keys needed only when searching older sets. */
  gone: () => Promise<GoneKeys>;
}

/** The centers and gone keys of the live sets, read once by an isolate. */
export class SetCache {
  /** By name and generation. */
  private kept = new Map<string, CachedSet>();

  /** Keep only the current sets. All closures and pending reads stay request-local. */
  get(sets: readonly EpisodeSet[], readRange: RangeReader): Kept[] {
    const next = new Map<string, CachedSet>();
    const out = sets.map((set) => {
      const key = `${set.name}/${set.search.generation}`;
      const held: CachedSet = this.kept.get(key) ?? {};
      next.set(key, held);
      const whole = (file: "centers" | "gone") =>
        readSetFile(set, readRange, file, 0, setFileSize(set, file));
      let pending: Promise<GoneKeys> | undefined;
      return {
        centers: async () => {
          if (held.centers) return held.centers;
          const parsed = readCenters(await whole("centers"), set.search);
          if (parsed) held.centers = parsed;
          return parsed;
        },
        gone: () =>
          (pending ??= held.gone
            ? Promise.resolve(held.gone)
            : whole("gone").then((bytes) => {
                const gone = new GoneKeys(bytes);
                held.gone = gone;
                return gone;
              })),
      };
    });
    this.kept = next;
    return out;
  }
}

/** What a row holds in place of authors for an episode without a date. */
const NO_DATE = "-";

/**
 * What a row holds in place of authors: the date, then the show's title,
 * so that a show with a long title still has its date.
 *
 * @param at - When the episode was published, if known.
 * @param show - Its show's title, already cut to fit.
 * @returns The two.
 */
export function rowNames(at: number | undefined, show: string): string[] {
  return [at === undefined ? NO_DATE : String(at), show];
}

/**
 * Finds episodes by words and meaning. Of the best ones, those titled exactly
 * as the search come first.
 *
 * @param text - The search.
 * @param limit - Most episodes wanted, held within 1 to MAX_FOUND.
 * @param vector - The search's vector; without one only words are compared.
 * @param sets - The live sets of episodes, oldest first.
 * @param readRange - Reads object ranges.
 * @param cache - What this isolate keeps.
 * @param preview - Prepare a lexical backup for the three visible cards, retaining menu candidates.
 * @returns The episodes, best first.
 */
export async function searchEpisodes(
  text: string,
  limit: number,
  vector: Promise<SearchVector | undefined>,
  sets: readonly EpisodeSet[],
  readRange: RangeReader,
  cache: SetCache,
  preview = false,
): Promise<FoundEpisodes> {
  const wanted = wantedOf(limit);
  const kept = cache.get(sets, readRange);
  // An empty set has nothing to weigh, only keys it takes from older ones.
  const held = sets.flatMap((set, place) => {
    if (set.search.works === 0) return [];
    const newer = kept.filter((_, i) => i > place && (sets[i] as EpisodeSet).gone > 0);
    return [{ set, own: kept[place] as Kept, newer }];
  });
  const isGone = async (newer: readonly Kept[]): Promise<(key: string) => boolean> => {
    const lists = await Promise.all(newer.map((own) => own.gone()));
    return (key) => lists.some((list) => list.has(key));
  };
  const [{ candidates, meaning }, gone] = await Promise.all([
    weighSets(
      text,
      // Lexical weighing checks four ordinary rows per requested result.
      // Twelve rows can still fill a ten-choice menu without reading forty.
      preview ? Math.min(3, wanted) : wanted,
      preview ? Promise.resolve(undefined) : vector,
      held.map(({ set, own, newer }) => ({
        manifest: set.search,
        read: (file, offset, length) => readSetFile(set, readRange, file, offset, length),
        centers: own.centers,
        titles: "read" as const,
        ...(newer.length > 0 ? { gone: () => isGone(newer) } : {}),
      })),
      wanted <= 10 ? EPISODE_PAGE : EPISODE_READS,
      EPISODE_WEIGHING,
    ),
    Promise.all(held.map(({ newer }) => isGone(newer))),
  ]);
  const episodes = new Map<string, FoundEpisode>();
  for (const { set, rows, at, score } of candidates) {
    if (episodes.size === wanted) break;
    const key = rows.key(at);
    if (episodes.has(key) || gone[set]?.(key) === true) continue;
    const row = rows.work(at);
    if (row === undefined) continue;
    const [date = NO_DATE, podcast = ""] = row.authors;
    const published = Number(date);
    episodes.set(key, {
      ...episodeOf(key),
      title: row.title,
      podcast,
      ...(Number.isSafeInteger(published) ? { at: published } : {}),
      score: roundScore(score),
    });
  }
  return { episodes: [...episodes.values()], meaning };
}

/**
 * Weighs the shows.
 *
 * @param text - The search; empty when only meaning counts.
 * @param wanted - Shows wanted.
 * @param vector - The search's vector.
 * @param set - The live set of the shows.
 * @param readRange - Reads object ranges.
 * @param cache - What this isolate keeps.
 * @param how - What counts how much.
 * @param preview - Apply the same short lexical backup as the episode browser.
 * @returns The shows that fit, best first, and whether meaning was compared.
 */
async function weighShows(
  text: string,
  wanted: number,
  vector: Promise<SearchVector | undefined>,
  set: EpisodeSet,
  readRange: RangeReader,
  cache: SetCache,
  how: Weighing,
  preview = false,
): Promise<FoundPodcasts> {
  if (set.search.works === 0) return { podcasts: [], meaning: false };
  const [kept] = cache.get([set], readRange) as [Kept];
  const { candidates, meaning } = await weighSets(
    text,
    preview ? Math.min(3, wanted) : wanted,
    preview ? Promise.resolve(undefined) : vector,
    [
      {
        manifest: set.search,
        read: (file, offset, length) => readSetFile(set, readRange, file, offset, length),
        centers: kept.centers,
        titles: "indexed",
      },
    ],
    how === SHOW_WEIGHING && wanted <= 10 ? SHOW_PAGE : BOOK_READS,
    how,
  );
  const podcasts: FoundPodcast[] = [];
  for (const { rows, at, score } of candidates) {
    if (podcasts.length === wanted) break;
    const title = rows.work(at)?.title;
    if (title === undefined) continue;
    podcasts.push({ show: episodeOf(rows.key(at)).show, title, score: roundScore(score) });
  }
  return { podcasts, meaning };
}

/**
 * Finds shows by words and meaning. Shows titled exactly as the search come
 * first, since a show is mostly looked for by its name.
 *
 * @param text - The search.
 * @param limit - Most shows wanted, held within 1 to MAX_FOUND.
 * @param vector - The search's vector; without one only words are compared.
 * @param set - The live set of the shows.
 * @param readRange - Reads object ranges.
 * @param cache - What this isolate keeps.
 * @param preview - Prepare a lexical backup for the three visible cards, retaining menu candidates.
 * @returns The shows, best first.
 */
export async function searchPodcasts(
  text: string,
  limit: number,
  vector: Promise<SearchVector | undefined>,
  set: EpisodeSet,
  readRange: RangeReader,
  cache: SetCache,
  preview = false,
): Promise<FoundPodcasts> {
  return weighShows(text, wantedOf(limit), vector, set, readRange, cache, SHOW_WEIGHING, preview);
}

/**
 * Finds the shows nearest in meaning to a vector.
 *
 * @param vector - The vector.
 * @param most - Most shows wanted.
 * @param set - The live ALIKE_SET.
 * @param readRange - Reads object ranges.
 * @param cache - What this isolate keeps.
 * @returns The shows, nearest first; undefined when none could be compared,
 *   because another revision made the vector or the set's centers are damaged.
 */
export async function nearPodcasts(
  vector: SearchVector,
  most: number,
  set: EpisodeSet,
  readRange: RangeReader,
  cache: SetCache,
): Promise<readonly FoundPodcast[] | undefined> {
  if (set.search.works === 0) return [];
  const made = Promise.resolve(vector);
  const how = ALIKE_WEIGHING;
  const { podcasts, meaning } = await weighShows("", most, made, set, readRange, cache, how);
  return meaning ? podcasts : undefined;
}

/** The term that stands for a show in ALIKE_SET, so that one lookup finds its row. */
export function showTerm(show: number): string {
  return `#${show}`;
}

/**
 * Reads the vector a show is compared with others by.
 *
 * @param show - Its Podcast Index number.
 * @param set - The live ALIKE_SET.
 * @param readRange - Reads object ranges.
 * @returns The vector; undefined for a show the set does not hold, as one
 *   that was listed since it was built.
 */
export async function showVector(
  show: number,
  set: EpisodeSet,
  readRange: RangeReader,
): Promise<SearchVector | undefined> {
  const { revision, dims, works } = set.search;
  if (works === 0) return undefined;
  const read: Parameters<typeof readTerm>[0]["read"] = (file, offset, length) =>
    readSetFile(set, readRange, file, offset, length);
  const [row] = await readTerm({ manifest: set.search, read }, showTerm(show));
  if (row === undefined || row >= works) return undefined;
  const size = rowBytes(dims);
  const vector = new SearchRows(row, await read("works", row * size, size), dims).vector(0);
  return vector === undefined ? undefined : { revision, vector };
}
