// Which network an address counts against (client-network.ts), an
// untrusted-input boundary (fuzzing ADR decision 6): replays
// corpus/client_network/ and runs seeded mutation fuzzing against an oracle
// that reads the address by hand.
import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { clientNetwork } from "./client-network.ts";
import { mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Mutated inputs per seed. */
const ROUNDS = 2000;

/**
 * Oracle: the four numbers of a dotted IPv4 address.
 *
 * @param text - Candidate.
 * @returns The numbers, or null when it is not one.
 */
function oracleV4(text: string): number[] | null {
  const parts = text.split(".");
  if (parts.length !== 4) return null;
  const numbers = parts.map(Number);
  // Written back, a number is the same text: no sign, space, exponent or
  // leading zero.
  const ok = numbers.every((n, i) => n >= 0 && n <= 255 && String(n) === parts[i]);
  return ok ? numbers : null;
}

/**
 * Oracle: the eight 16-bit groups of an IPv6 address.
 *
 * @param text - Candidate.
 * @returns The groups, or null when it is not one.
 */
function oracleV6(text: string): number[] | null {
  const sides = text.split("::");
  if (sides.length > 2) return null;
  const read = sides.map((side, s) => {
    if (side === "") return [];
    const out: number[] = [];
    const parts = side.split(":");
    for (const [i, part] of parts.entries()) {
      const last = s === sides.length - 1 && i === parts.length - 1;
      const v4 = last ? oracleV4(part) : null;
      if (v4) out.push(v4[0]! * 256 + v4[1]!, v4[2]! * 256 + v4[3]!);
      else if (part.length >= 1 && part.length <= 4 && [...part].every(isHex))
        out.push(Number(`0x${part}`));
      else return null;
    }
    return out;
  });
  const [head, tail] = read;
  if (!head || tail === null) return null;
  if (tail === undefined) return head.length === 8 ? head : null;
  const gap = 8 - head.length - tail.length;
  return gap >= 1 ? [...head, ...Array<number>(gap).fill(0), ...tail] : null;
}

/**
 * Whether a character is a hex digit.
 *
 * @param ch - One character.
 * @returns True for 0-9, a-f and A-F.
 */
function isHex(ch: string): boolean {
  return "0123456789abcdefABCDEF".includes(ch);
}

/**
 * Oracle: the network of an address.
 *
 * @param text - The header's value.
 * @returns The limit's key.
 */
function oracleNetwork(text: string): string {
  if (oracleV4(text)) return text;
  const groups = text.includes(":") ? oracleV6(text) : null;
  if (!groups) return "unknown";
  if (groups.slice(0, 5).every((g) => g === 0) && groups[5] === 0xffff)
    return [groups[6]! >> 8, groups[6]! % 256, groups[7]! >> 8, groups[7]! % 256].join(".");
  return `${groups
    .slice(0, 3)
    .map((g) => g.toString(16))
    .join(":")}::/48`;
}

describe("client network boundary", () => {
  it("names the network a hand-read address belongs to, whatever its spelling", () => {
    const rand = rng(0xc11e);
    const fragments = [":", "::", ".", "0", "00", "f", "FFFF", "::ffff:", "255", "256", "1.2.3.4"];
    for (const [file, text] of seeds("client_network")) {
      assert.equal(clientNetwork(text), oracleNetwork(text), file);
      for (let i = 0; i < ROUNDS; i++) {
        const input = mutate(rand, text, fragments);
        assert.equal(
          clientNetwork(input),
          oracleNetwork(input),
          `${file} mutation ${i}: ${JSON.stringify(input)}`,
        );
      }
    }
  });

  it("gives every spelling of one address the same key", () => {
    const rand = rng(0x1b6);
    for (let i = 0; i < ROUNDS; i++) {
      const groups = Array.from({ length: 8 }, () =>
        rand() < 0.5 ? 0 : Math.floor(rand() * 0x10000),
      );
      const plain = groups.map((g) => g.toString(16));
      const spellings = [
        plain.join(":"),
        plain.map((g) => g.padStart(4, "0")).join(":"),
        plain.join(":").toUpperCase(),
      ];
      // Any run of zero groups may be the one that is left out.
      for (let from = 0; from < 8; from++)
        for (let to = from + 1; to <= 8 && groups[to - 1] === 0; to++)
          spellings.push(`${plain.slice(0, from).join(":")}::${plain.slice(to).join(":")}`);
      const want = oracleNetwork(spellings[0]!);
      for (const spelling of spellings) assert.equal(clientNetwork(spelling), want, spelling);
    }
  });
});
