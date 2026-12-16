// Sealed report lifetimes (sealed-meta.ts): seed corpus replay and seeded
// mutation fuzzing (fuzzing ADR decision 6) of the two inputs the Worker did
// not produce: the `X-Sealed-Meta` header of a workflow upload, and GitHub's
// repository advisory listing with its `Link` header, which decide whether a
// report is kept and until when. Each result is checked against an
// independent oracle written without the module's helpers.

import assert from "node:assert/strict";
import { describe, it } from "vitest";
import {
  MAX_DESCRIPTION_CHARS,
  MAX_META_CHARS,
  MAX_SIGNATURES,
  decodeAdvisoryPage,
  nextPageUrl,
  parseRecords,
  parseSealedMeta,
  trackRecords,
  type AdvisoryRecord,
} from "./sealed-meta.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

/** Characters a signature may hold. */
const HEX = "0123456789abcdef";

/** Characters of a GHSA ID segment. */
const GHSA_CHARS = "23456789cfghjmpqrvwx";

/**
 * Oracle: is this a 64-digit lowercase hex signature, by character walk.
 *
 * @param s - Any value.
 * @returns True for a signature.
 */
function isSignature(s: unknown): s is string {
  return typeof s === "string" && s.length === 64 && [...s].every((c) => HEX.includes(c));
}

/**
 * Oracle: is this a GHSA ID, by character walk.
 *
 * @param s - Any value.
 * @returns True for `GHSA-xxxx-xxxx-xxxx`.
 */
function isGhsa(s: unknown): s is string {
  if (typeof s !== "string" || s.length !== 19 || !s.startsWith("GHSA")) return false;
  for (let i = 4; i < 19; i++) {
    const c = s[i] ?? "";
    if (i % 5 === 4 ? c !== "-" : !GHSA_CHARS.includes(c)) return false;
  }
  return true;
}

/**
 * Oracle for parseSealedMeta.
 *
 * @param text - Header value.
 * @param label - Failure label.
 */
function checkMeta(text: string, label: string): void {
  let expected: { actionable: boolean; retires: boolean; signatures: string[] } | null = null;
  let v: unknown;
  let parsed = text.length <= MAX_META_CHARS;
  if (parsed) {
    try {
      v = JSON.parse(text);
    } catch {
      parsed = false;
    }
  }
  if (parsed && typeof v === "object" && v !== null && !Array.isArray(v)) {
    const o = v as Record<string, unknown>;
    const keys = Object.keys(o);
    const sigs = "signatures" in o && keys.includes("signatures") ? o.signatures : [];
    const retires = keys.includes("retires") ? o.retires : true;
    if (
      keys.every((k) => k === "actionable" || k === "retires" || k === "signatures") &&
      typeof o.actionable === "boolean" &&
      typeof retires === "boolean" &&
      Array.isArray(sigs) &&
      sigs.length <= MAX_SIGNATURES &&
      sigs.every(isSignature) &&
      new Set(sigs).size === sigs.length
    ) {
      expected = { actionable: o.actionable, retires, signatures: [...sigs] };
    }
  }
  assert.deepEqual(parseSealedMeta(text), expected, label);
}

/**
 * Oracle for decodeAdvisoryPage.
 *
 * @param text - Body.
 * @param label - Failure label.
 */
function checkPage(text: string, label: string): void {
  let v: unknown = null;
  try {
    v = JSON.parse(text);
  } catch {
    v = null;
  }
  const expected: AdvisoryRecord[] = [];
  if (Array.isArray(v)) {
    for (const a of v) {
      if (typeof a !== "object" || a === null || Array.isArray(a)) continue;
      const o = a as Record<string, unknown>;
      const state = o.state;
      const d = o.description;
      if (!isGhsa(o.ghsa_id)) continue;
      if (state !== "triage" && state !== "draft" && state !== "published" && state !== "closed")
        continue;
      if (typeof d !== "string" || d.length > MAX_DESCRIPTION_CHARS) continue;
      const signatures: string[] = [];
      const open = "<!-- fuzz-crash-signature: ";
      for (let at = d.indexOf(open); at >= 0; at = d.indexOf(open, at + 1)) {
        const sig = d.slice(at + open.length, at + open.length + 64);
        if (isSignature(sig) && d.slice(at + open.length + 64).startsWith(" -->")) {
          if (!signatures.includes(sig)) signatures.push(sig);
        }
      }
      const field =
        state === "closed" ? o.closed_at : state === "published" ? o.published_at : null;
      const t = typeof field === "string" ? new Date(field).getTime() : NaN;
      expected.push({
        ghsa: o.ghsa_id,
        state,
        endedAt: Number.isNaN(t) ? null : t,
        signatures,
      });
    }
  }
  assert.deepEqual(decodeAdvisoryPage(v), expected, label);
}

