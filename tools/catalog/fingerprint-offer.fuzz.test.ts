// Fingerprint offers: seed corpus replay and seeded mutation fuzzing.
//
// The body is untrusted input (fuzzing ADR decision 6): it decides which
// prints the catalog asks a key to upload and what they are filed under.
// Every offer parseOfferRequest accepts must pass an independent reading of
// its limits, hold only identifiers that are fixed points of normalization,
// and name its subjects in one spelling; an offer that fails is refused by
// itself, in its place; a body built only from plainly valid values must be
// accepted whole.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  MAX_OFFER_BODY,
  MAX_OFFER_IDS,
  MAX_OFFERS,
  MAX_PARTS,
  offerSubjects,
  parseOfferRequest,
  type Offer,
} from "./fingerprint-offer.ts";
import { normalize } from "./identifiers.ts";
import { MAX_PRINT_HASHES } from "./prints.ts";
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
  "9",
  "-",
  "null",
  '"isbn"',
  '"asin"',
  '"parts":0',
  '"x":1,',
  "e9",
  ".5",
  " ",
];

/**
 * Checks an accepted offer's invariants independently of the parser.
 *
 * @param offer - The offer.
 * @param label - Name for failure messages.
 */
function checkOffer(offer: Offer, label: string): void {
  assert.ok(offer.ids.length >= 1 && offer.ids.length <= MAX_OFFER_IDS, `${label}: id count`);
  const names = offer.ids.map((id) => `${id.scheme}:${id.value}`);
  assert.deepEqual(names, [...new Set(names)].sort(), `${label}: ids sorted, no duplicates`);
  for (const id of offer.ids)
    assert.deepEqual(normalize(id.scheme, id.value), id, `${label}: ${id.value} is normalized`);
  for (const n of [offer.part, offer.parts, offer.hashes, offer.durationMs])
    assert.ok(Number.isSafeInteger(n) && n >= 0, `${label}: whole numbers`);
  assert.ok(offer.parts >= 1 && offer.parts <= MAX_PARTS && offer.part < offer.parts, label);
  assert.ok(offer.hashes >= 1 && offer.hashes <= MAX_PRINT_HASHES, `${label}: hashes`);
  // A hash every 1,365 samples at 11,025 Hz, give or take ten seconds and
  // the rounding of that interval to whole microseconds.
  const spanned = (offer.hashes * 1365) / 11025;
  assert.ok(Math.abs(offer.durationMs / 1000 - spanned) <= 11.5, `${label}: length`);
  const digest = Buffer.from(offer.digest, "base64url");
  assert.ok(digest.length === 32 && digest.toString("base64url") === offer.digest, label);
  const subjects = offerSubjects(offer);
  assert.deepEqual(
    subjects,
    names.map((name) => `${name}#${offer.part}/${offer.parts}`),
    `${label}: subjects`,
  );
}

/**
 * Parses a body and checks whatever it accepts.
 *
 * @param body - The body.
 * @param label - Name for failure messages.
 * @returns How many of its offers were accepted; 0 for a refused body.
 */
function check(body: string, label: string): number {
  const parsed = parseOfferRequest(body);
  if (!parsed.ok) return 0;
  assert.ok(body.length <= MAX_OFFER_BODY, `${label}: within the cap`);
  assert.ok(parsed.offers.length >= 1 && parsed.offers.length <= MAX_OFFERS, `${label}: count`);
  // An independent reading of the body finds the same number of offers.
  const listed = (JSON.parse(body) as { offers: unknown[] }).offers;
  assert.equal(parsed.offers.length, listed.length, `${label}: one entry per offer`);
  let accepted = 0;
  parsed.offers.forEach((offer, i) => {
    if ("fault" in offer) return;
    accepted++;
    checkOffer(offer, `${label} offer ${i}`);
    // An accepted offer's own numbers are the ones the body wrote.
    const raw = listed[i] as Record<string, unknown>;
    assert.deepEqual(
      [offer.part, offer.parts, offer.digest, offer.hashes, offer.durationMs],
      [raw["part"], raw["parts"], raw["digest"], raw["hashes"], raw["duration_ms"]],
      `${label} offer ${i}: fields`,
    );
  });
  return accepted;
}

