// The import's autocomplete phases
// (docs/adr/global-catalog.md#name-index).
//
// Each decoding step writes one name run per set beside its index run.
// After the index phases:
//
// 1. Merge: each step merges up to MERGE_GROUP name runs of one set, and at
//    most MERGE_BYTES of them, and writes the merged run with its sparse
//    index.
// 2. Plan: one step per set reads every merged run's sparse index, picks
//    split keys for NAME_PARTITIONS parts, and writes the byte range of
//    each part in each merged run as a plan object.
// 3. Partition: each step streams its part of every merged run through a
//    merge and writes the part's name files under `names/<generation>/` as
//    they fill, holding at most PART_BYTES of slices at once.
//
// Steps are plain functions over a Store, like ol-import.ts's.

import { MERGE_BYTES, MERGE_GROUP, type Store } from "./ol-import.ts";
import { capLinks, LINK_NAME, MAX_LOOKALIKES, RECORD_KINDS, recordKey } from "./records.ts";
import { NAME_LAYOUT, RECORD_LAYOUT, streamNameFiles, type NameFile } from "./name-files.ts";
import {
  buildNameRun,
  decodeSparse,
  encodeSparse,
  mergeNameRuns,
  mergeNameStreams,
  sparseIndex,
  sparseRange,
  splitKeys,
  type NameEntry,
  type RunSet,
  type RunPieces,
} from "./name-runs.ts";

/** Parts each set is split into by its plan. */
export const NAME_PARTITIONS = 128;

/** Parts the works set is split into: it is small, and writes no files. */
export const WORK_PARTITIONS = 16;

/**
 * Most links one record run of the look-alike step holds: its links,
 * their encoding and the sort stay a few tens of MB, whatever the part
 * holds. A part with more writes several runs.
 */
export const LOOKALIKE_RUN_LINKS = 20_000;

/** Name slices a partition step fetches at once. */
const FETCH_CONCURRENCY = 16;

/**
 * Key of a scratch object of the name phases.
 *
 * @param generation - The generation being built.
 * @param set - The set.
 * @param kind - `run` of a decoding step, `merged` run or its `sparse`
 *   index of a merge step, or the set's `plan`.
 * @param step - The step's number; 0 for the plan.
 * @returns The object key, under `import/<generation>/`.
 */
export function nameScratchPath(
  generation: string,
  set: RunSet,
  kind: "run" | "merged" | "sparse" | "plan",
  step: number,
): string {
  return `import/${generation}/${set}-${kind}/${step.toString().padStart(5, "0")}.bin`;
}

/**
 * Key of a name file: `names/<generation>/<set>/` for an autocomplete set,
 * `records/<generation>/` for the records.
 *
 * @param generation - The generation.
 * @param set - The set.
 * @param part - The plan's part.
 * @param file - The file's number within the part.
 * @returns The key.
 */
export function nameFilePath(generation: string, set: RunSet, part: number, file: number): string {
  const name = `${part.toString().padStart(3, "0")}-${file.toString().padStart(3, "0")}.parquet`;
  return set === "records" ? `records/${generation}/${name}` : `names/${generation}/${set}/${name}`;
}

/** A merge step's share of the name runs. */
export interface NameGroup {
  /** The first decoding step it merges. */
  readonly first: number;
  /** Sizes in bytes of its runs, one per decoding step from `first`. */
  readonly sizes: readonly number[];
}

/**
 * Splits the decoding steps' name runs of one set into merge groups, in
 * order: a group closes once it holds MERGE_GROUP runs or the next run
 * would take it past `budget` bytes. Empty runs (a dump with no people
 * writes no person names) neither open a group nor count toward
 * MERGE_GROUP; one inside a group's span stays in it, read as empty.
 *
 * @param sizes - Each decoding step's run size, by step.
 * @param budget - Most bytes in one group; MERGE_BYTES unless a test needs less.
 * @returns The groups; none when every run is empty.
 */