/** The listing every next page must stay under. */
const PREFIX = "https://api.github.com/repos/Bookclerk/bookclerk/security-advisories";

/**
 * Oracle for nextPageUrl.
 *
 * @param header - Link header.
 * @param label - Failure label.
 */
function checkLink(header: string, label: string): void {
  let expected: string | null = null;
  if (header.length > 0 && header.length <= 4096) {
    for (const part of header.split(",")) {
      const t = part.trim();
      if (!t.startsWith("<")) continue;
      const close = t.indexOf(">");
      if (close < 0) continue;
      const url = t.slice(1, close);
      const rest = t
        .slice(close + 1)
        .split(";")
        .map((x) => x.trim());
      const relOk = rest.length === 2 && rest[0] === "" && rest[1] === 'rel="next"';
      const urlOk =
        url.length > 0 &&
        url.startsWith(PREFIX) &&
        [...url].every(
          (c) => c.charCodeAt(0) > 0x20 && c.charCodeAt(0) < 0x7f && c !== "<" && c !== ">",
        );
      if (relOk && urlOk) {
        expected = url;
        break;
      }
    }
  }
  assert.equal(nextPageUrl(header, PREFIX), expected, label);
}

/** Fragments for the meta header. */
const META_FRAGMENTS = [
  "{",
  "}",
  "[",
  "]",
  ",",
  ":",
  '"',
  "true",
  "false",
  "null",
  '"actionable"',
  '"signatures"',
  '"a"',
  "a".repeat(64),
  "A",
  "0",
  " ",
  "\\u0061",
];

/** Fragments for advisory pages. */
const PAGE_FRAGMENTS = [
  "{",
  "}",
  "[",
  "]",
  ",",
  '"',
  '"draft"',
  '"closed"',
  '"published"',
  '"triage"',
  "null",
  "<!-- fuzz-crash-signature: ",
  " -->",
  "c".repeat(64),
  "GHSA-2xq4-7m9c-h3vr",
  '"2026-12-14T20:12:34Z"',
  "\\u0000",
];

/** Fragments for Link headers. */
const LINK_FRAGMENTS = [
  "<",
  ">",
  ";",
  ",",
  " ",
  'rel="next"',
  'rel="prev"',
  PREFIX,
  "https://evil.example/",
  "?after=x",
  "\t",
  "é",
];

describe("sealed report meta header", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("sealed_meta")) checkMeta(text, name);
    assert.deepEqual(parseSealedMeta(seed("sealed_meta", "quiet.json")), {
      actionable: false,
      retires: true,
      signatures: [],
    });
    assert.deepEqual(parseSealedMeta(seed("sealed_meta", "unfinished.json")), {
      actionable: true,
      retires: false,
      signatures: [],
    });
  });

  it("holds the oracle under seeded mutation", () => {
    const all = seeds("sealed_meta").map(([, t]) => t);
    const rand = rng(20261216);
    for (let n = 0; n < 4000; n++) {
      const text = mutate(rand, choose(rand, all), META_FRAGMENTS);
      checkMeta(text, `iteration ${n}: ${JSON.stringify(text).slice(0, 200)}`);
    }
  });

  it("defaults an absent header and refuses non-strings and oversized values", () => {
    assert.deepEqual(parseSealedMeta(null), { actionable: true, retires: true, signatures: [] });
    assert.equal(parseSealedMeta('{"actionable":true,"retires":"no"}'), null);
    for (const v of [1, {}, ["{}"], true]) assert.equal(parseSealedMeta(v), null);
    const many = Array.from({ length: MAX_SIGNATURES + 1 }, (_, i) =>
      i.toString(16).padStart(64, "0"),
    );
    assert.equal(parseSealedMeta(JSON.stringify({ actionable: true, signatures: many })), null);
    assert.equal(parseSealedMeta(`{"actionable":true}${" ".repeat(MAX_META_CHARS)}`), null);
  });
});

