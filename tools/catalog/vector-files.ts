// Work vectors: embeddings of catalog works stored as Parquet files in the B2 bucket
// (docs/adr/global-catalog.md#vectors).
//
// Vectors are computed outside Cloudflare (a maintainer's GPU) and packed
// by scripts/pack-vectors.ts into files of one model each, sorted by work
// id as 32 hex digits, the same key the record files use. A row holds the
// key, the vector quantized to int8 (one byte a dimension) and the scale
// that turns those bytes back into floats. A node reads them like records:
// it sends the first 20 bits of the work ids it wants and gets every
// vector under each prefix, so the Worker never learns which work it asked
// for.
//
// The vector set has a manifest of its own (VECTOR_MANIFEST_KEY), because
// embeddings outlive an import generation: work ids are stable, so a
// re-import does not invalidate them. Sans-IO except for the reads the
// caller passes in.

import { parquetReadObjects, type AsyncBuffer, type FileMetaData } from "hyparquet";
import { parquetWriteBuffer } from "hyparquet-writer";

import { prefixRowGroups, type NameFile, type ReadBudget } from "./name-files.ts";
import { BOUNDED } from "./snappy.ts";

/** Bucket key of the vector manifest. */
export const VECTOR_MANIFEST_KEY = "vectors/manifest.json";

/** Rows per row group of a vector file. */
export const VECTOR_ROW_GROUP = 256;

/** Most rows per vector file. */
export const VECTOR_FILE_ROWS = 60_000;

/** Fewest dimensions a model may declare. */
export const MIN_DIMS = 16;

/** Most dimensions a model may declare. */
export const MAX_DIMS = 4096;

/** A model's name in paths and requests: lowercase letters, digits and dashes. */
export const MODEL_PATTERN = /^[a-z0-9][a-z0-9-]{0,39}$/;

/** A work's id as 32 lowercase hex digits. */
const KEY_PATTERN = /^[0-9a-f]{32}$/;

/** A model revision: 32 lowercase hex digits, as a library's plugin reports its own. */
export const REVISION_PATTERN = /^[0-9a-f]{32}$/;

/** Highest text format a manifest may state. */
export const MAX_TEXT_FORMAT = 65_535;

/** One work's vector as stored. */
export interface VectorRow {
  /** The work's id as 32 lowercase hex digits. */
  readonly key: string;
  /** The vector, one signed byte a dimension. */
  readonly vector: Int8Array;
  /** Multiplies each byte back into the model's float value. */
  readonly scale: number;
  /**
   * What the text it was made from hashes to (embed-changes.ts); only in a
   * set of changes, where every row has it.
   */
  readonly text?: string;
}

/** Vectors made since a model's files were packed, over those files. */
export interface VectorChanges {
  /** Their own generation, whose folder holds their files: a new one each run. */
  readonly generation: string;
  /** The generation of record changes they follow. */
  readonly records: string;
  /** The files, in key order. A work in them has its vector there, not in the base. */
  readonly files: readonly NameFile[];
}

/** One model's vector files. */
export interface VectorModel {
  /** Dimensions of every vector, MIN_DIMS to MAX_DIMS. */
  readonly dims: number;
  /**
   * EMBED_TEXT_FORMAT (work-texts.ts) of the texts the vectors were made
   * from; undefined when the manifest does not say. Vectors of two formats
   * are not comparable.
   */
  readonly textFormat?: number;
  /**
   * Revision of the model pack the vectors stand for; undefined when the
   * manifest does not say. It tells which build made them and is no test of
   * whether they compare: a library's own revision also changes with the
   * languages it has loaded, while the model's id names one vector space.
   */
  readonly revision?: string;
  /** The files, in key order. */
  readonly files: readonly NameFile[];
  /** Newer vectors of some works; absent when none were made since. */
  readonly changes?: VectorChanges;
}

/** The vector set's manifest. */
export interface VectorManifest {
  /** The set's generation: a new one each time vectors are packed. */
  readonly generation: string;
  /** Each model's files. */
  readonly models: Readonly<Record<string, VectorModel>>;
}

/**
 * The scale a vector is stored with: its largest magnitude over 127,
 * rounded to a 32-bit float.
 *
 * @param values - The model's output.
 * @returns The scale, 0 for a zero vector, or undefined when a value is
 *   not finite or a nonzero vector's scale is 0 or infinite as a 32-bit
 *   float (it would read back as zeros or be dropped).
 */
export function vectorScale(values: readonly number[]): number | undefined {
  let max = 0;
  for (const v of values) {
    if (!Number.isFinite(v)) return undefined;
    max = Math.max(max, Math.abs(v));
  }
  if (max === 0) return 0;
  const scale = Math.fround(max / 127);
  return scale > 0 && Number.isFinite(scale) ? scale : undefined;
}

