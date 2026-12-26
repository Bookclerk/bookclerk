// Identifier normalization and index keys.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { compareBytes, indexKey, indexShard, levelOf, normalize, rowCode } from "./identifiers.ts";

describe("normalize", () => {
  it("turns ISBN-10s into ISBN-13s and checks check digits", () => {
    assert.deepEqual(normalize("isbn", "0-306-40615-2"), {
      scheme: "isbn",
      value: "9780306406157",
    });
    assert.deepEqual(normalize("isbn", "080442957X"), { scheme: "isbn", value: "9780804429573" });
    assert.deepEqual(normalize("isbn", "978 0 306 40615 7"), {
      scheme: "isbn",
      value: "9780306406157",
    });
    assert.equal(normalize("isbn", "0306406153"), undefined);
    assert.equal(normalize("isbn", "9780306406158"), undefined);
    assert.equal(normalize("isbn", "1234567890128"), undefined);
  });

  it("strips OCLC prefixes and zeros", () => {
    assert.deepEqual(normalize("oclc", "(OCoLC)ocm00012345"), { scheme: "oclc", value: "12345" });
    assert.deepEqual(normalize("oclc", "ocn123456789"), { scheme: "oclc", value: "123456789" });
    assert.equal(normalize("oclc", "000"), undefined);
    assert.equal(normalize("oclc", "12a"), undefined);
  });

  it("normalizes LCCNs as the Library of Congress does", () => {
    assert.deepEqual(normalize("lccn", "n  78-890351 /AC"), { scheme: "lccn", value: "n78890351" });
    assert.deepEqual(normalize("lccn", "85-2 "), { scheme: "lccn", value: "85000002" });
    assert.deepEqual(normalize("lccn", "2001-000002"), { scheme: "lccn", value: "2001000002" });
    assert.equal(normalize("lccn", "85-1234567"), undefined);
    assert.equal(normalize("lccn", "abcd12345678"), undefined);
  });

  it("accepts Open Library keys and ASINs", () => {
    assert.deepEqual(normalize("olid", "/books/OL123M"), { scheme: "olid", value: "OL123M" });
    assert.deepEqual(normalize("olid", "OL9W"), { scheme: "olid", value: "OL9W" });
    assert.equal(normalize("olid", "/books/OL0M"), undefined);
    assert.equal(normalize("olid", "/languages/eng"), undefined);
    assert.deepEqual(normalize("asin", " b00abc1234 "), { scheme: "asin", value: "B00ABC1234" });
    assert.equal(normalize("asin", "B00ABC123"), undefined);
    assert.deepEqual(normalize("librivox", " 4711 "), { scheme: "librivox", value: "4711" });
    assert.equal(normalize("librivox", "0471"), undefined);
    assert.equal(normalize("librivox", "1234567890123"), undefined);
    assert.equal(normalize("asin", "B00\u00dfABCDE"), undefined);
  });

  it("reads other book sites' numbers, and knows what they name", () => {
    for (const scheme of ["gutenberg", "goodreads", "librarything", "hardcover"]) {
      assert.deepEqual(normalize(scheme, " 1184 "), { scheme, value: "1184" });
      assert.equal(normalize(scheme, "1184.Title"), undefined);
      const level = scheme === "librarything" ? "work" : "edition";
      assert.equal(levelOf({ scheme, value: "1184" }), level);
    }
  });

  it("takes any source's label, but not a shared scheme's name or a colon", () => {
    assert.deepEqual(normalize("some-store_2", " AbC:9 "), {
      scheme: "some-store_2",
      value: "AbC:9",
    });
    for (const label of ["", "Some", "a:b", "-a", "é", "x".repeat(65), "openlibrary", "catalog"])
      assert.equal(normalize(label, "1"), undefined, label);
    for (const id of ["", " ", "a\u0000b", "\ud800", "x".repeat(129), "é".repeat(65)])
      assert.equal(normalize("some-store", id), undefined);
    // One spelling whether an accent is composed or not; nothing invisible.
    assert.equal(normalize("some-store", "e\u0301")?.value, "\u00e9");
    assert.equal(normalize("some-store", "a\u200bb"), undefined);
    // A shared scheme keeps its own rules, whoever names it.
    assert.equal(normalize("isbn", "AbC"), undefined);
  });

  it("stores a source's ids by what they name, and shared ones by scheme", () => {
    assert.equal(rowCode({ scheme: "asin", value: "B00ABC1234" }), 5);
    assert.equal(rowCode({ scheme: "librivox", value: "47" }), 6);
    assert.equal(rowCode({ scheme: "librarything", value: "1" }), 9);
    assert.equal(rowCode({ scheme: "some-store", value: "1" }), 6);
    assert.equal(rowCode({ scheme: "goodreads", value: "1", level: "work" }), 9);
    assert.equal(rowCode({ scheme: "isbn", value: "9780306406157", level: "work" }), 1);
  });
});

describe("index keys", () => {
  it("are 16 bytes, stable, and differ by scheme", async () => {
    const a = await indexKey({ scheme: "isbn", value: "9780306406157" });
    const b = await indexKey({ scheme: "isbn", value: "9780306406157" });
    const c = await indexKey({ scheme: "asin", value: "9780306406157" });
    assert.equal(a.length, 16);
    assert.equal(compareBytes(a, b), 0);
    assert.notEqual(compareBytes(a, c), 0);
    const shard = indexShard(a);
    assert.ok(shard >= 0 && shard < 4096);
    assert.equal(shard, ((a[0] ?? 0) << 4) | ((a[1] ?? 0) >> 4));
  });

  it("compare bytes in unsigned order", () => {
    assert.ok(compareBytes(new Uint8Array([1]), new Uint8Array([255])) < 0);
    assert.ok(compareBytes(new Uint8Array([1, 2]), new Uint8Array([1])) > 0);
    assert.equal(compareBytes(new Uint8Array([]), new Uint8Array([])), 0);
  });
});