export function nameGroups(sizes: readonly number[], budget: number = MERGE_BYTES): NameGroup[] {
  const groups: NameGroup[] = [];
  let first = 0;
  let current: number[] = [];
  let count = 0;
  let bytes = 0;
  sizes.forEach((size, step) => {
    if (size === 0) {
      if (current.length > 0) current.push(0);
      return;
    }
    if (count > 0 && (count >= MERGE_GROUP || bytes + size > budget)) {
      groups.push({ first, sizes: current });
      current = [];
      count = 0;
      bytes = 0;
    }
    if (current.length === 0) first = step;
    current.push(size);
    count++;
    bytes += size;
  });
  if (current.length > 0) groups.push({ first, sizes: current });
  return groups;
}

/**
 * One name merge step.
 *
 * @param store - The bucket.
 * @param generation - The generation being built.
 * @param set - The set.
 * @param group - This step's group number.
 * @param first - The group's first decoding step.
 * @param sizes - Its runs' sizes.
 * @returns The merged run's size in bytes.
 * @throws Error when a run is missing or the wrong length.
 */
export async function nameMergeStep(
  store: Store,
  generation: string,
  set: RunSet,
  group: number,
  first: number,
  sizes: readonly number[],
): Promise<number> {
  const parts = await Promise.all(
    sizes.map(async (size, i) => {
      const step = first + i;
      if (size === 0) return new Uint8Array(0);
      const bytes = await store.get(nameScratchPath(generation, set, "run", step));
      if (bytes === undefined || bytes.length !== size)
        throw new Error(`${set} run of step ${step} is missing or the wrong length`);
      return bytes;
    }),
  );
  const merged = mergeNameRuns(parts);
  parts.length = 0;
  await store.put(nameScratchPath(generation, set, "merged", group), merged);
  await store.put(
    nameScratchPath(generation, set, "sparse", group),
    encodeSparse(sparseIndex(merged)),
  );
  return merged.length;
}

/** A set's plan: split keys and each part's byte range in each merged run. */
export interface NamePlan {
  /** Split keys as hex; part p holds keys in [split p - 1, split p). */
  readonly splits: string[];
  /** ranges[part][run] = [start, end) bytes of that merged run. */
  readonly ranges: [number, number][][];
}

/**
 * Bytes as lowercase hex.
 *
 * @param bytes - The bytes.
 * @returns The hex.
 */
function toHex(bytes: Uint8Array): string {
  let out = "";
  for (const b of bytes) out += b.toString(16).padStart(2, "0");
  return out;
}

/**
 * Hex back to bytes.
 *
 * @param hex - Lowercase hex of even length.
 * @returns The bytes.
 * @throws Error when the text is not such hex.
 */
function fromHex(hex: string): Uint8Array {
  if (!/^(?:[0-9a-f]{2})*$/.test(hex)) throw new Error("malformed name plan");
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(2 * i, 2 * i + 2), 16);
  return out;
}

/**
 * The plan step of one set: reads every merged run's sparse index, picks
 * the split keys and writes the plan.
 *
 * @param store - The bucket.
 * @param generation - The generation being built.
 * @param set - The set.
 * @param sizes - Each merged run's size in bytes.
 * @param parts - Parts to split into; NAME_PARTITIONS unless a test needs fewer.
 * @returns The number of parts planned (fewer when there are few names).
 * @throws Error when a sparse index is missing.
 */
export async function namePlanStep(
  store: Store,
  generation: string,
  set: RunSet,
  sizes: readonly number[],
  parts: number = NAME_PARTITIONS,
): Promise<number> {
  const indexes = await Promise.all(
    sizes.map(async (_, group) => {
      const bytes = await store.get(nameScratchPath(generation, set, "sparse", group));
      if (bytes === undefined) throw new Error(`${set} sparse index ${group} is missing`);
      return decodeSparse(bytes);
    }),
  );
  const splits = splitKeys(indexes, parts);
  const bounds = [undefined, ...splits, undefined];
  const ranges: [number, number][][] = [];
  for (let p = 0; p + 1 < bounds.length; p++)
    ranges.push(
      indexes.map((points, run) => sparseRange(points, sizes[run] ?? 0, bounds[p], bounds[p + 1])),
    );
  const plan: NamePlan = { splits: splits.map(toHex), ranges };
  await store.put(
    nameScratchPath(generation, set, "plan", 0),
    new TextEncoder().encode(JSON.stringify(plan)),
  );
  return ranges.length;
}

