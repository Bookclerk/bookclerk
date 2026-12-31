// Published fingerprint files: seed corpus replay and seeded mutation
// fuzzing of the readers.
//
// A layer's prints file and its postings files are Parquet files the fold
// or the merge wrote, read back from the bucket by every lookup and match
// and, whole, by the merge (fuzzing ADR decision 6: a store download). The seeds are two small files from the
// Worker's own writers. Read whole, they must give exactly the rows they
// were written from, which the test computes again by formula. With bytes
// changed, cut or added, a reader may refuse the file by throwing, but
// whatever it returns must still be rows a caller can use: digests of 32
// bytes under the prefix asked for, counts and positions in range, lists of
// subject strings, only postings of the hash asked for, never more than the
// limit and never more row groups than the budget. The merge's whole-file
// readers return only what a merge can write again: prints with rising
// digests and 1 to 256 subjects, and postings whose hashes do not fall and
// stay in the shard, of prints the layer has.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  digestPrefix,
  readPostings,
  readPostingsFile,
  readPrintPrefix,
  readPrintRow,
  readPrintsFile,
  type Posting,
  type PrintRow,
} from "./fingerprint-files.ts";
import { readIndexFooter } from "./parquet-index.ts";
import { blockFile } from "./storage.ts";
import { choose, rng, seed } from "./test-support/fuzz.ts";

/** Rows in the seed prints file. */
const PRINTS = 40;

/** Rows in the seed postings file. */
const POSTINGS = 200;

/** The most hashes a print may have, stated here apart from the reader. */
const MOST_HASHES = 3_000_000;

/**
 * Row `i` of the seed prints file, by the formula it was written from.
 *
 * @param i - The row number.
 * @returns The row.
 */
function seedPrint(i: number): PrintRow {
  return {
    digest: Uint8Array.from({ length: 32 }, (_, j) => (j === 0 ? i * 6 : (i * 31 + j * 7) & 255)),
    hashes: 100 + i,
    subjects:
      i % 5 === 0
        ? [`isbn:${9780000000000 + i}#1/2`, `asin:B${i}#1/1`]
        : [`isbn:${9780000000000 + i}#1/1`],
  };
}

/**
 * A file over bytes held in memory, read as the Worker reads the bucket.
 *
 * @param bytes - The file.
 * @returns The file, read by blocks.
 */
function fileOf(bytes: Uint8Array): ReturnType<typeof blockFile> {
  return blockFile("f", bytes.length, (_path, index, size, count) => {
    const from = index * 65536;
    return Promise.resolve(bytes.subarray(from, Math.min(size, from + count * 65536)));
  });
}

/**
 * The bytes of a hex seed.
 *
 * @param name - The seed's file name.
 * @returns Its bytes.
 */
function bytesOf(name: string): Uint8Array {
  return Uint8Array.from(Buffer.from(seed("fingerprint_files", name).trim(), "hex"));
}

/**
 * One to four edits of a file: bytes written over, a run cut out, a run of
 * random bytes put in, or the end cut off.
 *
 * @param rand - PRNG.
 * @param bytes - The file.
 * @returns The changed file.
 */
function damage(rand: () => number, bytes: Uint8Array): Uint8Array {
  const pick = (n: number): number => Math.floor(rand() * n);
  let out = [...bytes];
  for (let k = 1 + pick(4); k > 0; k--) {
    const at = pick(out.length + 1);
    const op = rand();
    if (op < 0.6) out[at % out.length] = pick(256);
    else if (op < 0.75) out.splice(at, 1 + pick(8));
    else if (op < 0.9) out.splice(at, 0, ...Array.from({ length: 1 + pick(8) }, () => pick(256)));
    else out = out.slice(0, at);
    if (out.length === 0) out = [0];
  }
  return Uint8Array.from(out);
}

/**
 * Whether a value is a whole number in a range.
 *
 * @param v - The value.
 * @param low - The least allowed.
 * @param high - The greatest allowed.
 * @returns True for a whole number from low to high.
 */
function whole(v: unknown, low: number, high: number): boolean {
  return typeof v === "number" && v % 1 === 0 && v >= low && v <= high;
}

