// A small search set for tests, written the way scripts/build-search.ts
// writes a real one. Vectors have 16 dimensions, one per theme, so which
// works are near in meaning can be read off the page.

import type { WorkNames } from "../edition-names.ts";
import { bookTerms, WordIndex, wordText, writeSearchSet } from "../search-build.ts";
import {
  SEARCH_MANIFEST_KEY,
  searchFilePath,
  type SearchFile,
  type SearchManifest,
} from "../search-files.ts";
import { searchTerms } from "../search-terms.ts";
import { quantize } from "../vector-files.ts";

/** Dimensions of the test vectors. */
export const DIMS = 16;

/** The revision the test vectors claim. */
export const REVISION = "r1";

/** A work of the set. */
export interface TestWork {
  /** Its number, which its id is made of. */
  readonly n: number | bigint;
  /** Its title. */
  readonly title: string;
  /** Its authors. */
  readonly authors?: readonly string[];
  /** Its description. */
  readonly description?: string;
  /** Terms it has or has not (WorkTerms). */
  readonly whole?: readonly string[];
  /** Edition evidence when the fixture uses ranked title postings. */
  readonly names?: WorkNames;
  /** Its vector, by dimension; the rest are 0. */
  readonly near?: Readonly<Record<number, number>>;
}

/**
 * A vector of length one from the dimensions it points along.
 *
 * @param near - Values by dimension.
 * @returns The vector.
 */
export function vectorOf(near: Readonly<Record<number, number>>): Float32Array {
  const values = Float32Array.from({ length: DIMS }, (_, i) => near[i] ?? 0);
  const length = Math.sqrt(values.reduce((sum, v) => sum + v * v, 0));
  return values.map((v) => (length === 0 ? 0 : v / length));
}

/**
 * A work's key.
 *
 * @param n - Its number.
 * @returns 32 hex digits.
 */
export function keyOf(n: number | bigint): string {
  return n.toString(16).padStart(32, "0");
}

/**
 * Builds a set.
 *
 * @param works - Its works.
 * @param generation - Its generation.
 * @param commonShare - Share of the works past which a word is common.
 * @returns The files with the manifest, by bucket key, and the manifest.
 */
export function searchSet(
  works: readonly TestWork[],
  generation = "s1",
  commonShare = 0.5,
): { files: Map<string, Uint8Array>; manifest: SearchManifest } {
  const words = new WordIndex();
  const bytes = new Int8Array(works.length * DIMS);
  works.forEach(({ title, authors = [], description = "", names, whole = [], near = {} }, i) => {
    words.add(
      names
        ? bookTerms({ title, authors, description, series: [], genres: [], names })
        : {
            terms: searchTerms(wordText({ title, authors, series: [], genres: [], description })),
            whole,
          },
    );
    bytes.set(quantize([...vectorOf(near)]).vector, i * DIMS);
  });
  const pieces = writeSearchSet({
    works: works.map((w) => ({ key: keyOf(w.n), title: w.title, authors: w.authors ?? [] })),
    vectors: { bytes, dims: DIMS },
    words,
    generation,
    model: "tiny",
    revision: REVISION,
    commonShare,
  });
  const parts: Record<SearchFile, number[]> = { works: [], centers: [], terms: [], postings: [] };
  let piece = pieces.next();
  for (; piece.done !== true; piece = pieces.next())
    for (const byte of piece.value.bytes) parts[piece.value.file].push(byte);
  const manifest = piece.value;
  const files = new Map<string, Uint8Array>([
    [SEARCH_MANIFEST_KEY, new TextEncoder().encode(JSON.stringify(manifest))],
  ]);
  for (const [file, content] of Object.entries(parts))
    files.set(searchFilePath(generation, file as SearchFile), Uint8Array.from(content));
  return { files, manifest };
}
