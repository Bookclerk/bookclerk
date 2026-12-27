// The client address the rate limits count (client-network.ts): seed corpus
// replay and seeded mutation fuzzing against an address reader written
// here without the URL parser: it expands an address to one 128-bit number.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { clientNetwork } from "../src/client-network.ts";
import { mutate, rng, seeds } from "../test-support/fuzz.ts";

/** Mutations per seed. */
const ROUNDS = 2000;

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  ":",
  "::",
  "0",
  "0000",
  "ffff",
  "::ffff:",
  "DB8",
  "1.2.3.4",
  ".",
  "255",
  "%1",
  "]",
];

/**
 * The 16-bit groups of colon-separated text.
 *
 * @param text - Text between the ends of an address and its `::`.
 * @param last - Whether the address ends here, where IPv4 may be written.
 * @returns The groups, or null when one is malformed.
 */
function groupsOf(text: string, last: boolean): bigint[] | null {
  if (text === "") return [];
  const out: bigint[] = [];
  const parts = text.split(":");
  for (const [i, part] of parts.entries()) {
    if (last && i === parts.length - 1 && part.includes(".")) {
      const bytes = part.split(".");
      if (bytes.length !== 4 || bytes.some((b) => String(Number(b)) !== b || Number(b) > 255))
        return null;
      const [a, b, c, d] = bytes.map(BigInt) as [bigint, bigint, bigint, bigint];
      out.push(a * 256n + b, c * 256n + d);
    } else if (/^[0-9a-fA-F]{1,4}$/.test(part)) {
      out.push(BigInt(`0x${part}`));
    } else {
      return null;
    }
  }
  return out;
}

/**
 * An IPv6 address as a number.
 *
 * @param text - Candidate.
 * @returns The number, or null when it is not an address.
 */
function numberOf(text: string): bigint | null {
  const halves = text.split("::");
  if (halves.length > 2) return null;
  const head = groupsOf(halves[0] ?? "", halves.length === 1);
  const tail = groupsOf(halves[1] ?? "", true);
  if (head === null || tail === null) return null;
  const missing = 8 - head.length - tail.length;
  if (halves.length === 2 ? missing < 1 : missing !== 0) return null;
  const all = [...head, ...Array<bigint>(missing).fill(0n), ...tail];
  return all.reduce((sum, group) => sum * 65536n + group, 0n);
}

/**
 * The network the limits must count.
 *
 * @param address - Header value.
 * @returns The expected key.
 */
function oracle(address: string): string {
  if (address === "") return "unknown";
  if (!address.includes(":")) return address;
  const value = numberOf(address);
  if (value === null) return "unknown";
  if (value >> 32n === 0xffffn)
    return [24n, 16n, 8n, 0n].map((shift) => String((value >> shift) & 255n)).join(".");
  const groups = [112n, 96n, 80n, 64n].map((shift) => ((value >> shift) & 65535n).toString(16));
  return `${groups.join(":")}::/64`;
}

describe("client address", () => {
  const corpus = seeds("client_address");

  it("agrees with the oracle on every seed and under mutation", () => {
    for (const [name, text] of corpus) assert.equal(clientNetwork(text), oracle(text), name);
    for (const [index, [name, text]] of corpus.entries()) {
      const rand = rng(index + 1);
      for (let i = 0; i < ROUNDS; i++) {
        const address = mutate(rand, text, FRAGMENTS);
        assert.equal(clientNetwork(address), oracle(address), `${name} mutation ${i}: ${address}`);
      }
    }
  });

  it("counts every host of a random /64 together and its neighbor apart", () => {
    const rand = rng(64);
    const group = () => Math.floor(rand() * 65536);
    const hex = (groups: number[]) => groups.map((g) => g.toString(16)).join(":");
    for (let i = 0; i < ROUNDS; i++) {
      const network = [0x2001, group(), group(), group()];
      const host = () => hex([...network, group(), group(), group(), group()]);
      const key = clientNetwork(host());
      assert.equal(clientNetwork(host().toUpperCase()), key);
      network[3] = (network[3] ?? 0) ^ (1 << Math.floor(rand() * 16));
      assert.notEqual(clientNetwork(host()), key);
    }
  });
});
