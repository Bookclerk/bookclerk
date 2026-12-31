// The visit boundary (fuzzing ADR decision 6): seed corpus replay
// (`corpus/visit/`) and seeded mutation against an oracle written without
// visits.ts's own patterns.
//
// parseVisit reads what the other Workers pass over their service binding,
// whose country and language come from visitors' requests. Its result names
// the rows of `visits` that grow, so no text a visitor chose may get
// through. Inputs are JSON text, parsed here into the value the RPC call
// would carry.

import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";
import { parseVisit } from "./visits.ts";

const UPPER = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const LOWER = UPPER.toLowerCase();

/** Language codes that appear with a script or region. */
const SPLIT = ["zh-Hans", "zh-Hant", "pt-BR", "pt-PT"];

/**
 * Oracle for the country counted.
 *
 * @param v - The country sent.
 * @returns It when it is an uppercase letter and an uppercase letter or
 *   digit, else `XX`.
 */
function oracleCountry(v: unknown): string {
  return typeof v === "string" &&
    v.length === 2 &&
    UPPER.includes(v.charAt(0)) &&
    `${UPPER}0123456789`.includes(v.charAt(1))
    ? v
    : "XX";
}

/**
 * Oracle for the language counted: a short code that agrees with the tag's
 * own first subtag.
 *
 * @param sent - The language sent.
 * @param got - The language counted.
 * @param label - Input name for failure messages.
 */
function checkLanguage(sent: unknown, got: string, label: string): void {
  if (got === "und") return;
  assert.ok(typeof sent === "string" && sent.length <= 35, label);
  const short = (got.length === 2 || got.length === 3) && [...got].every((c) => LOWER.includes(c));
  assert.ok(short || SPLIT.includes(got), label);
  // Canonicalizing may replace an old or longer code (`iw` is `he`), so the
  // comparison goes through the runtime's own canonical form.
  const [canonical = ""] = Intl.getCanonicalLocales(sent);
  assert.equal(got.split("-")[0], canonical.split("-")[0], label);
}

/**
 * Oracle for parseVisit.
 *
 * @param value - The visit value.
 * @param label - Input name for failure messages.
 */
function check(value: unknown, label: string): void {
  const got = parseVisit(value);
  const obj =
    value !== null && typeof value === "object" && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : null;
  const ok =
    obj !== null &&
    Object.keys(obj).sort().join(",") === "country,language,site" &&
    ["website", "demo", "sign-in", "reports"].some((s) => s === obj["site"]);
  if (!ok || got === null) {
    assert.equal(got, null, label);
    assert.ok(!ok, label);
    return;
  }
  assert.deepEqual(Object.keys(got).sort(), ["country", "language", "site"], label);
  assert.equal(got.site, obj["site"], label);
  assert.equal(got.country, oracleCountry(obj["country"]), label);
  checkLanguage(obj["language"], got.language, label);
}

/**
 * The value an input's JSON text carries, or the text itself when it is not JSON.
 *
 * @param text - Input.
 * @returns The value.
 */
function valueOf(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
}

const FRAGMENTS = [
  "{",
  "}",
  "[",
  ",",
  ":",
  '"',
  "null",
  "1",
  '"site":',
  '"country":',
  '"language":',
  '"website"',
  '"sign-in"',
  '"__proto__":{}',
  "toString",
  "-",
  "-x-",
  "und",
  "zh",
  "pt",
  "Hant",
  "BR",
  "iw",
  "*",
  "é",
  "a".repeat(40),
];

describe("parseVisit", () => {
  it("replays the seed corpus", () => {
    for (const [name, raw] of seeds("visit")) check(valueOf(raw), name);
    const counted: Record<string, [string, string]> = {
      "website.json": ["DE", "de"],
      "demo_nulls.json": ["XX", "und"],
      "tor.json": ["T1", "zh-Hant"],
      "portuguese.json": ["AO", "pt-PT"],
      "undetermined_region.json": ["BR", "und"],
      "private_tag.json": ["US", "en"],
      "star.json": ["US", "und"],
      "lower_country.json": ["XX", "de"],
      "long_tag.json": ["DE", "und"],
    };
    for (const [name, want] of Object.entries(counted)) {
      const got = parseVisit(valueOf(seed("visit", name)));
      assert.deepEqual([got?.country, got?.language], want, name);
    }
    for (const off of [
      "extra_field.json",
      "unknown_site.json",
      "inherited_site.json",
      "missing_language.json",
      "array.json",
    ])
      assert.equal(parseVisit(valueOf(seed("visit", off))), null, off);
    for (const v of [null, undefined, 7, "website", {}, []]) check(v, String(v));
  });

  it("holds the oracle under seeded mutation", () => {
    const all = seeds("visit").map(([, raw]) => raw);
    const rand = rng(20261230);
    for (let n = 0; n < 6000; n++) {
      const input = mutate(rand, choose(rand, all), FRAGMENTS);
      check(valueOf(input), `iteration ${n}: ${JSON.stringify(input).slice(0, 300)}`);
    }
  });
});
