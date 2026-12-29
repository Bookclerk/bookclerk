// The Open Library import's steps
// (docs/adr/global-catalog.md#open-library-import).
//
// The import builds one generation of identifier index, autocomplete and
// record files from the dumps in five phases, each a run of Workflow steps:
//
// 1. Decode: each step fetches the next few megabytes of the gzip dump,
//    decodes up to MAX_OUTPUT bytes of text from the previous step's
//    checkpoint, parses the lines, and writes the index rows as one sorted
//    run plus its state (checkpoint and the unfinished last line), both
//    under `import/<generation>/`. A retried step reads the same state and
//    overwrites the same objects.
// 2. Merge: each step merges up to MERGE_GROUP runs, and at most
//    MERGE_BYTES of them, into one, so the next phase reads a few hundred
//    objects per partition rather than thousands.
// 3. Partition: each of 256 steps reads its slice of every merged run,
//    sorts it, and writes its 16 index shards under `index/<generation>/`.
// 4. Names and records: the name and record runs each decoding step wrote
//    beside its index run become the sorted autocomplete and record files
//    (name-import.ts).
// 5. Publish: the manifest is rewritten to name the new generation and
//    list its files, and the scratch objects are deleted.
//
// A first step claims the generation for this import, and refuses one that
// another import claimed, that is live, or that already has index files:
// those files are cached as immutable by path, so a generation's files are
// written once.
//
// An import of changes (ImportParams.changes) runs the same phases over the
// records that changed since the base's dump, and over the dumps of deleted
// and merged records, and publishes them beside the base (changes.ts) in
// place of the changes before it.
//
// A replaced generation is listed in the manifest and its files are
// deleted by the first import that ends RETIRE_SECONDS later: until then a
// reader with an older manifest, or a person undoing an import, still
// finds them.
//
// Steps are plain functions over a Store and a Source, so tests drive them
// in memory; import-workflow.ts runs them as a Workflow.

import {
  checkGzipTrailer,
  gzipHeader,
  inflateRange,
  InflateError,
  type Checkpoint,
} from "./inflate.ts";
import { indexKey, INDEX_SHARDS, levelOf, rowCode } from "./identifiers.ts";
import {
  openLibraryEditionId,
  openLibraryPersonId,
  openLibraryWorkId,
  type CatalogId,
} from "./ids.ts";
import {
  buildRun,
  PARTITIONS,
  capNameRows,
  partitionShards,
  ROW_BYTES,
  mergeSorted,
  runFromSorted,
  unpackRows,
  validOffsets,
} from "./index-runs.ts";
import {
  NAME_PARTITIONS,
  nameGroups,
  nameMergeStep,
  namePartitionStep,
  namePlanStep,
  nameScratchPath,
  WORK_PARTITIONS,
  lookalikeStep,
} from "./name-import.ts";
import type { NameFile } from "./name-files.ts";
import { buildNameRun, RUN_SETS, type NameEntry, type NameSet, type RunSet } from "./name-runs.ts";
import { NAME_KINDS, nameForms, nameKeys, type NameKind } from "./names.ts";
import { isDay, changedSince, parseDumpLine, type SkipReason } from "./ol-dump.ts";
import {
  descriptionJson,
  editionData,
  LINK_NAME,
  audioEditionJson,
  personData,
  RECORD_KINDS,
  recordJson,
  recordKey,
  workData,
  workSameKey,
} from "./records.ts";
import { writeIndexFile, type IndexRow } from "./parquet-index.ts";
import {
  generations,
  indexPath,
  MANIFEST_KEY,
  MAX_RETIRED,
  parseManifest,
  type GenerationFiles,
  type Manifest,
  type RetiredGeneration,
} from "./storage.ts";

/** Compressed bytes a decoding step fetches. */
export const INPUT_FETCH = 8 * 1024 * 1024;

/** Text bytes a decoding step aims to decode. */
export const MAX_OUTPUT = 16 * 1024 * 1024;

/**
 * Longest unfinished line carried to the next step, in bytes. Longer lines
 * are longer than the parser reads (MAX_LINE code units), so the rest of
 * such a line is skipped.
 */
export const MAX_CARRY = 4 * 1024 * 1024;

/** Sizes a decoding step works in; tests shrink them. */
export interface DecodeLimits {
  /** Compressed bytes fetched per step. */
  readonly inputFetch: number;
  /** Text bytes decoded per step. */
  readonly maxOutput: number;
  /** Longest unfinished line carried to the next step. */
  readonly maxCarry: number;
}

/** The limits a real import uses. */
export const DEFAULT_LIMITS: DecodeLimits = {
  inputFetch: INPUT_FETCH,
  maxOutput: MAX_OUTPUT,
  maxCarry: MAX_CARRY,
};

/** Most steps one Workflow instance may take: the Workflows step limit. */
export const MAX_STEPS = 10_000;

/** Scratch objects one cleanup step deletes, unless fewer are left. */
export const CLEANUP_BATCH = 1000;

/** Scratch objects each decoding step writes: its run, a run per set and its state. */
const DECODE_OBJECTS = 2 + RUN_SETS.length;

/** Seconds a replaced generation's files are kept. */
export const RETIRE_SECONDS = 14 * 86_400;

/**
 * Steps the step count allows for deleting replaced generations: a full
 * one has under 9,000 files, and an import finds one or two of them due.
 */
export const RETIRE_STEPS = 64;

/** Look-alike record runs the step count allows for (stepsNeeded). */
export const LOOKALIKE_RUNS = 1024;

/** Most runs merged into one by a merge step. */
export const MERGE_GROUP = 16;

/**
 * Most bytes of runs one merge step reads (unless a single run is larger).
 *
 * A merge holds its inputs and its output at once (mergeSorted), about
 * twice this, which keeps it well under a Worker isolate's 128 MB.
 */
export const MERGE_BYTES = 32 * 1024 * 1024;

/** A merge step's share of the decoding runs. */
export interface MergeGroup {
  /** The first decoding step it merges. */
  readonly first: number;
  /** Partition offsets of its runs, one per decoding step from `first`. */
  readonly runs: readonly number[][];
}

/**
 * Counts merge groups as runs arrive, by the rule mergeGroups and
 * nameGroups apply to a whole list, so an import can foresee its merge
 * steps while it is still decoding.
 */
export class GroupCounter {
  /** Groups opened so far. */
  groups = 0;
  /** Runs in the open group that count toward MERGE_GROUP. */
  private runs = 0;
  /** Bytes in the open group. */
  private bytes = 0;
  /** Most bytes in one group. */
  private readonly budget: number;
  /** Whether empty runs open no group and do not count. */
  private readonly skipEmpty: boolean;

