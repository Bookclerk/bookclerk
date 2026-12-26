// What the scripts that pack one source's record files share: reading a
// catalog generation on disk, and merging sorted runs into files.

import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { open } from "node:fs/promises";
import { dirname, join } from "node:path";

import { parquetReadObjects, type AsyncBuffer } from "hyparquet";

import { indexKey, rowCode, type Identifier } from "../identifiers.ts";
import { formatId, parseId } from "../ids.ts";
import { RECORD_LAYOUT, streamNameFiles, type NameFile } from "../name-files.ts";
import { buildNameRun, mergeNameStreams, type NameEntry, type RunPieces } from "../name-runs.ts";
import { capLinks, keyBytes, RECORD_KINDS, recordKey, type EditionData } from "../records.ts";
import { editionLanguages } from "../translations.ts";

/** Bytes read from a spilled run at a time while merging. */
const PIECE = 1024 * 1024;

/**
 * A local file read whole, as hyparquet reads it.
 *
 * @param path - The file.
 * @returns The file.
 */
function wholeFile(path: string): AsyncBuffer {
  const bytes = readFileSync(path);
  const buffer = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
  return { byteLength: buffer.byteLength, slice: (start, end) => buffer.slice(start, end) };
}

/**
 * The rows of every Parquet file of a folder, files in name order.
 *
 * @param folder - The folder.
 * @yields Each row.
 */
async function* parquetRows(folder: string): AsyncGenerator<Record<string, unknown>> {
  const names = readdirSync(folder).filter((name) => name.endsWith(".parquet"));
  for (const name of names.sort())
    yield* await parquetReadObjects({ file: wholeFile(join(folder, name)), utf8: false });
}

/** An identifier as one text, for keying maps. */
export type IdentifierText = `${Identifier["scheme"]}:${string}`;

/**
 * An identifier as one text.
 *
 * @param id - The identifier.
 * @returns `scheme:value`.
 */
export function identifierText(id: Identifier): IdentifierText {
  return `${id.scheme}:${id.value}`;
}

/**
 * Finds what identifiers name in a catalog generation's identifier index.
 *
 * @param folder - A folder laid out like the bucket.
 * @param of - The catalog generation.
 * @param wanted - The identifiers.
 * @param max - Most ids kept of one identifier: one on a great many
 *   editions says nothing about any one of them.
 * @returns The ids each identifier's rows hold, for those that have any.
 */
export async function idsByIdentifier(
  folder: string,
  of: string,
  wanted: Iterable<Identifier>,
  max: number,
): Promise<Map<IdentifierText, Uint8Array[]>> {
  const byKey = new Map<string, Identifier>();
  for (const id of wanted) byKey.set(recordKey(await indexKey(id)), id);
  const found = new Map<IdentifierText, Uint8Array[]>();
  for await (const { key, scheme, cid } of parquetRows(join(folder, "index", of))) {
    if (!(key instanceof Uint8Array) || !(cid instanceof Uint8Array) || cid.length !== 16) continue;
    const id = byKey.get(recordKey(key));
    if (id === undefined || scheme !== rowCode(id)) continue;
    const text = identifierText(id);
    const list = found.get(text);
    if (list === undefined) found.set(text, [cid]);
    else if (list.length < max) list.push(cid);
  }
  return found;
}

/** What a pack reads of an edition's record. */
export interface EditionSummary {
  /** Its title. */
  readonly title: string;
  /** Its work's id bytes, when it names one. */
  readonly work?: Uint8Array;
}

/**
 * Reads some editions' titles and works from a catalog generation's
 * records, and hands every work's record to a visitor on the way.
 *
 * @param folder - A folder laid out like the bucket.
 * @param of - The catalog generation.
 * @param editions - Record keys (recordKey) of the editions wanted.
 * @param onWork - Called with each work's id and its record's JSON.
 * @returns The editions found, by record key.
 */
export async function editionSummaries(
  folder: string,
  of: string,
  editions: ReadonlySet<string>,
  onWork?: (cid: Uint8Array, json: string) => void,
): Promise<Map<string, EditionSummary>> {
  const found = new Map<string, EditionSummary>();
  for await (const { key, name, kind, cid } of parquetRows(join(folder, "records", of))) {
    if (typeof key !== "string" || typeof name !== "string") continue;
    if (kind === RECORD_KINDS.work && onWork !== undefined && cid instanceof Uint8Array)
      onWork(cid, name);
    if (kind !== RECORD_KINDS.edition || !editions.has(key)) continue;
    const { title, work } = JSON.parse(name) as { title?: unknown; work?: unknown };
    const id = typeof work === "string" ? parseId(work) : undefined;
    found.set(key, {
      title: typeof title === "string" ? title : "",
      ...(id?.kind === "work" ? { work: id.bytes } : {}),
    });
  }
  return found;
}

