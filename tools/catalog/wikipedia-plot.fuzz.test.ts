// Wikipedia article replies: seed corpus replay and seeded mutation fuzzing.
//
// The Wikidata import job reads Wikipedia's replies, bytes the catalog did
// not produce, so parseArticleReply and plotSection are an untrusted-input
// boundary (fuzzing ADR decision 6). Every reply must be read without
// throwing. The oracle re-reads the JSON on its own: a reply that is not
// a JSON object is an error, an API error is a retry exactly when its
// code is `maxlag` or `ratelimited` and an error otherwise, and an article
// is the first page with a usable title, text and positive whole revision.
// Every plot kept holds MIN_PLOT_CHARS to MAX_PLOT_BYTES of text with no
// control characters but line breaks, no heading lines, no blank runs and
// no line that is not in the article, and reads back unchanged.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";
import {
  MAX_BIO_BYTES,
  MAX_PLOT_BYTES,
  MIN_BIO_CHARS,
  MIN_PLOT_CHARS,
  bioFact,
  parseArticleReply,
  parseBioFact,
  parsePlotFact,
  plotFact,
  titleOk,
} from "./wikipedia-plot.ts";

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
  "\\n",
  "\\n\\n",
  "\\r\\n",
  "\\t",
  "\\u0000",
  "\\ud800",
  "== Plot ==",
  "\\n== Plot ==\\n",
  "\\n=== Part ===\\n",
  "\\n== Reception ==\\n",
  '"missing":true,',
  '"invalid":true,',
  '"revid":0',
  '"revid":-1',
  '"revid":1e3',
  '"error":{"code":"maxlag"},',
  '"code":"ratelimited"',
  '"title":"a|b",',
  "x".repeat(300),
];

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
 * Checks one reply against the oracle.
 *
 * @param text - The reply.
 * @param label - Names the case in failures.
 */
function check(text: string, label: string): void {
  const reply = parseArticleReply(text);
  let body: unknown;
  try {
    body = JSON.parse(text);
  } catch {
    assert.deepEqual(reply, { kind: "error" }, `${label}: not JSON`);
    return;
  }
  if (!isObject(body)) {
    assert.deepEqual(reply, { kind: "error" }, `${label}: not an object`);
    return;
  }
  if (body["error"] !== undefined) {
    const error = body["error"];
    const code = isObject(error) ? error["code"] : undefined;
    const retry = code === "maxlag" || code === "ratelimited";
    assert.equal(reply.kind, retry ? "retry" : "error", `${label}: error`);
    return;
  }
  const query = body["query"];
  const pages = isObject(query) && Array.isArray(query["pages"]) ? query["pages"] : [];
  const first = pages.find((p: unknown) => {
    if (!isObject(p) || Object.hasOwn(p, "missing") || Object.hasOwn(p, "invalid")) return false;
    const revs = p["revisions"];
    const rev = Array.isArray(revs) && isObject(revs[0]) ? revs[0]["revid"] : undefined;
    return (
      titleOk(p["title"]) &&
      typeof p["extract"] === "string" &&
      Number.isSafeInteger(rev) &&
      (rev as number) > 0
    );
  }) as Record<string, unknown> | undefined;
  if (first === undefined) {
    assert.deepEqual(reply, { kind: "none" }, `${label}: no article`);
    return;
  }
  assert.equal(reply.kind, "article", `${label}: article`);
  if (reply.kind !== "article") return;
  assert.equal(reply.title, first["title"], `${label}: title`);
  assert.equal(reply.extract, first["extract"], `${label}: extract`);
  const bio = bioFact(reply);
  if (bio !== undefined) {
    assert.equal(bio.article, reply.title, `${label}: bio title`);
    assert.ok(bio.text.length >= MIN_BIO_CHARS, `${label}: short bio`);
    assert.ok(new TextEncoder().encode(bio.text).length <= MAX_BIO_BYTES, `${label}: long bio`);
    assert.ok(!/[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/.test(bio.text), `${label}: bio control`);
    // The introduction is a prefix of the article's lines: nothing after a heading.
    const lead = reply.extract
      .split(/\r\n?|\n/)
      .findIndex((l) => /^(={2,6})\s*(.*?)\s*\1\s*$/.test(l));
    const words = (t: string): string => t.replace(/\s+/g, " ").trim();
    const before = reply.extract
      .replace(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g, "\uFFFD")
      .split(/\r\n?|\n/)
      .slice(0, lead < 0 ? undefined : lead)
      .map((l) => l.replace(/[\u0000-\u0009\u000b\u000c\u000e-\u001f\u007f-\u009f]/g, " "))
      .join("\n");
    assert.ok(words(before).startsWith(words(bio.text)), `${label}: bio is not the lead`);
    assert.deepEqual(parseBioFact(JSON.parse(JSON.stringify(bio))), bio, `${label}: bio read back`);
  }
  const plot = plotFact(reply);
  if (plot === undefined) return;
  assert.equal(plot.article, reply.title, `${label}: plot title`);
  assert.equal(plot.revision, reply.revision, `${label}: plot revision`);
  assert.ok(plot.text.length >= MIN_PLOT_CHARS, `${label}: short`);
  assert.ok(new TextEncoder().encode(plot.text).length <= MAX_PLOT_BYTES, `${label}: long`);
  assert.ok(!/[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/.test(plot.text), `${label}: control`);
  assert.ok(!/\n\n\n/.test(plot.text), `${label}: blank run`);
  const source = new Set(
    reply.extract
      .replace(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g, "�")
      .split(/\r\n?|\n/)
      .map((l) => l.replace(/[\u0000-\u0009\u000b\u000c\u000e-\u001f\u007f-\u009f]/g, " ").trim()),
  );
  for (const line of plot.text.split("\n")) {
    if (line === "") continue;
    assert.equal(line, line.trim(), `${label}: untrimmed line`);
    assert.ok(!/^={2,6}.*={2,6}$/.test(line), `${label}: heading kept`);
    assert.ok(source.has(line), `${label}: line not in the article`);
  }
  assert.deepEqual(parsePlotFact(JSON.parse(JSON.stringify(plot))), plot, `${label}: read back`);
}

describe("parseArticleReply fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("wikipedia_plot")) check(text.trim(), name);
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("wikipedia_plot");
    for (let s = 1; s <= 3000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text.trim(), FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
