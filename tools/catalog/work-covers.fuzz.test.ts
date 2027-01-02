/** Fixed-size catalog ranges must match the full 128-bit work ID, even for neighbors. */
import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { rng, seed, seeds } from "./test-support/fuzz.ts";
import { coverInPage, workCover } from "./work-covers.ts";

/** Two-byte prefix 0x1234 followed by fourteen zero bytes. */
const WORK = {
  kind: "work",
  bytes: Uint8Array.of(0x12, 0x34, ...Array<number>(14).fill(0)),
} as const;

/** Pad the abbreviated fixture to its deployed length and add the page checksum. */
async function page(hex: string) {
  const bytes = new Uint8Array(4096);
  bytes.set((hex.trim().match(/../g) ?? []).map((pair) => Number.parseInt(pair, 16)));
  await seal(bytes);
  return bytes;
}

/** Recompute the trailing digest so mutations reach the row decoder too. */
async function seal(bytes: Uint8Array) {
  bytes.set(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes.subarray(0, 4064))), 4064);
}

describe("work jacket range", () => {
  it("checks every byte of a work ID and the deployed offset", async () => {
    const bytes = await page(seed("work_covers", "two.hex"));
    const read = async (path: string, offset: number, length: number) => {
      assert.match(path, /^covers\/v1\/[0-9a-f]{64}\.bin$/);
      assert.equal(offset, 0x1234 * 4096);
      assert.equal(length, 4096);
      return bytes;
    };
    assert.equal(await workCover(read, WORK), 42);
    const other = WORK.bytes.slice();
    other[15] = 1;
    assert.equal(await coverInPage(bytes, { ...WORK, bytes: other }), 999);
    other[15] = 2;
    assert.equal(await coverInPage(bytes, { ...WORK, bytes: other }), undefined);
    other[0] = 0;
    other[15] = 0;
    assert.equal(await coverInPage(bytes, { ...WORK, bytes: other }), undefined);
    assert.equal(await coverInPage(bytes, { ...WORK, kind: "edition" }), undefined);
    assert.equal(await coverInPage(bytes.subarray(1), WORK), undefined);
    assert.equal(await coverInPage(new Uint8Array(4097), WORK), undefined);
    bytes[21] = 0;
    await seal(bytes);
    assert.equal(await coverInPage(bytes, WORK), undefined);
  });

  it("rejects damaged data and checks resealed mutations against a separate exact-row scan", async () => {
    const rand = rng(124);
    for (const [, hex] of seeds("work_covers")) {
      const original = await page(hex);
      for (let i = 0; i < 256; i++) {
        const bytes = original.slice();
        const at = Math.floor(rand() * (i % 2 ? 4096 : 44));
        bytes[at] = bytes[at]! ^ (1 << Math.floor(rand() * 8));
        assert.equal(await coverInPage(bytes, WORK), undefined);
        await seal(bytes);
        const view = new DataView(bytes.buffer);
        const n = view.getUint16(6);
        const rows: number[] = [];
        if (bytes.slice(0, 6).join(",") === "66,67,74,1,18,52" && n <= 225)
          for (let j = 0; j < n; j++) {
            const pos = 8 + j * 18;
            if (bytes.slice(pos, pos + 14).every((v) => v === 0))
              rows.push(view.getInt32(pos + 14));
          }
        const expected = rows.length === 1 && rows[0]! > 0 ? rows[0] : undefined;
        assert.equal(await coverInPage(bytes, WORK), expected);
      }
    }
  });
});