  /**
   * Starts an empty count.
   *
   * @param budget - Most bytes in one group, as mergeGroups and nameGroups take it.
   * @param skipEmpty - Whether empty runs open no group and do not count,
   *   as in nameGroups.
   */
  constructor(budget: number = MERGE_BYTES, skipEmpty = false) {
    this.budget = budget;
    this.skipEmpty = skipEmpty;
  }

  /**
   * Counts the next run.
   *
   * @param size - The run's size in bytes.
   */
  add(size: number): void {
    if (this.skipEmpty && size === 0) return;
    if (this.runs > 0 && (this.runs >= MERGE_GROUP || this.bytes + size > this.budget)) {
      this.runs = 0;
      this.bytes = 0;
    }
    if (this.runs === 0) this.groups++;
    this.runs++;
    this.bytes += size;
  }
}

/** What an import has decoded so far, for counting the steps it needs. */
export interface StepCounts {
  /** Decoding steps taken. */
  readonly decode: number;
  /** Merge groups of the index runs. */
  readonly indexGroups: number;
  /** Merge groups of each set's runs, in RUN_SETS order. */
  readonly nameGroups: readonly number[];
}

/**
 * Workflow steps an import needs if decoding stopped here: the claim, the
 * decoding steps, each phase's steps at most, publication and cleanup.
 *
 * @param counts - What has been decoded so far.
 * @returns The number of steps.
 */
export function stepsNeeded(counts: StepCounts): number {
  // The look-alike works steps add record runs of LOOKALIKE_RUN_LINKS links
  // each, which the records' merge reads in more groups. Their number is
  // not known while decoding; LOOKALIKE_RUNS (20 million links) bounds it
  // well above what the dumps give.
  const extraGroups = Math.ceil(LOOKALIKE_RUNS / MERGE_GROUP);
  const names = counts.nameGroups.reduce((n, groups, s) => {
    const set = RUN_SETS[s];
    const parts = set === "works" ? WORK_PARTITIONS : NAME_PARTITIONS;
    return n + groups + (set === "records" ? extraGroups : 0) + 1 + parts;
  }, 0);
  const objects =
    DECODE_OBJECTS * counts.decode +
    counts.indexGroups +
    counts.nameGroups.reduce((n, groups) => n + 2 * groups + 1, 0) +
    LOOKALIKE_RUNS +
    2 * extraGroups;
  // The last cleanup step finds nothing left and ends the loop.
  const cleanup = Math.ceil(objects / CLEANUP_BATCH) + 1;
  return 1 + counts.decode + counts.indexGroups + PARTITIONS + names + 1 + cleanup + RETIRE_STEPS;
}

/**
 * Splits the decoding runs into merge groups, in order.
 *
 * A group closes once it holds MERGE_GROUP runs or the next run would take
 * it past `budget` bytes; a run larger than the budget gets a group of its
 * own.
 *
 * @param runs - Each decoding step's partition offsets, by step.
 * @param budget - Most bytes in one group; MERGE_BYTES unless a test needs less.
 * @returns The groups.
 * @throws Error when a run's offsets are malformed.
 */
export function mergeGroups(runs: readonly number[][], budget: number = MERGE_BYTES): MergeGroup[] {
  const groups: MergeGroup[] = [];
  let first = 0;
  let current: number[][] = [];
  let bytes = 0;
  runs.forEach((offsets, step) => {
    if (!validOffsets(offsets)) throw new Error(`offsets of step ${step} are malformed`);
    const size = (offsets[PARTITIONS] ?? 0) * ROW_BYTES;
    if (current.length > 0 && (current.length >= MERGE_GROUP || bytes + size > budget)) {
      groups.push({ first, runs: current });
      first = step;
      current = [];
      bytes = 0;
    }
    current.push(offsets);
    bytes += size;
  });
  if (current.length > 0) groups.push({ first, runs: current });
  return groups;
}

/** Run slices a partition step fetches at once. */
const FETCH_CONCURRENCY = 16;

/** The bucket as the import sees it. */
export interface Store {
  /**
   * Reads an object or a byte range of one.
   *
   * @returns The bytes, or undefined when the object does not exist.
   */
  get(key: string, range?: { offset: number; length: number }): Promise<Uint8Array | undefined>;
  /** Writes an object. */
  put(key: string, bytes: Uint8Array): Promise<void>;
  /**
   * Writes an object only if none exists under its key, atomically.
   *
   * @returns True when this call wrote it, or the same bytes were already
   *   written (the writer retrying); false when other bytes are held.
   */
  putIfAbsent(key: string, bytes: Uint8Array): Promise<boolean>;
  /**
   * Takes or renews a lease, atomically; 0 seconds gives it up.
   *
   * @returns False when another holder's lease has not ended.
   */
  lease(key: string, holder: string, seconds: number): Promise<boolean>;
  /** Lists up to 1,000 keys under a prefix, from a cursor. */
  list(prefix: string, cursor?: string): Promise<{ keys: string[]; cursor?: string }>;
  /** Deletes up to 1,000 objects. */
  delete(keys: string[]): Promise<void>;
}

/**
 * Reads a byte range of the dump.
 *
 * @param offset - First byte.
 * @param length - Most bytes to return; fewer only at the end of the file.
 * @returns The bytes.
 */
export type Source = (offset: number, length: number) => Promise<Uint8Array>;

/** The lease an import holds while it reads and rewrites the manifest. */
const MANIFEST_LEASE = "leases/manifest";

/**
 * How long that lease lasts, in seconds: as long as a step may run, and less
 * than a step's retries wait, so a run that died does not fail the next.
 */
const MANIFEST_LEASE_SECONDS = 600;

/** What an import is asked to do. */
export interface ImportParams {
  /** Name of the generation to build, such as `ol-2026-11-30`. */
  readonly generation: string;
  /**
   * HTTPS URL of one dated editions dump, on openlibrary.org or
   * archive.org; never a `latest` link, which moves to the next dump.
   */
  readonly url: string;
  /**
   * HTTPS URL of the authors dump of the same date, under the same rules;
   * its names become person keys. Optional: without it the generation has
   * no person keys.
   */
  readonly authorsUrl?: string;
  /**
   * HTTPS URL of the works dump of the same date, under the same rules;
   * it gives works their records. Optional: without it a work's record
   * only lists its editions.
   */
  readonly worksUrl?: string;
  /**
   * Imports only what changed since the base. The authors and works dumps
   * and both dumps below are then required.
   */
  readonly changes?: ChangesParams;
  /** HTTPS URL of the dump of deleted records of the same date; only with `changes`. */
  readonly deletesUrl?: string;
  /** HTTPS URL of the dump of merged records of the same date; only with `changes`. */
  readonly redirectsUrl?: string;
}

/** What an import of changes is relative to. */
export interface ChangesParams {
  /** The base generation, which must be live when the import starts and when it ends. */
  readonly base: string;
  /** First UTC day whose changes are read, `YYYY-MM-DD`: the base's dump date or before. */
  readonly since: string;
}

