// Catalog ids: minting, text form and buckets.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { BUCKET_COUNT, bucketOf, formatId, mintId, parseId } from "./ids.ts";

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
