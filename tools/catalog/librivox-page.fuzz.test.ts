// LibriVox feed pages: seed corpus replay and seeded mutation fuzzing.
//
// The feed is bytes the catalog did not produce, so parseLibrivoxPage is an
// untrusted-input boundary (fuzzing ADR decision 6). It must never throw,
// accept exactly the pages an independent reading accepts, keep exactly the
// finished books of them, and take every fact from where the feed says it.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  MAX_CREDITS,
  PAGE_BOOKS,
  parseLibrivoxPage,
  type LibrivoxBook,
  type LibrivoxPerson,
} from "./librivox-feed.ts";
import { MAX_TEXT } from "./ol-dump.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "[",
  "]",
  "{",
  "}",
  ":",
  "0",
  "-1",
  "1.5",
  "null",
  " (version 3)",
  " (Dramatic Reading)",
  " (version 4, dramatic reading)",
  "(version 1)",
  '"totaltimesecs": 1e99',
  '"playtime": "0x10"',
  '"sections": 4',
  '"authors": [null, {}]',
  "https://www.gutenberg.org/ebooks/0",
  "https://www.gutenberg.org/cache/epub/1184/pg1184.txt",
  "c. 9 BCE",
  "\\ud800",
  "x".repeat(2100),
];

/** What the oracle reads of a book it expects to be kept. */
type Raw = Record<string, unknown>;

/**
 * Whether a value is a plain JSON object.
 *
 * @param v - The value.
 * @returns True for an object that is not an array or null.
 */
function isObject(v: unknown): v is Raw {
  return Object.prototype.toString.call(v) === "[object Object]";
}

/**
 * Whether text is a number of one to nine digits with no leading zero.
 *
 * @param v - The value.
 * @returns True for such text, spaces around it aside.
 */
function isNumber(v: unknown): v is string {
  if (typeof v !== "string") return false;
  const s = v.trim();
  return s.length > 0 && s.length < 10 && s[0] !== "0" && [...s].every((c) => c >= "0" && c <= "9");
}

/**
 * Whether a value is text with something in it.
 *
 * @param v - The value.
 * @returns True for a string that is not blank.
 */
function hasText(v: unknown): v is string {
  return typeof v === "string" && v.trim().length > 0;
}

/**
 * A length as the feed writes it, a whole number or its digits.
 *
 * @param v - The value.
 * @returns The seconds, 0 for anything else or past 1,000 hours.
 */
function lengthOf(v: unknown): number {
  let n = NaN;
  if (typeof v === "number") n = v;
  else if (typeof v === "string") {
    const s = v.trim();
    if (s !== "" && s.length <= 7 && [...s].every((c) => c >= "0" && c <= "9")) n = parseInt(s, 10);
  }
  return n % 1 === 0 && n >= 1 && n <= 1000 * 3600 ? n : 0;
}

/**
 * Checks a list of people: numbered, named, capped and each once.
 *
 * @param people - What the parser kept.
 * @param raw - The feed's list.
 * @param field - The field that holds a person's number.
 * @param label - Name for failures.
 */
function checkPeople(
  people: readonly LibrivoxPerson[],
  raw: unknown,
  field: string,
  label: string,
): void {
  assert.ok(people.length <= MAX_CREDITS, `${label}: people within cap`);
  assert.equal(new Set(people.map((p) => p.id)).size, people.length, `${label}: people once`);
  const numbers = (Array.isArray(raw) ? (raw as unknown[]) : [])
    .filter(isObject)
    .map((p) => p[field])
    .filter(isNumber)
    .map((n) => n.trim());
  for (const p of people) {
    assert.ok(numbers.includes(p.id), `${label}: person ${p.id} is in the feed`);
    assert.ok(p.name.length > 0 && p.name.length <= MAX_TEXT, `${label}: name within cap`);
    assert.equal(p.name, p.name.trim(), `${label}: name trimmed`);
  }
}

/**
 * Checks one kept book against its entry of the feed.
 *
 * @param book - What the parser kept.
 * @param raw - The entry.
 * @param label - Name for failures.
 */
