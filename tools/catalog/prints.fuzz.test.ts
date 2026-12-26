// Print bodies: seed corpus replay and seeded mutation fuzzing, and the
// comparison of two prints.
//
// An uploaded print is untrusted input (fuzzing ADR decision 6).
// parsePrint must accept exactly the bodies an independent reading accepts
// (one algorithm byte, then whole big-endian hashes), give exactly the
// hashes that reading gives, and printBytes must spell them back to the
// same bytes. The comparison is checked against a bit-by-bit count.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  COMPARE_SHIFT,
  comparableLengths,
  MAX_PRINT_BODY,
  MAX_PRINT_HASHES,
  parsePrint,
  printBytes,
  printError,
  sameRecording,
} from "./prints.ts";
import { choose, rng, seeds } from "./test-support/fuzz.ts";

/**
 * An independent reading of a print body.
 *
 * @param body - The body.
 * @returns The hashes, or undefined when the body is not a print.
 */
function oracle(body: Buffer): number[] | undefined {
  if (body.length < 5 || body[0] !== 1 || (body.length - 1) % 4 !== 0) return undefined;
  if ((body.length - 1) / 4 > MAX_PRINT_HASHES) return undefined;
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
  const parsed = parsePrint(body);
  const expected = oracle(body);
  if (expected === undefined) {
    assert.equal(parsed.ok, false, `${label}: refused`);
    return false;
  }
  assert.ok(parsed.ok, `${label}: accepted`);
  assert.deepEqual([...parsed.hashes], expected, `${label}: hashes`);
  assert.deepEqual(Buffer.from(printBytes(parsed.hashes)), body, `${label}: round trip`);
  return true;
}

/**
 * Differing bits between two prints at one shift, counted bit by bit.
 *
 * @param a - One print.
 * @param b - The other.
 * @param shift - Hash i of a sits beside hash i + shift of b.
 * @returns The share of differing bits, or undefined without an overlap.
 */
function slowError(a: Uint32Array, b: Uint32Array, shift: number): number | undefined {
  let bits = 0;
  let differing = 0;
  for (let i = 0; i < a.length; i++) {
    const other = b[i + shift];
    if (other === undefined) continue;
    for (let bit = 0n; bit < 32n; bit++) {
      bits++;
      if (((BigInt(a[i] ?? 0) >> bit) & 1n) !== ((BigInt(other) >> bit) & 1n)) differing++;
    }
  }
  return bits === 0 ? undefined : differing / bits;
}

/**
 * A random print.
 *
 * @param rand - PRNG.
 * @param length - Hashes.
 * @returns The hashes.
 */
function randomPrint(rand: () => number, length: number): Uint32Array {
  return Uint32Array.from({ length }, () => Math.floor(rand() * 2 ** 32));
}

describe("print body fuzz", () => {
  it("replays the seed corpus", () => {
    const accepted = seeds("prints")
      .filter(([name, hex]) => check(Buffer.from(hex.trim(), "hex"), name))
      .map(([name]) => name);
    assert.deepEqual(accepted, ["four_hundred.hex", "one_hash.hex"]);
  });

  it("names why a body is refused", () => {
    const reason = (...bytes: number[]): string => {
      const parsed = parsePrint(Uint8Array.from(bytes));
      return parsed.ok ? "ok" : parsed.reason;
    };
    assert.equal(reason(), "empty");
    assert.equal(reason(2, 0, 0, 0, 0), "algorithm");
    assert.equal(reason(1), "length");
    assert.equal(reason(1, 0, 0, 0), "length");
    assert.equal(reason(1, 0, 0, 0, 0), "ok");
    const long = new Uint8Array(MAX_PRINT_BODY + 4);
    long[0] = 1;
    assert.deepEqual(parsePrint(long), { ok: false, reason: "too_long" });
    assert.equal(parsePrint(long.subarray(0, MAX_PRINT_BODY)).ok, true);
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("prints");
    let accepted = 0;
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, hex] = choose(rand, corpus);
      const bytes = [...Buffer.from(hex.trim(), "hex")];
      for (let k = 1 + Math.floor(rand() * 4); k > 0; k--) {
        const at = Math.floor(rand() * (bytes.length + 1));
        const op = rand();
        if (op < 0.4) bytes.splice(at, 0, Math.floor(rand() * 256));
        else if (op < 0.7) bytes.splice(at, 1 + Math.floor(rand() * 5));
        else if (at < bytes.length) bytes[at] = Math.floor(rand() * 256);
      }
      // A view into a larger buffer, as a request body may be.
      const padded = Buffer.concat([Buffer.from([9, 9, 9]), Buffer.from(bytes)]);
      if (check(padded.subarray(3), `${name} seed ${s}`)) accepted++;
    }
    assert.ok(accepted > 500 && accepted < 4500, `${accepted} accepted`);
  });
});

describe("print comparison", () => {
  it("matches a bit-by-bit count at the best shift", () => {
    for (let s = 1; s <= 200; s++) {
      const rand = rng(s);
      const a = randomPrint(rand, 20 + Math.floor(rand() * 60));
      // b is a with some bits flipped, shifted, and a little longer or shorter.
      const shift = Math.floor(rand() * 5) - 2;
      const noisy = a.map((hash) => (rand() < 0.5 ? hash ^ (1 << Math.floor(rand() * 32)) : hash));
      const b =
        shift >= 0
          ? Uint32Array.from([...randomPrint(rand, shift), ...noisy])
          : noisy.subarray(-shift);
      let expected = 1;
      for (let k = -COMPARE_SHIFT; k <= COMPARE_SHIFT; k++)
        expected = Math.min(expected, slowError(a, b, k) ?? 1);
      assert.equal(printError(a, b), expected, `seed ${s}`);
      assert.ok(sameRecording(a, b), `seed ${s}: one recording`);
      assert.equal(printError(b, a), expected, `seed ${s}: either way round`);
    }
  });

  it("tells unrelated prints and unequal lengths apart", () => {
    const rand = rng(3);
    const a = randomPrint(rand, 400);
    const b = randomPrint(rand, 400);
    assert.ok(printError(a, b) > 0.4);
    assert.equal(sameRecording(a, b), false);
    assert.equal(printError(a, a), 0);
    // Half the book is not the book, however well it lines up.
    assert.equal(printError(a, a.subarray(0, 200)), 1);
    assert.equal(comparableLengths(400, 408), true);
    assert.equal(comparableLengths(400, 409), false);
    assert.equal(comparableLengths(100_000, 101_000), true);
    assert.equal(comparableLengths(100_000, 101_011), false);
  });
});
