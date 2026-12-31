/** Replay title page seeds and independently check all accepted ranges and identities. */
import assert from "node:assert/strict";
import { it } from "vitest";
import { parseId } from "./ids.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";
import { DIRECTORY, SLOT, TITLE_LIMIT, parseTitlePage, titleRange } from "./title-index.ts";

it("bounds every directory read and checks the requested prefix and record ids", () => {
  const corpus = seeds("title_page");
  const encoder = new TextEncoder();
  const directory = new Uint8Array(DIRECTORY);
  for (let i = 0; i < 2000 + corpus.length; i++) {
    const random = rng(i);
    const input =
      corpus[i]?.[1] ??
      mutate(random, choose(random, corpus)[1], ["12345", "16", "[]", "null", "work"]);
    const page = parseTitlePage(encoder.encode(input), "12345", "g");
    if (i < corpus.length) assert.equal(!!page, corpus[i]?.[0] === "valid.json");
    if (page) {
      const { rows, generation, titles } = JSON.parse(input) as {
        rows: Record<string, [string, number, string][]>;
        generation: string;
        titles: { id: string; type: string }[];
      };
      assert.equal(generation, "g");
      assert.deepEqual(Object.keys(rows), ["12345"]);
      for (const [key, scheme, cid] of rows["12345"] ?? []) {
        assert.match(key, /^12345[a-f0-9]{27}$/);
        assert.equal(scheme, 16);
        assert.match(cid, /^[a-f0-9]{32}$/);
      }
      for (const item of titles) assert.equal(parseId(item.id)?.kind, item.type);
    }
    const slot = i % 256;
    const offset = Math.floor(random() * DIRECTORY * 2),
      length = Math.floor(random() * TITLE_LIMIT * 2);
    const view = new DataView(directory.buffer);
    view.setUint32(slot * SLOT, offset);
    view.setUint32(slot * SLOT + 4, length);
    const range = titleRange(directory, slot);
    assert.equal(!!range, offset >= DIRECTORY && length >= 1 && length <= TITLE_LIMIT);
    if (range) assert.deepEqual([range.offset, range.length], [offset, length]);
  }
});
