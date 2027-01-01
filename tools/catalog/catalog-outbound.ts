// The catalog's own files, served to a job in one of the Worker's
// Containers (docs/adr/global-catalog.md#wikidata-import).
//
// A job that joins its source to the catalog reads the live generation's
// index and record files. The Container holds no bucket credentials:
// what it requests from CATALOG_ORIGIN never leaves for the network but is
// answered by the Worker, which reads the bucket with its own key. The job
// processes untrusted bytes, so its requests are untrusted too: only whole
// reads of the manifest, the index files and the record files are answered,
// which are the facts anyone may look up anyway, and of the entities the last
// full Wikidata pass kept (entity-files.ts), which are Wikidata's own. The Podcast Index job
// (podcast-job.ts) may read the podcast manifest and the state it names.

import { appleNumbers } from "./apple-claim.ts";
import type { CatalogBucket } from "./bucket.ts";
import { isEntityObjectKey } from "./entity-files.ts";
import { listKeys } from "./feed-parts.ts";
import { PODCAST_MANIFEST_KEY } from "./podcast-files.ts";
import { MANIFEST_KEY } from "./storage.ts";

/** The host the Worker answers for. `.internal` is never a public name. */
export const CATALOG_HOST = "catalog.internal";

/** Where a job reads the catalog's files; an object's key is the path. */
export const CATALOG_ORIGIN = `http://${CATALOG_HOST}`;

/** Keys a job may read besides the manifest: index shards and record files. */
const FILE_KEY =
  /^(?:index\/[a-z0-9-]{1,40}\/[0-9a-f]{3}|records\/[a-z0-9-]{1,40}\/\d{3}-\d{3})\.parquet$/;

/**
 * Parses what a job asked for.
 *
 * @param method - The request's method.
 * @param url - The request's URL, untrusted.
 * @returns The object key, or undefined unless it is a GET of exactly
 *   CATALOG_ORIGIN, a slash and the manifest's, an index file's or a
 *   record file's key, or one of the kept Wikidata entities'.
 */
export function catalogFileKey(method: string, url: string): string | undefined {
  if (method !== "GET" || !url.startsWith(`${CATALOG_ORIGIN}/`)) return undefined;
  const key = url.slice(CATALOG_ORIGIN.length + 1);
  return key === MANIFEST_KEY || FILE_KEY.test(key) || isEntityObjectKey(key) ? key : undefined;
}

/** What the last podcast run left for the next (podcast-files.ts). */
const PODCAST_STATE_KEY = /^podcasts\/state-[0-9a-f]{16}\.txt$/;

/**
 * Parses what the Podcast Index job asked for.
 *
 * @param method - The request's method.
 * @param url - The request's URL, untrusted.
 * @returns The object key, or undefined unless it is a GET of exactly
 *   CATALOG_ORIGIN, a slash and the podcast manifest's key or a state's.
 */
export function podcastFileKey(method: string, url: string): string | undefined {
  if (method !== "GET" || !url.startsWith(`${CATALOG_ORIGIN}/`)) return undefined;
  const key = url.slice(CATALOG_ORIGIN.length + 1);
  return key === PODCAST_MANIFEST_KEY || PODCAST_STATE_KEY.test(key) ? key : undefined;
}

/**
 * Answers a job's request for a catalog file.
 *
 * @param request - The job's request.
 * @param bucket - The catalog bucket.
 * @param keyOf - Which files the job may read; the book catalog's unless told.
 * @returns The object's bytes, or 404 for anything else.
 * @throws Error when the bucket cannot be read; the job then sees a failed
 *   request and asks again.
 */
export async function serveCatalogFile(
  request: Request,
  bucket: Pick<CatalogBucket, "get">,
  keyOf: (method: string, url: string) => string | undefined = catalogFileKey,
): Promise<Response> {
  const key = keyOf(request.method, request.url);
  const bytes = key === undefined ? undefined : await bucket.get(key);
  return bytes === undefined
    ? new Response("not found\n", { status: 404 })
    : new Response(bytes, { headers: { "content-length": String(bytes.length) } });
}

/** What the Podcast Index job reads the vested Apple numbers as. */
export const APPLE_NUMBERS_KEY = "podcasts/apple.txt";

/**
 * Answers the Podcast Index job: the files podcastFileKey allows, and the
 * vested Apple numbers, which are in no file.
 *
 * @param request - The job's request.
 * @param bucket - The catalog bucket.
 * @param db - The intake database, where it is bound; without it there are no numbers.
 * @returns The file, the numbers (parseAppleNumbers reads them), or 404.
 * @throws Error when the bucket or the database cannot be read; the job then asks again.
 */
export async function servePodcastFile(
  request: Request,
  bucket: Pick<CatalogBucket, "get">,
  db: D1Database | undefined,
): Promise<Response> {
  if (request.method !== "GET" || request.url !== `${CATALOG_ORIGIN}/${APPLE_NUMBERS_KEY}`)
    return serveCatalogFile(request, bucket, podcastFileKey);
  let text = "";
  if (db !== undefined) for await (const lines of appleNumbers(db)) text += lines;
  return new Response(text);
}

/** Inputs to the offline show build. Only episode sets can provide summaries, removals and rows. */
const ABOUT_KEY =
  /^podcasts\/search\/(?:manifest\.json|(?:seed-\d{2}|\d{4}-\d{2})\/[a-z0-9-]{1,40}\/(?:about|gone|works)-\d{3}\.bin)$/;

/** A folder of a month's embedded episodes or of the shows, or a file in it (episode-set-build.ts). */
const FOUND_KEY =
  /^podcasts\/found\/(?:\d{4}-\d{2}|shows)\/(?:\d{1,9}-[0-9a-f]{2}-\d{1,3}-\d{1,6}(?:\.[0-9a-f]{64})?\.jsonl\.gz)?$/;

/**
 * Parses what the build of the episodes' search asked for.
 *
 * @param method - The request's method.
 * @param url - The request's URL, untrusted.
 * @returns The object key, or a folder's prefix with a slash at its end, or
 *   undefined for anything else.
 */
export function foundKey(method: string, url: string): string | undefined {
  if (method !== "GET" || !url.startsWith(`${CATALOG_ORIGIN}/`)) return undefined;
  const key = url.slice(CATALOG_ORIGIN.length + 1);
  return FOUND_KEY.test(key) || ABOUT_KEY.test(key) ? key : undefined;
}

/**
 * Answers the build of the episodes' search: a folder's files, a key a line,
 * or one of them.
 *
 * @param request - The job's request.
 * @param bucket - The catalog bucket.
 * @returns The list or the file's bytes; 404 for anything else.
 * @throws Error when the bucket cannot be read; the job then asks again.
 */
export async function serveFound(
  request: Request,
  bucket: Pick<CatalogBucket, "get" | "list">,
): Promise<Response> {
  const key = foundKey(request.method, request.url);
  if (key?.endsWith("/") !== true) return serveCatalogFile(request, bucket, foundKey);
  return new Response((await listKeys(bucket, key)).join("\n"));
}