/** Hosts the dump may be fetched from: Open Library and its archive.org mirror. */
const DUMP_HOSTS = /^(?:openlibrary\.org|archive\.org|[a-z0-9-]+\.us\.archive\.org)$/;

/**
 * Validates an import's parameters.
 *
 * @param value - The Workflow event's payload.
 * @returns The parameters, or undefined when they are malformed.
 */
export function parseImportParams(value: unknown): ImportParams | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { generation, url, authorsUrl, worksUrl, changes, deletesUrl, redirectsUrl } =
    value as Record<string, unknown>;
  if (typeof generation !== "string" || !/^[a-z0-9-]{1,40}$/.test(generation)) return undefined;
  if (!dumpUrl(url)) return undefined;
  if (authorsUrl !== undefined && (!dumpUrl(authorsUrl) || authorsUrl === url)) return undefined;
  if (worksUrl !== undefined && (!dumpUrl(worksUrl) || worksUrl === url || worksUrl === authorsUrl))
    return undefined;
  const full = {
    generation,
    url,
    ...(authorsUrl === undefined ? {} : { authorsUrl }),
    ...(worksUrl === undefined ? {} : { worksUrl }),
  };
  if (changes === undefined)
    return deletesUrl === undefined && redirectsUrl === undefined ? full : undefined;
  const over = parseChanges(changes);
  if (over === undefined || over.base === generation) return undefined;
  if (!dumpUrl(deletesUrl) || !dumpUrl(redirectsUrl)) return undefined;
  const urls = [url, authorsUrl, worksUrl, deletesUrl, redirectsUrl];
  if (urls.includes(undefined) || new Set(urls).size !== urls.length) return undefined;
  return { ...full, changes: over, deletesUrl, redirectsUrl };
}

/**
 * Validates what an import of changes is relative to. The base's name must
 * hold its dump's day, which `since` may not be after.
 *
 * @param value - Untrusted value.
 * @returns The base and the day, or undefined when malformed.
 */
function parseChanges(value: unknown): ChangesParams | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { base, since } = value as Record<string, unknown>;
  if (typeof base !== "string" || !/^[a-z0-9-]{1,40}$/.test(base)) return undefined;
  if (typeof since !== "string" || !isDay(since)) return undefined;
  // A later day would leave out what changed between the base and it.
  const built = generationDay(base);
  if (built === undefined || since > built) return undefined;
  return { base, since };
}

/**
 * The day of the dump a generation was built from.
 *
 * @param generation - Its name, such as `ol-2026-11-30` or `ol-2026-11-30-b`.
 * @returns The day, or undefined when the name holds none.
 */
export function generationDay(generation: string): string | undefined {
  const day = /^ol-(\d{4}-\d{2}-\d{2})(?:-|$)/.exec(generation)?.[1];
  return day !== undefined && isDay(day) ? day : undefined;
}

/**
 * Whether a value is a URL a dump may be fetched from: HTTPS on an allowed
 * host, no port, query or user, and not a `latest` link.
 *
 * @param url - Untrusted value.
 * @returns True when it is.
 */
function dumpUrl(url: unknown): url is string {
  if (typeof url !== "string" || !URL.canParse(url)) return false;
  const parsed = new URL(url);
  return (
    parsed.protocol === "https:" &&
    DUMP_HOSTS.test(parsed.hostname) &&
    parsed.port === "" &&
    !/latest/i.test(parsed.pathname) &&
    parsed.search === "" &&
    parsed.username === ""
  );
}

/** Lines skipped, by reason. */
export type SkipCounts = Partial<Record<SkipReason | "carry", number>>;

/** One decoding step's result, persisted by the Workflow. */
export interface DecodeResult {
  /** True once the dump's last line is read. */
  readonly done: boolean;
  /** Editions read in this step. */
  readonly editions: number;
  /** Authors read in this step. */
  readonly people: number;
  /** Works read in this step. */
  readonly works: number;
  /** Deleted and merged records read in this step; an import of changes only. */
  readonly removed: number;
  /** Index rows written in this step. */
  readonly rows: number;
  /** Partition offsets of this step's run (index-runs.ts). */
  readonly offsets: number[];
  /** Bytes of this step's run of each sorted set, in RUN_SETS order. */
  readonly nameSizes: number[];
  /** Lines skipped in this step, by reason. */
  readonly skipped: SkipCounts;
}

/** What one decoding step hands the next. */
interface DecodeState {
  /** Where decoding resumes. */
  readonly checkpoint: Checkpoint;
  /** Bytes after the last newline decoded so far. */
  readonly carry: Uint8Array;
  /** True while the rest of an over-long line is being skipped. */
  readonly skipping: boolean;
}

/**
 * Key of a scratch object of an import.
 *
 * @param generation - The generation being built.
 * @param kind - `run` or `state` of a decoding step, or `merged` run of a
 *   merge step.
 * @param step - The step's number.
 * @returns The object key.
 */
export function scratchPath(
  generation: string,
  kind: "run" | "merged" | "state",
  step: number,
): string {
  return `import/${generation}/${kind}/${step.toString().padStart(5, "0")}.bin`;
}

/**
 * Encodes a decoding state: a JSON header's length (4 bytes), the header,
 * the window and the carry.
 *
 * @param state - The state.
 * @returns Its bytes.
 */
export function encodeState(state: DecodeState): Uint8Array {
  const { bit, crc, size, done } = state.checkpoint;
  const header = new TextEncoder().encode(
    JSON.stringify({
      bit,
      crc,
      size,
      done,
      skipping: state.skipping,
      window: state.checkpoint.window.length,
      carry: state.carry.length,
    }),
  );
  const out = new Uint8Array(
    4 + header.length + state.checkpoint.window.length + state.carry.length,
  );
  new DataView(out.buffer).setUint32(0, header.length);
  out.set(header, 4);
  out.set(state.checkpoint.window, 4 + header.length);
  out.set(state.carry, 4 + header.length + state.checkpoint.window.length);
  return out;
}

/**
 * Decodes a state written by encodeState.
 *
 * @param bytes - The object's bytes.
 * @returns The state.
 * @throws Error when the object is not a valid state.
 */
