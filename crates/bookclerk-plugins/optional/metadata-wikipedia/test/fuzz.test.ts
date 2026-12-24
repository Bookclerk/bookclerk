/**
 * Fuzzing for the Wikidata and Wikipedia response mapping, as the fuzzing
 * ADR asks of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * Each seed under `fuzz/` is replayed, then seeded mutations of the seeds
 * (edits to the parsed JSON tree and to its text) are checked against an
 * independent oracle: what a search, an item read or a passage may hold,
 * read from the ABI's rules (`validate_metadata_passages`) rather than from
 * the mapping code. `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a
 * failure prints the seed, iteration and input that reproduce it.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import type { MetadataPassage } from "@bookclerk/plugin-sdk/workerd";

import {
  MAX_FIELD_BYTES,
  MAX_ITEMS,
  MAX_PASSAGE_BYTES,
  ProviderFailure,
  articleFromQuery,
  factsFromEntities,
  itemsFromIsbnQuery,
  itemsFromSearch,
  planItems,
  passageOf,
} from "../src/wikipedia.ts";

import {
  COMMONS_IMAGES,
  MAX_BIOGRAPHY_BYTES,
  MAX_LABEL_BYTES,
  MAX_PERSON_FIELD_BYTES,
  biographyOf,
  personFacts,
  personFromQuery,
  pictureFromQuery,
} from "../src/people.ts";

/**
 * Every seed of one corpus directory, by file name, as JSON text.
 *
 * @param dir - Directory under `fuzz/`.
 * @returns The seeds.
 */
function seedsOf(dir: string): ReadonlyMap<string, string> {
  const url = new URL(`../fuzz/${dir}/`, import.meta.url);
  return new Map(
    readdirSync(url)
      .filter((name) => name.endsWith(".json"))
      .sort()
      .map((name) => [name, readFileSync(new URL(name, url), "utf8")]),
  );
}

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x5eed);

/** Mutated inputs checked per corpus. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 3000);

/**
 * Small deterministic PRNG (mulberry32).
 *
 * @param seed - Starting state.
 * @returns A function returning floats in `[0, 1)`.
 */
function prng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Values a mutation may put in place of a JSON node. */
const ODD_VALUES: readonly unknown[] = [
  null,
  0,
  -1,
  1.5,
  Number.MAX_SAFE_INTEGER,
  "",
  " ",
  "Q1",
  "Q99999999999999",
  "== Plot ==",
  "\u0000",
  "\uD800",
  "a|b",
  "x".repeat(3000),
  [],
  {},
  { id: "Q7" },
  true,
];

/**
 * Applies one random edit to a JSON tree.
 *
 * @param value - The tree (mutated in place where it is a container).
 * @param rand - PRNG.
 * @returns The edited tree.
 */
function mutateTree(value: unknown, rand: () => number): unknown {
  if (rand() < 0.15 || value === null || typeof value !== "object") {
    return ODD_VALUES[Math.floor(rand() * ODD_VALUES.length)];
  }
  if (Array.isArray(value)) {
    if (value.length === 0 || rand() < 0.2) {
      value.push(mutateTree(null, rand));
      return value;
    }
    const at = Math.floor(rand() * value.length);
    if (rand() < 0.2) value.splice(at, 1);
    else value[at] = mutateTree(value[at], rand);
    return value;
  }
  const record = value as Record<string, unknown>;
  const keys = Object.keys(record);
  if (keys.length === 0 || rand() < 0.1) {
    record[
      ["missing", "error", "Q3", "enwiki", "P629", "invalid", "P18"][Math.floor(rand() * 7)] ?? "x"
    ] = mutateTree(null, rand);
    return record;
  }
  const key = keys[Math.floor(rand() * keys.length)] ?? "";
  if (rand() < 0.15) delete record[key];
  else record[key] = mutateTree(record[key], rand);
  return record;
}

/**
 * One mutated input: a tree edit, or a text edit that may not parse.
 *
 * @param seed - The seed's JSON text.
 * @param rand - PRNG.
 * @returns The parsed input, or `undefined` when the edited text is not JSON.
 */
function mutate(seed: string, rand: () => number): unknown {
  if (rand() < 0.3) {
    const at = Math.floor(rand() * seed.length);
    const text =
      seed.slice(0, at) + String.fromCharCode(Math.floor(rand() * 128)) + seed.slice(at + 1);
    try {
      return JSON.parse(text) as unknown;
    } catch {
      return undefined;
    }
  }
  let tree = JSON.parse(seed) as unknown;
  const edits = 1 + Math.floor(rand() * 4);
  for (let i = 0; i < edits; i++) tree = mutateTree(tree, rand);
  return tree;
}

