// Replay and mutation fuzzing of the sealed-archive tar reader.
//
// The MCP tools list and read the members of sealed CI archives
// (tar-reader.ts), whose contents come from contributor input and CI
// tools, so the reader is an untrusted-input boundary. Python's tarfile
// (scripts/tests/tar_listing_oracle.py) is the independent oracle: every
// seed archive and every mutation of one is listed by both, and whenever the
// TypeScript reader accepts an archive, Python must accept it too and list
// the same members. The TypeScript reader may refuse more than Python
// (base-256 numbers, sparse members, truncated archives): refusing is the
// safe answer. Each archive is also fed in odd chunk sizes, which must not
// change the answer, and window reads of a known member must return exactly
// its bytes at every offset and chunk size.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";
import { describe, it } from "vitest";
import { TarError, TarScanner, readTar, type TarMember } from "./tar-reader.ts";

/** Type flags with no data after the header (every other member type has data). */
const NO_DATA_TYPES = ["1", "2", "3", "4", "5", "6"];
import { rng } from "./test-support/fuzz.ts";

const CORPUS = new URL("corpus/sealed_tar/", import.meta.url);
const ORACLE = fileURLToPath(new URL("../../scripts/tests/tar_listing_oracle.py", import.meta.url));

/** One oracle answer. */
type OracleAnswer = { members?: Omit<TarMember, "index">[]; error?: string };

/** The seed archives as `[name, bytes]`, sorted by name. */
function seeds(): [string, Uint8Array][] {
  return readdirSync(CORPUS)
    .sort()
    .map((name): [string, Uint8Array] => [
      name,
      new Uint8Array(readFileSync(new URL(name, CORPUS))),
    ]);
}

/**
 * Lists every archive with Python's tarfile in one process.
 *
 * @param archives - Archives.
 * @returns One answer per archive, in order.
 */
function oracle(archives: Uint8Array[]): OracleAnswer[] {
  const input = archives.map((a) => Buffer.from(a).toString("base64")).join("\n") + "\n";
  const run = spawnSync("python3", ["-I", ORACLE], { input, encoding: "utf8", maxBuffer: 1 << 28 });
  assert.equal(run.status, 0, `oracle failed: ${run.stderr}`);
  const lines = run.stdout.split("\n").filter((l) => l !== "");
  assert.equal(lines.length, archives.length, "one answer per archive");
  return lines.map((l): OracleAnswer => JSON.parse(l));
}

/**
 * Our listing, or the refusal.
 *
 * @param bytes - Archive.
 * @param chunk - Feed size.
 * @returns Members without their index, or "refused".
 */
function ours(bytes: Uint8Array, chunk: number): Omit<TarMember, "index">[] | "refused" {
  try {
    return readTar(bytes, null, chunk).members.map(({ name, type, size, linkname, offset }) => ({
      name,
      type,
      size,
      linkname,
      offset,
    }));
  } catch (error) {
    if (error instanceof TarError) return "refused";
    throw error;
  }
}

/**
 * Checks every archive against the oracle.
 *
 * @param cases - `[label, archive]` pairs.
 */
function agree(cases: [string, Uint8Array][]): void {
  const answers = oracle(cases.map(([, a]) => a));
  cases.forEach(([label, archive], i) => {
    const mine = ours(archive, 65536);
    for (const chunk of [1, 7, 512, 513]) {
      assert.deepEqual(
        ours(archive, chunk),
        mine,
        `${label}: chunk size ${chunk} changed the answer`,
      );
    }
    if (mine === "refused") return;
    const answer = answers[i];
    assert.ok(answer?.members, `${label}: accepted here but Python refused it (${answer?.error})`);
    assert.deepEqual(mine, answer.members, label);
  });
}

/**
 * Writes a valid checksum into a header block, so mutations reach the
 * fields behind it.
 *
 * @param bytes - Archive, changed in place.
 * @param at - Header offset.
 */
function fixChecksum(bytes: Uint8Array, at: number): void {
  if (at + 512 > bytes.length) return;
  bytes.fill(0x20, at + 148, at + 156);
  let sum = 0;
  for (let i = 0; i < 512; i++) sum += bytes[at + i] ?? 0;
  const text = sum.toString(8).padStart(6, "0") + "\0 ";
  for (let i = 0; i < 8; i++) bytes[at + 148 + i] = text.charCodeAt(i);
}

/** Byte strings spliced into header fields. */
const FRAGMENTS = [
  "0000644 ",
  "00000000017",
  "77777777777",
  "\u0080\u0000\u0000\u0001",
  "ÿÿ",
  "ustar\u000000",
  "ustar  \u0000",
  "L",
  "K",
  "x",
  "g",
  "S",
  "5",
  "2",
  "1",
  "\u0000",
  "../",
  "/",
  "30 path=a/b/c/../../etc/pass\n",
  "13 size=999\n",
  "20 GNU.sparse.map=1\n",
  "5 x=\n",
  "Ã(",
];