export function decodeState(bytes: Uint8Array): DecodeState {
  const fail = (): never => {
    throw new Error("malformed import state");
  };
  if (bytes.length < 4) fail();
  const headerLength = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(0);
  if (headerLength > bytes.length - 4) fail();
  let header: unknown;
  try {
    header = JSON.parse(
      new TextDecoder("utf-8", { fatal: true, ignoreBOM: false }).decode(
        bytes.subarray(4, 4 + headerLength),
      ),
    );
  } catch {
    fail();
  }
  const h = header as Record<string, unknown>;
  const whole = (v: unknown): v is number =>
    typeof v === "number" && Number.isSafeInteger(v) && v >= 0;
  if (
    typeof h !== "object" ||
    h === null ||
    !whole(h["bit"]) ||
    !whole(h["crc"]) ||
    !whole(h["size"]) ||
    !whole(h["window"]) ||
    !whole(h["carry"]) ||
    typeof h["done"] !== "boolean" ||
    typeof h["skipping"] !== "boolean" ||
    4 + headerLength + h["window"] + h["carry"] !== bytes.length
  ) {
    fail();
  }
  const windowStart = 4 + headerLength;
  const carryStart = windowStart + (h["window"] as number);
  return {
    checkpoint: {
      bit: h["bit"] as number,
      crc: h["crc"] as number,
      size: h["size"] as number,
      done: h["done"] as boolean,
      window: bytes.slice(windowStart, carryStart),
    },
    carry: bytes.slice(carryStart),
    skipping: h["skipping"] as boolean,
  };
}

/** Most alternate names of one author that get keys. */
export const MAX_ALTERNATE_NAMES = 8;

/** Most series statements of one edition that get keys. */
export const MAX_SERIES = 8;

/** What one dump line gave the index, the autocomplete files and the records. */
interface LineRows {
  /** What the line was. */
  readonly kind: "edition" | "person" | "work" | "removed";
  /** Its index rows. */
  readonly rows: IndexRow[];
  /** Its entries for the set sorted by name. */
  readonly names: NameEntry[];
  /** Its entries for the set sorted by phonetic code. */
  readonly sounds: NameEntry[];
  /** Its entry for the set that finds look-alike works (records.ts workSameKey). */
  readonly works: NameEntry[];
  /** Its record entries (records.ts). */
  readonly records: NameEntry[];
}

/**
 * Adds the name keys and autocomplete entries of some names, all pointing
 * at one id.
 *
 * @param out - Rows and entries to add to.
 * @param kind - What the names name.
 * @param names - The names; duplicates add duplicate rows, which the run
 *   sorts fold.
 * @param cid - The id they point at.
 */
async function pushNames(
  out: LineRows,
  kind: NameKind,
  names: Iterable<string>,
  cid: Uint8Array,
): Promise<void> {
  const code = NAME_KINDS[kind];
  for (const name of new Set(names)) {
    const forms = nameForms(kind, name);
    if (forms === undefined) continue;
    for (const { key, scheme } of await nameKeys(kind, name)) out.rows.push({ key, scheme, cid });
    out.names.push({ key: forms.normalized, name: "", kind: code, cid });
    out.sounds.push({ key: forms.phonetic, name: forms.normalized, kind: code, cid });
  }
}

/**
 * Rows of a line that has given none yet.
 *
 * @param kind - What the line is.
 * @returns Empty rows.
 */
function emptyRows(kind: LineRows["kind"]): LineRows {
  return { kind, rows: [], names: [], sounds: [], works: [], records: [] };
}

/**
 * Adds a work's or edition's description entry, when it has one.
 *
 * @param out - Rows and entries to add to.
 * @param text - The description.
 * @param kind - The entry kind: a work's or an edition's description.
 * @param cid - The id it describes.
 */
function pushDescription(
  out: LineRows,
  text: string | undefined,
  kind: (typeof RECORD_KINDS)["workDescription" | "editionDescription"],
  cid: Uint8Array,
): void {
  const json = text === undefined ? undefined : descriptionJson(text);
  if (json !== undefined) out.records.push({ key: recordKey(cid), name: json, kind, cid });
}

/**
 * The catalog id of any Open Library record.
 *
 * @param olid - Its Open Library id, which parseDumpLine checked.
 * @returns The id.
 */
function openLibraryId(olid: string): Promise<CatalogId> {
  if (olid.endsWith("M")) return openLibraryEditionId(olid);
  return olid.endsWith("W") ? openLibraryWorkId(olid) : openLibraryPersonId(olid);
}

/**
 * Index rows of one dump line.
 *
 * - An edition gets one row per identifier, pointing at itself (or at its
 *   work, for an identifier that names works: levelOf), and the
 *   exact and phonetic keys of its title (and of its title with its
 *   subtitle) and of its series, pointing at its work, so the partition
 *   sort folds the editions of a work into one row per name. An edition
 *   that names no work gets no name keys: name rows hold work or person
 *   ids only, so a row's scheme alone says what its id names.
 * - An author gets the keys of its name and of up to MAX_ALTERNATE_NAMES
 *   other names, pointing at its person id.
 * - Every edition, work and author also gets its record entry, a work or
 *   edition with a description a description entry, and an edition that
 *   names a work a link entry under the work (records.ts).
 * - A deleted or merged record gets an entry saying so, which only an
 *   import of changes keeps.
 *
 * @param line - The line.
 * @param skipped - Skip counts to add to.
 * @returns The rows, or undefined for a line that is none of these.
 */
async function lineRows(line: string, skipped: SkipCounts): Promise<LineRows | undefined> {
  const parsed = parseDumpLine(line);
  if (!parsed.ok) {
    skipped[parsed.reason] = (skipped[parsed.reason] ?? 0) + 1;
    return undefined;
  }
  const record = parsed.record;
  switch (record.type) {
    case "author": {
      const out = emptyRows("person");
      const cid = (await openLibraryPersonId(record.olid)).bytes;
      const json = recordJson(personData(record));
      if (json !== undefined)
        out.records.push({ key: recordKey(cid), name: json, kind: RECORD_KINDS.person, cid });
      await pushNames(
        out,
        "person",
        [record.name, ...record.alternateNames.slice(0, MAX_ALTERNATE_NAMES)],
        cid,
      );
      return out;
    }
    case "work": {
      const out = emptyRows("work");
      const cid = (await openLibraryWorkId(record.olid)).bytes;
      const authors = await Promise.all(record.authors.map(openLibraryPersonId));
      const json = recordJson(workData(record, authors));
      if (json !== undefined)
        out.records.push({ key: recordKey(cid), name: json, kind: RECORD_KINDS.work, cid });
      pushDescription(out, record.description, RECORD_KINDS.workDescription, cid);
      const same = workSameKey(record);
      if (same !== undefined) out.works.push({ key: same, name: "", kind: RECORD_KINDS.work, cid });
      return out;
    }
    case "edition":
      break;
    case "redirect":
    case "delete": {
      const out = emptyRows("removed");
      const { bytes: cid } = await openLibraryId(record.olid);
      out.records.push({ key: recordKey(cid), name: "{}", kind: RECORD_KINDS.removed, cid });
      return out;
    }
  }
  const out = emptyRows("edition");
  const edition = await openLibraryEditionId(record.olid);
  const cid = edition.bytes;
  const work = record.works[0];
  const workId = work === undefined ? undefined : await openLibraryWorkId(work);
  for (const id of record.identifiers) {
    const names = levelOf(id) === "work" ? workId?.bytes : cid;
    if (names !== undefined)
      out.rows.push({ key: await indexKey(id), scheme: rowCode(id), cid: names });
  }
  const authors = await Promise.all(record.authors.map(openLibraryPersonId));
  const data = editionData(record, workId, authors);
  const json = recordJson(data);
  if (json !== undefined)
    out.records.push({ key: recordKey(cid), name: json, kind: RECORD_KINDS.edition, cid });
  pushDescription(out, record.description, RECORD_KINDS.editionDescription, cid);
  if (workId === undefined) return out;
  const workCid = workId.bytes;
  // The work lists its editions: imported editions are not in its bucket.
  out.records.push({
    key: recordKey(workCid),
    name: LINK_NAME,
    kind: RECORD_KINDS.editionOf,
    cid,
  });
  // Audio editions also carry their identifiers there (records.ts).
  const audio = audioEditionJson(data);
  if (audio !== undefined)
    out.records.push({
      key: recordKey(workCid),
      name: audio,
      kind: RECORD_KINDS.audioEdition,
      cid,
    });
  const titles = [record.title];
  if (record.subtitle !== undefined) titles.push(`${record.title} ${record.subtitle}`);
  await pushNames(out, "title", titles, workCid);
  await pushNames(out, "series", record.series.slice(0, MAX_SERIES), workCid);
  return out;
}

