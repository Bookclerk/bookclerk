// Resumable gzip decoding: seeded fuzzing against node:zlib.
//
// The Open Library dump is bytes the catalog did not produce, so the
// decoder is an untrusted-input boundary (fuzzing ADR decision 6). Runs in
// Node so node:zlib can serve as the independent oracle: valid streams,
// compressed at random levels and strategies and decoded in random-sized
// ranges with checkpoints in between, must match zlib byte for byte and
// pass the gzip trailer check; corrupted streams must either raise
// InflateError or decode to exactly what zlib decodes.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";
import { constants, gzipSync, inflateRawSync } from "node:zlib";
import { describe, it } from "vitest";

import {
  checkGzipTrailer,
  crc32,
  gzipHeader,
  InflateError,
  inflateRange,
  startCheckpoint,
} from "./inflate.ts";
import { choose, rng } from "./test-support/fuzz.ts";

/** Seed streams: plain files compressed by the test. */
const SEED_DIR = fileURLToPath(new URL("corpus/inflate/", import.meta.url));
const SEEDS = readdirSync(SEED_DIR).map((name) => ({
  name,
  bytes: readFileSync(`${SEED_DIR}${name}`),
}));

/**
 * Decodes a whole gzip file in ranges whose size the PRNG picks.
 *
 * @param gz - The file.
 * @param rand - PRNG for range and output sizes.
 * @returns The decoded bytes.
 * @throws InflateError on invalid data, or Error when it stops making progress.
 */
function decodeInRanges(gz: Uint8Array, rand: () => number): Uint8Array {
  const start = gzipHeader(gz);
  if (start === undefined) throw new InflateError("header truncated");
  let checkpoint = startCheckpoint(start * 8);
  const parts: Uint8Array[] = [];
  let width = 1 + Math.floor(rand() * 4096);
  for (let guard = 0; !checkpoint.done; guard++) {
    if (guard > 100_000) throw new Error("no progress");
    const from = Math.floor(checkpoint.bit / 8);
    const step = inflateRange(
      gz.subarray(from, from + width),
      checkpoint,
      1 + Math.floor(rand() * 65536),
    );
    if (step.checkpoint.bit === checkpoint.bit) {
      if (from + width >= gz.length) throw new InflateError("truncated stream");
      width *= 2;
    }
    parts.push(step.output);
    checkpoint = step.checkpoint;
  }
  const at = Math.floor(checkpoint.bit / 8);
  checkGzipTrailer(gz.subarray(at, at + 8), checkpoint);
  return Buffer.concat(parts);
}

/**
 * Random input: a seed slice, random bytes, or runs that compress well.
 *
 * @param rand - PRNG.
 * @returns Bytes.
 */
function randomInput(rand: () => number): Buffer {
  const kind = rand();
  const len = Math.floor(rand() * 100_000);
  if (kind < 0.4) {
    const seed = choose(rand, SEEDS).bytes;
    const from = Math.floor(rand() * seed.length);
    return seed.subarray(from, from + len);
  }
  if (kind < 0.6) return Buffer.from(Array.from({ length: len }, () => Math.floor(rand() * 256)));
  const alphabet = 1 + Math.floor(rand() * 8);
  return Buffer.from(Array.from({ length: len }, () => 97 + Math.floor(rand() * alphabet)));
}

