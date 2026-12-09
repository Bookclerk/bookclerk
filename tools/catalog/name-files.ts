// Sorted name files for autocomplete
// (docs/adr/global-catalog.md#name-index).
//
// Each set (names, sounds) is split into Parquet files of entries sorted by
// key, in row groups of NAME_ROW_GROUP rows. The manifest lists each file's
// first key and size, so a reader picks the file a prefix falls in without
// a request, reads its footer once, and from the footer's key statistics
// reads only the row groups that can hold the prefix: usually one range
// read of about 70 KB.

import { parquetReadObjects, type AsyncBuffer, type FileMetaData } from "hyparquet";
import { parquetWriteBuffer } from "hyparquet-writer";

import { compareBytes } from "./identifiers.ts";
import { NAME_KINDS } from "./names.ts";
import { nameRunChunks, type NameEntry } from "./name-runs.ts";

/** Rows per row group of a name file. */
export const NAME_ROW_GROUP = 1500;

/** Most rows in one name file. */
export const NAME_FILE_ROWS = 60_000;

/** One name file as the manifest lists it. */
export interface NameFile {
  /** Object key of the file. */
  readonly path: string;
  /** Key of the file's first entry. */
  readonly first: string;
  /** File size in bytes. */
  readonly size: number;
}

/** UTF-8 encoder shared by this module. */
const encoder = new TextEncoder();

/**
 * Writes one name file.
 *
 * @param entries - Entries sorted as name-runs.ts sorts them.
 * @param rowGroupSize - Rows per row group; NAME_ROW_GROUP unless a test needs another.
 * @returns The Parquet file's bytes.
 */
export function writeNameFile(
  entries: readonly NameEntry[],
  rowGroupSize: number = NAME_ROW_GROUP,
): ArrayBuffer {
  return parquetWriteBuffer({
    codec: "SNAPPY",
    rowGroupSize,
    statisticsTruncateLength: Infinity,
    columnData: [
      { name: "key", data: entries.map((e) => e.key), type: "STRING", nullable: false },
      { name: "name", data: entries.map((e) => e.name), type: "STRING", nullable: false },
      { name: "kind", data: entries.map((e) => e.kind), type: "INT32", nullable: false },
      { name: "cid", data: entries.map((e) => e.cid), type: "BYTE_ARRAY", nullable: false },
    ],
  });
}

/**
 * Splits a sorted name run into name files of at most `rows` rows,
 * decoding one file's entries at a time.
 *
 * @param run - A run sorted as name-runs.ts sorts it.
 * @param rows - Rows per file; NAME_FILE_ROWS unless a test needs fewer.
 * @yields Each file's first key and bytes, in order.
 * @throws EntryError when the run is malformed.
 */
export function* nameFiles(
  run: Uint8Array,
  rows: number = NAME_FILE_ROWS,
): Generator<{ first: string; bytes: Uint8Array }> {
  for (const chunk of nameRunChunks(run, rows))
    yield { first: chunk[0]?.key ?? "", bytes: new Uint8Array(writeNameFile(chunk)) };
}

/**
 * The files a prefix's entries can be in: the last file whose first key is
 * below the prefix (it may run on into keys with the prefix), and each
 * later file whose first key starts with it. A file whose first key equals
 * the prefix may follow one holding the same key, so "below" is strict.
 *
 * @param files - A set's files, in order.
 * @param prefix - The normalized prefix.
 * @returns Indexes into files, in order.
 */
export function prefixFiles(files: readonly Pick<NameFile, "first">[], prefix: string): number[] {
  const p = encoder.encode(prefix);
  let first = 0;
  files.forEach((file, i) => {
    if (compareBytes(encoder.encode(file.first), p) < 0) first = i;
  });
  const out: number[] = [];
  for (let i = first; i < files.length; i++) {
    const head = encoder.encode(files[i]?.first ?? "");
    if (i === first || startsWith(head, p)) out.push(i);
    else break;
  }
  return out;
}

/**
 * Whether bytes start with a prefix.
 *
 * @param bytes - The bytes.
 * @param prefix - The prefix.
 * @returns True when they do.
 */
function startsWith(bytes: Uint8Array, prefix: Uint8Array): boolean {
  if (bytes.length < prefix.length) return false;
  for (let i = 0; i < prefix.length; i++) if (bytes[i] !== prefix[i]) return false;
  return true;
}

/**
 * Row groups of a name file that can hold keys starting with a prefix:
 * those whose key range meets [prefix, prefix followed by 0xFF), since no
 * UTF-8 text holds the byte 0xFF.
 *
 * @param metadata - The file's footer, its statistics kept as bytes.
 * @param prefix - The normalized prefix.
 * @returns Row group indexes, in order.
 */
export function prefixRowGroups(metadata: FileMetaData, prefix: string): number[] {
  const low = encoder.encode(prefix);
  const high = new Uint8Array(low.length + 1);
  high.set(low);
  high[low.length] = 0xff;
  const out: number[] = [];
  metadata.row_groups.forEach((group, i) => {
    const stats = group.columns[0]?.meta_data?.statistics;
    const min = stats?.min_value;
    const max = stats?.max_value;
    if (!(min instanceof Uint8Array) || !(max instanceof Uint8Array)) {
      out.push(i);
      return;
    }
    if (compareBytes(max, low) >= 0 && compareBytes(min, high) < 0) out.push(i);
  });
  return out;
}

/** What one request may still read: row groups across all its files. */
export interface ReadBudget {
  /** Row groups left to read. */
  groups: number;
}

/** Most row groups one autocomplete request reads (about 70 KB each). */
export const MAX_NAME_GROUPS = 4;

/**
 * Reads up to `limit` entries whose key starts with a prefix from one name
 * file, reading no more row groups than the budget allows.
 *
 * @param file - The file, read by ranges.
 * @param metadata - Its footer.
 * @param prefix - The normalized prefix.
 * @param limit - Most entries returned.
 * @param budget - Row groups this request may still read; spent here.
 * @param keep - Which matching entries count; all when omitted.
 * @returns The entries, in key order. Rows whose name, kind or id is not
 *   what the import writes are skipped.
 */
export async function readNamePrefix(
  file: AsyncBuffer,
  metadata: FileMetaData,
  prefix: string,
  limit: number,
  budget: ReadBudget,
  keep: (entry: NameEntry) => boolean = () => true,
): Promise<NameEntry[]> {
  const out: NameEntry[] = [];
  let rowStart = 0;
  const starts = metadata.row_groups.map((group) => {
    const start = rowStart;
    rowStart += Number(group.num_rows);
    return start;
  });
  for (const g of prefixRowGroups(metadata, prefix)) {
    if (out.length >= limit || budget.groups <= 0) break;
    budget.groups--;
    const start = starts[g] ?? 0;
    const rows = await parquetReadObjects({
      file,
      metadata,
      // Keys and names are annotated as strings; the id stays bytes.
      utf8: false,
      rowStart: start,
      rowEnd: start + Number(metadata.row_groups[g]?.num_rows ?? 0),
    });
    for (const row of rows) {
      const { key, name, kind, cid } = row;
      if (typeof key !== "string" || !key.startsWith(prefix)) continue;
      if (typeof name !== "string" || !(cid instanceof Uint8Array) || cid.length !== 16) continue;
      if (kind !== NAME_KINDS.title && kind !== NAME_KINDS.person && kind !== NAME_KINDS.series)
        continue;
      const entry: NameEntry = { key, name, kind, cid };
      if (keep(entry)) out.push(entry);
      if (out.length >= limit) break;
    }
  }
  return out;
}