/**
 * Concatenates two byte strings.
 *
 * @param a - First.
 * @param b - Second.
 * @returns a then b.
 */
function concat(a: Uint8Array, b: Uint8Array): Uint8Array {
  if (a.length === 0) return b;
  const out = new Uint8Array(a.length + b.length);
  out.set(a);
  out.set(b, a.length);
  return out;
}

/**
 * The state the first decoding step starts from: just past the gzip header.
 *
 * @param source - The dump.
 * @returns The state.
 * @throws InflateError when the dump does not start with a gzip header.
 */
async function firstState(source: Source): Promise<DecodeState> {
  const head = await source(0, 65_536);
  const start = gzipHeader(head);
  if (start === undefined) throw new InflateError("not a gzip file");
  return {
    checkpoint: { bit: start * 8, window: new Uint8Array(0), crc: 0, size: 0, done: false },
    carry: new Uint8Array(0),
    skipping: false,
  };
}

/**
 * One decoding step.
 *
 * @param store - The bucket.
 * @param source - The dump.
 * @param generation - The generation being built.
 * @param step - This step's number, from 0.
 * @param limits - Step sizes; DEFAULT_LIMITS unless a test needs others.
 * @param first - The step that starts this dump: it decodes from the gzip
 *   header, and later steps from the state the step before saved.
 * @param since - Reads only records changed on or after this day, and
 *   deleted and merged ones too; every record when left out.
 * @returns What the step wrote.
 * @throws InflateError when the dump is not valid gzip, and Error when a
 *   DEFLATE block does not fit in one fetch or the previous state is missing.
 */
export async function decodeStep(
  store: Store,
  source: Source,
  generation: string,
  step: number,
  limits: DecodeLimits = DEFAULT_LIMITS,
  first = 0,
  since?: string,
): Promise<DecodeResult> {
  let state: DecodeState;
  if (step === first) {
    state = await firstState(source);
  } else {
    const saved = await store.get(scratchPath(generation, "state", step - 1));
    if (saved === undefined) throw new Error(`state of step ${step - 1} is missing`);
    state = decodeState(saved);
  }
  const base = Math.floor(state.checkpoint.bit / 8);
  const input = await source(base, limits.inputFetch);
  const { output, checkpoint } = inflateRange(input, state.checkpoint, limits.maxOutput);
  if (!checkpoint.done && checkpoint.bit === state.checkpoint.bit) {
    if (input.length < limits.inputFetch) throw new InflateError("gzip stream truncated");
    throw new Error("a DEFLATE block is larger than one fetch");
  }
  if (checkpoint.done) {
    const at = checkpoint.bit / 8 - base;
    const trailer =
      input.length >= at + 8 ? input.subarray(at, at + 8) : await source(checkpoint.bit / 8, 8);
    checkGzipTrailer(trailer, checkpoint);
    // A second gzip member, or anything else after the trailer, would be
    // silently left out of the index; refuse it.
    const after =
      input.length > at + 8
        ? input.length - at - 8
        : (await source(checkpoint.bit / 8 + 8, 1)).length;
    if (after > 0) throw new InflateError("data after the gzip trailer");
  }

  const skipped: SkipCounts = {};
  const bytes = concat(state.carry, output);
  let skipping = state.skipping;
  const lastNewline = bytes.lastIndexOf(0x0a);
  // Complete lines end at the last newline, or at the end of the dump.
  const end = checkpoint.done ? bytes.length : lastNewline + 1;
  let carry = bytes.slice(end);
  let start = 0;
  if (skipping) {
    if (lastNewline >= 0) {
      // The first line is the rest of an over-long one; skip it whole.
      start = bytes.indexOf(0x0a) + 1;
      skipping = false;
    } else {
      // Still inside it (or it ends the dump): nothing to read or carry.
      start = end;
      carry = new Uint8Array(0);
      skipping = !checkpoint.done;
    }
  }
  if (carry.length > limits.maxCarry) {
    skipped.carry = (skipped.carry ?? 0) + 1;
    carry = new Uint8Array(0);
    skipping = true;
  }

  // Lines are decoded one at a time, so the step never holds the whole
  // decoded text as one string.
  const decoder = new TextDecoder();
  const rows: IndexRow[] = [];
  const entries: Record<RunSet, NameEntry[]> = { names: [], sounds: [], works: [], records: [] };
  let editions = 0;
  let people = 0;
  let works = 0;
  let removed = 0;
  while (start < end) {
    const newline = bytes.indexOf(0x0a, start);
    const stop = newline < 0 || newline >= end ? end : newline;
    if (stop > start) {
      const line = decoder.decode(bytes.subarray(start, stop));
      const read = since === undefined || changedSince(line, since);
      const found = read ? await lineRows(line, skipped) : undefined;
      if (found !== undefined && (since !== undefined || found.kind !== "removed")) {
        if (found.kind === "edition") editions++;
        else if (found.kind === "removed") removed++;
        else if (found.kind === "person") people++;
        else works++;
        for (const row of found.rows) rows.push(row);
        for (const set of RUN_SETS) for (const entry of found[set]) entries[set].push(entry);
      }
    }
    start = stop + 1;
  }
  const run = buildRun(rows);
  await store.put(scratchPath(generation, "run", step), run.bytes);
  const nameSizes: number[] = [];
  for (const set of RUN_SETS) {
    const nameRun = buildNameRun(entries[set]);
    await store.put(nameScratchPath(generation, set, "run", step), nameRun);
    nameSizes.push(nameRun.length);
  }
  await store.put(
    scratchPath(generation, "state", step),
    encodeState({ checkpoint, carry, skipping }),
  );
  return {
    done: checkpoint.done,
    editions,
    people,
    works,
    removed,
    rows: run.bytes.length / ROW_BYTES,
    nameSizes,
    offsets: run.offsets,
    skipped,
  };
}

