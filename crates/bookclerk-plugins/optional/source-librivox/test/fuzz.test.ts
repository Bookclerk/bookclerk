/**
 * Fuzzing for the readers of LibriVox's and the Internet Archive's answers,
 * as the fuzzing ADR asks of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * Target `librivox_books`: the input is an answer of LibriVox's audiobooks
 * feed (JSON text). Target `librivox_archive`: the input is an item's
 * metadata or a search answer of the Internet Archive. Between them they
 * decide what the catalog shows and which files the host downloads.
 *
 * Each seed is replayed, then seeded mutations of the seeds are checked
 * against an independent oracle:
 *
 * - a book's id is one the input holds, 1 to 9 digits with no leading zero,
 *   and no id is given twice;
 * - every link of a record is `https` on librivox.org or archive.org;
 * - every file is a single name inside a named item, so its download link
 *   has exactly the path `/download/<item>/<name>`;
 * - chapters start at 0 and never go back;
 * - any refusal is an `unavailable` plugin error, and reading the same
 *   answer twice gives the same result.
 *
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input that reproduce it.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

const { publishedBooks } = await import("../src/books.ts");
const { downloadUrl, itemMp3s, searchTitles } = await import("../src/archive.ts");
const { catalogHit } = await import("../src/records.ts");
const { chapterMarkers, sectionPart } = await import("../src/fetch.ts");

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x11b1);
/** Mutated inputs checked per target and run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 4000);
/** Largest input worth parsing. */
const MAX_INPUT_BYTES = 64 * 1024;

/** Strict UTF-8 decoding: invalid bytes throw. */
const UTF8 = new TextDecoder("utf-8", { fatal: true });

/**
 * A small deterministic PRNG (mulberry32).
 *
 * @param seed - The seed.
 * @returns A function giving floats in `[0, 1)`.
 */
