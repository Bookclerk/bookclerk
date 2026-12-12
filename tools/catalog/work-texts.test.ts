// Work texts and vector packing.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parquetMetadataAsync } from "hyparquet";

import { readVectorPrefix } from "./vector-files.ts";
import { parseVectorLine, VectorPacker } from "./vector-pack.ts";
import { personName, TEXT_AUTHORS, workText } from "./work-texts.ts";

describe("work texts", () => {
  it("joins title, known authors and subjects", () => {
    const names = new Map([
      ["p1", "J. R. R. Tolkien"],
      ["p2", " "],
    ]);
    assert.equal(
      workText(
        { title: "The Hobbit", authors: ["p1", "p2", "p9"], subjects: ["Fantasy", " ", "Dragons"] },
        names,
      ),
      "The Hobbit by J. R. R. Tolkien. Fantasy; Dragons",
    );
    assert.equal(workText({ title: "Untitled?", authors: [], subjects: [] }, names), "Untitled?");
    assert.equal(workText({ title: " ", authors: ["p1"], subjects: [] }, names), undefined);
    const many = new Map(Array.from({ length: 9 }, (_, i) => [`a${i}`, `Author ${i}`]));
    const text = workText({ title: "T", authors: [...many.keys()], subjects: [] }, many) ?? "";
    assert.equal(text.split(", ").length, TEXT_AUTHORS);
    assert.equal(personName({ name: " Ann ", alternateNames: [] }), "Ann");
    assert.equal(personName({ name: "", alternateNames: ["x"] }), undefined);
  });
});

describe("vector packing", () => {
  const key = (n: number): string => n.toString(16).padStart(32, "0");

  it("parses only well-formed lines of the right width", () => {
    const good = parseVectorLine(JSON.stringify({ id: key(1), vector: [0.5, -0.5] }), 2);
    assert.deepEqual(good, { ok: true, key: key(1), values: [0.5, -0.5] });
    const reason = (line: string) => {
      const r = parseVectorLine(line, 2);
      return r.ok ? undefined : r.reason;
    };
    assert.equal(reason("{"), "json");
    assert.equal(reason("[1]"), "shape");
    assert.equal(reason(JSON.stringify({ id: "W1", vector: [1, 2] })), "id");
    assert.equal(reason(JSON.stringify({ id: key(1), vector: [1] })), "dims");
    assert.equal(reason(JSON.stringify({ id: key(1), vector: [1, "2"] })), "value");
    assert.equal(reason(JSON.stringify({ id: key(1), vector: [1e41, 0] })), "scale");
    assert.equal(reason(JSON.stringify({ id: key(1), vector: [1e-50, 0] })), "scale");
  });

  it("cuts files in key order and refuses keys that do not rise", async () => {
    const packer = new VectorPacker(16, 2);
    const vec = (n: number) => Array.from({ length: 16 }, (_, d) => d - n);
    assert.equal(packer.add(key(1), vec(1)), undefined);
    const first = packer.add(key(2), vec(2));
    assert.equal(first?.first, key(1));
    assert.throws(() => packer.add(key(2), vec(2)), RangeError);
    packer.add(key(3), vec(3));
    const last = packer.flush();
    assert.equal(last?.first, key(3));
    assert.equal(packer.flush(), undefined);
    const bytes = (last?.bytes ?? new Uint8Array()).slice().buffer;
    const file = {
      byteLength: bytes.byteLength,
      slice: (s: number, e?: number) => bytes.slice(s, e),
    };
    const rows = await readVectorPrefix(file, await parquetMetadataAsync(file), "00000", 16, {
      groups: 4,
    });
    assert.deepEqual(
      rows.map((r) => r.key),
      [key(3)],
    );
  });
});
