// The weekly LibriVox import's steps over its job, sans-IO
// (docs/adr/global-catalog.md#librivox-import).
//
// The job (scripts/librivox-job.ts) reads LibriVox's whole feed, which is
// small, and joins it to the live catalog. So one kind of run both brings the
// new recordings and matches the older ones again. The job processes
// untrusted bytes, so what it wrote is untrusted too, as the Wikidata job's
// is (wikidata-job-protocol.ts).

import type { CatalogBucket } from "./bucket.ts";
import {
  LIBRIVOX_MANIFEST_KEY,
  parseLibrivoxManifest,
  type LibrivoxManifest,
} from "./librivox-records.ts";
import { copyFiles, jsonOf, pollJob, type ImportState } from "./wikidata-job-protocol.ts";

/** Seconds between polls: a run takes an hour or two. */
export const LIBRIVOX_POLL_SECONDS = 300;

/**
 * Least share of the live files' bytes a new set must have. LibriVox hardly
 * ever withdraws a recording, so a set much smaller is a feed that ended early.
 */
export const MIN_SHARE = 0.9;

/** Where a LibriVox run is. */
export type LibrivoxState = ImportState<{ readonly manifest: LibrivoxManifest }>;

/** Keys of record files. */
const FILE_KEY = /^librivox\/[a-z0-9-]{1,40}\/\d{3}-\d{3}\.parquet$/;

/**
 * Whether the job may serve a key of its output.
 *
 * @param key - The key, untrusted.
 * @returns True for the manifest's and record files' keys.
 */
export function isLibrivoxObjectKey(key: string): boolean {
  return key === LIBRIVOX_MANIFEST_KEY || FILE_KEY.test(key);
}

/**
 * The generation a run writes.
 *
 * @param time - When it starts, milliseconds since the epoch.
 * @returns `lv-YYYY-MM-DD` in UTC.
 */
export function librivoxGeneration(time: number): string {
  return `lv-${new Date(time).toISOString().slice(0, 10)}`;
}

/**
 * Reads the live LibriVox manifest.
 *
 * @param bucket - The catalog bucket.
 * @returns It, or undefined when there is none.
 * @throws Error when it is malformed.
 */
export async function publishedLibrivox(
  bucket: Pick<CatalogBucket, "get">,
): Promise<LibrivoxManifest | undefined> {
  const bytes = await bucket.get(LIBRIVOX_MANIFEST_KEY);
  if (bytes === undefined) return undefined;
  const manifest = parseLibrivoxManifest(JSON.parse(new TextDecoder().decode(bytes)));
  if (manifest === undefined) throw new Error("the live LibriVox manifest is malformed");
  return manifest;
}

/**
 * How much a set's files hold.
 *
 * @param manifest - The set's manifest.
 * @returns Bytes.
 */
function sizeOf(manifest: LibrivoxManifest): number {
  return manifest.records.reduce((sum, { size }) => sum + size, 0);
}

/** What a tick needs from outside. */
export interface LibrivoxDeps {
  /** A GET of a path on the job. */
  readonly get: (path: string) => Promise<Response>;
  /** The catalog bucket. */
  readonly bucket: Pick<CatalogBucket, "get" | "put">;
}

/**
 * One step of a run: polls the job, copies the next files, or publishes.
 *
 * @param state - Where the run is.
 * @param deps - The job and the bucket.
 * @returns Where it is after this step; "published" and "failed" are final.
 */
export async function librivoxTick(
  state: LibrivoxState,
  deps: LibrivoxDeps,
): Promise<LibrivoxState> {
  const { generation } = state;
  const fail = (error: string): LibrivoxState => ({ phase: "failed", generation, error });
  switch (state.phase) {
    case "published":
    case "failed":
      return state;
    case "running": {
      const polled = await pollJob(generation, deps);
      if (polled === "running") return state;
      if (polled !== "done") return fail(polled.error);
      const manifest = parseLibrivoxManifest(
        await jsonOf(await deps.get(`/out/${LIBRIVOX_MANIFEST_KEY}`)),
      );
      if (manifest === undefined || manifest.generation !== generation)
        return fail("the job wrote a malformed manifest");
      const live = await publishedLibrivox(deps.bucket);
      const size = sizeOf(manifest);
      const least = live === undefined ? 1 : sizeOf(live) * MIN_SHARE;
      if (size < least) return fail(`the job packed ${size} bytes, fewer than ${least}`);
      return { phase: "copying", generation, manifest, next: 0 };
    }
    case "copying": {
      const { manifest, next } = state;
      const copied = await copyFiles(manifest.records, next, {
        get: deps.get,
        put: (key, bytes) => deps.bucket.put(key, bytes),
      });
      if (typeof copied !== "number") return fail(copied.error);
      if (copied < manifest.records.length) return { ...state, next: copied };
      await deps.bucket.put(
        LIBRIVOX_MANIFEST_KEY,
        new TextEncoder().encode(JSON.stringify({ version: 1, ...manifest }, null, 2)),
      );
      return { phase: "published", generation, files: manifest.records.length };
    }
  }
}
