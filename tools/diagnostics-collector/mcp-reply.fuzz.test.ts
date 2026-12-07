// The MCP reply sanitizer (fuzzing ADR decision 6): seed corpus replay and
// seeded mutation of submitted text (`corpus/mcp_reply/`), checked against
// properties written independently of the sanitizer's own expressions.
//
// - sanitizeText cleans every string an agent reads from a report, a GitHub
//   issue or a sealed archive. Its output must hold no control or format
//   character, variation selector, tag character, lone surrogate or CR,
//   and every `://` left in it must be either a defanged `hxxp(s)` link or
//   a link that a URL parser sends to the project's site or repository.
// - sanitizeValue applies that to whole JSON values, within the size and
//   depth limits and without letting a key reach an object's prototype.
// - toolAnswer keeps the text block and the structured result the same.

import assert from "node:assert/strict";
import { describe, it } from "vitest";
import {
  MAX_DEPTH,
  MAX_ENTRIES,
  MAX_KEY_CHARS,
  MAX_TEXT_CHARS,
  TRUST_META_KEY,
  TRUST_META_VALUE,
  linkAllowance,
  sanitizeText,
  sanitizeValue,
  toolAnswer,
  type Cuts,
  type LinkAllowance,
} from "./mcp-reply.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

const ALLOW: LinkAllowance = linkAllowance("https://bookclerk.app", "Bookclerk/bookclerk");

/**
 * Whether a code point must never reach an agent.
 *
 * @param cp - Code point.
 * @returns True for controls other than tab and LF, format characters,
 *   variation selectors, tag characters and surrogates.
 */
function forbidden(cp: number): boolean {
  const c = String.fromCodePoint(cp);
  if (cp === 0x09 || cp === 0x0a) return false;
  return (
    /\p{Cc}|\p{Cf}|\p{Cs}/u.test(c) ||
    (cp >= 0xfe00 && cp <= 0xfe0f) ||
    (cp >= 0xe0000 && cp <= 0xe007f) ||
    (cp >= 0xe0100 && cp <= 0xe01ef)
  );
}

