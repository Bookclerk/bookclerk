// Exercise the exact byte range consumed by the Worker independently of the packer.
import assert from "node:assert/strict";
import { describe, it, vi } from "vitest";
import { formatId, parseId } from "./ids.ts";
import { rng, seed, seeds } from "./test-support/fuzz.ts";
import { editionPriorities, prioritiesInPage } from "./work-editions.ts";

/** The first work in two.hex shares fourteen prefix bits with its neighbor. */
const WORK = {
  kind: "work",
  bytes: Uint8Array.of(0x12, 0x34, ...Array<number>(14).fill(0)),
} as const;

/** Restore the trailing checksum after a deliberate change to the page. */
async function seal(bytes: Uint8Array) {
  bytes.set(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes.subarray(0, 4064))), 4064);
  return bytes;
}

/** The fixture skips zero padding and the digest. A nonzero offset exercises ranged byte views. */
function page(hex: string) {
  const bytes = new Uint8Array(4101).subarray(5);
  bytes.set((hex.trim().match(/../g) ?? []).map((v) => Number.parseInt(v, 16)));
  return seal(bytes);
}

/** Scan the fixed test prefix using raw bytes and compare against decoded catalog IDs. */
function expected(bytes: Uint8Array): string[] {
  if (bytes.slice(0, 6).join(",") !== "66,67,69,1,4,141") return [];
  const count = 256 * bytes[6]! + bytes[7]!;
  if (count > 21) return [];
  const rows = Array.from({ length: count }, (_, index) =>
    bytes.slice(8 + 193 * index, 8 + 193 * (index + 1)),
  );
  const matching = rows.filter((row) =>
    row.slice(0, 16).every((value, i) => value === WORK.bytes[i]),
  );
  const [row] = matching;
  if (!row || matching.length !== 1 || !row[16] || row[16] > 11) return [];
  const entries = Array.from({ length: row[16] }, (_, i) =>
    row.slice(17 + i * 16, 33 + i * 16).join(","),
  );
  return new Set(entries).size === entries.length ? entries : [];
}

describe("edition priorities", () => {
  it("requests a single 4 KiB page and matches all 16 bytes of the work ID", async () => {
    const bytes = await page(seed("work_editions", "two.hex"));
    const read = vi.fn(async (path: string, offset: number, length: number) => {
      assert.match(path, /^editions\/v1\/[0-9a-f]{64}\.bin$/);
      assert.equal(offset, 0x048d * 4096);
      assert.equal(length, 4096);
      return bytes;
    });
    const key = (n: number) =>
      formatId({ kind: "edition", bytes: Uint8Array.of(...Array<number>(15).fill(0), n) });
    assert.deepEqual(await editionPriorities(read, WORK), [key(21), key(27)]);
    const sibling = WORK.bytes.slice();
    sibling[15] = 1;
    assert.deepEqual(await prioritiesInPage(bytes, { ...WORK, bytes: sibling }), [key(33)]);
    sibling[15] = 2;
    assert.deepEqual(await prioritiesInPage(bytes, { ...WORK, bytes: sibling }), []);
    for (const malformed of [
      { ...WORK, kind: "edition" as const },
      { ...WORK, bytes: WORK.bytes.slice(1) },
    ]) {
      assert.deepEqual(await editionPriorities(read, malformed), []);
      assert.deepEqual(await prioritiesInPage(bytes, malformed), []);
    }
    assert.equal(read.mock.calls.length, 1);
  });

  it("ignores damaged, truncated, oversized, foreign, duplicate and overfull pages", async () => {
    const bytes = await page(seed("work_editions", "two.hex"));
    for (const bad of [new Uint8Array(), bytes.slice(0, -1), new Uint8Array(4097)])
      assert.deepEqual(await prioritiesInPage(bad, WORK), []);
    for (const [offset, value] of [
      [0, 0], // magic
      [3, 2], // version
      [5, 0], // another prefix
      [7, 22], // too many rows
      [24, 0], // no editions
      [24, 12], // more than the eleven identifiers that fit
      [56, 21], // repeated edition
      [216, 0], // repeated work
    ] as const) {
      const bad = bytes.slice();
      bad[offset] = value;
      assert.deepEqual(await prioritiesInPage(await seal(bad), WORK), []);
    }
  });

  it("rejects bit damage and checks resealed mutations against an independent row scan", async () => {
    const rand = rng(0x7e2a);
    for (const [, hex] of seeds("work_editions")) {
      const original = await page(hex);
      for (let i = 0; i < 512; i++) {
        const bytes = original.slice();
        const pos = Math.floor(rand() * [4096, 394, 57][i % 3]!);
        bytes[pos] = bytes[pos]! ^ (1 << Math.floor(rand() * 8));
        assert.deepEqual(await prioritiesInPage(bytes, WORK), []);
        const ids = await prioritiesInPage(await seal(bytes), WORK);
        const actual = ids.map((text) => {
          const parsed = parseId(text);
          assert.ok(parsed && parsed.kind === "edition");
          return parsed.bytes.join(",");
        });
        assert.deepEqual(actual, expected(bytes));
      }
    }
  });
});
