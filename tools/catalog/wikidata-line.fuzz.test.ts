// Wikidata dump lines: seed corpus replay and seeded mutation fuzzing.
//
// The Wikidata dump is bytes the catalog did not produce, so
// parseEntityLine is an untrusted-input boundary (fuzzing ADR decision 6).
// Every line must yield an entity or a skip reason without throwing. Each
// entity is checked against an independent reading of the same JSON: its
// id, its authors and its identifiers are re-derived by a separate walk,
// every string and list stays inside its caps, and every other value has
// its one spelling. The text checks are checked too: entityIdHint never
// names another id than the parser, and parseBookLine keeps only books.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { normalize, type Identifier } from "./identifiers.ts";
import { MAX_ITEMS, MAX_TEXT } from "./ol-dump.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";
import {
  entityIdHint,
  EXTERNAL_IDS,
  FORMATS,
  mayBeBook,
  mayBeLibrivoxPerson,
  parseBookLine,
  parseEntityLine,
  type WikidataEntity,
} from "./wikidata-dump.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  "{",
  "}",
  "[",
  "]",
  ",",
  ":",
  "null",
  '"deprecated"',
  '"preferred"',
  '"somevalue"',
  '"P648"',
  '"P212"',
  '"P957"',
  '"P50"',
  '"P2034"',
  '"P1899"',
  '"P629"',
  '"tolkienjrr"',
  '"P1545"',
  '"OL1W"',
  '"0306406152"',
  '"Q0"',
  '"Q42"',
  '"id":"Q7"',
  '"type":"property"',
  '"precision":7',
  '"+0000-00-00T00:00:00Z"',
  '"-0500-01-01T00:00:00Z"',
  '"\\u0050648"',
  "\ud800",
  "x".repeat(2100),
];

/** A Wikidata item id. */
const ID = /^Q[1-9]\d{0,11}$/;

/**
 * Whether a value is a plain JSON object.
 *
 * @param v - The value.
 * @returns True for an object.
 */
function isObject(v: unknown): v is Record<string, unknown> {
  return Object.prototype.toString.call(v) === "[object Object]";
}

/**
 * The values of a property's usable statements, read independently.
 *
 * @param claims - The entity's claims.
 * @param p - The property.
 * @returns The data values, in order.
 */
function valuesOf(claims: Record<string, unknown>, p: string): unknown[] {
  const raw = Object.keys(claims).includes(p) ? claims[p] : undefined;
  if (!Array.isArray(raw)) return [];
  return raw
    .filter(
      (s): s is Record<string, unknown> =>
        isObject(s) &&
        s["rank"] !== "deprecated" &&
        isObject(s["mainsnak"]) &&
        s["mainsnak"]["snaktype"] === "value" &&
        isObject(s["mainsnak"]["datavalue"]),
    )
    .slice(0, MAX_ITEMS * 4)
    .map(
      (s) =>
        ((s["mainsnak"] as Record<string, unknown>)["datavalue"] as Record<string, unknown>)[
          "value"
        ],
    );
}

/**
 * First distinct items of a list, capped.
 *
 * @param items - The items.
 * @returns At most MAX_ITEMS distinct items, in order.
 */
function firstDistinct(items: string[]): string[] {
  return [...new Set(items)].slice(0, MAX_ITEMS);
}

/**
 * Checks one entity's caps and spellings.
 *
 * @param e - The entity.
 * @param label - Name for failures.
 */
function checkShape(e: WikidataEntity, label: string): void {
  for (const s of [e.label, e.wikipedia])
    if (s !== undefined) assert.ok(s.length > 0 && s.length <= MAX_TEXT, `${label}: text cap`);
  for (const l of [
    e.instanceOf,
    e.authors,
    e.genres,
    e.awards,
    e.viaf,
    e.isni,
    e.series,
    e.pseudonyms,
  ]) {
    assert.ok(l.length <= MAX_ITEMS, `${label}: list cap`);
  }
  for (const q of [...e.instanceOf, ...e.authors, ...e.genres, ...e.awards])
    assert.match(q, ID, `${label}: item id`);
  for (const s of e.series) {
    assert.match(s.qid, ID, `${label}: series id`);
    if (s.ordinal !== undefined) assert.ok(s.ordinal.length > 0 && s.ordinal.length <= 16);
  }
  for (const v of e.viaf) assert.match(v, /^[1-9]\d{0,21}$/, `${label}: viaf`);
  for (const v of e.isni) assert.match(v, /^\d{15}[\dX]$/, `${label}: isni`);
  for (const v of e.pseudonyms)
    assert.ok(v.length > 0 && v.length <= MAX_TEXT, `${label}: pseudonym cap`);
  if (e.published !== undefined)
    assert.match(e.published, /^\d{4}(-\d{2}(-\d{2})?)?$/, `${label}: date`);
  const keys = e.identifiers.map((i) => `${i.scheme}:${i.value}`);
  assert.equal(new Set(keys).size, keys.length, `${label}: identifiers distinct`);
  for (const i of e.identifiers) {
    assert.ok(i.scheme === "isbn" || i.scheme === "olid", `${label}: scheme`);
    assert.equal(normalize(i.scheme, i.value)?.value, i.value, `${label}: normalized`);
  }
}

