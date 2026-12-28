// Edition claims: seed corpus replay and seeded mutation fuzzing.
//
// The body is untrusted input (fuzzing ADR decision 6): what two of them
// state is published to every library. Every claim parseClaimRequest accepts
// must pass an independent reading of the format's limits, be filed under a
// normalized identifier and read back from its stored text the same; a claim
// that fails is refused by itself, in its place; a body built only from
// plainly valid values must be accepted whole.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  claimSubject,
  claimText,
  FACT_NAMES,
  MAX_CLAIM_AUTHORS,
  MAX_CLAIM_BODY,
  MAX_CLAIM_IDS,
  MAX_CLAIM_MINUTES,
  MAX_CLAIM_NAME,
  MAX_CLAIM_NARRATORS,
  MAX_CLAIM_POSITION,
  MAX_CLAIMS,
  MAX_CLAIM_SERIES,
  MAX_CLAIM_TITLE,
  MAX_FACTS_JSON,
  parseClaimRequest,
  readFacts,
  statementJson,
  type EditionClaim,
  type Statement,
} from "./edition-claim.ts";
import { normalize } from "./identifiers.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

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
  "-",
  "null",
  "true",
  '"asin"',
  '"isbn"',
  '"libro"',
  '"librivox"',
  '"title":"x",',
  '"minutes":1,',
  '"minutes":1.5,',
  '"published":"2020",',
  '"language":"en-us",',
  '"narrators":["A"],',
  '"series":[{"name":"S"}],',
  '"abridged":true,',
  '"media":"print",',
  '"x":1,',
  "\\u0000",
  "\\ud83d",
  "\u00a0",
  "\u200b",
  "\u202e",
  "e\u0301",
];

/** Characters no accepted text may hold: controls, bidi and zero-width marks. */
const UNSEEN =
  /[\u0000-\u001f\u007f-\u009f\u00a0\u00ad\u200b\u200e\u200f\u2028-\u202e\u2060-\u2069\ufeff]/;

/**
 * Checks a text independently of claimText.
 *
 * @param text - The text.
 * @param max - Most characters.
 * @param label - Name for failure messages.
 */
function checkText(text: unknown, max: number, label: string): void {
  assert.ok(typeof text === "string" && text.length >= 1 && text.length <= max, `${label}: length`);
  assert.equal(text, text.trim(), `${label}: trimmed`);
  assert.equal(text, text.normalize("NFC"), `${label}: composed`);
  assert.ok(!UNSEEN.test(text) && !text.includes("  "), `${label}: plain text`);
  assert.equal(Buffer.from(text, "utf8").toString("utf8"), text, `${label}: whole characters`);
}

/**
 * Checks an accepted claim's invariants independently of the parser.
 *
 * @param claim - The claim.
 * @param label - Name for failure messages.
 */