/**
 * Quantizes a float vector to int8 with one scale: the largest magnitude
 * maps to 127.
 *
 * @param values - The model's output.
 * @returns The bytes and the scale, already a 32-bit float as stored; a
 *   zero vector gets scale 0.
 * @throws RangeError when a value is not finite or the vector has no
 *   32-bit scale (see vectorScale).
 */
export function quantize(values: readonly number[]): { vector: Int8Array; scale: number } {
  const scale = vectorScale(values);
  if (scale === undefined) throw new RangeError("vector has no 32-bit scale");
  const vector = new Int8Array(values.length);
  if (scale === 0) return { vector, scale };
  values.forEach((v, i) => {
    vector[i] = Math.max(-127, Math.min(127, Math.round(v / scale)));
  });
  return { vector, scale };
}

/**
 * A vector's float values from its stored bytes.
 *
 * @param row - The stored row.
 * @returns One float a dimension.
 */
export function dequantize(row: Pick<VectorRow, "vector" | "scale">): number[] {
  return Array.from(row.vector, (b) => b * row.scale);
}

/**
 * Writes one vector file.
 *
 * @param rows - Rows sorted by key, every vector `dims` long.
 * @param dims - The model's dimensions.
 * @param rowGroupSize - Rows per row group; VECTOR_ROW_GROUP unless a test needs another.
 * @returns The Parquet file's bytes.
 * @throws RangeError when a row's vector has another length, or keys are
 *   not 32 hex digits in strictly rising order.
 */
export function writeVectorFile(
  rows: readonly VectorRow[],
  dims: number,
  rowGroupSize: number = VECTOR_ROW_GROUP,
): ArrayBuffer {
  let previous = "";
  for (const row of rows) {
    if (row.vector.length !== dims) throw new RangeError("vector has the wrong dimensions");
    if (!KEY_PATTERN.test(row.key) || row.key <= previous)
      throw new RangeError("vector keys must be rising hex ids");
    previous = row.key;
  }
  const texts = rows.flatMap(({ text }) => (text === undefined ? [] : [text]));
  return parquetWriteBuffer({
    codec: "SNAPPY",
    rowGroupSize,
    // Keys are 32 characters; the vector column keeps no statistics.
    statisticsTruncateLength: 32,
    columnData: [
      { name: "key", data: rows.map((r) => r.key), type: "STRING", nullable: false },
      {
        name: "vector",
        data: rows.map((r) => new Uint8Array(r.vector.buffer, r.vector.byteOffset, dims)),
        type: "BYTE_ARRAY",
        nullable: false,
        statistics: false,
      },
      { name: "scale", data: rows.map((r) => r.scale), type: "FLOAT", nullable: false },
      ...(texts.length === rows.length && rows.length > 0
        ? [{ name: "text", data: texts, type: "STRING" as const, nullable: false }]
        : []),
    ],
  });
}

/**
 * Reads every vector whose key starts with a prefix from one file, reading
 * no more row groups than the budget allows.
 *
 * @param file - The file, read by ranges.
 * @param metadata - Its footer.
 * @param prefix - Five hex digits.
 * @param dims - The model's dimensions; rows of another width are skipped.
 * @param budget - Row groups this prefix may still read; spent here.
 * @returns The rows, in key order.
 */
export async function readVectorPrefix(
  file: AsyncBuffer,
  metadata: FileMetaData,
  prefix: string,
  dims: number,
  budget: ReadBudget,
): Promise<VectorRow[]> {
  const out: VectorRow[] = [];
  let rowStart = 0;
  const starts = metadata.row_groups.map((group) => {
    const start = rowStart;
    rowStart += Number(group.num_rows);
    return start;
  });
  for (const g of prefixRowGroups(metadata, prefix)) {
    if (budget.groups <= 0) {
      budget.stopped = true;
      break;
    }
    budget.groups--;
    const start = starts[g] ?? 0;
    const rows = await parquetReadObjects({
      file,
      metadata,
      utf8: false,
      compressors: BOUNDED,
      rowStart: start,
      rowEnd: start + Number(metadata.row_groups[g]?.num_rows ?? 0),
    });
    for (const row of rows) {
      const { key, vector, scale, text } = row;
      if (typeof key !== "string" || !key.startsWith(prefix) || !KEY_PATTERN.test(key)) continue;
      if (!(vector instanceof Uint8Array) || vector.length !== dims) continue;
      if (typeof scale !== "number" || !Number.isFinite(scale)) continue;
      out.push({
        key,
        vector: new Int8Array(vector.buffer, vector.byteOffset, vector.length),
        scale,
        ...(typeof text === "string" ? { text } : {}),
      });
    }
  }
  return out;
}

/** A generation name: lowercase letters, digits and dashes. */
export const GENERATION_PATTERN = /^[a-z0-9-]{1,40}$/;

/** Longest model list a manifest may carry. */
const MAX_MODELS = 8;

