import assert from "node:assert/strict";

import { describe, it } from "vitest";

import { added, embedTexts, MAX_PIECES, textParts } from "./batch.ts";

/** A model that answers from a table and notes what it was asked. */
function table(answers: Record<string, readonly number[]>) {
  const asked: string[] = [];
  const embed = (piece: string): Promise<Float32Array<ArrayBuffer>> => {
    asked.push(piece);
    return Promise.resolve(new Float32Array(answers[piece] ?? [0, 0]));
  };
  return { asked, embed };
}

/** Asserts two vectors are equal within float rounding. */
function close(found: Float32Array | undefined, wanted: readonly number[]): void {
  assert.equal(found?.length, wanted.length);
  wanted.forEach((n, i) => assert.ok(Math.abs(n - (found?.[i] ?? NaN)) < 1e-6));
}

// These replay the cases of KindPlan's own tests
// (crates/bookclerk-discover/src/embed.rs): the two must stay equal.
describe("embedTexts", () => {
  const half = Math.SQRT1_2;

  it("embeds a kind once and adds it to its text", async () => {
    const { asked, embed } = table({
      Dune: [2, 0],
      "A note": [0, 3],
      Hyperion: [0, 1],
      Emma: [1, 0],
      "Science Fiction": [0, 5],
      Romance: [0, 0],
    });
    const made = await embedTexts(
      ["Dune\u{1e}Science Fiction", "A note", "Hyperion\u{1e}Science Fiction", "Emma\u{1e}Romance"],
      embed,
    );
    assert.equal(asked.length, 6);
    close(made[0], [half, half]);
    assert.deepEqual([...(made[1] ?? [])], [0, 3]);
    close(made[2], [0, 1]);
    assert.deepEqual([...(made[3] ?? [])], [1, 0]);
  });

  it("averages a text's pieces before its kind", async () => {
    const { embed } = table({
      "Dune\nA": [3, 0, 0],
      "Dune\nB": [0, 2, 0],
      Emma: [0, 0, 7],
      "Science Fiction": [0, 0, 1],
    });
    const made = await embedTexts(["Dune\nA\u{1f}Dune\nB\u{1e}Science Fiction", "Emma"], embed);
    close(made[0], [0.5, 0.5, half]);
    assert.deepEqual([...(made[1] ?? [])], [0, 0, 7]);
  });
});

describe("textParts", () => {
  it("takes a blank kind for none and leaves out pieces past the limit", () => {
    assert.deepEqual(textParts("Dune\u{1e} "), { pieces: ["Dune"], kind: undefined });
    assert.equal(textParts("a\u{1f}".repeat(40)).pieces.length, MAX_PIECES);
  });
});

describe("added", () => {
  it("keeps the first vector when none has a length, and vectors that cancel out", () => {
    const vector = (...n: number[]): Float32Array<ArrayBuffer> => new Float32Array(n);
    assert.deepEqual(added([vector(0, 0), vector(0, 0)]), vector(0, 0));
    assert.deepEqual(added([vector(0, 0), vector(0, 4)]), vector(0, 4));
    assert.deepEqual(added([vector(1, 0), vector(-1, 0)]), vector(0, 0));
  });
});