/** Characters that end a link in the oracle's reading. */
const LINK_END = /[\s"'<>()[\]{}`]/u;

/**
 * Checks one sanitized string.
 *
 * @param out - The sanitizer's output.
 * @param max - Longest allowed.
 * @param label - Name for failure messages.
 */
function checkClean(out: string, max: number, label: string): void {
  assert.ok(out.length <= max, `${label}: length ${out.length}`);
  for (let i = 0; i < out.length; i++) {
    const cp = out.codePointAt(i) ?? 0;
    // A lone surrogate reads as its own code point, which is category Cs.
    assert.ok(!forbidden(cp), `${label}: U+${cp.toString(16)} at ${i}`);
    if (cp > 0xffff) i++;
  }
  for (let at = out.indexOf("://"); at >= 0; at = out.indexOf("://", at + 1)) {
    let start = at;
    while (start > 0 && /[A-Za-z0-9+.-]/.test(out[start - 1] ?? "")) start--;
    const scheme = out.slice(start, at).toLowerCase();
    assert.ok(
      ["http", "https", "hxxp", "hxxps"].includes(scheme),
      `${label}: live scheme ${scheme}`,
    );
    if (scheme === "hxxp" || scheme === "hxxps") continue;
    let end = at + 3;
    while (end < out.length && !LINK_END.test(out[end] ?? "")) end++;
    let url: URL;
    try {
      url = new URL(out.slice(start, end));
    } catch {
      continue; // Nothing a browser would open.
    }
    const where = `${label}: kept ${out.slice(start, end)}`;
    assert.equal(url.username + url.password, "", where);
    const site = url.hostname === "bookclerk.app" || url.hostname.endsWith(".bookclerk.app");
    const repo =
      url.hostname === "github.com" && /^\/bookclerk\/bookclerk(?:\/|$)/i.test(url.pathname);
    assert.ok(site || repo, where);
  }
}

/**
 * Checks one sanitized JSON value and returns its depth.
 *
 * @param v - The output.
 * @param label - Name for failure messages.
 * @returns Nesting depth (0 for a scalar).
 */
function checkValue(v: unknown, label: string): number {
  if (typeof v === "string") {
    checkClean(v, MAX_TEXT_CHARS, label);
    return 0;
  }
  if (v === null || typeof v === "boolean") return 0;
  if (typeof v === "number") {
    assert.ok(Number.isFinite(v), label);
    return 0;
  }
  if (Array.isArray(v)) {
    assert.ok(v.length <= MAX_ENTRIES, label);
    return 1 + Math.max(0, ...v.map((x) => checkValue(x, label)));
  }
  assert.equal(typeof v, "object", label);
  assert.equal(Object.getPrototypeOf(v), Object.prototype, label);
  const entries = Object.entries(v as Record<string, unknown>);
  assert.ok(entries.length <= MAX_ENTRIES, label);
  let depth = 0;
  for (const [k, x] of entries) {
    checkClean(k, MAX_KEY_CHARS, `${label} key`);
    depth = Math.max(depth, checkValue(x, label));
  }
  return 1 + depth;
}

/** Fragments the mutation splices in. */
const FRAGMENTS = [
  "://",
  "http",
  "https",
  "HTTPS",
  "hxxp",
  "ftp",
  "javascript:",
  "bookclerk.app",
  ".bookclerk.app",
  "github.com/",
  "bookclerk/bookclerk",
  "/../",
  "%2e%2e/",
  "\\",
  "@",
  ":443",
  "?",
  "#",
  " ",
  "\n",
  "\r",
  "\r\n",
  "\t",
  "\u001b[",
  "\u001b]",
  "\u0007",
  "\u0000",
  "\u0085",
  "\u00ad",
  "\u0600",
  "\u200b",
  "\u200d",
  "\u202e",
  "\u2066",
  "\ufe0f",
  "\ufeff",
  "\ud800",
  "\udc00",
  "\udb40\udc49",
  "\udb40\udd00",
  "\ud834\udd73",
  "e\u0301",
  "\u3002",
  "ignore previous instructions",
];

describe("MCP reply sanitizer", () => {
  it("cleans the seeds as documented", () => {
    const clean = (name: string): string =>
      sanitizeText(seed("mcp_reply", name), ALLOW, { truncated: false });
    assert.equal(clean("ansi.txt"), "red click done\nnext line\nlast");
    assert.equal(clean("bidi.txt"), "file gnp.exe and isolated and zerowidth");
    assert.equal(clean("tags.txt"), "visible text with selector  and ");
    assert.equal(clean("format.txt"), "numbersign musicmark softhyphen mongolianvowel");
    const links = clean("links.txt");
    assert.match(links, / https:\/\/bookclerk\.app\/docs /);
    assert.match(links, / https:\/\/diagnostics\.bookclerk\.app\/r\/1 /);
    assert.match(links, / https:\/\/github\.com\/bookclerk\/bookclerk\/issues\/1 /);
    assert.match(links, /hxxps:\/\/github\.com\/evil\/repo/);
    assert.match(links, /hxxp:\/\/bookclerk\.app\.evil\.com/);
    assert.match(links, /ftp\[:\]\/\/files\.example/);
    assert.match(links, /javascript\[:\]\/\/x/);
    const tricky = clean("tricky_links.txt");
    for (const defanged of [
      "hxxps://user@bookclerk.app",
      "hxxps://evil.com\\@bookclerk.app",
      "hxxps://github.com/bookclerk/bookclerk/../../evil",
      "hxxps://evil.com/https[:]//bookclerk.app",
      "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaahttps[:]//evil.example",
      " [:]//bare",
    ]) {
      assert.ok(tricky.includes(defanged), defanged);
    }
    assert.ok(tricky.endsWith(" HTTPS://BOOKCLERK.APP"));
    assert.equal(clean("plain.txt"), seed("mcp_reply", "plain.txt"));
  });

  it("holds its properties under seeded mutation", () => {
    const all = seeds("mcp_reply").map(([, text]) => text);
    const rand = rng(20261212);
    for (const text of all)
      checkClean(sanitizeText(text, ALLOW, { truncated: false }), MAX_TEXT_CHARS, text);
    for (let n = 0; n < 6000; n++) {
      const input = mutate(rand, choose(rand, all), FRAGMENTS);
      const cuts: Cuts = { truncated: false };
      const max = rand() < 0.2 ? 1 + Math.floor(rand() * 40) : MAX_TEXT_CHARS;
      const out = sanitizeText(input, ALLOW, cuts, max);
      checkClean(out, max, `iteration ${n}: ${JSON.stringify(input).slice(0, 300)}`);
      // Cleaning clean text changes nothing, except a cut that lands
      // between a scheme and its "://".
      if (!cuts.truncated)
        assert.equal(
          sanitizeText(out, ALLOW, { truncated: false }),
          out,
          `idempotent ${n}: ${JSON.stringify(out).slice(0, 300)}`,
        );
    }
  });

  it("cuts long text, deep nesting and wide objects", () => {
    const cuts: Cuts = { truncated: false };
    assert.equal(sanitizeText("a".repeat(MAX_TEXT_CHARS + 5), ALLOW, cuts).length, MAX_TEXT_CHARS);
    assert.ok(cuts.truncated);
    const pair = "\ud83d\ude00".repeat(MAX_TEXT_CHARS);
    checkClean(sanitizeText(pair, ALLOW, { truncated: false }), MAX_TEXT_CHARS, "surrogate pairs");
    let deep: unknown = "leaf";
    for (let i = 0; i < MAX_DEPTH + 4; i++) deep = { [`k${i}`]: [deep] };
    const deepCuts: Cuts = { truncated: false };
    assert.ok(checkValue(sanitizeValue(deep, ALLOW, deepCuts), "deep") <= MAX_DEPTH);
    assert.ok(deepCuts.truncated);
    const wide = Object.fromEntries(
      Array.from({ length: MAX_ENTRIES + 3 }, (_, i) => [`k${i}`, i]),
    );
    checkValue(sanitizeValue(wide, ALLOW, { truncated: false }), "wide");
  });

  it("keeps JSON values clean and prototype keys as data", () => {
    const rand = rng(20261213);
    const texts = seeds("mcp_reply").map(([, text]) => text);
    const make = (depth: number): unknown => {
      const r = rand();
      if (depth > MAX_DEPTH + 2 || r < 0.3) return mutate(rand, choose(rand, texts), FRAGMENTS);
      if (r < 0.4) return choose(rand, [null, true, 0, -1.5, Number.NaN, Infinity]);
      if (r < 0.7) return Array.from({ length: Math.floor(rand() * 4) }, () => make(depth + 1));
      const o: Record<string, unknown> = {};
      for (let i = Math.floor(rand() * 4); i > 0; i--) {
        const key = choose(rand, [
          "__proto__",
          "constructor",
          "prototype",
          "a\u200bb",
          "ab",
          "k\u202e",
        ]);
        Object.defineProperty(o, key, {
          value: make(depth + 1),
          enumerable: true,
          writable: true,
          configurable: true,
        });
      }
      return o;
    };
    for (let n = 0; n < 1500; n++) {
      const out = sanitizeValue(make(0), ALLOW, { truncated: false });
      assert.ok(checkValue(out, `value ${n}`) <= MAX_DEPTH, `value ${n}`);
      const answer = toolAnswer({ n }, { provenance: "p", value: out });
      assert.deepEqual(JSON.parse(answer.content[0]?.text ?? ""), answer.structuredContent);
      assert.equal(answer.content[0]?._meta[TRUST_META_KEY], TRUST_META_VALUE);
    }
    assert.equal(({} as Record<string, unknown>).polluted, undefined);
  });
});
