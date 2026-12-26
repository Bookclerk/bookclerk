// Clip bodies: seed corpus replay and seeded mutation fuzzing, and the
// comparison of a clip with a stretch of a print.
//
// A clip to match is untrusted input (fuzzing ADR decision 6). parseClip
// must accept exactly the bodies an independent reading accepts (one
// algorithm byte, then 60 to 1,000 whole big-endian hashes) and give
// exactly the hashes that reading gives. The comparison is checked against
// a bit-by-bit count over the same shifts.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { clipError, COMPARE_SHIFT, MAX_CLIP_HASHES, MIN_CLIP_HASHES, parseClip } from "./prints.ts";
import { choose, rng, seeds } from "./test-support/fuzz.ts";

/**
 * An independent reading of a clip body.
 *
 * @param body - The body.
 * @returns The hashes, or undefined when the body is not a clip.
 */
function oracle(body: Buffer): number[] | undefined {
  if (body.length < 1 || body[0] !== 1 || (body.length - 1) % 4 !== 0) return undefined;
  const count = (body.length - 1) / 4;
  if (count < 60 || count > 1000) return undefined;
  const hashes: number[] = [];
  for (let at = 1; at < body.length; at += 4) hashes.push(body.readUInt32BE(at));
  return hashes;
}

/**
 * Checks one body against the oracle.
 *
 * @param body - The body.
 * @param label - Name for failure messages.
 * @returns Whether it parsed.
 */
function check(body: Buffer, label: string): boolean {
  const parsed = parseClip(body);
  const expected = oracle(body);
  if (expected === undefined) {
    assert.equal(parsed.ok, false, `${label}: refused`);
    return false;
  }
  assert.ok(parsed.ok, `${label}: accepted`);
  assert.deepEqual([...parsed.hashes], expected, `${label}: hashes`);
  return true;
}

/**
 * Differing bits between a clip and a stretch with the clip at one start,
 * counted bit by bit.
 *
 * @param clip - The clip.
 * @param stretch - The stretch.
 * @param start - Hash i of the clip sits beside hash start + i of the stretch.
 * @returns The share of differing bits, or undefined when fewer than
 *   MIN_CLIP_HASHES hashes overlap.
 */
function slowError(clip: Uint32Array, stretch: Uint32Array, start: number): number | undefined {
  let hashes = 0;
  let differing = 0;
  for (let i = 0; i < clip.length; i++) {
    const other = start + i < 0 ? undefined : stretch[start + i];
    if (other === undefined) continue;
    hashes++;
    for (let bit = 0n; bit < 32n; bit++)
      if (((BigInt(clip[i] ?? 0) >> bit) & 1n) !== ((BigInt(other) >> bit) & 1n)) differing++;
  }
  return hashes < MIN_CLIP_HASHES ? undefined : differing / (32 * hashes);
}

describe("clip body fuzz", () => {
  it("replays the seed corpus", () => {
    const accepted = seeds("clips")
      .filter(([name, hex]) => check(Buffer.from(hex.trim(), "hex"), name))
      .map(([name]) => name);
    assert.deepEqual(accepted, ["sixty.hex", "twenty_seconds.hex"]);
  });

  it("accepts the longest clip and nothing longer", () => {
    const body = Buffer.alloc(1 + 4 * (MAX_CLIP_HASHES + 1), 1);
    assert.equal(check(body.subarray(0, 1 + 4 * MAX_CLIP_HASHES), "longest"), true);
    assert.equal(check(body, "one more"), false);
    assert.equal(check(Buffer.alloc(1 + 4 * 5_000_000, 1), "past a print's cap"), false);
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("clips");
    let accepted = 0;
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, hex] = choose(rand, corpus);
      const bytes = [...Buffer.from(hex.trim(), "hex")];
      for (let k = 1 + Math.floor(rand() * 4); k > 0; k--) {
        const at = Math.floor(rand() * (bytes.length + 1));
        const op = rand();
        if (op < 0.35) bytes.splice(at, 0, Math.floor(rand() * 256));
        else if (op < 0.5) bytes.splice(at, 0, ...Array.from({ length: 4 }, () => 7));
        else if (op < 0.7) bytes.splice(at, 4 * (1 + Math.floor(rand() * 3)));
        else if (at < bytes.length) bytes[at] = Math.floor(rand() * 256);
      }
      // A view into a larger buffer, as a request body may be.
      const padded = Buffer.concat([Buffer.from([9, 9, 9]), Buffer.from(bytes)]);
      if (check(padded.subarray(3), `${name} seed ${s}`)) accepted++;
    }
    assert.ok(accepted > 500 && accepted < 4500, `${accepted} accepted`);
  });
});

describe("clip comparison", () => {
  it("matches a bit-by-bit count at the best shift, wherever the clip lies", () => {
    for (let s = 1; s <= 300; s++) {
      const rand = rng(s);
      const stretch = Uint32Array.from({ length: 150 + Math.floor(rand() * 100) }, () =>
        Math.floor(rand() * 2 ** 32),
      );
      // The clip is a noisy copy of part of the stretch, sometimes hanging
      // over either end, and the index places it a few hashes off.
      const length = 60 + Math.floor(rand() * 80);
      const true_ = Math.floor(rand() * (stretch.length + 60)) - 30;
      const clip = Uint32Array.from({ length }, (_, i) => {
        const hash = stretch[true_ + i] ?? Math.floor(rand() * 2 ** 32);
        return rand() < 0.5 ? (hash ^ (1 << Math.floor(rand() * 32))) >>> 0 : hash;
      });
      const at = true_ + Math.floor(rand() * 13) - 6;
      let expected = { error: 1, start: at };
      for (let k = -COMPARE_SHIFT; k <= COMPARE_SHIFT; k++) {
        const error = slowError(clip, stretch, at + k);
        if (error !== undefined && error < expected.error) expected = { error, start: at + k };
      }
      assert.deepEqual(clipError(clip, stretch, at), expected, `seed ${s}`);
      if (Math.abs(at - true_) <= COMPARE_SHIFT && slowError(clip, stretch, true_) !== undefined)
        assert.equal(expected.start, true_, `seed ${s}: found where it lies`);
    }
  });
});