function checkBook(book: LibrivoxBook, raw: Raw, label: string): void {
  assert.equal(book.id, (raw["id"] as string).trim(), `${label}: number`);
  assert.equal(book.seconds, lengthOf(raw["totaltimesecs"]), `${label}: length`);
  const title = (raw["title"] as string).trim();
  // The title is the feed's without the marks at its end, perhaps with an
  // article of the page's address before it.
  assert.ok(book.title.length > 0, `${label}: title`);
  const words = book.title.split(" ");
  const bare = title.startsWith(book.title) ? book.title : words.slice(1).join(" ");
  assert.ok(title.startsWith(bare), `${label}: title is the feed's`);
  if (bare !== book.title)
    assert.ok(
      String(raw["url_librivox"]).includes(`librivox.org/${words[0]?.toLowerCase()}-`),
      `${label}: article is the address's`,
    );
  const cut = title.length > MAX_TEXT ? "" : title.slice(bare.length).toLowerCase();
  assert.equal(book.dramatic, cut.includes("dramatic reading)"), `${label}: dramatic`);
  if (book.version !== undefined)
    assert.ok(
      /\((version|ver|v)/.test(cut) && cut.includes(String(book.version)),
      `${label}: mark`,
    );
  if (book.gutenberg !== undefined) {
    assert.ok(isNumber(book.gutenberg), `${label}: Gutenberg number`);
    assert.match(String(raw["url_text_source"]).toLowerCase(), /gutenberg\.org\//, label);
    assert.ok(String(raw["url_text_source"]).includes(book.gutenberg), label);
  }
  if (book.archive !== undefined)
    assert.ok(String(raw["url_iarchive"]).includes(`/details/${book.archive}`), `${label}: item`);
  if (book.textYear !== undefined)
    assert.equal(book.textYear, String(raw["copyright_year"]).trim(), `${label}: year`);
  checkPeople(book.authors, raw["authors"], "id", `${label}: authors`);
  checkPeople(book.translators, raw["translators"], "id", `${label}: translators`);
  assert.equal(new Set(book.genres).size, book.genres.length, `${label}: genres once`);
  // Every section stays, so the chapters after one keep their place.
  const sections = (Array.isArray(raw["sections"]) ? (raw["sections"] as unknown[]) : []).filter(
    isObject,
  );
  assert.equal(book.sections.length, sections.length, `${label}: sections`);
  book.sections.forEach((section, i) => {
    assert.equal(section.seconds, lengthOf(sections[i]?.["playtime"]), `${label}: section ${i}`);
    assert.ok(section.title.length <= MAX_TEXT, `${label}: section title within cap`);
    checkPeople(section.readers, sections[i]?.["readers"], "reader_id", `${label}: readers`);
  });
}

/**
 * Checks one page against the oracle.
 *
 * @param text - The page.
 * @param label - Name for failures.
 */
function check(text: string, label: string): void {
  const page = parseLibrivoxPage(text);
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    assert.equal(page, undefined, `${label}: not JSON`);
    return;
  }
  const raw = isObject(value) ? value["books"] : undefined;
  if (!Array.isArray(raw) || raw.length > PAGE_BOOKS) {
    assert.equal(page, undefined, `${label}: not a page`);
    return;
  }
  assert.ok(page !== undefined, `${label}: a page`);
  const finished = (raw as unknown[]).filter(
    (b): b is Raw =>
      isObject(b) &&
      isNumber(b["id"]) &&
      hasText(b["title"]) &&
      hasText(b["url_librivox"]) &&
      lengthOf(b["totaltimesecs"]) > 0,
  );
  assert.equal(page.books.length, finished.length, `${label}: finished books`);
  assert.equal(page.skipped, raw.length - finished.length, `${label}: skipped`);
  page.books.forEach((book, i) => checkBook(book, finished[i] ?? {}, `${label} book ${i}`));
}

describe("parseLibrivoxPage fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("librivox_page")) {
      assert.ok(parseLibrivoxPage(text) !== undefined, `${name} is a page`);
      check(text, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("librivox_page");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