/**
 * Reads and checks a set's plan.
 *
 * @param store - The bucket.
 * @param generation - The generation being built.
 * @param set - The set.
 * @returns The split keys and ranges.
 * @throws Error when the plan is missing or malformed.
 */
async function readPlan(
  store: Store,
  generation: string,
  set: RunSet,
): Promise<{ splits: Uint8Array[]; ranges: [number, number][][] }> {
  const bytes = await store.get(nameScratchPath(generation, set, "plan", 0));
  if (bytes === undefined) throw new Error(`${set} plan is missing`);
  let plan: unknown;
  try {
    plan = JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    throw new Error("malformed name plan");
  }
  const { splits, ranges } = (plan ?? {}) as Partial<NamePlan>;
  const whole = (n: unknown): n is number => Number.isSafeInteger(n) && (n as number) >= 0;
  if (
    !Array.isArray(splits) ||
    !splits.every((k) => typeof k === "string") ||
    !Array.isArray(ranges) ||
    !ranges.every(
      (part) =>
        Array.isArray(part) &&
        part.every(
          (r) => Array.isArray(r) && r.length === 2 && whole(r[0]) && whole(r[1]) && r[0] <= r[1],
        ),
    )
  )
    throw new Error("malformed name plan");
  return { splits: splits.map(fromHex), ranges };
}

/**
 * Most bytes of slices a partition step holds at once. A part normally
 * fits, and each slice is read whole; a larger part (a key shared by very
 * many entries cannot be split between parts) is read in pieces of
 * PART_BYTES divided among its slices, however many there are.
 */
export const PART_BYTES = 32 * 1024 * 1024;

/**
 * One name partition step: streams its part of every merged run through a
 * merge and writes the part's name files as they fill, so it holds about
 * PART_BYTES of slices and one file's entries however large the part is.
 *
 * @param store - The bucket.
 * @param generation - The generation being built.
 * @param set - The set.
 * @param part - The plan's part.
 * @param fileRows - Rows per name file; the default unless a test needs fewer.
 * @param partBytes - Bytes of slices held at once; PART_BYTES unless a test needs less.
 * @returns The part's files, in order.
 * @throws Error when the plan or a slice is missing.
 */
export async function namePartitionStep(
  store: Store,
  generation: string,
  set: RunSet,
  part: number,
  fileRows?: number,
  partBytes: number = PART_BYTES,
): Promise<NameFile[]> {
  const files: NameFile[] = [];
  const merged = await partEntries(store, generation, set, part, partBytes);
  for await (const { first: key, bytes } of streamNameFiles(
    set === "records" ? capLinks(merged) : merged,
    fileRows,
    undefined,
    set === "records" ? RECORD_LAYOUT : NAME_LAYOUT,
  )) {
    const path = nameFilePath(generation, set, part, files.length);
    await store.put(path, bytes);
    files.push({ path, first: key, size: bytes.length });
  }
  return files;
}

/**
 * One look-alike works step: reads its part of the works set, where each
 * work is keyed by its authors and normalized title, and writes one
 * record run of `maybeSame` links for the groups of two to MAX_LOOKALIKES
 * works that share a key, each work linked to every other. Nothing is
 * merged: a title is never proof of identity, so the links only flag the
 * works for a strong identifier or a node's contribution to confirm. A
 * larger group is left alone: so many works under one title and author
 * are more likely different books ("Poems") than copies of one.
 *
 * @param store - The bucket.
 * @param generation - The generation being built.
 * @param part - The works plan's part.
 * @param step - The number of its first record run, after every decoding
 *   step's and every earlier look-alike run's.
 * @param partBytes - Bytes of slices held at once; PART_BYTES unless a test needs less.
 * @param runLinks - Most links in one run; LOOKALIKE_RUN_LINKS unless a test needs fewer.
 * @returns The size in bytes of each record run it wrote, numbered from
 *   `step`; empty when it found no look-alikes.
 * @throws Error when the plan or a slice is missing.
 */