/**
 * How many of an entity's identifiers mark a book: ISBNs, Open Library
 * edition or work ids and Project Gutenberg numbers.
 *
 * @param e - The entity.
 * @returns The count.
 */
function bookIds(e: WikidataEntity): number {
  return (
    e.identifiers.filter((i) => i.scheme === "isbn" || /[MW]$/.test(i.value)).length +
    (e.external ?? []).filter(([scheme]) => scheme === "gutenberg").length
  );
}

/**
 * Checks one line against the independent reading.
 *
 * @param line - The line.
 * @param label - Name for failures.
 */
function check(line: string, label: string): void {
  const got = parseEntityLine(line);
  const hint = entityIdHint(line);
  if (!got.ok) {
    assert.ok(got.reason.length > 0, `${label}: reason`);
    assert.equal(parseBookLine(line), undefined, `${label}: not a book`);
    return;
  }
  const e = got.entity;
  checkShape(e, label);
  if (hint !== undefined) assert.equal(hint, e.qid, `${label}: hint`);
  const body = line.trim().replace(/,$/, "");
  const v = JSON.parse(body) as Record<string, unknown>;
  assert.equal(v["type"], "item", `${label}: type`);
  assert.equal(v["id"], e.qid, `${label}: id`);
  const claims = isObject(v["claims"]) ? v["claims"] : {};
  const items = (p: string): string[] =>
    valuesOf(claims, p).flatMap((x) =>
      isObject(x) && typeof x["id"] === "string" && ID.test(x["id"]) ? [x["id"]] : [],
    );
  assert.deepEqual(e.authors, firstDistinct(items("P50")), `${label}: authors`);
  const ids: Identifier[] = [];
  const add = (scheme: "olid" | "isbn", raw: unknown[]): void => {
    const kept: string[] = [];
    for (const x of raw) {
      const n = typeof x === "string" ? normalize(scheme, x) : undefined;
      if (n !== undefined && !kept.includes(n.value)) kept.push(n.value);
      if (kept.length >= MAX_ITEMS) break;
    }
    for (const value of kept)
      if (!ids.some((i) => i.scheme === scheme && i.value === value)) ids.push({ scheme, value });
  };
  add("olid", valuesOf(claims, "P648"));
  add("isbn", [...valuesOf(claims, "P212"), ...valuesOf(claims, "P957")]);
  assert.deepEqual(e.identifiers, ids, `${label}: identifiers`);
  // Links and other sites' ids are absent, not empty, when there are none.
  const some = <T>(l: T[]): T[] | undefined => (l.length === 0 ? undefined : l);
  assert.deepEqual(e.languages, some(firstDistinct(items("P407"))), `${label}: languages`);
  assert.deepEqual(e.translators, some(firstDistinct(items("P655"))), `${label}: translators`);
  const parents = firstDistinct(items("P629"));
  assert.equal(e.editionOf, parents.length === 1 ? parents[0] : undefined, `${label}: edition of`);
  assert.equal(e.editionOfSeveral === true, parents.length > 1, `${label}: of several`);
  const external = Object.entries(EXTERNAL_IDS).flatMap(([scheme, p]) => {
    const valid = scheme === "librarythingAuthor" ? /^[a-z0-9][a-z0-9-]{0,63}$/ : /^[1-9]\d{0,8}$/;
    const strings = valuesOf(claims, p).filter((x): x is string => typeof x === "string");
    const kept = firstDistinct(strings.filter((x) => valid.test(x))).slice(0, 8);
    return kept.map((x) => [scheme, x]);
  });
  assert.deepEqual(e.external, some(external), `${label}: other sites' ids`);
  if (external.some(([scheme]) => scheme?.startsWith("librivox")))
    assert.ok(mayBeLibrivoxPerson(line), `${label}: missed LibriVox person`);
  // A format only when every known one agrees; pages only when one count.
  const formats = new Set(
    firstDistinct(items("P437")).flatMap((q) => (FORMATS.has(q) ? [FORMATS.get(q)] : [])),
  );
  assert.equal(e.format, formats.size === 1 ? [...formats][0] : undefined, `${label}: format`);
  const counts = new Set(
    valuesOf(claims, "P1104").flatMap((x) => {
      const amount = isObject(x) ? x["amount"] : undefined;
      if (typeof amount !== "string") return [];
      const n = Number(amount);
      return /^\+?\d+$/.test(amount) && n >= 1 && n < 100_000 && !/^\+?0/.test(amount) ? [n] : [];
    }),
  );
  assert.equal(e.pages, counts.size === 1 ? [...counts][0] : undefined, `${label}: pages`);
  const book = parseBookLine(line);
  if (book !== undefined) {
    assert.ok(mayBeBook(line) && bookIds(e) > 0, `${label}: book`);
    assert.deepEqual(book, e, `${label}: same entity`);
  } else {
    assert.ok(!mayBeBook(line) || bookIds(e) === 0, `${label}: missed book`);
  }
}

describe("parseEntityLine fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("wikidata_line")) {
      assert.ok(parseEntityLine(text.trim()).ok, `${name} is accepted`);
      check(text.trim(), name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("wikidata_line");
    for (let s = 1; s <= 3000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text.trim(), FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
