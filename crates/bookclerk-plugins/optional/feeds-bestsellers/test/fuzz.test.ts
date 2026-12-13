/**
 * Fuzzing for the two list readers, as the fuzzing ADR asks of boundaries
 * outside the Rust workspace (docs/adr/untrusted-input-fuzzing.md,
 * decision 6).
 *
 * Each seed in `fuzz/nyt_response/` and `fuzz/aba_page/` is replayed, then
 * seeded mutations of the seeds (edits to the parsed JSON tree, and to the
 * text) are checked against an oracle read from the input and the host's
 * feed rules rather than from the readers: ranks that never go down, each
 * ISBN once with a valid check digit and present in the input, bounded
 * clean text, real dates and `https` covers. `FUZZ_SEED` and
 * `FUZZ_ITERATIONS` pick another run; a failure prints the seed, iteration
 * and input that reproduce it.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import { abaLists } from "../src/aba.ts";
import { MAX_ENTRIES, MAX_TEXT, feedEntry, type ListEntry } from "../src/lists.ts";
import { nytList } from "../src/nyt.ts";

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x5eed);

/** Mutated inputs checked per reader. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 2000);

/**
 * Every seed of one corpus directory, by file name.
 *
 * @param dir - Directory under `fuzz/`.
 * @returns The seeds' text.
 */
function seedsOf(dir: string): string[] {
  const url = new URL(`../fuzz/${dir}/`, import.meta.url);
  return readdirSync(url)
    .sort()
    .map((name) => readFileSync(new URL(name, url), "utf8"));
}

/**
 * A small deterministic PRNG (mulberry32).
 *
 * @param seed - The seed.
 * @returns A function giving floats in [0, 1).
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

/** Fragments spliced into text mutations. */
const FRAGMENTS = [
  "<",
  ">",
  "</td>",
  "<td>",
  "<tr>",
  "</table>",
  "<table>",
  "<caption>X</caption>",
  '<a href="/buy-local/9781954118812">',
  "</a>",
  "<br>",
  "&amp;",
  "&#0;",
  "&#x110000;",
  ",",
  "$",
  "New / ",
  " / ",
  "9780385550345",
  "\u0000",
  "\u{1F4DA}",
  '"',
  "{",
  "}",
  "[",
  "]",
  "null",
  "-1",
  "1e400",
];

/**
 * `text` with a few random edits: deletions, duplications and splices.
 *
 * @param text - The seed.
 * @param rand - The PRNG.
 * @returns The mutated text.
 */
function mutateText(text: string, rand: () => number): string {
  let out = text;
  const edits = 1 + Math.floor(rand() * 4);
  for (let i = 0; i < edits; i += 1) {
    const at = Math.floor(rand() * (out.length + 1));
    const len = Math.floor(rand() * 40);
    switch (Math.floor(rand() * 3)) {
      case 0:
        out = out.slice(0, at) + out.slice(at + len);
        break;
      case 1:
        out =
          out.slice(0, at) +
          out.slice(at, at + len).repeat(1 + Math.floor(rand() * 3)) +
          out.slice(at);
        break;
      default:
        out =
          out.slice(0, at) +
          (FRAGMENTS[Math.floor(rand() * FRAGMENTS.length)] ?? "") +
          out.slice(at);
    }
  }
  return out;
}

/** Values swapped into the JSON tree. */
const VALUES: unknown[] = [
  null,
  0,
  -1,
  1,
  2.5,
  1e9,
  "",
  "9781954118812",
  "None",
  [],
  {},
  true,
  "x".repeat(5000),
];

/**
 * `value` with one random node of its tree replaced, removed or copied.
 *
 * @param value - A parsed JSON value.
 * @param rand - The PRNG.
 * @returns The mutated value.
 */
function mutateTree(value: unknown, rand: () => number): unknown {
  if (Array.isArray(value)) {
    if (value.length === 0 || rand() < 0.2) return VALUES[Math.floor(rand() * VALUES.length)];
    const copy = [...value];
    const i = Math.floor(rand() * copy.length);
    if (rand() < 0.2) copy.push(copy[i]);
    else copy[i] = mutateTree(copy[i], rand);
    return copy;
  }
  if (typeof value === "object" && value !== null) {
    const keys = Object.keys(value);
    if (keys.length === 0 || rand() < 0.15) return VALUES[Math.floor(rand() * VALUES.length)];
    const copy: Record<string, unknown> = { ...(value as Record<string, unknown>) };
    const key = keys[Math.floor(rand() * keys.length)] ?? "";
    if (rand() < 0.2) delete copy[key];
    else copy[key] = mutateTree(copy[key], rand);
    return copy;
  }
  return VALUES[Math.floor(rand() * VALUES.length)];
}

/**
 * Whether `isbn` is an ISBN-13 with a valid check digit (restated here
 * rather than imported, as the oracle).
 *
 * @param isbn - The value.
 * @returns Whether it is one.
 */
function validIsbn(isbn: string): boolean {
  if (!/^97[89]\d{10}$/.test(isbn)) return false;
  const sum = [...isbn.slice(0, 12)].reduce((s, d, i) => s + Number(d) * (i % 2 ? 3 : 1), 0);
  return (10 - (sum % 10)) % 10 === Number(isbn[12]);
}

