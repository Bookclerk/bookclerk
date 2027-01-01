/** Replay and mutate both widened boundaries and check release and request limits. */
import assert from "node:assert/strict";
import { it } from "vitest";
import { bookQuery, parseBookRequest } from "./book-query.ts";
import { MAX_EVIDENCE, evidenceRef, parseEvidence } from "./book-evidence.ts";
import { DISPLAY, PUBLIC_FIELDS } from "./field-search.ts";
import { seeds, rng, mutate, choose } from "./test-support/fuzz.ts";

it("never accepts an unknown search option, misroutes a predicate or exceeds query limits", () => {
  const corpus = seeds("book_query").filter(([n]) => n.endsWith(".json"));
  for (let i = 0; i < 2500; i++) {
    const random = rng(i);
    const text =
      corpus[i]?.[1] ??
      mutate(random, choose(random, corpus)[1], [
        '"limit":51',
        '"private"',
        "constructor",
        "-",
        ":",
        " OR ",
        " NOT ",
        '"',
        ".",
        "\u0000",
        "輸",
      ]);
    const parsed = parseBookRequest(text);
    if (i < corpus.length) assert.equal(parsed.ok, corpus[i]![0] !== "private.json");
    if (!parsed.ok) continue;
    const raw = JSON.parse(text);
    assert.ok(Object.keys(raw).every((key) => ["text", "limit", "fields"].includes(key)));
    assert.equal(raw.text, parsed.request.text);
    assert.ok(raw.text.length <= 1600 && /[\p{L}\p{N}]/u.test(raw.text));
    assert.ok(
      Number.isInteger(parsed.request.limit) &&
        parsed.request.limit >= 1 &&
        parsed.request.limit <= 50,
    );
    if (raw.fields !== undefined) {
      const keys = Object.keys(raw.fields);
      assert.ok(
        keys.length > 0 &&
          keys.length <= 6 &&
          keys.every((k) => PUBLIC_FIELDS.some((field) => k === field)),
      );
      assert.ok(parsed.filters.length > 0 && parsed.filters.length <= 12);
      for (const term of parsed.filters) assert.ok(keys.includes(term.split("\0")[0]!));
    }
    const query = bookQuery(raw.text);
    assert.ok(query.arms.length <= 8);
    let count = 0;
    for (const arm of query.arms) {
      assert.ok(arm.words.length || arm.required.length);
      count += arm.words.length;
      for (const term of [...arm.required, ...arm.excluded]) {
        assert.ok(!term.field || PUBLIC_FIELDS.includes(term.field));
        count += term.words.length;
      }
    }
    assert.ok(count <= 32);
    if (query.or) assert.equal(query.meaning, undefined);
  }
});

it("does not trust file offsets, wrong work IDs or arbitrary metadata", () => {
  const corpus = seeds("book_evidence");
  const id = "W00000000000000000000000001";
  for (let i = 0; i < 1000; i++) {
    const random = rng(i);
    const text =
      corpus[i]?.[1] ??
      mutate(random, choose(random, corpus)[1], [
        "null",
        "private",
        "..",
        "[]",
        "true",
        "token",
        "[]",
        "{}",
      ]);
    const bytes = new TextEncoder().encode(text);
    const proof = parseEvidence(id, bytes);
    if (i < corpus.length) assert.equal(!!proof, corpus[i]![0] === "work.json");
    if (proof) {
      assert.equal(JSON.parse(text)[0], id);
      assert.ok(proof.parts.length >= 1 && proof.parts.length <= 4096);
      for (const part of proof.parts)
        for (const [field, values] of Object.entries(part)) {
          assert.ok(
            PUBLIC_FIELDS.some((key) => key === field) &&
              Array.isArray(values) &&
              values.every((v) => typeof v === "string"),
          );
        }
      assert.equal(parseEvidence("other", bytes), undefined);
    }
    const data = new Uint8Array(DISPLAY);
    const ref = data.subarray(DISPLAY - 37);
    const view = new DataView(ref.buffer, ref.byteOffset, ref.byteLength);
    ref[0] = i % 4;
    view.setUint32(1, Math.floor(random() * 500000));
    view.setUint32(5, i);
    view.setUint32(9, Math.floor(random() * 30000000));
    const pointer = evidenceRef(data);
    if (pointer) {
      assert.match(pointer.path, /^(?:evidence-\d+|corrections\/[a-f0-9]{64})\.bin$/);
      assert.ok(
        pointer.length > 0 &&
          pointer.length <= MAX_EVIDENCE &&
          pointer.offset + pointer.length <= 16 * 1024 ** 2,
      );
    }
  }
});
