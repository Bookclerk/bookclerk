// Catalog ids: minting, text form and buckets.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  BUCKET_COUNT,
  bucketOf,
  derivedId,
  formatId,
  mintId,
  openLibraryEditionId,
  openLibraryWorkId,
  parseId,
} from "./ids.ts";

describe("catalog ids", () => {
  it("round-trips through text for every kind", () => {
    for (const kind of ["work", "expression", "edition", "person", "series"] as const) {
      const id = mintId(kind);
      const text = formatId(id);
      assert.equal(text.length, 27);
      assert.deepEqual(parseId(text), id);
      assert.deepEqual(parseId(text.toLowerCase()), id);
    }
  });

  it("mints in the bucket it is asked for", () => {
    for (const bucket of [0, 1, 2047, BUCKET_COUNT - 1]) {
      assert.equal(bucketOf(mintId("edition", bucket).bytes), bucket);
    }
    assert.throws(() => mintId("work", BUCKET_COUNT), RangeError);
    assert.throws(() => mintId("work", -1), RangeError);
    assert.throws(() => mintId("work", 1.5), RangeError);
  });

  it("writes the all-zero and all-one ids", () => {
    assert.equal(formatId({ kind: "work", bytes: new Uint8Array(16) }), "W" + "0".repeat(26));
    const max = formatId({ kind: "edition", bytes: new Uint8Array(16).fill(255) });
    assert.equal(max, "E7" + "Z".repeat(25));
    assert.equal(bucketOf(new Uint8Array(16).fill(255)), BUCKET_COUNT - 1);
  });

  it("refuses text that is not an id", () => {
    for (const text of [
      "",
      "W",
      "Q" + "0".repeat(26),
      "W" + "0".repeat(25),
      "W" + "I".repeat(26),
      "W8" + "0".repeat(25),
      "E" + "0".repeat(27),
      "E" + "0".repeat(24) + "\u00df",
    ]) {
      assert.equal(parseId(text), undefined, text);
    }
  });
});

describe("derived ids", () => {
  it("are stable and depend on the source key", async () => {
    const a = await derivedId("edition", "ol:OL1M");
    assert.deepEqual(await derivedId("edition", "ol:OL1M"), a);
    assert.notDeepEqual((await derivedId("edition", "ol:OL2M")).bytes, a.bytes);
    assert.deepEqual(parseId(formatId(a)), a);
    // Pinned: a change to the domain or the digest would re-number every
    // imported record on the next rebuild.
    assert.equal(formatId(a), "E432C7EEK9HRQ826M9TT6PC7G2B");
  });

  it("take a bucket from another key only when asked", async () => {
    for (let n = 1; n < 50; n++) {
      const work = await derivedId("work", `ol:OL${n}W`);
      const edition = await derivedId("edition", `ol:OL${n}M`, `ol:OL${n}W`);
      assert.equal(bucketOf(edition.bytes), bucketOf(work.bytes));
      // Only the bucket bits come from the other key: the rest is its own.
      const own = await derivedId("edition", `ol:OL${n}M`);
      assert.deepEqual(edition.bytes.subarray(2), own.bytes.subarray(2));
      assert.equal((edition.bytes[1] ?? 0) & 0x0f, (own.bytes[1] ?? 0) & 0x0f);
    }
  });

  it("give Open Library records ids from their own keys alone", async () => {
    assert.deepEqual(await openLibraryEditionId("OL1M"), await derivedId("edition", "ol:OL1M"));
    assert.deepEqual(await openLibraryWorkId("OL1W"), await derivedId("work", "ol:OL1W"));
    assert.equal((await openLibraryWorkId("OL1W")).kind, "work");
  });
});
