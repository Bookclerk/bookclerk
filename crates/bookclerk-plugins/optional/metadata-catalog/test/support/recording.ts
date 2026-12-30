/** Transcribed recordings as a library lists them. */

import type { StoredVector } from "../../src/heard.ts";
import { sha256 } from "./intake.ts";

/** Numbers in the vectors. */
export const DIMS = 384;

/**
 * Floats as the library hands them over.
 *
 * @param values - The numbers.
 * @returns Their bytes, little-endian, at an odd place in a larger buffer.
 */
export function floats(values: readonly number[]): Uint8Array {
  const bytes = new Uint8Array(1 + 4 * values.length);
  const view = new DataView(bytes.buffer);
  values.forEach((value, i) => view.setFloat32(1 + 4 * i, value, true));
  return bytes.subarray(1);
}

/**
 * A recording a store sold.
 *
 * @param n - Which one.
 * @param change - What differs.
 * @returns The recording.
 */
export function recording(n: number, change: Partial<StoredVector> = {}): StoredVector {
  return {
    editionId: `edition-${n}`,
    revision: "r1",
    store: "libro",
    files: [sha256(`${n}/0`, "hex"), sha256(`${n}/1`, "hex")],
    model: "@embedder/bookclerk-a8m-1",
    format: 1,
    sampled: true,
    coveredMs: 1_920_000,
    vector: floats(Array.from({ length: DIMS }, (_, i) => Math.sin(n + i) / 14)),
    ...change,
  };
}