/**
 * Runs `check` on every seed and on mutations of them.
 *
 * @param dir - Corpus directory.
 * @param check - The oracle for one input.
 */
function fuzz(dir: string, check: (input: unknown) => void): void {
  const seeds = [...seedsOf(dir).entries()];
  assert.ok(seeds.length > 0, `no seeds in fuzz/${dir}`);
  for (const [name, text] of seeds) {
    try {
      check(JSON.parse(text) as unknown);
    } catch (err) {
      assert.fail(`seed ${name}: ${String(err)}`);
    }
  }
  const rand = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const [, text] = seeds[Math.floor(rand() * seeds.length)] ?? ["", "{}"];
    const input = mutate(text, rand);
    if (input === undefined) continue;
    try {
      check(input);
    } catch (err) {
      assert.fail(
        `FUZZ_SEED=${SEED} iteration ${i} failed: ${String(err)}\ninput: ${JSON.stringify(input).slice(0, 2000)}`,
      );
    }
  }
}

/**
 * Runs `map`, allowing only a `ProviderFailure` for an input with an
 * `error` member.
 *
 * @param input - The parsed input.
 * @param map - The mapping under test.
 * @returns What `map` returned, or `undefined` when it threw as allowed.
 */
function allowingApiError<T>(input: unknown, map: () => T): T | undefined {
  try {
    return map();
  } catch (err) {
    const hasError =
      typeof input === "object" && input !== null && !Array.isArray(input) && "error" in input;
    assert.ok(err instanceof ProviderFailure && hasError, `unexpected throw: ${String(err)}`);
    return undefined;
  }
}

/**
 * Restates the ABI's passage rules (`validate_metadata_passages`).
 *
 * @param passage - A passage the mapping produced.
 * @param lang - The language it was read in.
 */
function assertPassageKept(passage: MetadataPassage, lang: string): void {
  const bytes = (s: string): number => new TextEncoder().encode(s).length;
  assert.equal(passage.kind, "plot");
  assert.equal(passage.language, lang);
  assert.ok(passage.text.trim().length > 0 && bytes(passage.text) <= MAX_PASSAGE_BYTES);
  assert.ok(
    [...passage.text].every((c) => {
      const code = c.codePointAt(0) ?? 0;
      const control = code < 0x20 || (code >= 0x7f && code <= 0x9f);
      return !control || c === "\n" || c === "\r" || c === "\t";
    }),
  );
  assert.ok(passage.sourceUrl.startsWith(`https://${lang}.wikipedia.org/`));
  assert.ok(bytes(passage.sourceUrl) <= MAX_FIELD_BYTES && !/\s/.test(passage.sourceUrl));
  assert.ok(/^[1-9]\d*$/.test(passage.revision));
  assert.equal(passage.licence, "CC-BY-SA-4.0");
  assert.ok(bytes(passage.title) <= MAX_FIELD_BYTES && !/\p{Cc}/u.test(passage.title));
  // The text must encode to UTF-8 unchanged: no lone surrogates.
  assert.equal(new TextDecoder().decode(new TextEncoder().encode(passage.text)), passage.text);
}

test("search answers map to bounded, distinct item ids", () => {
  fuzz("search_response", (input) => {
    const items = allowingApiError(input, () => itemsFromSearch(input));
    if (items === undefined) return;
    assert.ok(items.length <= MAX_ITEMS);
    assert.equal(new Set(items).size, items.length);
    for (const id of items) assert.match(id, /^Q\d{1,12}$/);
  });
});

test("ISBN query answers map to bounded, distinct item ids of asked ISBNs", () => {
  const plan = planItems({
    identifiers: [
      { scheme: "isbn", value: "9780441172719" },
      { scheme: "isbn", value: "9780593135204" },
    ],
    languages: [],
  });
  fuzz("isbn_query_response", (input) => {
    const items = itemsFromIsbnQuery(input, plan);
    assert.ok(items.length <= MAX_ITEMS);
    assert.equal(new Set(items).size, items.length);
    for (const id of items) assert.match(id, /^Q\d{1,12}$/);
  });
});

