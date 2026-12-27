// Snappy decoding: seed corpus replay and seeded mutation fuzzing.
//
// Pages of the Parquet files the Worker reads back from the bucket are
// Snappy blocks (fuzzing ADR decision 6: a store download). The seeds are
// plain files the test compresses with the Parquet writer's compressor.
// snappyDecode must give the plain bytes back; a damaged stream it may
// refuse with SnappyError, and one it accepts must decode to exactly what
// the Parquet library's own decoder gives. That decoder is the oracle only
// for streams snappyDecode accepts: on others it may run for seconds, which
// is why the Worker does not use it.

import assert from "node:assert/strict";
import { snappyUncompress } from "hyparquet";
import { snappyCompress } from "hyparquet-writer/src/snappy.js";
import { describe, it } from "vitest";

import { SnappyError, snappyDecode } from "./snappy.ts";
import { choose, rng, seeds } from "./test-support/fuzz.ts";

/** The seeds, plain and compressed. */
const SEEDS = seeds("snappy").map(([name, text]) => {
  const plain = new TextEncoder().encode(text);
  return { name, plain, packed: snappyCompress(plain) };
});

/**
 * One to four edits of a stream: bytes written over, a run cut out, a run
 * of random bytes put in, or the end cut off.
 *
 * @param rand - PRNG.
 * @param bytes - The stream.
 * @returns The changed stream.
 */
function damage(rand: () => number, bytes: Uint8Array): Uint8Array {
  const pick = (n: number): number => Math.floor(rand() * n);
  let out = [...bytes];
  for (let k = 1 + pick(4); k > 0; k--) {
    const at = pick(out.length + 1);
    const op = rand();
    if (op < 0.6 && out.length > 0) out[at % out.length] = pick(256);
    else if (op < 0.75) out.splice(at, 1 + pick(8));
    else if (op < 0.9) out.splice(at, 0, ...Array.from({ length: 1 + pick(8) }, () => pick(256)));
    else out = out.slice(0, at);
  }
  return Uint8Array.from(out);
}

describe("snappyDecode fuzz", () => {
  it("replays the seed corpus", () => {
    assert.ok(SEEDS.length >= 5);
    for (const { name, plain, packed } of SEEDS) {
      assert.deepEqual(snappyDecode(packed, plain.length), plain, name);
      // The length the caller expects is part of the check.
      assert.throws(() => snappyDecode(packed, plain.length + 1), SnappyError, name);
    }
  });

  it("decodes each kind of element, and refuses each way to be wrong", () => {
    const decode = (bytes: number[], length: number): number[] => [
      ...snappyDecode(Uint8Array.from(bytes), length),
    ];
    // A literal, then copies with 1, 2 and 4 byte offsets; the first overlaps itself.
    assert.deepEqual(decode([5, 0 << 2, 7, 1, 1], 5), [7, 7, 7, 7, 7]);
    assert.deepEqual(decode([6, 1 << 2, 1, 2, (3 << 2) | 2, 2, 0], 6), [1, 2, 1, 2, 1, 2]);
    assert.deepEqual(decode([6, 1 << 2, 1, 2, (3 << 2) | 3, 2, 0, 0, 0], 6), [1, 2, 1, 2, 1, 2]);
    // A literal whose length takes a byte of its own.
    const long = Array.from({ length: 61 }, (_, i) => i);
    assert.deepEqual(decode([61, 60 << 2, 60, ...long], 61), long);
    // A length of two preamble bytes.
    const wide = Array.from({ length: 200 }, (_, i) => i);
    assert.deepEqual(decode([0xc8, 0x01, 60 << 2, 199, ...wide], 200), wide);
    const bad: [number[], number][] = [
      [[], 0],
      [[0x80], 0],
      [[0x80, 0x80, 0x80, 0x80, 0x80, 0x01], 0],
      [[2, 0 << 2, 7], 2],
      [[1, 1 << 2, 7, 7], 1],
      [[1, 1 << 2, 7], 1],
      [[1, 60 << 2], 1],
      [[1, 63 << 2, 0xff, 0xff, 0xff, 0xff, 7], 1],
      [[5, 0 << 2, 7, 1], 5],
      [[5, 0 << 2, 7, 1, 0], 5],
      [[5, 0 << 2, 7, 1, 2], 5],
      [[2, 0 << 2, 7, 1, 1], 2],
      [[5, 0 << 2, 7, 2, 1], 5],
      [[5, 0 << 2, 7, 3, 1, 0, 0], 5],
    ];
    for (const [bytes, length] of bad)
      assert.throws(() => decode(bytes, length), SnappyError, JSON.stringify(bytes));
  });

  it("survives seeded mutations", () => {
    let accepted = 0;
    let refused = 0;
    for (let s = 1; s <= 8000; s++) {
      const rand = rng(s);
      const { name, plain, packed } = choose(rand, SEEDS);
      const stream = damage(rand, packed);
      // Mostly the true length, sometimes another.
      const length = rand() < 0.9 ? plain.length : Math.floor(rand() * 300);
      let got: Uint8Array;
      try {
        got = snappyDecode(stream, length);
      } catch (error) {
        assert.ok(error instanceof SnappyError, `${name} seed ${s}: ${String(error)}`);
        refused++;
        continue;
      }
      accepted++;
      assert.equal(got.length, length, `${name} seed ${s}: length`);
      const want = new Uint8Array(length);
      snappyUncompress(stream, want);
      assert.ok(Buffer.compare(got, want) === 0, `${name} seed ${s}: content`);
    }
    // Both happen, so neither half of the check is idle.
    assert.ok(accepted > 100 && refused > 100, `${accepted} accepted, ${refused} refused`);
  });
});
