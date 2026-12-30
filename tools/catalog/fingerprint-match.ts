// Reads of the published fingerprint set: which prints a digest prefix
// holds, and which print a clip of audio is from
// (docs/adr/global-catalog.md#matching).
//
// A clip is matched in two steps. The index proposes: some of the clip's
// hashes are looked up in every layer's postings, and each place a hash
// occurs votes for a print and for where in it the clip would start. The
// print decides: the clip is compared bit by bit with the stretch of each
// proposed print, and only a print that differs in fewer than
// SAME_RECORDING_ERROR of its bits is a match.

import {
  MAX_LAYERS,
  SILENCE_HASH,
  digestPrefix,
  digestText,
  hashRest,
  hashShard,
  postingsPath,
  printPath,
  printSize,
  printsPath,
  readPostings,
  readPrintPrefix,
  readPrintRow,
  type FingerprintManifest,
  type Layer,
  type PrintRow,
} from "./fingerprint-files.ts";
import { compareBytes } from "./identifiers.ts";
import type { ReadBudget } from "./name-files.ts";
import { COMPARE_SHIFT, SAME_RECORDING_ERROR, clipError } from "./prints.ts";
import { blockFile, eachPrefix, type BlockReader, type FooterCache } from "./storage.ts";

/**
 * Hashes of a clip looked up first. Over 993 measured books, 64 lookups
 * found 99% or more of 20-second clips re-encoded three ways.
 */
export const FIRST_LOOKUPS = 64;

/**
 * Most hashes of one clip looked up, when the first did not find it. In
 * the same measurement 96 lookups found every clip.
 */
export const MAX_CLIP_LOOKUPS = 128;

/** Most places taken for one hash from one layer. */
export const MAX_HASH_POSTINGS = 256;

/**
 * Row groups of postings one clip may read: MAX_CLIP_LOOKUPS hashes in
 * each of the most layers a manifest may name.
 */
export const MAX_MATCH_GROUPS = MAX_CLIP_LOOKUPS * MAX_LAYERS;

/** Prints one clip is compared with, after each round of lookups. */
export const MAX_CANDIDATES = 8;

/** Most subjects listed for one print in an answer. */
export const MAX_ANSWER_SUBJECTS = 64;

/** Row groups a digest prefix may read in each layer. */
export const PRINT_GROUPS_PER_PREFIX = 2;

/** One print in an answer. */
export interface PrintAnswer {
  /** The print's digest, 43 base64url characters. */
  readonly digest: string;
  /** Hashes in the print. */
  readonly hashes: number;
  /** Subjects the print is vested for, sorted, at most MAX_ANSWER_SUBJECTS. */
  readonly subjects: readonly string[];
  /** True when the print has more subjects than are listed. */
  readonly more: boolean;
}

/** What a lookup found under one digest prefix. */
export interface PrefixPrints {
  /** The prints, in digest order. */
  readonly prints: readonly PrintAnswer[];
  /** True when a read stopped at its budget with prints possibly left unread. */
  readonly truncated: boolean;
}

/** A print a clip was found in. */
export interface ClipMatch extends PrintAnswer {
  /** Where in the print the clip starts, in hashes; negative when it starts before the print. */
  readonly offset: number;
  /** Share of the bits that differ between the clip and that stretch, 0 to SAME_RECORDING_ERROR. */
  readonly error: number;
}

/** What matching a clip found. */
export interface ClipMatches {
  /** The matches, closest first. */
  readonly matches: readonly ClipMatch[];
  /** True when the lookups stopped at their budget, so a match may have been missed. */
  readonly truncated: boolean;
}

/**
 * One layer's rows for a digest prefix.
 *
 * @param layer - The layer.
 * @param prefix - 0 to PREFIX_COUNT - 1.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @param budget - Row groups the read may spend.
 * @returns The rows, in digest order.
 */
async function layerPrints(
  layer: Layer,
  prefix: number,
  readBlock: BlockReader,
  footers: FooterCache,
  budget: ReadBudget,
): Promise<PrintRow[]> {
  const path = printsPath(layer.name);
  const file = blockFile(path, layer.printsSize, readBlock);
  return readPrintPrefix(file, await footers.get(path, file), prefix, budget);
}

/**
 * Joins the rows layers hold for prints into one answer a print: a print
 * that vested for another subject later has a row in a later layer.
 *
 * @param rows - Rows from every layer.
 * @returns One answer per digest, in digest order.
 */