/**
 * Key of the object that claims a generation for one import.
 *
 * @param generation - The generation.
 * @returns The key; outside `import/`, so cleanup keeps it.
 */
export function claimPath(generation: string): string {
  return `claims/${generation}.json`;
}

/**
 * The live manifest as the import reads it.
 *
 * @param store - The bucket.
 * @returns The manifest, or undefined when there is none or it is malformed.
 */
async function liveFiles(store: Store): Promise<Manifest | undefined> {
  const bytes = await store.get(MANIFEST_KEY);
  if (bytes === undefined) return undefined;
  try {
    return parseManifest(JSON.parse(new TextDecoder().decode(bytes)));
  } catch {
    return undefined;
  }
}

/**
 * Refuses a generation whose files may already be served (the live one,
 * or one with index files), then claims it for one import. The claim is
 * written only if absent, so of two imports started with the same name
 * only one gets it; the owner's own retries pass.
 *
 * @param store - The bucket.
 * @param generation - The generation to build.
 * @param owner - Who is importing: the Workflow instance id.
 * @param base - The generation an import of changes is relative to.
 * @throws Error when another import holds the claim, the generation is
 *   live or has index files, or the base is not live.
 */
export async function checkGenerationStep(
  store: Store,
  generation: string,
  owner: string,
  base?: string,
): Promise<void> {
  // Checked on every attempt, the owner's retries included: the step's
  // result is kept once it succeeds, so it never runs after this import
  // has written index files of its own.
  const live = await liveFiles(store);
  if (live?.generation === generation || live?.changes?.generation === generation)
    throw new Error(`generation ${generation} is live; pick a new name`);
  if (base !== undefined && live?.generation !== base)
    throw new Error(`the changes are relative to ${base}, which is not live`);
  if ((await store.list(`index/${generation}/`)).keys.length > 0)
    throw new Error(`generation ${generation} already has index files; pick a new name`);
  const claim = new TextEncoder().encode(JSON.stringify({ owner }));
  if (await store.putIfAbsent(claimPath(generation), claim)) return;
  const held = await store.get(claimPath(generation));
  let holder: unknown;
  try {
    holder = (JSON.parse(new TextDecoder().decode(held)) as { owner?: unknown }).owner;
  } catch {
    holder = undefined;
  }
  if (holder !== owner)
    throw new Error(`generation ${generation} is claimed by another import; pick a new name`);
}

/**
 * One merge step: merges one group of decoding runs (mergeGroups) into one.
 *
 * @param store - The bucket.
 * @param generation - The generation being built.
 * @param group - The merge step's number, which names its output.
 * @param first - The first decoding step it merges; it merges runs
 *   [first, first + runs.length).
 * @param runs - Those runs' partition offsets.
 * @returns The merged run's partition offsets.
 * @throws Error when a run's offsets are malformed or a run is missing or
 *   not the length its offsets say.
 */
export async function mergeStep(
  store: Store,
  generation: string,
  group: number,
  first: number,
  runs: readonly number[][],
): Promise<number[]> {
  const parts = await Promise.all(
    runs.map(async (offsets, i) => {
      const step = first + i;
      if (!validOffsets(offsets)) throw new Error(`offsets of step ${step} are malformed`);
      const bytes = await store.get(scratchPath(generation, "run", step));
      if (bytes === undefined || bytes.length !== (offsets[PARTITIONS] ?? 0) * ROW_BYTES)
        throw new Error(`run of step ${step} is missing or the wrong length`);
      return bytes;
    }),
  );
  // Each run is sorted, so a k-way merge holds only the inputs and the output.
  const run = runFromSorted(mergeSorted(parts));
  parts.length = 0;
  await store.put(scratchPath(generation, "merged", group), run.bytes);
  return run.offsets;
}

/**
 * One partition step: sorts the partition's rows from every merged run and
 * writes its index shards.
 *
 * @param store - The bucket.
 * @param generation - The generation being built.
 * @param partition - 0 to PARTITIONS - 1.
 * @param runs - Each merge step's partition offsets, by merge step.
 * @returns The size in bytes of each of the partition's shard files, in
 *   shard order; 0 for an empty shard, which gets no file.
 * @throws Error when a run's offsets are malformed or a run is missing.
 */
export async function partitionStep(
  store: Store,
  generation: string,
  partition: number,
  runs: readonly number[][],
): Promise<number[]> {
  const slices: { step: number; offset: number; length: number }[] = [];
  runs.forEach((offsets, step) => {
    if (!validOffsets(offsets)) throw new Error(`offsets of merged run ${step} are malformed`);
    const start = offsets[partition] ?? 0;
    const end = offsets[partition + 1] ?? 0;
    if (end > start)
      slices.push({ step, offset: start * ROW_BYTES, length: (end - start) * ROW_BYTES });
  });
  const parts: Uint8Array[] = [];
  for (let i = 0; i < slices.length; i += FETCH_CONCURRENCY) {
    const batch = slices.slice(i, i + FETCH_CONCURRENCY);
    const fetched = await Promise.all(
      batch.map(async ({ step, offset, length }) => {
        const bytes = await store.get(scratchPath(generation, "merged", step), { offset, length });
        if (bytes === undefined || bytes.length !== length)
          throw new Error(`merged run ${step} is missing or short`);
        return bytes;
      }),
    );
    parts.push(...fetched);
  }
  const merged = mergeSorted(parts);
  parts.length = 0;
  const sizes: number[] = [];
  const sorted = capNameRows(merged);
  for (const { shard, start, end } of partitionShards(sorted, partition)) {
    if (end === start) {
      sizes.push(0);
      continue;
    }
    const file = new Uint8Array(writeIndexFile(unpackRows(sorted, start, end)));
    await store.put(indexPath(generation, shard), file);
    sizes.push(file.length);
  }
  return sizes;
}

/**
 * Publishes a generation: writes the manifest naming it, and lists the
 * generation it replaces as retired. A full import replaces the base and
 * its changes; an import of changes replaces only the changes before it.
 * A retry finds its own generation live and writes the same again.
 *
 * @param store - The bucket.
 * @param generation - The generation built.
 * @param partitionSizes - Each partition step's shard sizes, by partition.
 * @param names - Each autocomplete set's files, in key order.
 * @param records - The record files, in key order.
 * @param base - The generation the changes are relative to; a full import
 *   when left out.
 * @param now - The time, in seconds since the epoch.
 * @throws RangeError when there is not one size per shard.
 * @throws Error when the base is no longer live, what is live comes from a
 *   later dump, the generation was replaced already, or another run is
 *   changing the manifest.
 */
