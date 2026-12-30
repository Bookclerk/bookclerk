// The podcasts most like one, for a show's page
// (docs/adr/global-catalog.md#similar-podcasts):
//
//     {"show": 920666, "limit": 12}
//     {"key": "<an identifier index key, 32 hex digits>"}
//
// The search files are grouped by meaning and hold no way from a show to
// its vector, so the show's text is embedded again: it is read from its
// record, as it was the first time, and the vector is the same.
//
// The body is untrusted input: parseSimilarRequest turns it sans-IO into a
// checked request. Which show was asked for is never logged.

import { lookupLayer } from "./claim-files.ts";
import { SHOW_TEXT, type TextVectorsService } from "./episode-embed.ts";
import { nearPodcasts, type SetCache } from "./episode-search.ts";
import type { EpisodeSet } from "./episode-sets.ts";
import { cut } from "./feed-values.ts";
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
import { DEFAULT_FOUND, MAX_FOUND, type RangeReader, type SearchVector } from "./search.ts";
import { readRecord, type BlockReader, type FooterCache } from "./storage.ts";
import { recordText } from "./work-texts.ts";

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
  /** The live set of the shows. */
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

/**
 * Finds the shows most like one.
 *
 * @param request - The checked request.
 * @param files - The live files.
 * @param embed - Embeds the show's text; undefined when there is no vector in time.
 * @returns The shows, best first and never the one asked about; `unknown`
 *   when it is not listed, and `no_vector` when it could not be compared.
 */
export async function similarPodcasts(
  { of, limit }: SimilarRequest,
  files: SimilarFiles,
  embed: (text: string) => Promise<SearchVector | undefined>,
): Promise<SimilarPodcast[] | "unknown" | "no_vector"> {
  const { podcasts, set, cache, readBlock, readRange, footers } = files;
  const recordOf = (key: string): Promise<RecordAnswer | undefined> =>
    readRecord(key, podcasts, readBlock, footers);
  const [key] = await keysOf(of, files);
  if (key === undefined) return "unknown";
  const record = await recordOf(key);
  const own = podcastOf(record);
  const text = record === undefined ? undefined : recordText(record, new Map());
  if (own === undefined || text === undefined) return "unknown";
  const vector = await embed(cut(text, SHOW_TEXT));
  // A set another model made cannot be compared with it.
  if (vector === undefined || vector.revision !== set.search.revision) return "no_vector";
  // One more than wanted, since the show itself is the nearest.
  const nearest = await nearPodcasts(vector, limit + 1, set, readRange, cache);
  if (nearest === undefined) return "no_vector";
  const near = nearest.filter(({ show }) => show !== own.podcast.podcastIndex).slice(0, limit);
  const found = await Promise.all(
    near.map(async ({ show, score }) => {
      // One that left the list since the set was built has no record.
      const about = podcastOf(await recordOf(recordKey((await podcastWorkId(show)).bytes)));
      return about === undefined ? [] : [{ ...about, score }];
    }),
  );
  return found.flat();
}

/**
 * Embeds one text with the Worker that embeds the shows.
 *
 * @param service - That Worker.
 * @param text - The text.
 * @returns Its vector, or undefined when it gives none.
 */
export async function embedOne(
  service: TextVectorsService,
  text: string,
): Promise<SearchVector | undefined> {
  const answer = await service.embed([text]);
  const vector = answer.ok ? answer.vectors[0] : undefined;
  return answer.ok && vector !== undefined ? { revision: answer.revision, vector } : undefined;
}