function joined(rows: readonly PrintRow[]): PrintAnswer[] {
  const byDigest = new Map<string, { row: PrintRow; subjects: Set<string> }>();
  for (const row of rows) {
    const text = digestText(row.digest);
    let entry = byDigest.get(text);
    if (entry === undefined) byDigest.set(text, (entry = { row, subjects: new Set() }));
    for (const subject of row.subjects) entry.subjects.add(subject);
  }
  return [...byDigest.entries()]
    .sort(([, a], [, b]) => compareBytes(a.row.digest, b.row.digest))
    .map(([digest, { row, subjects }]) => ({
      digest,
      hashes: row.hashes,
      subjects: [...subjects].sort().slice(0, MAX_ANSWER_SUBJECTS),
      more: subjects.size > MAX_ANSWER_SUBJECTS,
    }));
}

/**
 * Answers a batch of 20-bit digest prefixes: every published print whose
 * digest starts with each. Each prefix reads at most
 * PRINT_GROUPS_PER_PREFIX row groups of each layer.
 *
 * @param prefixes - Validated prefixes, the first 20 bits of digests.
 * @param manifest - The fingerprint manifest.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @returns The prints under each prefix, and whether each read was cut short.
 */
export async function lookupPrints(
  prefixes: readonly number[],
  manifest: FingerprintManifest,
  readBlock: BlockReader,
  footers: FooterCache,
): Promise<Map<number, PrefixPrints>> {
  return eachPrefix(prefixes, async (prefix) => {
    const layers = await Promise.all(
      manifest.layers.map(async (layer) => {
        const budget: ReadBudget = { groups: PRINT_GROUPS_PER_PREFIX };
        const rows = await layerPrints(layer, prefix, readBlock, footers, budget);
        return { rows, stopped: budget.stopped === true };
      }),
    );
    return {
      prints: joined(layers.flatMap((layer) => layer.rows)),
      truncated: layers.some((layer) => layer.stopped),
    };
  });
}

/**
 * The positions of a clip whose hashes are looked up, in the order they
 * are: first FIRST_LOOKUPS spread evenly over the clip, then the rest.
 * Silence and a hash already chosen are left out.
 *
 * @param clip - The clip's hashes.
 * @returns Positions in the clip, at most MAX_CLIP_LOOKUPS.
 */
export function lookupOrder(clip: Uint32Array): number[] {
  const usable: number[] = [];
  const seen = new Set<number>();
  for (const [i, hash] of clip.entries()) {
    if (hash === SILENCE_HASH || seen.has(hash)) continue;
    seen.add(hash);
    usable.push(i);
  }
  if (usable.length <= FIRST_LOOKUPS) return usable;
  const first = new Set<number>();
  for (let n = 0; n < FIRST_LOOKUPS; n++)
    first.add(usable[Math.floor((n * usable.length) / FIRST_LOOKUPS)] ?? 0);
  return [...first, ...usable.filter((i) => !first.has(i))].slice(0, MAX_CLIP_LOOKUPS);
}

/** Where a clip may start in a print, and how many hashes say so. */
interface Candidate {
  /** Index of the print's layer in the manifest. */
  readonly layer: number;
  /** The print's row number in the layer. */
  readonly print: number;
  /** Where the clip would start, in hashes of the print. */
  readonly offset: number;
  /** Hashes that agree on that start, within COMPARE_SHIFT. */
  readonly votes: number;
}

/**
 * The best-supported start of a clip in each print that got a vote.
 *
 * @param votes - Each print's proposed starts, by `<layer>:<print>`.
 * @returns One candidate per print, most votes first.
 */
function candidates(votes: ReadonlyMap<string, number[]>): Candidate[] {
  const out: Candidate[] = [];
  for (const [key, offsets] of votes) {
    const [layer, print] = key.split(":").map(Number);
    if (layer === undefined || print === undefined) continue;
    offsets.sort((a, b) => a - b);
    // The widest agreement: most starts within twice the shift of each other.
    let best = { from: 0, count: 0 };
    let from = 0;
    for (let to = 0; to < offsets.length; to++) {
      while ((offsets[to] ?? 0) - (offsets[from] ?? 0) > 2 * COMPARE_SHIFT) from++;
      if (to - from + 1 > best.count) best = { from, count: to - from + 1 };
    }
    const offset = offsets[best.from + Math.floor(best.count / 2)] ?? 0;
    out.push({ layer, print, offset, votes: best.count });
  }
  return out.sort((a, b) => b.votes - a.votes || a.layer - b.layer || a.print - b.print);
}

/**
 * Finds the prints a clip of audio is from.
 *
 * @param clip - The clip's hashes (prints.ts parseClip).
 * @param manifest - The fingerprint manifest.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @returns The prints the clip matches, closest first, with their
 *   subjects from every layer.
 */