test("item reads map to bounded facts with safe titles", () => {
  fuzz("entities_response", (input) => {
    const facts = allowingApiError(input, () => factsFromEntities(input, ["en", "de"]));
    if (facts === undefined) return;
    assert.ok(facts.size <= MAX_ITEMS);
    for (const [id, item] of facts) {
      assert.match(id, /^Q\d{1,12}$/);
      assert.ok(item.editionOf.length <= MAX_ITEMS);
      for (const work of item.editionOf) assert.match(work, /^Q\d{1,12}$/);
      for (const [lang, title] of item.articles) {
        assert.ok(lang === "en" || lang === "de");
        assert.ok(title.trim().length > 0 && title.length <= 255);
        assert.doesNotMatch(title, /[\p{Cc}#<>[\]{}|]/u);
      }
    }
  });
});

test("article reads give passages the host accepts, or none", () => {
  fuzz("article_response", (input) => {
    const article = allowingApiError(input, () => articleFromQuery(input));
    if (article === undefined) return;
    for (const lang of ["en", "de"]) {
      const passage = passageOf(lang, article);
      if (passage !== undefined) assertPassageKept(passage, lang);
    }
  });
});

test("person queries name one person the answer holds, or nobody", () => {
  fuzz("person_query_response", (input) => {
    const id = personFromQuery(input);
    if (id === undefined) return;
    assert.match(id, /^Q\d{1,12}$/);
    const rows = (input as { results: { bindings: unknown[] } }).results.bindings;
    // Restated on the rows' text: whoever is named was found, and no other
    // row found someone else the same certain way.
    const found = (how: string): Set<string> =>
      new Set(
        rows
          .map((row) => row as { how?: { value?: unknown }; p?: { value?: unknown } } | null)
          .filter((row) => row?.how?.value === how && typeof row.p?.value === "string")
          .map((row) => String(row?.p?.value))
          .filter((uri) => /^http:\/\/www\.wikidata\.org\/entity\/Q\d{1,12}$/.test(uri)),
      );
    const uri = `http://www.wikidata.org/entity/${id}`;
    const [ids, works, names] = [found("id"), found("work"), found("name")];
    if (ids.size > 0) assert.deepEqual([...ids], [uri]);
    else if (works.size > 0) assert.deepEqual([...works], [uri]);
    else assert.ok(names.has(uri));
  });
});

test("person reads map to safe titles", () => {
  fuzz("person_entities_response", (input) => {
    const facts = allowingApiError(input, () => personFacts(input, "Q12053543", ["en", "de"]));
    if (facts === undefined) return;
    assert.ok(facts.articles.length <= 2);
    for (const title of [...facts.articles.map((a) => a.title), facts.picture ?? "x"]) {
      assert.ok(title.trim().length > 0 && title.length <= 255);
      assert.doesNotMatch(title, /[\p{Cc}#<>[\]{}|]/u);
    }
  });
});

test("introductions give biographies the host accepts, or none", () => {
  const size = (s: string): number => new TextEncoder().encode(s).length;
  fuzz("article_response", (input) => {
    const article = allowingApiError(input, () => articleFromQuery(input));
    if (article === undefined) return;
    const biography = biographyOf("en", article);
    if (biography === undefined) return;
    assert.ok(biography.text.trim() !== "" && size(biography.text) <= MAX_BIOGRAPHY_BYTES);
    assert.doesNotMatch(biography.text.replace(/[\n\r\t]/g, ""), /\p{Cc}/u);
    assert.equal(
      new TextDecoder().decode(new TextEncoder().encode(biography.text)),
      biography.text,
    );
    assert.ok(biography.sourceUrl?.startsWith("https://en.wikipedia.org/"));
    assert.ok(size(biography.sourceUrl ?? "") <= MAX_PERSON_FIELD_BYTES);
    assert.match(biography.revision ?? "", /^[1-9]\d*$/);
  });
});

test("picture reads give pictures the host accepts, or none", () => {
  const size = (s: string): number => new TextEncoder().encode(s).length;
  fuzz("picture_response", (input) => {
    const picture = allowingApiError(input, () => pictureFromQuery(input));
    if (picture === undefined) return;
    assert.ok(picture.imageUrl.startsWith(`https://${COMMONS_IMAGES}/`));
    assert.ok(size(picture.imageUrl) <= MAX_PERSON_FIELD_BYTES);
    if (picture.sourceUrl !== undefined) {
      assert.ok(picture.sourceUrl.startsWith("https://commons.wikimedia.org/"));
      assert.doesNotMatch(picture.sourceUrl, /[\s\p{Cc}]/u);
    }
    for (const [line, max] of [
      [picture.credit, MAX_PERSON_FIELD_BYTES],
      [picture.licence, MAX_LABEL_BYTES],
    ] as const) {
      if (line === undefined) continue;
      assert.ok(line.trim() === line && line !== "" && size(line) <= max);
      assert.doesNotMatch(line, /\p{Cc}/u);
      assert.equal(new TextDecoder().decode(new TextEncoder().encode(line)), line);
    }
  });
});
