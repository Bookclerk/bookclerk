// Manifests of the kept Wikidata entities: seed corpus replay and seeded
// mutation fuzzing.
//
// A job that ran over untrusted dump bytes writes entities/manifest.json, so
// it is untrusted (fuzzing ADR decision 6). parseEntityManifest must accept
// exactly the documents an independent validator accepts and return the same
// generation and files.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parseEntityManifest, type EntityFile } from "./entity-files.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "[",
  "]",
  "{",
  "}",
  "0",
  "-1",
  ".5",
  "null",
  "../",
  "entities/",
  "books",
  "linked",
  "plots",
  "bios",
  "-001",
  "-1000",
  ".gz",
  "x".repeat(41),
];

/**
 * The independent check: rebuilds the list the outputs' part counts give.
 *
 * @param value - The parsed JSON.
 * @returns What an accepted manifest yields, or undefined when it is invalid.
 */
function oracle(value: unknown): { generation: string; files: EntityFile[] } | undefined {
  const document = value as { version?: unknown; generation?: unknown; files?: unknown } | null;
  if (Object.prototype.toString.call(value) !== "[object Object]" || document === null)
    return undefined;
  const { version, generation, files } = document;
  if (version !== 1 || typeof generation !== "string" || !Array.isArray(files)) return undefined;
  if (generation === "" || generation.length > 40) return undefined;
  for (const c of generation)
    if (!"abcdefghijklmnopqrstuvwxyz0123456789-".includes(c)) return undefined;
  const list = (files as unknown[]).map((file) => {
    const { path, size } = (file ?? {}) as Partial<EntityFile>;
    return { path: path as string, size: size as number };
  });
  const expected = ["books", "linked", "plots", "bios"].flatMap((name) => {
    const count = list.filter(({ path }) => String(path).includes(`/${name}-`)).length;
    if (count === 0 || count > 1000) return ["absent"];
    return Array.from(
      { length: count },
      (_, i) => `entities/${generation}/${name}-${`${1000 + i}`.slice(1)}.jsonl.gz`,
    );
  });
  if (list.length !== expected.length || list.some(({ path }, i) => path !== expected[i]))
    return undefined;
  for (const { size } of list)
    if (typeof size !== "number" || size % 1 !== 0 || size < 1 || size > 33_554_432)
      return undefined;
  return { generation, files: list };
}

/**
 * Checks one document against the oracle.
 *
 * @param text - The document.
 * @param label - Name for failures.
 */
function check(text: string, label: string): void {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return;
  }
  assert.deepEqual(parseEntityManifest(value), oracle(value), label);
}

describe("parseEntityManifest fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("entity_manifest")) {
      assert.ok(parseEntityManifest(JSON.parse(text)) !== undefined, `${name} is accepted`);
      check(text, name);
    }
  });

  it("refuses a list that lost, repeats or reorders a file", () => {
    for (const [name, text] of seeds("entity_manifest")) {
      const manifest = JSON.parse(text) as { files: unknown[] };
      manifest.files.forEach((file, i) => {
        const { files } = manifest;
        const rest = [...files.slice(0, i), ...files.slice(i + 1)];
        for (const list of [rest, [...files, file], [file, ...files], [...rest, file]])
          check(JSON.stringify({ ...manifest, files: list }), `${name} file ${i}`);
      });
      for (const files of [[], undefined, [null], [[]], Array<number>(4001).fill(0)])
        check(JSON.stringify({ ...manifest, files }), name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("entity_manifest");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