export async function lookalikeStep(
  store: Store,
  generation: string,
  part: number,
  step: number,
  partBytes: number = PART_BYTES,
  runLinks: number = LOOKALIKE_RUN_LINKS,
): Promise<number[]> {
  const sizes: number[] = [];
  let links: NameEntry[] = [];
  const write = async (): Promise<void> => {
    if (links.length === 0) return;
    const run = buildNameRun(links);
    links = [];
    await store.put(nameScratchPath(generation, "records", "run", step + sizes.length), run);
    sizes.push(run.length);
  };
  const flush = async (works: Uint8Array[]): Promise<void> => {
    if (works.length < 2 || works.length > MAX_LOOKALIKES) return;
    for (const work of works)
      for (const other of works)
        if (other !== work)
          links.push({
            key: recordKey(work),
            name: LINK_NAME,
            kind: RECORD_KINDS.maybeSame,
            cid: other,
          });
    if (links.length >= runLinks) await write();
  };
  let key: string | undefined;
  let works: Uint8Array[] = [];
  for await (const entry of await partEntries(store, generation, "works", part, partBytes)) {
    if (entry.key !== key) {
      await flush(works);
      key = entry.key;
      works = [];
    }
    // Entries sort by id within a key; a repeated id is one work. Past
    // MAX_LOOKALIKES the group is left alone, so no more need be held.
    const last = works[works.length - 1];
    if (
      works.length <= MAX_LOOKALIKES &&
      (last === undefined || recordKey(last) !== recordKey(entry.cid))
    )
      works.push(entry.cid);
  }
  await flush(works);
  await write();
  return sizes;
}

/**
 * The entries of one part of a set, merged from every merged run's slice
 * for it, read in pieces so a step holds about `partBytes` of slices.
 *
 * @param store - The bucket.
 * @param generation - The generation being built.
 * @param set - The set.
 * @param part - The plan's part.
 * @param partBytes - Bytes of slices held at once.
 * @returns The entries in order.
 * @throws Error when the plan or a slice is missing.
 */
async function partEntries(
  store: Store,
  generation: string,
  set: RunSet,
  part: number,
  partBytes: number,
): Promise<AsyncGenerator<NameEntry>> {
  const { splits, ranges } = await readPlan(store, generation, set);
  const low = part === 0 ? undefined : splits[part - 1];
  const high = splits[part];
  const slices = (ranges[part] ?? [])
    .map(([start, end], run) => ({ run, start, end }))
    .filter(({ start, end }) => end > start);
  const total = slices.reduce((n, { start, end }) => n + end - start, 0);
  const piece =
    total <= partBytes
      ? Number.MAX_SAFE_INTEGER
      : // No per-slice floor: pieces shrink as slices grow, so the pieces held
        // stay within partBytes (plus at most one cut entry per slice).
        Math.max(1, Math.floor(partBytes / slices.length));
  const sources = slices.map(({ run, start, end }): RunPieces => {
    let at = start;
    return async () => {
      if (at >= end) return undefined;
      const length = Math.min(piece, end - at);
      const bytes = await store.get(nameScratchPath(generation, set, "merged", run), {
        offset: at,
        length,
      });
      if (bytes === undefined || bytes.length !== length)
        throw new Error(`${set} merged run ${run} is missing or short`);
      at += length;
      return bytes;
    };
  });
  // Read every slice's first piece FETCH_CONCURRENCY at a time, so the
  // merge does not open them one request after another.
  const first: (Uint8Array | undefined)[] = [];
  for (let i = 0; i < sources.length; i += FETCH_CONCURRENCY)
    first.push(...(await Promise.all(sources.slice(i, i + FETCH_CONCURRENCY).map((s) => s()))));
  const runs = sources.map((source, i): RunPieces => {
    let pending = first[i];
    return async () => {
      if (pending === undefined) return source();
      const bytes = pending;
      pending = undefined;
      return bytes;
    };
  });
  return mergeNameStreams(runs, low, high);
}