/**
 * One mutation of an archive: byte flips, field splices, block copies and
 * truncation, with checksums often rewritten.
 *
 * @param rand - PRNG.
 * @param input - Seed archive.
 * @returns A new archive.
 */
function mutateTar(rand: () => number, input: Uint8Array): Uint8Array {
  const pick = (n: number): number => Math.floor(rand() * n);
  let bytes = input.slice(0, Math.max(512, input.length - pick(4) * 512));
  const headers = Math.max(1, Math.floor(bytes.length / 512));
  for (let k = 1 + pick(4); k > 0; k--) {
    const at = pick(Math.min(headers, 6)) * 512;
    const op = rand();
    if (op < 0.4) {
      bytes[at + pick(512)] = pick(256);
    } else if (op < 0.8) {
      const fragment = FRAGMENTS[pick(FRAGMENTS.length)] ?? "";
      const field = [0, 100, 124, 136, 156, 157, 257, 345, 512][pick(9)] ?? 0;
      for (let i = 0; i < fragment.length && at + field + i < bytes.length; i++) {
        bytes[at + field + i] = fragment.charCodeAt(i) & 0xff;
      }
    } else if (op < 0.9) {
      const copy = new Uint8Array(bytes.length + 512);
      copy.set(bytes.subarray(0, at + 512));
      copy.set(bytes.subarray(at), at + 512);
      bytes = copy;
    } else {
      bytes = bytes.slice(0, Math.max(0, bytes.length - 1 - pick(700)));
    }
    if (rand() < 0.8) fixChecksum(bytes, at);
  }
  return bytes;
}

describe("tar reader", () => {
  it("lists every seed archive as Python's tarfile does", () => {
    const cases = seeds();
    for (const [name, bytes] of cases) {
      assert.notEqual(ours(bytes, 65536), "refused", `${name} is a valid seed`);
    }
    agree(cases);
  });

  it("reads windows of members byte for byte", () => {
    const [, archive] = seeds().find(([name]) => name === "ustar_basic.tar") ?? [];
    assert.ok(archive);
    const all = readTar(archive).members;
    const input = all.find((m) => m.name === "crashes/input.bin");
    assert.ok(input);
    const expected = new Uint8Array(768).map((_, i) => i % 256);
    for (const [offset, length] of [
      [0, 768],
      [0, 10],
      [500, 100],
      [760, 100],
      [900, 10],
    ] as const) {
      for (const chunk of [1, 100, 65536]) {
        const { data } = readTar(archive, { index: input.index, offset, length }, chunk);
        assert.deepEqual(
          data,
          expected.slice(offset, offset + length),
          `${offset}+${length}/${chunk}`,
        );
      }
    }
    assert.equal(readTar(archive, { index: 99, offset: 0, length: 10 }).data, null);
    // The data offset points at the member's bytes in the tar stream.
    assert.deepEqual(archive.slice(input.offset, input.offset + input.size), expected);
  });

  it("hands every member's data to the sink without padding", () => {
    for (const [name, archive] of seeds()) {
      let listed;
      try {
        listed = readTar(archive).members;
      } catch (error) {
        if (error instanceof TarError) continue;
        throw error;
      }
      for (const chunk of [1, 509, 65536]) {
        const got = new Map<number, number[]>();
        const scanner = new TarScanner(null, (index, bytes) => {
          got.set(index, [...(got.get(index) ?? []), ...bytes]);
        });
        for (let at = 0; at < archive.length && !scanner.done; at += chunk)
          scanner.push(archive.subarray(at, at + chunk));
        scanner.finish();
        for (const m of listed) {
          const want = !NO_DATA_TYPES.includes(m.type)
            ? [...archive.slice(m.offset, m.offset + m.size)]
            : undefined;
          if (want === undefined || want.length === 0) assert.equal(got.get(m.index), undefined);
          else assert.deepEqual(got.get(m.index), want, `${name} #${m.index}/${chunk}`);
        }
      }
    }
  });

  it("refuses empty, truncated and extension-only archives", () => {
    assert.throws(() => readTar(new Uint8Array(0)), TarError);
    const [, archive] = seeds().find(([name]) => name === "ustar_basic.tar") ?? [];
    assert.ok(archive);
    assert.throws(() => readTar(archive.slice(0, 1000)), TarError);
    assert.throws(() => readTar(archive.slice(0, 1536 + 100)), TarError);
  });

  it("agrees with Python on mutated archives", () => {
    const base = seeds();
    const rand = rng(0x7a12);
    const cases: [string, Uint8Array][] = [];
    for (let i = 0; i < 3000; i++) {
      const [name, bytes] = base[i % base.length] ?? ["", new Uint8Array(0)];
      cases.push([`${name} mutation ${i}`, mutateTar(rand, bytes)]);
    }
    // Enough mutations must get past the checks to exercise the oracle.
    const accepted = cases.filter(([, a]) => ours(a, 65536) !== "refused").length;
    assert.ok(accepted > cases.length / 5, `only ${accepted} mutations were accepted`);
    agree(cases);
  });
});
