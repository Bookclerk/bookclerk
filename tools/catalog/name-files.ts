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
import { isKindCode } from "./names.ts";
import { isRecordKind } from "./records.ts";
import { BOUNDED } from "./snappy.ts";
import { nameRunChunks, type NameEntry } from "./name-runs.ts";

/** Rows per row group of a name file. */
export const NAME_ROW_GROUP = 1500;

/** Most rows in one name file. */
export const NAME_FILE_ROWS = 60_000;

/**
 * Most decoded entry bytes one name file is written from (see entryWeight),
 * so a file of very long names stays as small in memory as a typical one.
 */
export const NAME_FILE_BYTES = 16 * 1024 * 1024;

/** One name file as the manifest lists it. */
export interface NameFile {
  /** Object key of the file. */
  readonly path: string;
  /** Key of the file's first entry. */
  readonly first: string;
  /** File size in bytes. */
  readonly size: number;
}

/** How a set's files are cut into row groups and what their footers keep. */
export interface FileLayout {
  /** Rows per row group. */
  readonly rowGroup: number;
  /**
   * Longest min or max a footer keeps of a text column, in bytes; longer
   * ones are cut (a max is rounded up), so ranges stay true bounds.
   */
  readonly statistics: number;
}

/** The autocomplete files: whole keys in the footer, row groups of NAME_ROW_GROUP. */
export const NAME_LAYOUT: FileLayout = { rowGroup: NAME_ROW_GROUP, statistics: Infinity };

/**
 * The record files: row groups of 250 rows (about 37 KB, since records are
 * larger than names), and footer statistics cut to 64 bytes, which keeps
 * the 32-digit id keys whole but not the records' JSON.
 */
export const RECORD_LAYOUT: FileLayout = { rowGroup: 250, statistics: 64 };

/** UTF-8 encoder shared by this module. */
const encoder = new TextEncoder();

/**
 * Writes one name file.
 *
 * @param entries - Entries sorted as name-runs.ts sorts them.
 * @param rowGroupSize - Rows per row group; NAME_ROW_GROUP unless a test needs another.
 * @param statistics - Longest footer min or max of a text column; whole by default.
 * @returns The Parquet file's bytes.
 */
export function writeNameFile(
  entries: readonly NameEntry[],
  rowGroupSize: number = NAME_ROW_GROUP,
  statistics: number = Infinity,
): ArrayBuffer {
  return parquetWriteBuffer({
    codec: "SNAPPY",
    rowGroupSize,
    statisticsTruncateLength: statistics,
    columnData: [
      { name: "key", data: entries.map((e) => e.key), type: "STRING", nullable: false },
      { name: "name", data: entries.map((e) => e.name), type: "STRING", nullable: false },
      { name: "kind", data: entries.map((e) => e.kind), type: "INT32", nullable: false },
      { name: "cid", data: entries.map((e) => e.cid), type: "BYTE_ARRAY", nullable: false },
    ],
  });
}

/**
 * About how many bytes a decoded entry takes in memory: both texts as
 * UTF-16, plus the id and the object.
 *
 * @param entry - The entry.
 * @returns The estimate.
 */
function entryWeight(entry: NameEntry): number {
  return 2 * (entry.key.length + entry.name.length) + 64;
}

/**
 * Gathers sorted entries into name files: a file closes at `rows` rows or
 * NAME_FILE_BYTES of entries, whichever comes first.
 */
class FileBatcher {
  /** Entries of the open file. */
  private entries: NameEntry[] = [];
  /** Their weight. */
  private weight = 0;
  /** Most rows per file. */
  private readonly rows: number;
  /** Most entry weight per file. */
  private readonly bytes: number;
  /** How files are written. */
  private readonly layout: FileLayout;

  /**
   * Starts with no open file.
   *
   * @param rows - Most rows per file.
   * @param bytes - Most entry weight per file.
   * @param layout - How files are written.
   */
  constructor(rows: number, bytes: number, layout: FileLayout) {
    this.rows = rows;
    this.bytes = bytes;
    this.layout = layout;
  }

  /**
   * Adds the next entry.
   *
   * @param entry - The entry, after every one added before.
   * @returns The file that closed, if one did.
   */
  add(entry: NameEntry): { first: string; bytes: Uint8Array } | undefined {
    this.entries.push(entry);
    this.weight += entryWeight(entry);
    return this.entries.length >= this.rows || this.weight >= this.bytes ? this.flush() : undefined;
  }

  /**
   * Closes the open file.
   *
   * @returns The file; undefined when it holds no entries.
   */
  flush(): { first: string; bytes: Uint8Array } | undefined {
    const entries = this.entries;
    if (entries.length === 0) return undefined;
    this.entries = [];
    this.weight = 0;
    const { rowGroup, statistics } = this.layout;
    return {
      first: entries[0]?.key ?? "",
      bytes: new Uint8Array(writeNameFile(entries, rowGroup, statistics)),
    };
  }
}