/** What a pack reads of a work's editions. */
export interface WorkEditions {
  /** Codes of the editions' languages; undefined when some edition's is unknown. */
  languages: Set<string> | undefined;
  /** Whether some audio edition has an ISBN or ASIN. */
  audio: boolean;
}

/**
 * Reads the languages of some works' editions from a catalog generation's
 * records, and which works have a record.
 *
 * @param folder - A folder laid out like the bucket.
 * @param of - The catalog generation.
 * @param works - Record keys (recordKey) of the works wanted.
 * @param stated - Languages another source states of an edition, by record
 *   key, for editions whose record names none.
 * @returns The works that have editions, by record key, and the keys of
 *   those that have a record of their own.
 */
export async function workEditions(
  folder: string,
  of: string,
  works: ReadonlySet<string>,
  stated: ReadonlyMap<string, ReadonlySet<string>>,
): Promise<{ editions: Map<string, WorkEditions>; recorded: Set<string> }> {
  const found = new Map<string, WorkEditions>();
  const recorded = new Set<string>();
  // Editions name their work by its text form; most name none wanted, so tell before parsing.
  const ids = new Map<string, string>();
  for (const key of works) ids.set(formatId({ kind: "work", bytes: keyBytes(key) }), key);
  for await (const { key: at, name, kind } of parquetRows(join(folder, "records", of))) {
    if (kind === RECORD_KINDS.work && typeof at === "string" && works.has(at)) recorded.add(at);
    if (kind !== RECORD_KINDS.edition || typeof name !== "string") continue;
    const key = ids.get(/"work":"(W[0-9A-Z]{26})"/.exec(name)?.[1] ?? "");
    if (key === undefined) continue;
    const data = JSON.parse(name) as EditionData;
    const held: WorkEditions = found.get(key) ?? { languages: new Set(), audio: false };
    const spoken = editionLanguages(
      data.languages,
      typeof at === "string" ? stated.get(at) : undefined,
    );
    if (spoken === undefined) held.languages = undefined;
    else for (const code of spoken) held.languages?.add(code);
    held.audio ||=
      data.media === "audio" && data.identifiers.some(([s]) => s === "isbn" || s === "asin");
    found.set(key, held);
  }
  return { editions: found, recorded };
}

/** One sorted set being packed: entries are sorted in runs, spilled, then merged. */
export class Packing {
  /** Folder the runs are spilled to. */
  private readonly folder: string;
  /** Name of the set in run file names. */
  private readonly name: string;
  /** Paths of the runs spilled so far. */
  private readonly runs: string[] = [];
  /** Entries not yet spilled. */
  private pending: NameEntry[] = [];

  /**
   * Starts an empty set.
   *
   * @param folder - An existing folder for its runs.
   * @param name - Its name, unlike any other set's in the folder.
   */
  constructor(folder: string, name: string) {
    this.folder = folder;
    this.name = name;
  }

  /**
   * Adds entries, in any order.
   *
   * @param entries - The entries.
   */
  add(entries: readonly NameEntry[]): void {
    for (const e of entries) this.pending.push(e);
  }

  /** Sorts the pending entries and spills them as one run. */
  spill(): void {
    if (this.pending.length === 0) return;
    const run = `${this.name}-${String(this.runs.length).padStart(5, "0")}.run`;
    const path = join(this.folder, run);
    writeFileSync(path, buildNameRun(this.pending));
    this.runs.push(path);
    this.pending = [];
  }

  /**
   * Merges the runs into Parquet files; entries still pending are spilled
   * first.
   *
   * @param outFolder - A folder laid out like the bucket.
   * @param pathOf - Object key of the set's n-th file.
   * @param cap - Whether a key's links are capped (record files).
   * @returns The files written, in key order.
   */
  async write(
    outFolder: string,
    pathOf: (index: number) => string,
    cap: boolean,
  ): Promise<NameFile[]> {
    this.spill();
    const files: NameFile[] = [];
    const merged = mergeNameStreams(this.runs.map(pieces));
    const entries = cap ? capLinks(merged) : merged;
    for await (const file of streamNameFiles(entries, undefined, undefined, RECORD_LAYOUT)) {
      const path = pathOf(files.length);
      const target = join(outFolder, path);
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(target, file.bytes);
      files.push({ path, first: file.first, size: file.bytes.length });
    }
    return files;
  }
}

/**
 * A spilled run, read in pieces.
 *
 * @param path - The run's file.
 * @returns Its pieces.
 */
function pieces(path: string): RunPieces {
  let handle: Awaited<ReturnType<typeof open>> | undefined;
  return async () => {
    handle ??= await open(path);
    const buffer = new Uint8Array(PIECE);
    const { bytesRead } = await handle.read(buffer, 0, PIECE);
    if (bytesRead > 0) return buffer.subarray(0, bytesRead);
    await handle.close();
    return undefined;
  };
}