describe("repository advisory listing", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("advisory_page")) checkPage(text, name);
    const normal = decodeAdvisoryPage(JSON.parse(seed("advisory_page", "normal.json")));
    assert.deepEqual(
      normal.map((a) => [a.ghsa, a.state, a.signatures.length, a.endedAt]),
      [
        ["GHSA-2xq4-7m9c-h3vr", "draft", 1, null],
        ["GHSA-9f3h-c5w8-q2rx", "closed", 1, Date.UTC(2026, 11, 14, 20, 12, 34)],
        ["GHSA-m8vr-6q2c-j4wx", "published", 0, Date.UTC(2026, 11, 1)],
      ],
    );
  });

  it("holds the oracle under seeded mutation", () => {
    const all = seeds("advisory_page").map(([, t]) => t);
    const rand = rng(20261217);
    for (let n = 0; n < 3000; n++) {
      const text = mutate(rand, choose(rand, all), PAGE_FRAGMENTS);
      checkPage(text, `iteration ${n}: ${JSON.stringify(text).slice(0, 200)}`);
    }
  });

  it("follows only next links under the listing", () => {
    for (const [name, text] of seeds("link_header")) checkLink(text, name);
    assert.equal(nextPageUrl(seed("link_header", "other_host.txt"), PREFIX), null);
    assert.equal(nextPageUrl(null, PREFIX), null);
    const rand = rng(20261218);
    const all = seeds("link_header").map(([, t]) => t);
    for (let n = 0; n < 3000; n++) {
      const text = mutate(rand, choose(rand, all), LINK_FRAGMENTS);
      checkLink(text, `iteration ${n}: ${JSON.stringify(text).slice(0, 200)}`);
    }
  });
});

describe("triage report lifetime", () => {
  /**
   * Oracle for trackRecords: the expiry is the cap unless every signature
   * is on an advisory and every advisory naming one has ended.
   *
   * @param sigs - Report signatures.
   * @param advisories - Listing.
   * @param capAt - The kind's cap.
   * @param grace - Grace, ms.
   * @param label - Failure label.
   */
  function check(
    sigs: string[],
    advisories: AdvisoryRecord[],
    capAt: number,
    grace: number,
    label: string,
  ): void {
    const named = advisories.filter((a) => a.signatures.some((s) => sigs.includes(s)));
    const covered =
      sigs.length > 0 && sigs.every((s) => named.some((a) => a.signatures.includes(s)));
    const ended = named.every((a) => a.endedAt !== null);
    let want = capAt;
    if (covered && ended) {
      const latest = Math.max(...named.map((a) => a.endedAt ?? 0));
      want = Math.min(capAt, latest + grace);
    }
    const got = trackRecords(sigs, advisories, capAt, grace);
    assert.equal(got.expiresAt, want, label);
    const ids = [...new Set(named.map((a) => a.ghsa))].sort();
    assert.deepEqual(
      got.records.map((r) => r.ghsa),
      ids,
      label,
    );
    // The records round-trip through the stored column.
    assert.deepEqual(parseRecords(JSON.stringify(got.records)), got.records, label);
  }

  it("holds the oracle over random listings", () => {
    const rand = rng(20261219);
    const sigPool = ["a", "b", "c", "d"].map((c) => c.repeat(64));
    const ghsaPool = ["GHSA-2xq4-7m9c-h3vr", "GHSA-9f3h-c5w8-q2rx", "GHSA-m8vr-6q2c-j4wx"];
    for (let n = 0; n < 3000; n++) {
      const sigs = sigPool.filter(() => rand() < 0.5);
      const advisories: AdvisoryRecord[] = Array.from({ length: Math.floor(rand() * 5) }, () => {
        const endedAt = rand() < 0.4 ? null : Math.floor(rand() * 1e12);
        return {
          ghsa: choose(rand, ghsaPool),
          state: endedAt === null ? "draft" : choose(rand, ["closed", "published"] as const),
          endedAt,
          signatures: sigPool.filter(() => rand() < 0.4),
        };
      });
      check(sigs, advisories, Math.floor(rand() * 2e12), Math.floor(rand() * 1e9), `case ${n}`);
    }
  });

  it("reads stored records defensively", () => {
    assert.deepEqual(parseRecords(null), []);
    assert.deepEqual(parseRecords("not json"), []);
    assert.deepEqual(
      parseRecords(
        '[{"ghsa":"GHSA-2xq4-7m9c-h3vr","state":"draft"},{"ghsa":"x","state":"draft"},null]',
      ),
      [{ ghsa: "GHSA-2xq4-7m9c-h3vr", state: "draft" }],
    );
  });
});