/**
 * Checks a print a reader returned is one a caller can use.
 *
 * @param row - The print.
 * @param label - Name for failures.
 */
function usablePrint(row: PrintRow, label: string): void {
  assert.ok(row.digest instanceof Uint8Array && row.digest.length === 32, `${label}: digest`);
  assert.ok(whole(row.hashes, 1, MOST_HASHES), `${label}: hashes`);
  assert.ok(Array.isArray(row.subjects), `${label}: subjects`);
  for (const subject of row.subjects) assert.equal(typeof subject, "string", `${label}: subject`);
}

/**
 * Reads a possibly damaged prints file every way the Worker does.
 *
 * @param bytes - The file.
 * @param rand - PRNG that picks what to ask for.
 * @param label - Name for failures.
 * @returns True when the file was read without being refused.
 */
async function readPrints(bytes: Uint8Array, rand: () => number, label: string): Promise<boolean> {
  try {
    const file = fileOf(bytes);
    const metadata = await readIndexFooter(file);
    const prefix = digestPrefix(seedPrint(Math.floor(rand() * PRINTS)).digest);
    const budget = { groups: 3 };
    const found = await readPrintPrefix(file, metadata, prefix, budget);
    assert.ok(budget.groups >= 0, `${label}: budget`);
    for (const row of found) {
      usablePrint(row, label);
      assert.equal(digestPrefix(row.digest), prefix, `${label}: prefix`);
    }
    const row = await readPrintRow(file, metadata, Math.floor(rand() * (PRINTS + 2)));
    if (row !== undefined) usablePrint(row, label);
    return true;
  } catch (error) {
    if (error instanceof assert.AssertionError) throw error;
    return false;
  }
}

/**
 * Reads a possibly damaged postings file as the Worker does.
 *
 * @param bytes - The file.
 * @param rand - PRNG that picks what to ask for.
 * @param label - Name for failures.
 * @returns True when the file was read without being refused.
 */
async function readShard(bytes: Uint8Array, rand: () => number, label: string): Promise<boolean> {
  try {
    const file = fileOf(bytes);
    const metadata = await readIndexFooter(file);
    const budget = { groups: 3 };
    const limit = 1 + Math.floor(rand() * 4);
    const found: Posting[] = await readPostings(
      file,
      metadata,
      Math.floor(rand() * 70),
      budget,
      limit,
    );
    assert.ok(budget.groups >= 0, `${label}: budget`);
    assert.ok(found.length <= limit, `${label}: limit`);
    for (const posting of found) {
      assert.ok(whole(posting.print, 0, 2 ** 31 - 1), `${label}: print`);
      assert.ok(whole(posting.position, 0, MOST_HASHES), `${label}: position`);
    }
    return true;
  } catch (error) {
    if (error instanceof assert.AssertionError) throw error;
    return false;
  }
}

/**
 * Reads a possibly damaged prints file whole, as the merge does.
 *
 * @param bytes - The file.
 * @param _rand - Unused: the whole file is read.
 * @param label - Name for failures.
 * @returns True when the file was read without being refused.
 */
async function readWholePrints(
  bytes: Uint8Array,
  _rand: () => number,
  label: string,
): Promise<boolean> {
  let rows: PrintRow[];
  try {
    rows = await readPrintsFile(bytes.slice());
  } catch {
    return false;
  }
  let previous: Uint8Array | undefined;
  for (const row of rows) {
    usablePrint(row, label);
    assert.ok(row.subjects.length >= 1 && row.subjects.length <= 256, `${label}: subject count`);
    if (previous !== undefined)
      assert.ok(Buffer.compare(previous, row.digest) < 0, `${label}: digests rise`);
    previous = row.digest;
  }
  return true;
}

/**
 * Reads a possibly damaged postings file whole, as the merge does.
 *
 * @param bytes - The file.
 * @param rand - PRNG that picks the layer the file is read as part of.
 * @param label - Name for failures.
 * @returns True when the file was read without being refused.
 */