function checkClaim(claim: EditionClaim, label: string): void {
  const [registry, ...name] = claim.source.split("/");
  assert.ok(["bookclerk", "npm", "cargo", "pypi"].includes(registry ?? ""), `${label}: registry`);
  assert.ok(name.length === 1 || (registry === "npm" && name.length === 2), `${label}: package`);
  assert.ok(!/[:\s#]/.test(claim.source) && !claim.source.includes(".."), `${label}: source`);

  assert.ok(claim.ids.length >= 1 && claim.ids.length <= MAX_CLAIM_IDS, `${label}: id count`);
  const names = claim.ids.map((id) => `${id.scheme}:${id.value}`);
  assert.equal(new Set(names).size, names.length, `${label}: no id twice`);
  for (const id of claim.ids) {
    assert.deepEqual(normalize(id.scheme, id.value), id, `${label}: ${id.value} is normalized`);
    assert.ok(!["oclc", "lccn", "olid", "librarything"].includes(id.scheme), `${label}: scheme`);
  }
  assert.ok(
    !names.some((n) => n.startsWith("librivox:")) ||
      claim.source === "bookclerk/bookclerk-plugin-source-librivox",
    `${label}: LibriVox's numbers are its plugin's`,
  );
  const leading =
    names.find((n) => n.startsWith("asin:")) ??
    names.find((n) => n.startsWith("isbn:")) ??
    [...names].sort()[0];
  assert.equal(claimSubject(claim), leading, `${label}: subject`);

  const { facts } = claim;
  for (const field of Object.keys(facts))
    assert.ok((FACT_NAMES as readonly string[]).includes(field), `${label}: ${field}`);
  assert.ok(JSON.stringify(facts).length <= MAX_FACTS_JSON, `${label}: size`);
  checkText(facts.title, MAX_CLAIM_TITLE, `${label} title`);
  if (facts.subtitle !== undefined) checkText(facts.subtitle, MAX_CLAIM_TITLE, `${label} subtitle`);
  if (facts.publisher !== undefined)
    checkText(facts.publisher, MAX_CLAIM_NAME, `${label} publisher`);
  for (const [people, most] of [
    [facts.authors, MAX_CLAIM_AUTHORS],
    [facts.narrators, MAX_CLAIM_NARRATORS],
  ] as const) {
    if (people === undefined) continue;
    assert.ok(people.length >= 1 && people.length <= most, `${label}: people`);
    for (const person of people) checkText(person, MAX_CLAIM_NAME, `${label} person`);
  }
  if (facts.series !== undefined) {
    assert.ok(facts.series.length >= 1 && facts.series.length <= MAX_CLAIM_SERIES, label);
    for (const { name: series, position } of facts.series) {
      checkText(series, MAX_CLAIM_NAME, `${label} series`);
      if (position !== undefined) checkText(position, MAX_CLAIM_POSITION, `${label} position`);
    }
  }
  if (facts.published !== undefined) {
    const [year = "", month = "01", day = "01", ...rest] = facts.published.split("-");
    assert.ok(rest.length === 0 && year.length === 4, `${label}: date`);
    assert.ok(Number(month) >= 1 && Number(month) <= 12 && month.length === 2, `${label}: month`);
    assert.ok(Number(day) >= 1 && Number(day) <= 31 && day.length === 2, `${label}: day`);
  }
  if (facts.minutes !== undefined)
    assert.ok(
      Number.isSafeInteger(facts.minutes) &&
        facts.minutes >= 1 &&
        facts.minutes <= MAX_CLAIM_MINUTES,
      `${label}: minutes`,
    );
  if (facts.language !== undefined)
    assert.equal(new Intl.Locale(facts.language).toString().toLowerCase(), facts.language, label);
  assert.ok(facts.abridged === undefined || typeof facts.abridged === "boolean", label);
  assert.ok([undefined, "audio", "ebook", "print"].includes(facts.media), label);

  // What is stored is what was read, and reading it again changes nothing.
  const stored = JSON.parse(statementJson(claim)) as Statement;
  assert.deepEqual(stored.facts, facts, `${label}: stored facts`);
  assert.deepEqual(readFacts(stored.facts), facts, `${label}: a fixed point`);
  assert.deepEqual(
    stored.ids.map((id) => id.join(":")),
    names,
    `${label}: stored ids`,
  );
}

/**
 * Parses a body and checks whatever it accepts.
 *
 * @param body - The body.
 * @param label - Name for failure messages.
 * @returns How many of its claims were accepted; 0 for a refused body.
 */
function check(body: string, label: string): number {
  const parsed = parseClaimRequest(body);
  if (!parsed.ok) return 0;
  assert.ok(body.length <= MAX_CLAIM_BODY, `${label}: within the cap`);
  assert.ok(parsed.claims.length >= 1 && parsed.claims.length <= MAX_CLAIMS, `${label}: count`);
  // An independent reading of the body finds the same number of claims.
  const listed = (JSON.parse(body) as { claims: unknown[] }).claims;
  assert.equal(parsed.claims.length, listed.length, `${label}: one entry per claim`);
  let accepted = 0;
  parsed.claims.forEach((claim, i) => {
    if ("fault" in claim) return;
    accepted++;
    checkClaim(claim, `${label} claim ${i}`);
    // An accepted claim's plain values are the ones the body wrote.
    const raw = listed[i] as { source: unknown; data: Record<string, unknown> };
    assert.equal(claim.source, raw.source, label);
    assert.deepEqual(Object.keys(claim.facts).sort(), Object.keys(raw.data).sort(), label);
    for (const field of ["published", "minutes", "language", "abridged", "media"] as const)
      assert.equal(claim.facts[field], raw.data[field], `${label} claim ${i}: ${field}`);
  });
  return accepted;
}

describe("edition claim fuzz", () => {
  it("replays the seed corpus", () => {
    const accepted = seeds("edition_claim")
      .filter(([name, text]) => check(text, name) > 0)
      .map(([name]) => name);
    assert.deepEqual(accepted, [
      "bare.json",
      "full.json",
      "librivox.json",
      "mixed.json",
      "scoped_package.json",
    ]);
    // A bad claim costs only itself.
    const mixed = parseClaimRequest(seed("edition_claim", "mixed.json"));
    assert.ok(mixed.ok);
    assert.deepEqual(
      mixed.claims.map((claim) => ("fault" in claim ? claim.fault : claim.facts.title)),
      ["Holes", "ids", "Le Petit Prince", "data"],
    );
  });

  it("files a claim under its ASIN, then its ISBN, then its store's id", () => {
    const parsed = parseClaimRequest(seed("edition_claim", "full.json"));
    assert.ok(parsed.ok);
    const [claim] = parsed.claims as EditionClaim[];
    assert.deepEqual(claim?.ids, [
      { scheme: "asin", value: "B0036I54I6" },
      { scheme: "isbn", value: "9780261102217" },
    ]);
    assert.equal(claimSubject({ ids: claim?.ids.slice(1) ?? [] }), "isbn:9780261102217");
    assert.equal(claimSubject({ ids: [] }), "");
  });

  it("spells one text one way", () => {
    assert.equal(claimText(" The\u00a0\tHobbit\u200b \n", 20), "The Hobbit");
    assert.equal(claimText("Cafe\u0301", 20), "Caf\u00e9");
    // The joiners Persian and some emoji need stay.
    assert.equal(claimText("می\u200cروم", 20), "می\u200cروم");
    assert.equal(claimText("a\ud83d", 20), undefined);
    assert.equal(claimText(" \u200b ", 20), undefined);
    assert.equal(claimText("x".repeat(21), 20), undefined);
    assert.equal(claimText(" ".repeat(90), 20), undefined);
    assert.equal(claimText(7, 20), undefined);
  });

  it("names why a body is refused", () => {
    // The body's own reason, or else its first claim's.
    const reason = (body: string): string => {
      const parsed = parseClaimRequest(body);
      if (!parsed.ok) return parsed.reason;
      const first = parsed.claims[0];
      return first !== undefined && "fault" in first ? first.fault : "ok";
    };
    const named = (name: string): string => reason(seed("edition_claim", name));
    const good = JSON.parse(seed("edition_claim", "full.json")) as {
      claims: { data: Record<string, unknown> }[];
    };
    const change = (fields: Record<string, unknown>): string =>
      reason(JSON.stringify({ v: 1, claims: [{ ...good.claims[0], ...fields }] }));
    const fact = (fields: Record<string, unknown>): string =>
      change({ data: { ...good.claims[0]?.data, ...fields } });
    assert.equal(reason(" ".repeat(MAX_CLAIM_BODY + 1)), "too_long");
    assert.equal(reason("{"), "json");
    assert.equal(reason("[]"), "shape");
    assert.equal(reason('{"v":1,"claims":{}}'), "shape");
    assert.equal(reason('{"v":1,"claims":[],"at":1}'), "shape");
    assert.equal(named("newer_version.json"), "version");
    assert.equal(named("no_claims.json"), "count");
    const many = Array.from({ length: MAX_CLAIMS + 1 }, () => good.claims[0]);
    assert.equal(reason(JSON.stringify({ v: 1, claims: many })), "count");
    assert.equal(reason(JSON.stringify({ v: 1, claims: many.slice(1) })), "ok");
    assert.equal(reason('{"v":1,"claims":[null]}'), "shape");
    assert.equal(change({ extra: 1 }), "shape");
    assert.equal(named("other_kind.json"), "kind");
    assert.equal(named("raw_plugin_key.json"), "source");
    assert.equal(change({ source: 7 }), "source");
    assert.equal(change({ source: "bookclerk/a/b" }), "source");
    assert.equal(named("looked_up_id.json"), "ids");
    assert.equal(change({ ids: [] }), "ids");
    assert.equal(change({ ids: "isbn" }), "ids");
    assert.equal(change({ ids: [["isbn"]] }), "ids");
    assert.equal(change({ ids: [["isbn", 9780261102217]] }), "ids");
    assert.equal(change({ ids: [["toString", "x"]] }), "ids");
    assert.equal(change({ ids: [["librarything", "12"]] }), "ids");
    assert.equal(change({ ids: [["asin", "B".repeat(200)]] }), "ids");
    const nine = Array.from({ length: MAX_CLAIM_IDS + 1 }, (_, i) => ["libro", String(i)]);
    assert.equal(change({ ids: nine }), "ids");
    assert.equal(change({ ids: nine.slice(1) }), "ok");
    assert.equal(named("with_description.json"), "data");
    assert.equal(named("bad_date.json"), "data");
    for (const bad of [
      { title: "" },
      { title: "x".repeat(MAX_CLAIM_TITLE + 1) },
      { authors: [] },
      { authors: "Tolkien" },
      { authors: ["a", 7] },
      { authors: new Array(MAX_CLAIM_AUTHORS + 1).fill("a") },
      { narrators: new Array(MAX_CLAIM_NARRATORS).fill("x".repeat(MAX_CLAIM_NAME)) },
      { minutes: 0 },
      { minutes: 1.5 },
      { minutes: "683" },
      { minutes: MAX_CLAIM_MINUTES + 1 },
      { language: "EN" },
      { language: "english" },
      { abridged: "no" },
      { media: "podcast" },
      { series: [{}] },
      { series: ["Middle-earth"] },
      { series: [{ name: "x", position: "" }] },
      { series: [{ name: "x", position: 1 }] },
      { series: [{ name: "x", place: "1" }] },
      { subtitle: null },
    ])
      assert.equal(fact(bad), "data", JSON.stringify(bad).slice(0, 80));
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("edition_claim");
    let accepted = 0;
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      if (check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`) > 0) accepted++;
    }
    assert.ok(accepted > 0 && accepted < 2500, `${accepted} accepted`);
  });

  it("accepts bodies built from valid values", () => {
    for (let s = 1; s <= 300; s++) {
      const rand = rng(s);
      const word = (): string =>
        choose(rand, ["The", "Hobbit", "Émile", "日本", "🐉", "a-b", "O'Neil"]);
      const words = (): string =>
        Array.from({ length: 1 + Math.floor(rand() * 6) }, word).join(" ");
      const some = <T>(value: () => T): T | undefined => (rand() < 0.5 ? value() : undefined);
      const people = (most: number): (() => string[]) => {
        return () => Array.from({ length: 1 + Math.floor(rand() * most) }, words);
      };
      const claims = Array.from({ length: 1 + Math.floor(rand() * MAX_CLAIMS) }, () => ({
        kind: "edition",
        source: choose(rand, ["bookclerk/store", "npm/@a/b", "npm/b.c", "cargo/x_y", "pypi/Z-1"]),
        ids: [
          ["libro", String(1 + Math.floor(rand() * 20_000))],
          ["isbn", "9780261102217"],
          ["asin", "B0036I54I6"],
        ].slice(Math.floor(rand() * 3)),
        data: {
          title: words(),
          subtitle: some(words),
          authors: some(people(MAX_CLAIM_AUTHORS)),
          narrators: some(people(20)),
          publisher: some(words),
          published: some(() => choose(rand, ["1937", "1937-09", "1937-09-21"])),
          minutes: some(() => 1 + Math.floor(rand() * MAX_CLAIM_MINUTES)),
          language: some(() => choose(rand, ["en", "pt-br", "zh-hant", "fil"])),
          abridged: some(() => rand() < 0.5),
          media: some(() => choose(rand, ["audio", "ebook", "print"])),
          series: some(() => [{ name: words(), position: "2.5" }, { name: words() }]),
        },
      }));
      assert.equal(
        check(JSON.stringify({ v: 1, claims }), `seed ${s}`),
        claims.length,
        `seed ${s}`,
      );
    }
  });
});