export async function publishStep(
  store: Store,
  generation: string,
  partitionSizes: readonly number[][],
  names: Readonly<Record<NameSet, readonly NameFile[]>> = { names: [], sounds: [] },
  records: readonly NameFile[] = [],
  base?: string,
  now: number = Math.floor(Date.now() / 1000),
): Promise<void> {
  const indexSizes = partitionSizes.flat();
  if (partitionSizes.length !== PARTITIONS || indexSizes.length !== INDEX_SHARDS)
    throw new RangeError("one size per index shard is needed");
  const files: GenerationFiles = { generation, indexSizes, names, records };
  await withManifest(store, () => publishFiles(store, files, base, now));
}

/**
 * Makes a generation live. The caller holds the manifest's lease.
 *
 * @param store - The bucket.
 * @param files - The generation built.
 * @param base - The generation the changes are relative to; undefined for a
 *   full import.
 * @param now - The time, in seconds since the epoch.
 * @throws Error when the base is no longer live, what is live comes from a
 *   later dump, or the generation was replaced already.
 */
async function publishFiles(
  store: Store,
  files: GenerationFiles,
  base: string | undefined,
  now: number,
): Promise<void> {
  const { generation } = files;
  const live = await liveFiles(store);
  const newest = live?.changes?.generation ?? live?.generation;
  // Two imports can overlap, and a delayed one must not take the catalog back.
  if (newest !== undefined && (generationDay(newest) ?? "") > (generationDay(generation) ?? "~"))
    throw new Error(`${newest} is live, from a later dump than ${generation}`);
  // A step retried after another import replaced what it published.
  if (live?.retired?.some((old) => old.generation === generation))
    throw new Error(`${generation} was replaced already`);
  let next: Manifest = files;
  const replaced: string[] = [];
  if (base !== undefined) {
    if (live?.generation !== base)
      throw new Error(`the changes are relative to ${base}, which is not live any more`);
    const { changes, ...kept } = live;
    next = { ...kept, changes: files };
    if (changes !== undefined) replaced.push(changes.generation);
  } else if (live !== undefined) {
    replaced.push(live.generation);
    if (live.changes !== undefined) replaced.push(live.changes.generation);
  }
  const known = live?.retired ?? [];
  // A retry of this step finds what its first run listed.
  for (const name of earlierAttempts(generation))
    if (!known.some((old) => old.generation === name)) replaced.push(name);
  // An earlier name can be live all the same: the base an import is relative to.
  const inUse = new Set(generations(next).map((files) => files.generation));
  const retired = [
    ...known,
    ...replaced.filter((name) => !inUse.has(name)).map((name) => ({ generation: name, at: now })),
  ];
  await writeManifest(store, next, retired);
}

/**
 * Reads and rewrites the manifest with no other import doing so in between,
 * so none writes back a manifest that another has replaced.
 *
 * @param store - The bucket.
 * @param change - Reads the manifest and writes it.
 * @throws Error when another run holds the lease; the step is retried.
 */
async function withManifest(store: Store, change: () => Promise<void>): Promise<void> {
  const holder = crypto.randomUUID();
  if (!(await store.lease(MANIFEST_LEASE, holder, MANIFEST_LEASE_SECONDS)))
    throw new Error("another import is changing the manifest");
  try {
    await change();
  } finally {
    // A lease that could not be given up ends by itself.
    await store.lease(MANIFEST_LEASE, holder, 0).catch(() => false);
  }
}

/**
 * Writes the manifest. The caller holds its lease (withManifest).
 *
 * @param store - The bucket.
 * @param manifest - What it says is live; its own retired list is not used.
 * @param retired - The replaced generations whose files are left.
 * @throws RangeError when more than MAX_RETIRED generations are listed.
 * @throws Error when a live generation is listed, which readers would refuse.
 */
async function writeManifest(
  store: Store,
  manifest: Manifest,
  retired: readonly RetiredGeneration[],
): Promise<void> {
  const inUse = generations(manifest).map((files) => files.generation);
  if (retired.some((old) => inUse.includes(old.generation)))
    throw new Error("a live generation is listed as replaced");
  if (retired.length > MAX_RETIRED) throw new RangeError("too many replaced generations are left");
  const { retired: _, ...live } = manifest;
  const text = JSON.stringify({ version: 1, ...live, ...(retired.length > 0 ? { retired } : {}) });
  await store.put(MANIFEST_KEY, new TextEncoder().encode(text));
}

/**
 * The names of a generation's attempts before it, which failed: their files
 * are in no manifest, so the attempt that succeeds retires them.
 *
 * @param generation - The generation; a later attempt ends in `-try` and
 *   its number (ol-schedule.ts).
 * @returns The names; none for a first attempt.
 */
export function earlierAttempts(generation: string): string[] {
  const match = /^(.+)-try([2-9])$/.exec(generation);
  if (match === null) return [];
  const [, first = "", last] = match;
  return Array.from({ length: Number(last) - 1 }, (_, i) =>
    i === 0 ? first : `${first}-try${i + 1}`,
  );
}

/**
 * Deletes up to CLEANUP_BATCH files of the generations replaced at least
 * RETIRE_SECONDS ago, and takes them off the manifest's list once none is
 * left. Only generations the manifest lists as replaced are touched, and
 * parseManifest refuses a list that names a live one.
 *
 * @param store - The bucket.
 * @param now - The time, in seconds since the epoch.
 * @returns True when nothing is left to delete.
 * @throws Error when another run is changing the manifest.
 */
export async function retireStep(
  store: Store,
  now: number = Math.floor(Date.now() / 1000),
): Promise<boolean> {
  const live = await liveFiles(store);
  const due = (live?.retired ?? []).filter(({ at }) => at + RETIRE_SECONDS <= now);
  if (live === undefined || due.length === 0) return true;
  for (const { generation } of due)
    for (const set of ["index", "names", "records", "import"])
      if (await deleteSome(store, `${set}/${generation}/`)) return false;
  // Deleting took a while, so what is live is read again under the lease.
  await withManifest(store, async () => {
    const current = await liveFiles(store);
    if (current === undefined) return;
    const left = (current.retired ?? []).filter(
      (old) => !due.some(({ generation, at }) => old.generation === generation && old.at === at),
    );
    await writeManifest(store, current, left);
  });
  return true;
}

/**
 * Deletes CLEANUP_BATCH of an import's scratch objects, or all that are
 * left. A listing may return a short page while more objects remain, so
 * the step lists on until it has a full batch; stepsNeeded counts on it.
 *
 * @param store - The bucket.
 * @param generation - The generation built.
 * @returns True when nothing was left to delete.
 */
export async function cleanupStep(store: Store, generation: string): Promise<boolean> {
  return !(await deleteSome(store, `import/${generation}/`));
}

/**
 * Deletes CLEANUP_BATCH objects under a prefix, or all that are left.
 *
 * @param store - The bucket.
 * @param prefix - The prefix.
 * @returns True when it deleted any.
 */