function prng(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * Runs a reader twice.
 *
 * @param reader - The reader.
 * @returns Its result, or `undefined` when it refused.
 */
function read<T>(reader: () => T): T | undefined {
  const once = (): { value: T } | { error: string } => {
    try {
      return { value: reader() };
    } catch (err) {
      assert.ok(
        err instanceof PluginError,
        `unexpected error: ${err instanceof Error ? err.stack : String(err)}`,
      );
      assert.equal(err.code, "unavailable");
      return { error: err.message };
    }
  };
  const first = once();
  assert.deepEqual(once(), first, "not deterministic");
  return "value" in first ? first.value : undefined;
}

/**
 * Checks a link the host may follow.
 *
 * @param link - The link, if any.
 */
function checkLink(link: string | undefined): void {
  if (link === undefined) return;
  const [, host] = /^https:\/\/([a-z0-9.-]+)\//.exec(link) ?? [];
  assert.ok(host !== undefined, `not a plain https link: ${link}`);
  assert.ok(/(^|\.)(librivox|archive)\.org$/.test(host), `a foreign host: ${link}`);
}

/**
 * Checks where a file is downloaded from.
 *
 * @param item - Its item.
 * @param name - Its name.
 */
function checkFile(item: string, name: string): void {
  const link = downloadUrl({ item, name });
  checkLink(link);
  const parts = new URL(link).pathname.split("/");
  assert.equal(parts.length, 4, `not one file of an item: ${link}`);
  assert.equal(parts[1], "download");
  assert.equal(parts[2], item);
  assert.equal(decodeURIComponent(parts[3] ?? ""), name);
}

/**
 * Checks LibriVox's answer.
 *
 * @param answer - The parsed JSON.
 */
function checkBooks(answer: unknown): void {
  const books = read(() => publishedBooks(answer));
  if (books === undefined) return;
  const given = new Set(
    ((answer as { books?: unknown[] }).books ?? []).map((item) =>
      String((item as { id?: unknown } | null)?.id).trim(),
    ),
  );
  const ids = books.map((book) => book.id);
  assert.equal(new Set(ids).size, ids.length, "an id twice");
  for (const book of books) {
    assert.match(book.id, /^[1-9][0-9]{0,8}$/);
    assert.ok(given.has(book.id), "an id the answer does not hold");
    assert.ok(book.seconds > 0);
    const hit = catalogHit(book, "fuzz");
    assert.equal(hit.productId, book.id);
    assert.notEqual(hit.title.trim(), "");
    for (const link of [hit.url, hit.coverUrl, hit.sampleUrl]) checkLink(link);
    const parts = book.sections.flatMap((section) => sectionPart(section, new Map(), "128") ?? []);
    for (const { item, mp3 } of parts) checkFile(item, mp3.name);
    let last = 0;
    for (const [at, { startMs }] of chapterMarkers(book.sections, []).entries()) {
      assert.ok(at === 0 ? startMs === 0 : startMs > last, "chapters out of order");
      last = startMs;
    }
  }
}

/**
 * Checks the Internet Archive's answer, as either kind.
 *
 * @param answer - The parsed JSON.
 */
function checkArchive(answer: unknown): void {
  for (const title of read(() => searchTitles(answer)) ?? []) assert.notEqual(title.trim(), "");
  for (const [name, mp3] of read(() => itemMp3s(answer)) ?? []) {
    assert.equal(mp3.name, name);
    checkFile("item", name);
    if (mp3.original !== undefined) checkFile("item", mp3.original);
    if (mp3.size !== undefined) assert.ok(Number.isSafeInteger(mp3.size) && mp3.size > 0);
    if (mp3.durationMs !== undefined) {
      assert.ok(Number.isSafeInteger(mp3.durationMs) && mp3.durationMs > 0);
    }
    if (mp3.md5 !== undefined) assert.match(mp3.md5, /^[0-9a-f]{32}$/);
  }
}

/** Values the mutator puts in place of others. */
const VALUES: unknown[] = [
  null,
  true,
  0,
  -1,
  1e300,
  0.5,
  "",
  " ",
  "0",
  "00:00",
  "99999999999999999999",
  "\ud800",
  "../x.mp3",
  "a/b.mp3",
  "a%2fb.mp3",
  "https://archive.org/download/i/%2e%2e.mp3",
  "https://archive.org/download/../x.mp3",
  "https://archive.org/download/i/a%2Fb.mp3",
  "https://archive.org/download/i/a%00.mp3",
  "https://archive.org@evil.example/download/i/a.mp3",
  "https://archive.org.evil.example/download/i/a.mp3",
  "http://www.archive.org:80/download/i/a b.mp3?x#y",
  "https://librivox.org:8443/a",
  "javascript:alert(1)",
  [],
  {},
];

/**
 * One mutation of a seed: a change to its JSON tree, or to one byte.
 *
 * @param seed - The seed.
 * @param random - The PRNG.
 * @returns The mutated input.
 */
function mutate(seed: Uint8Array, random: () => number): Uint8Array {
  const pick = <T>(items: readonly T[]): T => items[Math.floor(random() * items.length)] as T;
  const out = new Uint8Array(seed);
  let value: unknown;
  try {
    value = JSON.parse(UTF8.decode(seed)) as unknown;
  } catch {
    value = undefined;
  }
  const nodes: [Record<string, unknown>, string][] = [];
  const walk = (node: unknown): void => {
    if (typeof node !== "object" || node === null) return;
    for (const key of Object.keys(node)) {
      nodes.push([node as Record<string, unknown>, key]);
      walk((node as Record<string, unknown>)[key]);
    }
  };
  walk(value);
  if (nodes.length === 0 || random() < 0.3) {
    if (out.length > 0) out[Math.floor(random() * out.length)] = Math.floor(random() * 256);
    return out;
  }
  const [parent, key] = pick(nodes);
  if (random() < 0.15 && !Array.isArray(parent)) delete parent[key];
  else parent[key] = structuredClone(random() < 0.2 ? pick(nodes)[0] : pick(VALUES));
  try {
    return new TextEncoder().encode(JSON.stringify(value));
  } catch {
    // The copy held its own parent.
    return out;
  }
}

/**
 * Replays a target's seeds and checks mutations of them.
 *
 * @param target - The target's name: its folder under `fuzz/`.
 * @param check - The oracle.
 */
function run(target: string, check: (answer: unknown) => void): void {
  const one = (bytes: Uint8Array): void => {
    if (bytes.length > MAX_INPUT_BYTES) return;
    let answer: unknown;
    try {
      answer = JSON.parse(UTF8.decode(bytes)) as unknown;
    } catch {
      return;
    }
    check(answer);
  };
  const dir = new URL(`../fuzz/${target}/`, import.meta.url);
  const corpus = readdirSync(dir)
    .sort()
    .map((name): [string, Uint8Array] => [name, readFileSync(new URL(name, dir))]);
  assert.ok(corpus.length >= 5, "the seed corpus is present");
  for (const [, bytes] of corpus) one(bytes);
  const random = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const [name, seed] = corpus[Math.floor(random() * corpus.length)] as [string, Uint8Array];
    let input = mutate(seed, random);
    if (random() < 0.3) input = mutate(input, random);
    try {
      one(input);
    } catch (err) {
      const text = JSON.stringify(new TextDecoder().decode(input));
      assert.fail(
        `FUZZ_SEED=${SEED} iteration ${i} (from ${name}) input ${text}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }
}

test("librivox_books seeds and their mutations hold the oracle", () => {
  run("librivox_books", checkBooks);
});

test("librivox_archive seeds and their mutations hold the oracle", () => {
  run("librivox_archive", checkArchive);
});

test("named seeds keep their meaning", () => {
  const answer = (target: string, name: string): unknown =>
    JSON.parse(readFileSync(new URL(`../fuzz/${target}/${name}`, import.meta.url), "utf8"));
  const books = (name: string) => publishedBooks(answer("librivox_books", name));
  assert.equal(books("live_book")[0]?.sections[0]?.file?.item, "count_monte_cristo_0711_librivox");
  assert.equal(books("live_two").length, 2);
  assert.equal(books("numeric_id")[0]?.id, "47");
  assert.equal(books("duplicate_id").length, 1);
  assert.equal(books("no_cover")[0]?.cover, undefined);
  assert.equal(books("regression_link_port")[0]?.cover, undefined);
  for (const none of [
    "not_found",
    "unfinished",
    "leading_zero_id",
    "wrong_types",
    "foreign_links",
  ]) {
    assert.deepEqual(books(none), [], none);
  }
  for (const name of ["listen_url_traversal", "listen_url_bad_escape"]) {
    assert.equal(books(name)[0]?.sections[0]?.file, undefined, name);
  }
  // A link cannot carry a lone surrogate, so its parser replaced it.
  assert.equal(books("lone_surrogate")[0]?.sections[0]?.file?.name, "\ufffd.mp3");
  const mp3s = (name: string) => itemMp3s(answer("librivox_archive", name));
  assert.equal(mp3s("live_item").size, 4);
  assert.equal(mp3s("unknown_item").size, 0);
  assert.deepEqual([...mp3s("path_names").values()], [{ name: "ok.mp3" }]);
  assert.deepEqual(
    [...mp3s("odd_lengths").values()].map((mp3) => mp3.durationMs),
    [undefined, 3_723_000, undefined, undefined],
  );
  assert.throws(() => mp3s("files_not_list"), { code: "unavailable" });
  assert.ok(searchTitles(answer("librivox_archive", "search")).length > 0);
});
