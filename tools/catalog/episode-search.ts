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
  roundScore,
  wantedOf,
  weighSets,
  type RangeReader,
  type SearchReads,
  type SearchVector,
} from "./search.ts";
import { readCenters, type Centers } from "./search-files.ts";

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
  /** False when only words were compared, since the search had no vector. */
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
  /** False when only words were compared, since the search had no vector. */
  readonly meaning: boolean;
}

/** What an isolate keeps of a set. */
interface Kept {
  /** Its centers; undefined when the file is damaged. */
  readonly centers: Promise<Centers | undefined>;
  /** What it takes from older sets. */
  readonly gone: Promise<GoneKeys>;
}

/** The centers and gone keys of the live sets, read once by an isolate. */
export class SetCache {
  /** By name and generation. */
  private kept = new Map<string, Kept>();

  /**
   * What is kept of some sets; that of others is let go. The shows' set and
   * the episodes' have a cache each.
   *
   * @param sets - The live sets.
   * @param readRange - Reads object ranges.
   * @returns One for each, in order.
   */
  get(sets: readonly EpisodeSet[], readRange: RangeReader): Kept[] {
    const next = new Map<string, Kept>();
    const out = sets.map((set) => {
      const key = `${set.name}/${set.search.generation}`;
      const held = this.kept.get(key) ?? this.read(key, set, readRange);
      next.set(key, held);
      return held;
    });
    this.kept = next;
    return out;
  }

  /**
   * Reads what is kept of a set.
   *
   * @param key - Its name here.
   * @param set - The set.
   * @param readRange - Reads object ranges.
   * @returns The reads under way.
   */
  private read(key: string, set: EpisodeSet, readRange: RangeReader): Kept {
    const whole = (file: "centers" | "gone"): Promise<Uint8Array> =>
      readSetFile(set, readRange, file, 0, setFileSize(set, file));
    const kept: Kept = {
      centers: whole("centers").then((bytes) => readCenters(bytes, set.search)),
      gone: whole("gone").then((bytes) => new GoneKeys(bytes)),
    };
    // A failed read is tried again by the next search.
    const forget = (): void => {
      if (this.kept.get(key) === kept) this.kept.delete(key);
    };
    kept.centers.catch(forget);
    kept.gone.catch(forget);
    return kept;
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
 * @returns The episodes, best first.
 */
export async function searchEpisodes(
  text: string,
  limit: number,
  vector: Promise<SearchVector | undefined>,
  sets: readonly EpisodeSet[],
  readRange: RangeReader,
  cache: SetCache,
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
    const lists = await Promise.all(newer.map((own) => own.gone));
    return (key) => lists.some((list) => list.has(key));
  };
  const [{ candidates, meaning }, gone] = await Promise.all([
    weighSets(
      text,
      wanted,
      vector,
      held.map(({ set, own, newer }) => ({
        manifest: set.search,
        read: (file, offset, length) => readSetFile(set, readRange, file, offset, length),
        centers: () => own.centers,
        titles: "read" as const,
        ...(newer.length > 0 ? { gone: () => isGone(newer) } : {}),
      })),
      EPISODE_READS,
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
 * @returns The shows that fit, best first, and whether meaning was compared.
 */
async function weighShows(
  text: string,
  wanted: number,
  vector: Promise<SearchVector | undefined>,
  set: EpisodeSet,
  readRange: RangeReader,
  cache: SetCache,
): Promise<FoundPodcasts> {
  if (set.search.works === 0) return { podcasts: [], meaning: false };
  const [kept] = cache.get([set], readRange) as [Kept];
  const { candidates, meaning } = await weighSets(
    text,
    wanted,
    vector,
    [
      {
        manifest: set.search,
        read: (file, offset, length) => readSetFile(set, readRange, file, offset, length),
        centers: () => kept.centers,
        titles: "indexed",
      },
    ],
    BOOK_READS,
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
 * @returns The shows, best first.
 */
export async function searchPodcasts(
  text: string,
  limit: number,
  vector: Promise<SearchVector | undefined>,
  set: EpisodeSet,
  readRange: RangeReader,
  cache: SetCache,
): Promise<FoundPodcasts> {
  return weighShows(text, wantedOf(limit), vector, set, readRange, cache);
}

/**
 * Finds the shows nearest in meaning to a vector.
 *
 * @param vector - The vector.
 * @param most - Most shows wanted.
 * @param set - The live set of the shows.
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
  const { podcasts, meaning } = await weighShows("", most, made, set, readRange, cache);
  if (!meaning) return undefined;
  // Words are half of a search's score, and there are none here.
  return podcasts.map((found) => ({ ...found, score: roundScore(2 * found.score) }));
}