async function readWholeShard(
  bytes: Uint8Array,
  rand: () => number,
  label: string,
): Promise<boolean> {
  const bits = 1 + Math.floor(rand() * 12);
  const prints = 1 + Math.floor(rand() * 9);
  let columns: Awaited<ReturnType<typeof readPostingsFile>>;
  try {
    columns = await readPostingsFile(bytes.slice(), bits, prints);
  } catch {
    return false;
  }
  const rows = columns.rest.length;
  assert.ok(columns.print.length === rows && columns.position.length === rows, `${label}: columns`);
  for (let i = 0; i < rows; i++) {
    const rest = columns.rest[i] as number;
    assert.ok(whole(rest, 0, 2 ** (32 - bits) - 1), `${label}: hash in the shard`);
    if (i > 0) assert.ok(rest >= (columns.rest[i - 1] as number), `${label}: hashes do not fall`);
    assert.ok(whole(columns.print[i], 0, prints - 1), `${label}: print`);
    assert.ok(whole(columns.position[i], 0, MOST_HASHES - 1), `${label}: position`);
  }
  return true;
}

describe("published fingerprint files fuzz", () => {
  it("replays the seed corpus", async () => {
    const prints = fileOf(bytesOf("prints.hex"));
    const footer = await readIndexFooter(prints);
    for (let i = 0; i < PRINTS; i++) {
      const want = seedPrint(i);
      assert.deepEqual(await readPrintRow(prints, footer, i), want, `row ${i}`);
      assert.deepEqual(
        await readPrintPrefix(prints, footer, digestPrefix(want.digest), { groups: 9 }),
        [want],
        `prefix of row ${i}`,
      );
    }
    assert.equal(await readPrintRow(prints, footer, PRINTS), undefined);
    assert.deepEqual(
      await readPrintsFile(bytesOf("prints.hex").slice()),
      Array.from({ length: PRINTS }, (_, i) => seedPrint(i)),
    );

    const postings = fileOf(bytesOf("postings.hex"));
    const metadata = await readIndexFooter(postings);
    for (let rest = 0; rest < 70; rest++) {
      const want: Posting[] = [];
      for (let i = 0; i < POSTINGS; i++)
        if (Math.floor(i / 3) === rest) want.push({ print: i % 7, position: i * 2 });
      assert.deepEqual(
        await readPostings(postings, metadata, rest, { groups: 9 }, 9),
        want,
        `hash ${rest}`,
      );
    }
  });

  it("reads the seed postings whole, and refuses them as another layer's", async () => {
    const bytes = bytesOf("postings.hex");
    const columns = await readPostingsFile(bytes.slice(), 12, 7);
    assert.deepEqual(
      [[...columns.rest], [...columns.print], [...columns.position]],
      [
        Array.from({ length: POSTINGS }, (_, i) => Math.floor(i / 3)),
        Array.from({ length: POSTINGS }, (_, i) => i % 7),
        Array.from({ length: POSTINGS }, (_, i) => i * 2),
      ],
    );
    // Fewer prints than the file names.
    await assert.rejects(readPostingsFile(bytes.slice(), 12, 6), /out of range/);
    // A prints file is not a postings file, nor the other way round.
    await assert.rejects(readPostingsFile(bytesOf("prints.hex").slice(), 12, 7));
    await assert.rejects(readPrintsFile(bytes.slice()));
  });

  it("survives seeded mutations", async () => {
    const seeds = [
      ["prints.hex", bytesOf("prints.hex"), readPrints],
      ["postings.hex", bytesOf("postings.hex"), readShard],
      ["prints.hex whole", bytesOf("prints.hex"), readWholePrints],
      ["postings.hex whole", bytesOf("postings.hex"), readWholeShard],
    ] as const;
    let read = 0;
    let refused = 0;
    for (let s = 1; s <= 1500; s++) {
      const rand = rng(s);
      const [name, bytes, reader] = choose(rand, seeds);
      if (await reader(damage(rand, bytes), rand, `${name} seed ${s}`)) read++;
      else refused++;
    }
    // Both happen, so neither half of the check is idle.
    assert.ok(read > 0 && refused > 0, `${read} read, ${refused} refused`);
  });
});