/**
 * Asserts the oracle over one list's entries.
 *
 * @param entries - The entries read.
 * @param input - The input they were read from.
 */
function checkEntries(entries: readonly ListEntry[], input: string): void {
  assert.ok(entries.length <= MAX_ENTRIES);
  const seen = new Set<string>();
  let last = 1;
  const bytes = new TextEncoder();
  for (const e of entries) {
    assert.ok(Number.isInteger(e.rank) && e.rank >= last, `rank ${e.rank} after ${last}`);
    last = e.rank;
    assert.ok(validIsbn(e.isbn), e.isbn);
    assert.ok(input.includes(e.isbn), "an ISBN not in the input");
    assert.ok(!seen.has(e.isbn), "an ISBN twice");
    seen.add(e.isbn);
    for (const text of [e.title, e.authors, e.publisher ?? "", e.description ?? ""]) {
      assert.ok(bytes.encode(text).length <= MAX_TEXT);
      assert.ok(!/[\u0000-\u001f\u007f]/.test(text), "a control character");
      assert.equal(text, text.trim());
    }
    assert.notEqual(e.title, "");
    if (e.coverUrl !== undefined) assert.ok(e.coverUrl.startsWith("https://"));
    for (const n of [e.previousRank, e.weeksOnList]) {
      if (n !== undefined) assert.ok(Number.isInteger(n) && n > 0);
    }
    const entry = feedEntry(e, "List");
    assert.equal(entry.hit.mediaKind, "print");
    assert.deepEqual(entry.hit.identifiers, [{ scheme: "isbn", value: e.isbn }]);
  }
}

/**
 * Asserts a list date is a real `YYYY-MM-DD` day, when given.
 *
 * @param date - The date.
 */
function checkDate(date: string | undefined): void {
  if (date === undefined) return;
  assert.match(date, /^\d{4}-\d{2}-\d{2}$/);
  const d = new Date(`${date}T00:00:00Z`);
  assert.equal(d.toISOString().slice(0, 10), date);
}

/**
 * Whether the reader must refuse `body`: it is no object, or its `results`
 * is no object, or their `books` is no list.
 *
 * @param body - A parsed body.
 * @returns Whether it is no list answer.
 */
function refusesNyt(body: unknown): boolean {
  if (typeof body !== "object" || body === null) return true;
  const results = (body as Record<string, unknown>)["results"];
  if (typeof results !== "object" || results === null) return true;
  return !Array.isArray((results as Record<string, unknown>)["books"]);
}

/**
 * Runs `check` on `input`, naming the reproduction on failure.
 *
 * @param label - Which run.
 * @param input - The input.
 * @param check - The check.
 */
function reproducible(label: string, input: string, check: () => void): void {
  try {
    check();
  } catch (err) {
    throw new Error(
      `${label} (FUZZ_SEED=${SEED}) on input ${JSON.stringify(input).slice(0, 2000)}`,
      {
        cause: err,
      },
    );
  }
}

test("NYT answers keep the oracle under seeded mutations", () => {
  const seeds = seedsOf("nyt_response");
  assert.ok(seeds.length > 0);
  const rand = prng(SEED);
  for (let i = 0; i < seeds.length + ITERATIONS; i += 1) {
    const seed = seeds[i % seeds.length] ?? "";
    let text = seed;
    if (i >= seeds.length) {
      if (rand() < 0.5) {
        text = mutateText(seed, rand);
      } else {
        let tree: unknown = JSON.parse(seed);
        for (let n = 0; n < 1 + Math.floor(rand() * 3); n += 1) tree = mutateTree(tree, rand);
        text = JSON.stringify(tree) ?? "null";
      }
    }
    let body: unknown;
    try {
      body = JSON.parse(text);
    } catch {
      continue;
    }
    reproducible(`nyt iteration ${i}`, text, () => {
      const list = nytList(body);
      assert.equal(list === undefined, refusesNyt(body));
      if (list === undefined) return;
      checkEntries(list.entries, text);
      checkDate(list.listDate);
    });
  }
});

test("IndieBound pages keep the oracle under seeded mutations", () => {
  const seeds = seedsOf("aba_page");
  assert.ok(seeds.length > 0);
  const rand = prng(SEED ^ 0xaba);
  for (let i = 0; i < seeds.length + ITERATIONS; i += 1) {
    const seed = seeds[i % seeds.length] ?? "";
    const text = i < seeds.length ? seed : mutateText(seed, rand);
    reproducible(`aba iteration ${i}`, text, () => {
      const page = abaLists(text);
      checkDate(page.listDate);
      for (const [name, entries] of page.lists) {
        assert.match(name, /^[a-z0-9]+(-[a-z0-9]+)*$/);
        checkEntries(entries, text);
      }
    });
  }
});

test("a large page of unclosed tags reads in bounded time", () => {
  const row = '<tr><td><strong>1</strong></td><td><a href="/buy-local/97819541188';
  const page = `<table><caption>Young Adult</caption>${row.repeat(20_000)}`;
  const started = performance.now();
  const lists = abaLists(page);
  assert.equal(lists.lists.get("young-adult")?.length, 0);
  assert.ok(performance.now() - started < 5000);
});
