// Packs an embedding job's output into vector files
// (docs/adr/global-catalog.md#vectors).
//
// The job writes one JSON line per work, in the order export-texts wrote
// them (work id order):
//
//     {"id": "<32 hex digits>", "vector": [0.12, -0.03, ...]}
//
// The line is the job's output, not a request, but it is still parsed
// strictly: parseVectorLine refuses anything else. VectorPacker quantizes
// each vector and cuts files of VECTOR_FILE_ROWS rows. Sans-IO.

import {
  quantize,
  vectorScale,
  VECTOR_FILE_ROWS,
  writeVectorFile,
  type VectorRow,
} from "./vector-files.ts";

/** A work's id as 32 lowercase hex digits. */
const KEY_PATTERN = /^[0-9a-f]{32}$/;

/**
 * Parses one line of an embedding job's output.
 *
 * @param line - The line.
 * @param dims - The model's dimensions.
 * @returns The work's key and float vector, or a reason the line is refused.
 */
export function parseVectorLine(
  line: string,
  dims: number,
): { ok: true; key: string; values: number[] } | { ok: false; reason: string } {
  let value: unknown;
  try {
    value = JSON.parse(line);
  } catch {
    return { ok: false, reason: "json" };
  }
  if (typeof value !== "object" || value === null || Array.isArray(value))
    return { ok: false, reason: "shape" };
  const { id, vector } = value as Record<string, unknown>;
  if (typeof id !== "string" || !KEY_PATTERN.test(id)) return { ok: false, reason: "id" };
  if (!Array.isArray(vector) || vector.length !== dims) return { ok: false, reason: "dims" };
  for (const v of vector)
    if (typeof v !== "number" || !Number.isFinite(v)) return { ok: false, reason: "value" };
  if (vectorScale(vector as number[]) === undefined) return { ok: false, reason: "scale" };
  return { ok: true, key: id, values: vector as number[] };
}

/** Collects rows in key order and cuts them into files. */
export class VectorPacker {
  /** The model's dimensions. */
  private readonly dims: number;
  /** Most rows per file. */
  private readonly rows: number;
  /** Rows of the open file. */
  private pending: VectorRow[] = [];
  /** The last key added, so order is checked. */
  private last = "";

  /**
   * Starts with no rows.
   *
   * @param dims - The model's dimensions.
   * @param rows - Most rows per file; VECTOR_FILE_ROWS unless a test needs fewer.
   */
  constructor(dims: number, rows: number = VECTOR_FILE_ROWS) {
    this.dims = dims;
    this.rows = rows;
  }

  /**
   * Adds one work's vector.
   *
   * @param key - The work's id as 32 hex digits, above the last one added.
   * @param values - Its float vector.
   * @returns A finished file's first key and bytes when this row filled one.
   * @throws RangeError when keys do not rise.
   */
  add(key: string, values: readonly number[]): { first: string; bytes: Uint8Array } | undefined {
    if (key <= this.last) throw new RangeError(`vector ${key} is out of order`);
    this.last = key;
    this.pending.push({ key, ...quantize(values) });
    return this.pending.length >= this.rows ? this.flush() : undefined;
  }

  /**
   * Writes the open file, if it has rows.
   *
   * @returns Its first key and bytes, or undefined when empty.
   */
  flush(): { first: string; bytes: Uint8Array } | undefined {
    const rows = this.pending;
    if (rows.length === 0) return undefined;
    this.pending = [];
    return { first: rows[0]?.key ?? "", bytes: new Uint8Array(writeVectorFile(rows, this.dims)) };
  }
}
