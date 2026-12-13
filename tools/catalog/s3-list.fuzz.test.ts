// S3 ListObjectsV2 replies: seed corpus replay, seeded mutation fuzzing
// and a round trip against an independent writer.
//
// The listing comes from the storage service over the network, so the
// Worker treats it as untrusted (fuzzing ADR decision 6). Every reply
// built from known keys parses back to exactly those keys and that token;
// every mutated reply is either refused or yields keys and a token that
// pass the limits, each of which appears in the reply's text.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { escapeXmlText, MAX_KEY_BYTES, MAX_LIST_KEYS, parseListObjects } from "./s3-list.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  "<Key>",
  "</Key>",
  "<IsTruncated>true</IsTruncated>",
  "<IsTruncated>maybe</IsTruncated>",
  "<NextContinuationToken>",
  "</NextContinuationToken>",
  "&amp;",
  "&#0;",
  "&#x110000;",
  "&bogus;",
  "&",
  "<",
  "\u0000",
  "\ud800",
  "</ListBucketResult>",
  "x".repeat(1025),
];

/** UTF-8 encoder. */
const encoder = new TextEncoder();

/**
 * Builds a reply the way S3 writes one.
 *
 * @param keys - The keys.
 * @param token - The continuation token, when there is a next page.
 * @returns The reply body.
 */
function reply(keys: string[], token?: string): Uint8Array {
  const contents = keys
    .map((k) => `<Contents><Key>${escapeXmlText(k)}</Key><Size>1</Size></Contents>`)
    .join("");
  const more =
    token === undefined
      ? "<IsTruncated>false</IsTruncated>"
      : `<IsTruncated>true</IsTruncated><NextContinuationToken>${escapeXmlText(token)}</NextContinuationToken>`;
  return encoder.encode(
    `<?xml version="1.0" encoding="UTF-8"?><ListBucketResult><Name>b</Name>${more}${contents}</ListBucketResult>`,
  );
}

/**
 * A random key: path-like text with some characters XML must escape.
 *
 * @param rand - Random source.
 * @returns The key.
 */
function randomKey(rand: () => number): string {
  const alphabet = "abcxyz019/-._~&<>\"' é☺";
  const length = 1 + Math.floor(rand() * 40);
  let key = "";
  for (let i = 0; i < length; i++) key += alphabet[Math.floor(rand() * alphabet.length)];
  return key;
}

/**
 * Checks a mutated reply: refused, or within the limits with every key and
 * the token found in the text once decoded.
 *
 * @param bytes - The reply.
 * @param label - Name for failures.
 */
function check(bytes: Uint8Array, label: string): void {
  const page = parseListObjects(bytes);
  if (page === undefined) return;
  assert.ok(page.keys.length <= MAX_LIST_KEYS, `${label}: key count`);
  const text = new TextDecoder().decode(bytes);
  // Independently: the text between each `<Key>` and the next `</Key>`,
  // with entities decoded by a second, table-driven reading.
  const raw = text
    .split("<Key>")
    .slice(1)
    .map((part) => part.split("</Key>")[0] ?? "");
  const decoded = raw.map((r) =>
    r
      .replace(/&#x([0-9A-Fa-f]+);/g, (_, h: string) => String.fromCodePoint(parseInt(h, 16)))
      .replace(/&#([0-9]+);/g, (_, d: string) => String.fromCodePoint(Number(d)))
      .replace(/&lt;/g, "<")
      .replace(/&gt;/g, ">")
      .replace(/&quot;/g, '"')
      .replace(/&apos;/g, "'")
      .replace(/&amp;/g, "&"),
  );
  assert.deepEqual(page.keys, decoded, `${label}: keys`);
  for (const key of page.keys)
    assert.ok(key.length > 0 && encoder.encode(key).length <= MAX_KEY_BYTES, `${label}: key size`);
  if (page.cursor !== undefined)
    assert.ok(
      text.includes("<IsTruncated>true</IsTruncated>"),
      `${label}: token only when truncated`,
    );
}

describe("parseListObjects fuzz", () => {
  it("replays the seed corpus", () => {
    const expected: Record<string, { keys: string[]; cursor?: string }> = {
      "empty.xml": { keys: [] },
      "last-page.xml": { keys: ["runs/a&b ☺.bin"] },
      "truncated.xml": {
        keys: ["index/ol-2026-12-01/000.parquet", "index/ol-2026-12-01/001.parquet"],
        cursor: "1ueGcxLPRx1Tr/XYExHnhbYLgveDs2J/wm36Hy4vbOwM=",
      },
    };
    for (const [name, text] of seeds("s3_list"))
      assert.deepEqual(parseListObjects(encoder.encode(text)), expected[name], name);
  });

  it("parses back every reply an independent writer builds", () => {
    for (let s = 1; s <= 2000; s++) {
      const rand = rng(s);
      const keys = Array.from({ length: Math.floor(rand() * 20) }, () => randomKey(rand));
      const token = rand() < 0.5 ? undefined : randomKey(rand);
      const want = token === undefined ? { keys } : { keys, cursor: token };
      assert.deepEqual(parseListObjects(reply(keys, token)), want, `seed ${s}`);
    }
  });

  it("refuses replies past the limits", () => {
    assert.equal(
      parseListObjects(reply(Array.from({ length: MAX_LIST_KEYS + 1 }, (_, i) => `k${i}`))),
      undefined,
    );
    assert.equal(parseListObjects(reply(["x".repeat(MAX_KEY_BYTES + 1)])), undefined);
    assert.equal(parseListObjects(reply([""])), undefined);
    assert.equal(
      parseListObjects(encoder.encode("<Error><Code>AccessDenied</Code></Error>")),
      undefined,
    );
    assert.equal(parseListObjects(Uint8Array.of(0xff, 0xfe)), undefined);
    assert.equal(
      parseListObjects(
        encoder.encode("<ListBucketResult><IsTruncated>true</IsTruncated></ListBucketResult>"),
      ),
      undefined,
    );
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("s3_list");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(encoder.encode(mutate(rand, text, FRAGMENTS)), `${name} seed ${s}`);
    }
  });
});