/**
 * Path of one vector file.
 *
 * @param generation - The vector set's generation.
 * @param model - The model.
 * @param index - The file's position, 0 to 999,999.
 * @returns `vectors/<generation>/<model>/ppp-fff.parquet`.
 */
export function vectorFilePath(generation: string, model: string, index: number): string {
  const part = Math.floor(index / 1000);
  const n = index % 1000;
  return `vectors/${generation}/${model}/${String(part).padStart(3, "0")}-${String(n).padStart(3, "0")}.parquet`;
}

/**
 * Validates a list of a model's files.
 *
 * @param value - Untrusted value.
 * @param generation - The generation whose folder they are in.
 * @param model - The model.
 * @returns The files, or undefined when malformed.
 */
function parseFiles(value: unknown, generation: string, model: string): NameFile[] | undefined {
  if (!Array.isArray(value)) return undefined;
  const folder = `vectors/${generation}/${model}/`;
  const list: NameFile[] = [];
  let previous = "";
  for (const item of value as unknown[]) {
    if (typeof item !== "object" || item === null) return undefined;
    const { path, first, size } = item as Record<string, unknown>;
    if (
      typeof path !== "string" ||
      !path.startsWith(folder) ||
      !/^\d{3}-\d{3}\.parquet$/.test(path.slice(folder.length))
    )
      return undefined;
    if (typeof first !== "string" || first.length > 64 || first < previous) return undefined;
    if (typeof size !== "number" || !Number.isSafeInteger(size) || size <= 0) return undefined;
    previous = first;
    list.push({ path, first, size });
  }
  return list;
}

/**
 * Validates a model's newer vectors.
 *
 * @param value - Untrusted value.
 * @param base - The set's generation, which they may not share.
 * @param model - The model.
 * @returns The changes, or undefined when malformed.
 */
function parseChanges(value: unknown, base: string, model: string): VectorChanges | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { generation, records, files } = value as Record<string, unknown>;
  if (typeof generation !== "string" || !GENERATION_PATTERN.test(generation)) return undefined;
  if (typeof records !== "string" || !GENERATION_PATTERN.test(records)) return undefined;
  if (generation === base) return undefined;
  const list = parseFiles(files, generation, model);
  return list === undefined ? undefined : { generation, records, files: list };
}

/**
 * A vector manifest as the bucket holds it.
 *
 * @param manifest - The manifest.
 * @returns The JSON text parseVectorManifest reads back.
 */
export function vectorManifestJson(manifest: VectorManifest): string {
  const models = Object.fromEntries(
    Object.entries(manifest.models).map(([model, { textFormat, ...rest }]) => [
      model,
      { ...rest, ...(textFormat === undefined ? {} : { text_format: textFormat }) },
    ]),
  );
  return JSON.stringify({ version: 1, generation: manifest.generation, models });
}

/**
 * Validates a vector manifest read from the bucket.
 *
 * @param value - Untrusted value.
 * @returns The manifest, or undefined when malformed: each model needs a
 *   name MODEL_PATTERN accepts, whole dimensions in range, a whole text
 *   format and a REVISION_PATTERN revision where it states them, and files under
 *   `vectors/<generation>/<model>/` with string first keys that do not
 *   fall and positive sizes. Its changes, where it has any, are listed the
 *   same way under a generation of their own.
 */
export function parseVectorManifest(value: unknown): VectorManifest | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { version, generation, models } = value as Record<string, unknown>;
  if (version !== 1 || typeof generation !== "string" || !GENERATION_PATTERN.test(generation))
    return undefined;
  if (typeof models !== "object" || models === null || Array.isArray(models)) return undefined;
  const entries = Object.entries(models as Record<string, unknown>);
  if (entries.length > MAX_MODELS) return undefined;
  const out: Record<string, VectorModel> = {};
  for (const [model, spec] of entries) {
    if (!MODEL_PATTERN.test(model) || typeof spec !== "object" || spec === null) return undefined;
    const { dims, text_format, revision, files, changes } = spec as Record<string, unknown>;
    if (typeof dims !== "number" || !Number.isInteger(dims) || dims < MIN_DIMS || dims > MAX_DIMS)
      return undefined;
    if (
      text_format !== undefined &&
      (typeof text_format !== "number" ||
        !Number.isInteger(text_format) ||
        text_format < 1 ||
        text_format > MAX_TEXT_FORMAT)
    )
      return undefined;
    if (
      revision !== undefined &&
      (typeof revision !== "string" || !REVISION_PATTERN.test(revision))
    )
      return undefined;
    const list = parseFiles(files, generation, model);
    const over = changes === undefined ? undefined : parseChanges(changes, generation, model);
    if (list === undefined || (changes !== undefined && over === undefined)) return undefined;
    out[model] = {
      dims,
      ...(text_format === undefined ? {} : { textFormat: text_format }),
      ...(revision === undefined ? {} : { revision }),
      files: list,
      ...(over === undefined ? {} : { changes: over }),
    };
  }
  return { generation, models: out };
}
