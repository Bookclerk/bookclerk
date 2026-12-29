// The catalog's own files, served to a job in one of the Worker's
// Containers (docs/adr/global-catalog.md#wikidata-import).
//
// A job that joins its source to the catalog reads the live generation's
// index and record files. The Container holds no bucket credentials:
// what it requests from CATALOG_ORIGIN never leaves for the network but is
// answered by the Worker, which reads the bucket with its own key. The job
// processes untrusted bytes, so its requests are untrusted too: only whole
// reads of the manifest, the index files and the record files are answered,
// which are the facts anyone may look up anyway.

import type { CatalogBucket } from "./bucket.ts";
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
 *   record file's key.
 */
export function catalogFileKey(method: string, url: string): string | undefined {
  if (method !== "GET" || !url.startsWith(`${CATALOG_ORIGIN}/`)) return undefined;
  const key = url.slice(CATALOG_ORIGIN.length + 1);
  return key === MANIFEST_KEY || FILE_KEY.test(key) ? key : undefined;
}

/**
 * Answers a job's request for a catalog file.
 *
 * @param request - The job's request.
 * @param bucket - The catalog bucket.
 * @returns The object's bytes, or 404 for anything else.
 * @throws Error when the bucket cannot be read; the job then sees a failed
 *   request and asks again.
 */
export async function serveCatalogFile(
  request: Request,
  bucket: Pick<CatalogBucket, "get">,
): Promise<Response> {
  const key = catalogFileKey(request.method, request.url);
  const bytes = key === undefined ? undefined : await bucket.get(key);
  return bytes === undefined
    ? new Response("not found\n", { status: 404 })
    : new Response(bytes, { headers: { "content-length": String(bytes.length) } });
}