/**
 * Splits a sorted name run into name files of at most `rows` rows and
 * NAME_FILE_BYTES of entries, decoding one file's entries at a time.
 *
 * @param run - A run sorted as name-runs.ts sorts it.
 * @param rows - Rows per file; NAME_FILE_ROWS unless a test needs fewer.
 * @param bytes - Entry weight per file; NAME_FILE_BYTES unless a test needs less.
 * @param layout - How files are written; NAME_LAYOUT unless the set is the records.
 * @yields Each file's first key and bytes, in order.
 * @throws EntryError when the run is malformed.
 */
export function* nameFiles(
  run: Uint8Array,
  rows: number = NAME_FILE_ROWS,
  bytes: number = NAME_FILE_BYTES,
  layout: FileLayout = NAME_LAYOUT,
): Generator<{ first: string; bytes: Uint8Array }> {
  const batcher = new FileBatcher(rows, bytes, layout);
  for (const chunk of nameRunChunks(run, rows))
    for (const entry of chunk) {
      const file = batcher.add(entry);
      if (file !== undefined) yield file;
    }
  const file = batcher.flush();
  if (file !== undefined) yield file;
}

/**
 * Splits a stream of sorted entries into name files as nameFiles does,
 * holding one file's entries at a time.
 *
 * @param entries - Entries sorted as name-runs.ts sorts them.
 * @param rows - Rows per file; NAME_FILE_ROWS unless a test needs fewer.
 * @param bytes - Entry weight per file; NAME_FILE_BYTES unless a test needs less.
 * @param layout - How files are written; NAME_LAYOUT unless the set is the records.
 * @yields Each file's first key and bytes, in order.
 */
export async function* streamNameFiles(
  entries: AsyncIterable<NameEntry>,
  rows: number = NAME_FILE_ROWS,
  bytes: number = NAME_FILE_BYTES,
  layout: FileLayout = NAME_LAYOUT,
): AsyncGenerator<{ first: string; bytes: Uint8Array }> {
  const batcher = new FileBatcher(rows, bytes, layout);
  for await (const entry of entries) {
    const file = batcher.add(entry);
    if (file !== undefined) yield file;
  }
  const file = batcher.flush();
  if (file !== undefined) yield file;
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
  // The last file starting below the prefix; none when every file starts
  // above it, and then only files starting with it can hold it.
  let below = -1;
  files.forEach((file, i) => {
    if (compareBytes(encoder.encode(file.first), p) < 0) below = i;
  });
  const out: number[] = below < 0 ? [] : [below];
  for (let i = below + 1; i < files.length; i++) {
    if (startsWith(encoder.encode(files[i]?.first ?? ""), p)) out.push(i);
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
  /**
   * Set once a read stopped with matching rows possibly left unread (the
   * budget or the row limit ran out), so a caller can say its answer may
   * be incomplete.
   */
  stopped?: boolean;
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
 * @param together - Read every row group the budget allows at once: for a
 *   caller that wants all entries, not the first few.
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
  together = false,
): Promise<NameEntry[]> {
  const out: NameEntry[] = [];
  let rowStart = 0;
  const starts = metadata.row_groups.map((group) => {
    const start = rowStart;
    rowStart += Number(group.num_rows);
    return start;
  });
  const read = async (g: number): Promise<Record<string, unknown>[]> => {
    const start = starts[g] ?? 0;
    return parquetReadObjects({
      file,
      metadata,
      // Keys and names are annotated as strings; the id stays bytes.
      utf8: false,
      compressors: BOUNDED,
      rowStart: start,
      rowEnd: start + Number(metadata.row_groups[g]?.num_rows ?? 0),
    });
  };
  const groups = prefixRowGroups(metadata, prefix);
  const started = together ? groups.slice(0, Math.max(0, budget.groups)).map(read) : [];
  // The loop meets a failed read when it gets there, or never.
  for (const one of started) one.catch(() => undefined);
  for (const [i, g] of groups.entries()) {
    if (out.length >= limit || budget.groups <= 0) {
      budget.stopped = true;
      break;
    }
    budget.groups--;
    const rows = await (started[i] ?? read(g));
    for (const row of rows) {
      const { key, name, kind, cid } = row;
      if (typeof key !== "string" || !key.startsWith(prefix)) continue;
      if (typeof name !== "string" || !(cid instanceof Uint8Array) || cid.length !== 16) continue;
      if (typeof kind !== "number" || !(isKindCode(kind) || isRecordKind(kind))) continue;
      const entry: NameEntry = { key, name, kind, cid };
      if (keep(entry)) out.push(entry);
      if (out.length >= limit) {
        budget.stopped = true;
        break;
      }
    }
  }
  return out;
}
