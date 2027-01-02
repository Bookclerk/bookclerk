/** Exercise the offline writer and deployed decoder on the same records. */
import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { packCovers } from "./scripts/cover-pack.ts";
import { workCover } from "./work-covers.ts";
import { openLibraryWorkId } from "./ids.ts";
import { seed } from "./test-support/fuzz.ts";

describe("monthly work cover projection", () => {
  it("chooses the first valid jacket and keeps it scoped to the original work", async () => {
    async function* lines() {
      yield seed("ol_dump", "work-cover.txt").trim();
      yield "/type/work\t/works/OL2W\t1\t2026-11-29\t{}";
      yield '/type/edition\t/books/OL3M\t1\t2026-11-29\t{"covers":[42]}';
    }
    const { bytes, count, largest } = await packCovers(lines());
    const read = async (_path: string, offset: number, length: number) =>
      bytes.subarray(offset, offset + length);
    assert.equal(count, 1);
    assert.equal(largest, 1);
    assert.equal(await workCover(read, await openLibraryWorkId("OL1W")), 77);
    assert.equal(await workCover(read, await openLibraryWorkId("OL2W")), undefined);
  });
});