async function deleteSome(store: Store, prefix: string): Promise<boolean> {
  const keys: string[] = [];
  let cursor: string | undefined;
  do {
    const page = await store.list(prefix, cursor);
    for (const key of page.keys) if (keys.length < CLEANUP_BATCH) keys.push(key);
    cursor = page.cursor;
  } while (cursor !== undefined && keys.length < CLEANUP_BATCH);
  if (keys.length > 0) await store.delete(keys);
  return keys.length > 0;
}

/** The part of a Workflow step runner the import uses. */
export interface StepRunner {
  /** Runs a named step once, returning its persisted result on replay. */
  do<T>(name: string, callback: () => Promise<T>): Promise<T>;
}

/** What a finished import reports. */
export interface ImportSummary {
  /** The generation published. */
  readonly generation: string;
  /** Decoding steps taken. */
  readonly steps: number;
  /** Editions read. */
  readonly editions: number;
  /** Authors read. */
  readonly people: number;
  /** Works read. */
  readonly works: number;
  /** Deleted and merged records read; 0 for a full import. */
  readonly removed: number;
  /** Index rows written. */
  readonly rows: number;
  /** Lines skipped, by reason. */
  readonly skipped: SkipCounts;
}

/**
 * Runs a whole import.
 *
 * @param params - What to import.
 * @param step - Runs the steps.
 * @param store - The bucket.
 * @param source - The editions dump.
 * @param limits - Decoding step sizes; DEFAULT_LIMITS unless a test needs others.
 * @param owner - Who is importing (the Workflow instance id); only that
 *   owner may build the generation.
 * @param authors - The authors dump, decoded after the editions; none when
 *   the import has no authorsUrl.
 * @param works - The works dump, decoded after the authors; none when the
 *   import has no worksUrl.
 * @param removals - The dumps of deleted and of merged records, decoded
 *   last; used by an import of changes only.
 * @returns A summary.
 * @throws Error as soon as the dumps would need more than MAX_STEPS steps.
 */
export async function runImport(
  params: ImportParams,
  step: StepRunner,
  store: Store,
  source: Source,
  limits: DecodeLimits = DEFAULT_LIMITS,
  owner = "import",
  authors?: Source,
  works?: Source,
  removals: readonly Source[] = [],
): Promise<ImportSummary> {
  const { generation, changes } = params;
  await step.do("check generation", () =>
    checkGenerationStep(store, generation, owner, changes?.base),
  );
  const runs: number[][] = [];
  const nameSizes: number[][] = [];
  let editions = 0;
  let people = 0;
  let workCount = 0;
  let removed = 0;
  let rows = 0;
  const skipped: SkipCounts = {};
  // Merge groups are counted as runs arrive, so an import too large for
  // one Workflow fails while decoding rather than after it.
  const indexGroups = new GroupCounter();
  const nameCounters = RUN_SETS.map(() => new GroupCounter(MERGE_BYTES, true));
  // Each dump's steps continue the numbering, so every run and state has
  // its own scratch object; a dump's first step starts from its header.
  const dumps: [string, Source][] = [["decode", source]];
  if (authors !== undefined) dumps.push(["decode authors", authors]);
  if (works !== undefined) dumps.push(["decode works", works]);
  for (const [n, dump] of removals.entries()) dumps.push([`decode removals ${n}`, dump]);
  for (const [label, dump] of dumps) {
    const first = runs.length;
    for (let n = first; ; n++) {
      const result = await step.do(`${label} ${n}`, () =>
        decodeStep(store, dump, generation, n, limits, first, changes?.since),
      );
      runs.push(result.offsets);
      nameSizes.push(result.nameSizes);
      indexGroups.add(result.rows * ROW_BYTES);
      nameCounters.forEach((counter, s) => counter.add(result.nameSizes[s] ?? 0));
      const needed = stepsNeeded({
        decode: runs.length,
        indexGroups: indexGroups.groups,
        nameGroups: nameCounters.map((c) => c.groups),
      });
      if (needed > MAX_STEPS)
        throw new Error(`the dumps need more than ${MAX_STEPS} Workflow steps`);
      editions += result.editions;
      people += result.people;
      workCount += result.works;
      removed += result.removed;
      rows += result.rows;
      for (const [reason, count] of Object.entries(result.skipped) as [keyof SkipCounts, number][])
        skipped[reason] = (skipped[reason] ?? 0) + count;
      if (result.done) break;
    }
  }
  const merged: number[][] = [];
  for (const [g, { first, runs: group }] of mergeGroups(runs).entries()) {
    merged.push(await step.do(`merge ${g}`, () => mergeStep(store, generation, g, first, group)));
  }
  const sizes: number[][] = [];
  for (let p = 0; p < PARTITIONS; p++) {
    sizes.push(await step.do(`partition ${p}`, () => partitionStep(store, generation, p, merged)));
  }
  const names: Partial<Record<RunSet, NameFile[]>> = {};
  // Record runs of the look-alike works steps, numbered after the decoding steps'.
  const workRuns: number[] = [];
  for (const [s, set] of RUN_SETS.entries()) {
    const sizes = nameSizes.map((n) => n[s] ?? 0);
    if (set === "records") sizes.push(...workRuns);
    const merged: number[] = [];
    for (const [g, { first, sizes: group }] of nameGroups(sizes).entries())
      merged.push(
        await step.do(`merge ${set} ${g}`, () =>
          nameMergeStep(store, generation, set, g, first, group),
        ),
      );
    const parts = await step.do(`plan ${set}`, () =>
      namePlanStep(
        store,
        generation,
        set,
        merged,
        set === "works" ? WORK_PARTITIONS : NAME_PARTITIONS,
      ),
    );
    if (set === "works") {
      for (let p = 0; p < parts; p++) {
        const first = runs.length + workRuns.length;
        workRuns.push(
          ...(await step.do(`look-alike works ${p}`, () =>
            lookalikeStep(store, generation, p, first),
          )),
        );
      }
      continue;
    }
    const files: NameFile[] = [];
    for (let p = 0; p < parts; p++)
      files.push(
        ...(await step.do(`partition ${set} ${p}`, () =>
          namePartitionStep(store, generation, set, p),
        )),
      );
    names[set] = files;
  }
  await step.do("publish", () =>
    publishStep(
      store,
      generation,
      sizes,
      { names: names.names ?? [], sounds: names.sounds ?? [] },
      names.records ?? [],
      changes?.base,
    ),
  );
  for (let n = 0; ; n++) {
    if (await step.do(`cleanup ${n}`, () => cleanupStep(store, generation))) break;
  }
  for (let n = 0; n < RETIRE_STEPS; n++) {
    if (await step.do(`retire ${n}`, () => retireStep(store))) break;
  }
  return {
    generation,
    steps: runs.length,
    editions,
    people,
    works: workCount,
    removed,
    rows,
    skipped,
  };
}