export async function matchClip(
  clip: Uint32Array,
  manifest: FingerprintManifest,
  readBlock: BlockReader,
  footers: FooterCache,
): Promise<ClipMatches> {
  const budget: ReadBudget = { groups: MAX_MATCH_GROUPS };
  const votes = new Map<string, number[]>();
  // Where each print was already compared: a print is compared again when
  // more votes move its best-supported start.
  const tried = new Map<string, number[]>();
  const matches = new Map<string, { row: PrintRow; offset: number; error: number }>();
  const order = lookupOrder(clip);

  // Every position of the clip that holds a hash votes with it.
  const places = new Map<number, number[]>();
  for (const [i, hash] of clip.entries()) {
    const list = places.get(hash);
    if (list === undefined) places.set(hash, [i]);
    else list.push(i);
  }

  /**
   * Looks the hashes at some positions up in every layer and adds their
   * votes. Lookups are grouped by postings file, so each file's footer is
   * read once and files are read side by side.
   *
   * @param positions - Positions in the clip.
   */
  const look = async (positions: readonly number[]): Promise<void> => {
    const files = new Map<
      string,
      { layer: number; bits: number; size: number; hashes: number[] }
    >();
    for (const at of positions) {
      const hash = clip[at] ?? 0;
      for (const [l, layer] of manifest.layers.entries()) {
        const shard = hashShard(hash, layer.bits);
        const size = layer.shards[shard] ?? 0;
        if (size === 0) continue;
        const path = postingsPath(layer.name, shard);
        const entry = files.get(path);
        if (entry === undefined)
          files.set(path, { layer: l, bits: layer.bits, size, hashes: [hash] });
        else entry.hashes.push(hash);
      }
    }
    await Promise.all(
      [...files].map(async ([path, { layer, bits, size, hashes }]) => {
        const file = blockFile(path, size, readBlock);
        const metadata = await footers.get(path, file);
        for (const hash of hashes) {
          const found = await readPostings(
            file,
            metadata,
            hashRest(hash, bits),
            budget,
            MAX_HASH_POSTINGS,
          );
          for (const posting of found) {
            const key = `${layer}:${posting.print}`;
            let list = votes.get(key);
            if (list === undefined) votes.set(key, (list = []));
            for (const place of places.get(hash) ?? []) list.push(posting.position - place);
          }
        }
      }),
    );
  };

  /**
   * Compares the clip with the best-supported prints not yet compared.
   */
  const verify = async (): Promise<void> => {
    let compared = 0;
    for (const candidate of candidates(votes)) {
      if (compared >= MAX_CANDIDATES) break;
      const key = `${candidate.layer}:${candidate.print}`;
      const starts = tried.get(key) ?? [];
      if (starts.some((start) => Math.abs(start - candidate.offset) <= COMPARE_SHIFT)) continue;
      tried.set(key, [...starts, candidate.offset]);
      compared++;
      const layer = manifest.layers[candidate.layer];
      if (layer === undefined) continue;
      const path = printsPath(layer.name);
      const file = blockFile(path, layer.printsSize, readBlock);
      const row = await readPrintRow(file, await footers.get(path, file), candidate.print);
      if (row === undefined) continue;
      // The stretch the clip would cover, and the shift either side of it.
      const from = Math.max(0, candidate.offset - COMPARE_SHIFT);
      const to = Math.min(row.hashes, candidate.offset + clip.length + COMPARE_SHIFT);
      if (to <= from) continue;
      const text = digestText(row.digest);
      const bytes = await blockFile(printPath(text), printSize(row.hashes), readBlock).slice(
        1 + 4 * from,
        1 + 4 * to,
      );
      const view = new DataView(bytes);
      const stretch = new Uint32Array(Math.floor(bytes.byteLength / 4));
      for (let i = 0; i < stretch.length; i++) stretch[i] = view.getUint32(4 * i);
      const { error, start } = clipError(clip, stretch, candidate.offset - from);
      if (error >= SAME_RECORDING_ERROR) continue;
      const held = matches.get(text);
      if (held === undefined || error < held.error)
        matches.set(text, { row, offset: from + start, error });
    }
  };

  await look(order.slice(0, FIRST_LOOKUPS));
  await verify();
  if (matches.size === 0 && order.length > FIRST_LOOKUPS) {
    await look(order.slice(FIRST_LOOKUPS));
    await verify();
  }

  // A matched print's subjects may be spread over layers: read them all.
  const out: ClipMatch[] = [];
  for (const [text, { row, offset, error }] of matches) {
    const rows: PrintRow[] = [];
    for (const layer of manifest.layers) {
      const found = await layerPrints(layer, digestPrefix(row.digest), readBlock, footers, {
        groups: PRINT_GROUPS_PER_PREFIX,
      });
      rows.push(...found.filter((other) => compareBytes(other.digest, row.digest) === 0));
    }
    const [answer] = joined(rows.length === 0 ? [row] : rows);
    if (answer !== undefined) out.push({ ...answer, digest: text, offset, error });
  }
  out.sort((a, b) => a.error - b.error || (a.digest < b.digest ? -1 : 1));
  return { matches: out, truncated: budget.stopped === true };
}
