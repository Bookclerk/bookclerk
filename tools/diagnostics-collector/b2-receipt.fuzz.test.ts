import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";
import { parseB2UploadReceipt } from "./worker.ts";

/** Checks decoded JSON records, body bytes, and ID characters independently. */
function expectedId(text: string): string | null {
  if (new Blob([text]).size > 65_536) return null;
  try {
    const parsed: unknown = JSON.parse(text);
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) return null;
    const id: unknown = Object.entries(parsed).find(([key]) => key === "fileId")?.[1];
    if (typeof id !== "string" || id.length < 1 || id.length > 256) return null;
    for (const ch of id) {
      const code = ch.charCodeAt(0);
      if (code < 33 || code > 126) return null;
    }
    return id;
  } catch {
    return null;
  }
}

describe("B2 upload receipt", () => {
  it("replays the receipt corpus and mutates its JSON", () => {
    const corpus = seeds("b2_receipt");
    for (const [name, text] of corpus) {
      assert.equal(parseB2UploadReceipt(text), expectedId(text), name);
    }
    const random = rng(20261201);
    const fragments = ["{", "}", "[", "]", '"fileId":', "null", "123", '""', '"valid"', "é"];
    for (let n = 0; n < 2000; n++) {
      const [, original] = choose(random, corpus);
      const text = mutate(random, original, fragments);
      assert.equal(parseB2UploadReceipt(text), expectedId(text), `mutation ${n}`);
    }
  });

  it("enforces the response byte limit and the file ID length", () => {
    assert.equal(parseB2UploadReceipt(null), null);
    for (const size of [255, 256, 257]) {
      const text = JSON.stringify({ fileId: "a".repeat(size) });
      assert.equal(parseB2UploadReceipt(text), expectedId(text));
    }
    const base = JSON.stringify({ fileId: "file", note: "é" });
    const exact = base + " ".repeat(65_536 - new Blob([base]).size);
    assert.equal(parseB2UploadReceipt(exact), "file");
    assert.equal(parseB2UploadReceipt(exact + " "), null);
  });
});
