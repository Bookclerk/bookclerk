// The podcasts most like one, for a show's page
// (docs/adr/global-catalog.md#similar-podcasts):
//
//     {"show": 920666, "limit": 12}
//     {"key": "<an identifier index key, 32 hex digits>"}
//
// The shows have a second search set (ALIKE_SET) whose vectors are mostly the
// middle of each show's episodes'. It also finds a show's own row by its
// number, so nothing is embedded here.
//
// The body is untrusted input: parseSimilarRequest turns it sans-IO into a
// checked request. Which show was asked for is never logged.

import { lookupLayer } from "./claim-files.ts";
import { nearPodcasts, showVector, type SetCache } from "./episode-search.ts";
import type { EpisodeSet } from "./episode-sets.ts";
import type { PodcastManifest } from "./podcast-files.ts";
import { podcastWorkId } from "./podcast-records.ts";
import { keyPrefix } from "./parquet-index.ts";
import {
  keyBytes,
  recordKey,
  type PodcastData,
  type RecordAnswer,
  type WorkData,
} from "./records.ts";
import { DEFAULT_FOUND, MAX_FOUND, type RangeReader } from "./search.ts";
import { foldedWords } from "./search-terms.ts";
import { readRecord, type BlockReader, type FooterCache } from "./storage.ts";

/** Longest body accepted, in bytes. */
export const MAX_SIMILAR_BODY = 128;

/** Which show is asked about. */
export type AskedShow =
  /** By its Podcast Index number. */
  | {
      /** The number. */
      readonly show: number;
    }
  /** By any identifier the catalog holds of it: GUID, feed address or Apple number. */
  | {
      /** That identifier's index key (identifiers.ts indexKey), 32 hex digits. */
      readonly key: string;
    };

/** A checked request. */
export interface SimilarRequest {
  /** The show. */
  readonly of: AskedShow;
  /** Most shows answered. */
  readonly limit: number;
}

/** A show like the one asked about, with what it takes to follow it. */
export interface SimilarPodcast {
  /** Its title. */
  readonly title: string;
  /** How much alike, from 0 to 1. */
  readonly score: number;
  /** What its record says of it: its feed, author, picture and identifiers. */
  readonly podcast: PodcastData;
}

/** What the answer is made from. */
export interface SimilarFiles {
  /** The live podcast manifest. */
  readonly podcasts: PodcastManifest;
  /** The live ALIKE_SET. */
  readonly set: EpisodeSet;
  /** What this isolate keeps of that set. */
  readonly cache: SetCache;
  /** Reads file blocks. */
  readonly readBlock: BlockReader;
  /** Reads object ranges. */
  readonly readRange: RangeReader;
  /** Footer cache. */
  readonly footers: FooterCache;
}

/**
 * Parses a request's body.
 *
 * @param body - Untrusted text.
 * @returns The request, or undefined when malformed.
 */
export function parseSimilarRequest(body: string): SimilarRequest | undefined {
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { show, key, limit = DEFAULT_FOUND, ...rest } = value as Record<string, unknown>;
  if (Object.keys(rest).length > 0) return undefined;
  if (typeof limit !== "number" || !Number.isInteger(limit) || limit < 1 || limit > MAX_FOUND)
    return undefined;
  if (key === undefined && Number.isSafeInteger(show) && (show as number) > 0)
    return { of: { show: show as number }, limit };
  if (show === undefined && typeof key === "string" && /^[0-9a-f]{32}$/.test(key))
    return { of: { key }, limit };
  return undefined;
}

/**
 * The record keys of the shows an identifier names.
 *
 * @param of - What was asked about.
 * @param files - The live files.
 * @returns Their keys: one, or a few when shows share a GUID.
 */
async function keysOf(of: AskedShow, files: SimilarFiles): Promise<string[]> {
  if ("show" in of) return [recordKey((await podcastWorkId(of.show)).bytes)];
  const { podcasts, readBlock, footers } = files;
  const prefix = keyPrefix(keyBytes(of.key));
  const rows = await lookupLayer(prefix, podcasts.index, readBlock, footers);
  return rows.filter(({ key }) => recordKey(key) === of.key).map(({ cid }) => recordKey(cid));
}

/**
 * A show's title and what its record says of it.
 *
 * @param record - A record, if there is one.
 * @returns The two, or undefined when it is no podcast's.
 */
function podcastOf(
  record: RecordAnswer | undefined,
): { title: string; podcast: PodcastData } | undefined {
  if (record?.type !== "work" || record.data === undefined) return undefined;
  const { title, podcast } = record.data as WorkData;
  return podcast === undefined ? undefined : { title, podcast };
}

/** Words of a title that say which edition of a show a feed is, and not which show. */
const EDITION_WORDS = new Set([
  "the",
  "podcast",
  "video",
  "audio",
  "hd",
  "mp3",
  "archive",
  "unofficial",
]);

/**
 * What the feeds of one show share of their titles: hosts publish the same
 * show as audio, as video and as an archive.
 *
 * @param title - The title.
 * @returns It folded, without round brackets and EDITION_WORDS; the whole
 *   title when nothing else is left.
 */
export function editionTitle(title: string): string {
  const words = foldedWords(title.replace(/\([^()]*\)/g, " "));
  const own = words.filter((word) => !EDITION_WORDS.has(word));
  return own.length === 0 ? title : own.join(" ");
}

/** Shows read for each one wanted, since editions of one show fold together. */
const READ_PER_WANTED = 2;

/** At most this many record lookups in flight while skipping removed feeds. */
const RECORD_BATCH = 6;

/**
 * Finds the shows most like one.
 *
 * @param request - The checked request.
 * @param files - The live files.
 * @returns The shows, best first, never the one asked about nor another
 *   edition of a show already there; `unknown` when it is not listed, and
 *   `not_ready` when it is in no set yet or could not be compared.
 */
export async function similarPodcasts(
  { of, limit }: SimilarRequest,
  files: SimilarFiles,
): Promise<SimilarPodcast[] | "unknown" | "not_ready"> {
  const { podcasts, set, cache, readBlock, readRange, footers } = files;
  const recordOf = (key: string): Promise<RecordAnswer | undefined> =>
    readRecord(key, podcasts, readBlock, footers);
  const [key] = await keysOf(of, files);
  if (key === undefined) return "unknown";
  const own = podcastOf(await recordOf(key));
  if (own === undefined) return "unknown";
  const vector = await showVector(own.podcast.podcastIndex, set, readRange);
  if (vector === undefined) return "not_ready";
  // One more, since the show itself is the nearest.
  const most = READ_PER_WANTED * limit + 1;
  const nearest = await nearPodcasts(vector, most, set, readRange, cache);
  if (nearest === undefined) return "not_ready";
  const seen = new Set([editionTitle(own.title)]);
  const near = nearest.filter(({ show }) => show !== own.podcast.podcastIndex);
  const found: SimilarPodcast[] = [];
  for (let at = 0; at < near.length; at += RECORD_BATCH) {
    const batch = await Promise.all(
      near.slice(at, at + RECORD_BATCH).map(async ({ show, score }) => {
        const about = podcastOf(await recordOf(recordKey((await podcastWorkId(show)).bytes)));
        return about === undefined ? undefined : { ...about, score };
      }),
    );
    // Only a current record can claim a title or take a place in the answer.
    for (const listed of batch) {
      if (listed === undefined) continue;
      const edition = editionTitle(listed.title);
      if (seen.has(edition)) continue;
      seen.add(edition);
      found.push(listed);
      if (found.length === limit) return found;
    }
  }
  return found;
}
