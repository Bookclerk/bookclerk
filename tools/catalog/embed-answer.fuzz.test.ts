// The embedding Container's answers: seed corpus replay and seeded fuzzing.
//
// The Container works on texts from feeds anyone can write. The oracle reads
// the numbers of an answer byte by byte, apart from the code under test.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { embedAnswer } from "./embed-answer.ts";
import { choose, rng, seed, seeds } from "./test-support/fuzz.ts";

/** An answer, as a seed file holds it. */
interface Sample {
  /** The model header. */
  readonly model: string;
  /** The revision header. */
  readonly revision: string;
  /** How many texts were sent. */
  readonly count: number;
  /** The body. */
  readonly body: Uint8Array;
}

/**
 * Reads a seed file: `<model> <revision> <texts>`, then the body in base64.
 *
 * @param text - The file.
 * @returns The answer.
 */
function parse(text: string): Sample {
  const [head = "", body = ""] = text.split("\n");
  const [model = "", revision = "", count = ""] = head.split(" ");
  return {
    model,
    revision,
    count: Number(count),
    body: Uint8Array.from(atob(body), (c) => c.charCodeAt(0)),
  };
}

/**
 * Reads an answer with the code under test.
 *
 * @param sample - The answer.
 * @returns What it gives.
 */
function read({ model, revision, count, body }: Sample): ReturnType<typeof embedAnswer> {
  return embedAnswer(new Headers({ "x-model": model, "x-revision": revision }), body, count);
}

/**
 * One number, put together from its bits.
 *
 * @param body - The bytes.
 * @param at - Where its four start.
 * @returns The number; NaN for one that is not finite.
 */
function number(body: Uint8Array, at: number): number {
  const [a = 0, b = 0, c = 0, d = 0] = body.subarray(at, at + 4);
  const exponent = ((d & 127) << 1) | (c >> 7);
  const fraction = ((c & 127) << 16) | (b << 8) | a;
  if (exponent === 255) return Number.NaN;
  const size =
    exponent === 0 ? fraction * 2 ** -149 : (1 + fraction / 2 ** 23) * 2 ** (exponent - 127);
  return d > 127 ? -size : size;
}

/**
 * Checks an answer against the oracle.
 *
 * @param sample - The answer.
 * @returns Whether it was taken.
 */
function check(sample: Sample): boolean {
  const { model, revision, count, body } = sample;
  const answer = read(sample);
  const numbers = Array.from({ length: Math.floor(body.length / 4) }, (_, i) =>
    number(body, i * 4),
  );
  const fits =
    count === 0
      ? body.length === 0
      : body.length % (4 * count) === 0 &&
        numbers.length >= 16 * count &&
        numbers.length <= 4096 * count;
  const good =
    fits &&
    numbers.every((n) => !Number.isNaN(n)) &&
    /^[a-z0-9][a-z0-9-]*$/.test(model) &&
    model.length <= 40 &&
    /^[0-9a-f]{32}$/.test(revision);
  assert.equal(answer.ok, good);
  if (!answer.ok) return false;
  assert.deepEqual([answer.model, answer.revision], [model, revision]);
  assert.equal(answer.vectors.length, count);
  const sizes = new Set(answer.vectors.map(({ length }) => length));
  assert.ok(sizes.size <= 1);
  answer.vectors
    .flatMap((vector) => [...vector])
    .forEach((value, i) => assert.ok(value === numbers[i], `number ${i}`));
  return true;
}

describe("the embedding Container's answers", () => {
  it("are read from the corpus", () => {
    const taken = (file: string): boolean => check(parse(seed("embed_answer", file)));
    assert.deepEqual(["two.txt", "none.txt", "cut.txt", "nan.txt"].map(taken), [
      true,
      true,
      false,
      false,
    ]);
    assert.equal(embedAnswer(new Headers(), new Uint8Array(64), 1).ok, false);
    const { model, revision } = parse(seed("embed_answer", "two.txt"));
    const headers = new Headers({ "x-model": model, "x-revision": revision });
    assert.equal(embedAnswer(headers, undefined, 1).ok, false);
  });

  it("are taken only when every number is there and finite", () => {
    const rand = rng(23);
    const pick = (n: number): number => Math.floor(rand() * n);
    const all = seeds("embed_answer").map(([, text]) => parse(text));
    let taken = 0;
    for (let n = 0; n < 3000; n++) {
      const from = choose(rand, all);
      const count = rand() < 0.3 ? pick(5) : from.count;
      const length = rand() < 0.5 ? from.body.length : pick(3) * 64 * count + (pick(4) && pick(9));
      const body = Uint8Array.from({ length }, (_, i) => from.body[i] ?? 0);
      for (let k = pick(3); k > 0 && length > 0; k--) body[pick(length)] = pick(256);
      const model = rand() < 0.05 ? choose(rand, ["", "A", "a".repeat(41), "a/b"]) : from.model;
      const revision = rand() < 0.05 ? from.revision.slice(pick(3)) : from.revision;
      if (check({ model, revision, count, body })) taken++;
    }
    assert.ok(taken > 300 && taken < 2700, String(taken));
  });
});