describe("fingerprint offer fuzz", () => {
  it("replays the seed corpus", () => {
    const accepted = seeds("fingerprint_offer")
      .filter(([name, text]) => check(text, name) > 0)
      .map(([name]) => name);
    assert.deepEqual(accepted, ["mixed.json", "one.json", "two_parts.json"]);
    // A bad offer costs only itself.
    const mixed = parseOfferRequest(seed("fingerprint_offer", "mixed.json"));
    assert.ok(mixed.ok);
    assert.deepEqual(
      mixed.offers.map((offer) => ("fault" in offer ? offer.fault : "ok")),
      ["ok", "ids", "ok"],
    );
  });

  it("normalizes identifiers and drops repeats", () => {
    const parsed = parseOfferRequest(seed("fingerprint_offer", "two_parts.json"));
    assert.ok(parsed.ok);
    // The ISBN-10 and its ISBN-13 are one identifier.
    const second = parsed.offers[1] as Offer;
    assert.deepEqual(second.ids, [{ scheme: "isbn", value: "9780261102217" }]);
    assert.deepEqual(offerSubjects(second), ["isbn:9780261102217#1/2"]);
  });

  it("names why a body is refused", () => {
    // The body's own reason, or else its first offer's.
    const reason = (body: string): string => {
      const parsed = parseOfferRequest(body);
      if (!parsed.ok) return parsed.reason;
      const first = parsed.offers[0];
      return first !== undefined && "fault" in first ? first.fault : "ok";
    };
    const named = (name: string): string => reason(seed("fingerprint_offer", name));
    const good = JSON.parse(seed("fingerprint_offer", "one.json")) as { offers: object[] };
    const change = (fields: Record<string, unknown>): string =>
      reason(JSON.stringify({ v: 1, offers: [{ ...good.offers[0], ...fields }] }));
    assert.equal(reason(" ".repeat(MAX_OFFER_BODY + 1)), "too_long");
    assert.equal(reason("{"), "json");
    assert.equal(reason("[]"), "shape");
    assert.equal(reason('{"v":1,"offers":{}}'), "shape");
    assert.equal(reason('{"v":2,"offers":[]}'), "version");
    assert.equal(named("no_offers.json"), "count");
    const many = Array.from({ length: MAX_OFFERS + 1 }, () => good.offers[0]);
    assert.equal(reason(JSON.stringify({ v: 1, offers: many })), "count");
    assert.equal(reason(JSON.stringify({ v: 1, offers: many.slice(1) })), "ok");
    assert.equal(change({ extra: 1 }), "shape");
    assert.equal(named("bad_isbn.json"), "ids");
    assert.equal(named("unknown_scheme.json"), "ids");
    assert.equal(change({ ids: [] }), "ids");
    assert.equal(change({ ids: [["isbn"]] }), "ids");
    assert.equal(change({ ids: [["isbn", 9780261102217]] }), "ids");
    assert.equal(change({ ids: [["toString", "x"]] }), "ids");
    assert.equal(change({ ids: [["isbn", "9".repeat(65)]] }), "ids");
    assert.equal(named("part_past_parts.json"), "part");
    assert.equal(change({ parts: MAX_PARTS + 1 }), "part");
    assert.equal(change({ part: -1 }), "part");
    assert.equal(named("other_algorithm.json"), "algorithm");
    assert.equal(named("short_digest.json"), "digest");
    assert.equal(change({ digest: 7 }), "digest");
    assert.equal(change({ hashes: 0 }), "length");
    assert.equal(change({ hashes: MAX_PRINT_HASHES + 1 }), "length");
    assert.equal(named("duration_off.json"), "length");
    assert.equal(change({ duration_ms: "49524" }), "length");
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("fingerprint_offer");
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
      const offers = Array.from({ length: 1 + Math.floor(rand() * MAX_OFFERS) }, () => {
        const parts = 1 + Math.floor(rand() * MAX_PARTS);
        const hashes = 1 + Math.floor(rand() * MAX_PRINT_HASHES);
        return {
          ids: [
            ["librivox", String(1 + Math.floor(rand() * 20_000))],
            ["isbn", "9780261102217"],
          ].slice(0, 1 + Math.floor(rand() * 2)),
          part: Math.floor(rand() * parts),
          parts,
          algorithm: "chromaprint-1",
          digest: Buffer.from(Array.from({ length: 32 }, () => Math.floor(rand() * 256))).toString(
            "base64url",
          ),
          hashes,
          duration_ms: Math.round(hashes * 123.81) + Math.floor(rand() * 9000),
        };
      });
      assert.equal(
        check(JSON.stringify({ v: 1, offers }), `seed ${s}`),
        offers.length,
        `seed ${s}`,
      );
    }
  });
});