describe("inflate fuzz", () => {
  it("decodes the seeds in one range", () => {
    for (const { name, bytes } of SEEDS) {
      const gz = gzipSync(bytes);
      const step = inflateRange(
        gz.subarray(gzipHeader(gz)),
        startCheckpoint(gzipHeader(gz)! * 8),
        Infinity,
      );
      assert.ok(step.checkpoint.done, name);
      assert.deepEqual(Buffer.from(step.output), bytes, name);
    }
  });

  it("checks the gzip header CRC", () => {
    const gz = Buffer.from(gzipSync(Buffer.from("header crc")));
    // Rebuild the header with FHCRC set and its CRC-16 appended.
    const header = Buffer.from(gz.subarray(0, 10));
    header[3] = (header[3] ?? 0) | 2;
    const crc = crc32(0, header) & 0xffff;
    const good = Buffer.concat([header, Buffer.from([crc & 0xff, crc >> 8]), gz.subarray(10)]);
    assert.equal(gzipHeader(good), 12);
    assert.deepEqual(Buffer.from(decodeInRanges(good, rng(1))), Buffer.from("header crc"));
    const bad = Buffer.from(good);
    bad[10] = (bad[10] ?? 0) ^ 1;
    assert.throws(() => gzipHeader(bad), InflateError);
    assert.equal(gzipHeader(good.subarray(0, 11)), undefined);
  });

  it("waits for the whole gzip extra field", () => {
    // FEXTRA declaring 100 bytes, with only 2 of them present.
    const truncated = Buffer.from([0x1f, 0x8b, 8, 4, 0, 0, 0, 0, 0, 3, 100, 0, 1, 2]);
    assert.equal(gzipHeader(truncated), undefined);
    const whole = Buffer.concat([truncated, Buffer.alloc(98)]);
    assert.equal(gzipHeader(whole), 112);
  });

  it("matches zlib on valid streams decoded in ranges", () => {
    const strategies = [
      constants.Z_DEFAULT_STRATEGY,
      constants.Z_FILTERED,
      constants.Z_HUFFMAN_ONLY,
      constants.Z_RLE,
      constants.Z_FIXED,
    ];
    for (let s = 1; s <= 300; s++) {
      const rand = rng(s);
      const input = randomInput(rand);
      const gz = gzipSync(input, {
        level: Math.floor(rand() * 10),
        strategy: choose(rand, strategies),
      });
      assert.deepEqual(Buffer.from(decodeInRanges(gz, rand)), input, `seed ${s}`);
    }
  });

  it("agrees with zlib on corrupted streams", () => {
    for (let s = 1; s <= 4000; s++) {
      const rand = rng(10_000 + s);
      const gz = Buffer.from(gzipSync(randomInput(rand), { level: Math.floor(rand() * 10) }));
      const start = gzipHeader(gz) ?? 10;
      for (let k = 1 + Math.floor(rand() * 4); k > 0; k--) {
        const at = start + Math.floor(rand() * (gz.length - start - 8));
        gz[at] = (gz[at] ?? 0) ^ (1 << Math.floor(rand() * 8));
      }
      let expected: Buffer | undefined;
      try {
        expected = inflateRawSync(gz.subarray(start, gz.length - 8));
      } catch {
        expected = undefined;
      }
      // Decode the DEFLATE data alone, as zlib did, in ranges.
      let got: Buffer | undefined;
      try {
        let checkpoint = startCheckpoint(start * 8);
        const parts: Uint8Array[] = [];
        let width = 64;
        for (let guard = 0; !checkpoint.done && guard < 100_000; guard++) {
          const from = Math.floor(checkpoint.bit / 8);
          const step = inflateRange(
            gz.subarray(from, Math.min(from + width, gz.length - 8)),
            checkpoint,
            65536,
          );
          if (step.checkpoint.bit === checkpoint.bit) {
            if (from + width >= gz.length - 8) break;
            width *= 2;
          }
          parts.push(step.output);
          checkpoint = step.checkpoint;
        }
        got = checkpoint.done ? Buffer.concat(parts) : undefined;
      } catch (error) {
        assert.ok(
          error instanceof InflateError,
          `seed ${s}: only InflateError escapes, got ${String(error)}`,
        );
        got = undefined;
      }
      if (got !== undefined && expected !== undefined)
        assert.deepEqual(got, expected, `seed ${s}: same output as zlib`);
      assert.equal(
        got === undefined,
        expected === undefined,
        `seed ${s}: accepts exactly what zlib accepts`,
      );
    }
  });
});
