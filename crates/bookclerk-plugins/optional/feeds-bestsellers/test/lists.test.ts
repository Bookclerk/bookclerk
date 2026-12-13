/** Unit tests for the shared list rules and the feed descriptors. */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  ABA_LISTS,
  APPLE_LISTS,
  MAX_AUTHORS,
  MAX_ENTRIES,
  MAX_TEXT,
  authorCredits,
  clean,
  decodeEntities,
  feedEntry,
  feedId,
  feedsOf,
  httpsUrl,
  isbn13,
  listDate,
  parseFeedId,
  ranked,
  type ListEntry,
} from "../src/lists.ts";
import { VERSION } from "../src/version.ts";

test("VERSION matches plugin.toml", () => {
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  assert.ok(manifest.split(/\r?\n/).includes(`version = "${VERSION}"`));
});

test("feeds are listed per source turned on, as weekly print bestsellers", () => {
  assert.deepEqual(feedsOf([]), []);
  const aba = feedsOf(["aba"]);
  assert.equal(aba.length, ABA_LISTS.length);
  assert.equal(aba[0]?.feedId, "aba-hardcover-fiction");
  assert.equal(aba[0]?.title, "Indie Hardcover Fiction");
  assert.equal(aba[0]?.kind, "bestseller");
  assert.equal(aba[0]?.refreshEveryHours, 168);
  assert.deepEqual(aba[0]?.mediaKinds, ["print"]);
  assert.equal(aba[0]?.attribution.label, "American Booksellers Association");
  const both = feedsOf(["apple", "aba"]);
  assert.equal(both.length, APPLE_LISTS.length + ABA_LISTS.length);
  // Source order is fixed, whatever order the settings name them in.
  assert.ok(both[0]?.feedId.startsWith("aba-"));
  const ids = both.map((f) => f.feedId);
  assert.equal(new Set(ids).size, ids.length);
  for (const id of ids) assert.match(id, /^[a-z0-9._-]{1,64}$/);
});

test("Apple charts are daily feeds of their own carrier and country", () => {
  const apple = feedsOf(["apple"], { country: "fr", language: "fr" });
  assert.equal(apple.length, APPLE_LISTS.length);
  assert.deepEqual(
    apple.map((f) => [f.feedId, f.title, f.mediaKinds, f.regions, f.languages]),
    [
      ["apple-audiobooks", "Apple Books Top Audiobooks", ["audio"], ["fr"], ["fr"]],
      ["apple-paid-ebooks", "Apple Books Top Paid Ebooks", ["ebook"], ["fr"], ["fr"]],
      ["apple-free-ebooks", "Apple Books Top Free Ebooks", ["ebook"], ["fr"], ["fr"]],
    ],
  );
  assert.ok(apple.every((f) => f.refreshEveryHours === 24));
  // The other sources stay United States lists in English.
  assert.deepEqual(feedsOf(["aba"], { country: "fr", language: "fr" })[0]?.regions, ["us"]);
  assert.equal(parseFeedId("apple-free-ebooks")?.list.mediaKind, "ebook");
});

test("an audiobook entry is a narration with its source's product id", () => {
  const entry = feedEntry(
    { rank: 1, isbn: "9781954118812", productId: "42", title: "T", authors: "A" },
    "Top Audiobooks",
    "audio",
  );
  assert.equal(entry.hit.productId, "42");
  assert.equal(entry.hit.mediaKind, "audio");
  assert.equal(entry.hit.expressionKind, "narration");
});

test("feed ids parse back to their source and list", () => {
  assert.deepEqual(parseFeedId(feedId("aba", "young-adult")), {
    source: "aba",
    list: { name: "young-adult", title: "Young Adult" },
  });
  assert.equal(parseFeedId("aba-unknown"), undefined);
  // The retired New York Times feeds are no longer this plugin's.
  assert.equal(parseFeedId("nyt-hardcover-fiction"), undefined);
  assert.equal(parseFeedId("hardcover-fiction"), undefined);
});

test("entities decode, and unknown or out-of-range ones stay", () => {
  assert.equal(decodeEntities("Spiegel &amp; Grau"), "Spiegel & Grau");
  assert.equal(decodeEntities("Children&#039;s &#x2019; &rsquo;"), "Children's ’ ’");
  assert.equal(decodeEntities("&bogus; &#1114112; &#x1;"), "&bogus; &#1114112; &#x1;");
});

test("clean drops controls, folds space and cuts at a character", () => {
  assert.equal(clean(" a\u0000\n  b\t"), "a b");
  const long = clean("é".repeat(MAX_TEXT));
  assert.ok(new TextEncoder().encode(long).length <= MAX_TEXT);
  assert.equal(long.length, MAX_TEXT / 2);
});

test("isbn13 checks the shape and the check digit", () => {
  assert.equal(isbn13("978-1-954118-81-2"), "9781954118812");
  assert.equal(isbn13("9781954118813"), undefined);
  assert.equal(isbn13("0593135202"), undefined);
  assert.equal(isbn13("979 8 217 43865 5"), "9798217438655");
});

test("bylines split into distinct author credits", () => {
  assert.deepEqual(
    authorCredits("Ann One and Bob Two, with Cy Three & Ann One").map((c) => c.name),
    ["Ann One", "Bob Two", "Cy Three"],
  );
  assert.equal(
    authorCredits(Array.from({ length: 20 }, (_, i) => `N${i}`).join(", ")).length,
    MAX_AUTHORS,
  );
  assert.deepEqual(authorCredits(" "), []);
});

test("entries keep each ISBN once at its best rank, in rank order, capped", () => {
  const e = (rank: number, isbn: string): ListEntry => ({ rank, isbn, title: "T", authors: "" });
  assert.deepEqual(
    ranked([e(3, "a"), e(1, "b"), e(2, "a")]).map((x) => [x.rank, x.isbn]),
    [
      [1, "b"],
      [2, "a"],
    ],
  );
  const many = Array.from({ length: 150 }, (_, i) => e(i + 1, String(i)));
  assert.equal(ranked(many).length, MAX_ENTRIES);
});

test("a feed entry is a print book named by its ISBN", () => {
  const entry = feedEntry(
    {
      rank: 2,
      previousRank: 1,
      weeksOnList: 4,
      isbn: "9781954118812",
      title: "The Calamity Club",
      authors: "Kathryn Stockett",
      publisher: "Spiegel & Grau",
      description: "A novel.",
      coverUrl: "https://example.org/c.jpg",
    },
    "Hardcover Fiction",
  );
  assert.equal(entry.rank, 2);
  assert.equal(entry.previousRank, 1);
  assert.equal(entry.weeksOnList, 4);
  assert.equal(entry.hit.mediaKind, "print");
  assert.equal(entry.hit.expressionKind, "text");
  assert.deepEqual(entry.hit.identifiers, [{ scheme: "isbn", value: "9781954118812" }]);
  assert.equal(entry.hit.credits[0]?.name, "Kathryn Stockett");
  assert.equal(entry.hit.publisher, "Spiegel & Grau");
  const bare = feedEntry({ rank: 1, isbn: "9781954118812", title: "T", authors: "" }, "L");
  assert.equal(bare.previousRank, undefined);
  assert.equal(bare.hit.coverUrl, undefined);
});

test("list dates must be real days and URLs https", () => {
  assert.equal(listDate("2026-12-09T12:00:00Z"), "2026-12-09");
  assert.equal(listDate("2026-02-30"), undefined);
  assert.equal(listDate(20261209), undefined);
  assert.equal(httpsUrl("https://img.example/x.jpg"), "https://img.example/x.jpg");
  assert.equal(httpsUrl("http://img.example/x.jpg"), undefined);
  assert.equal(httpsUrl("not a url"), undefined);
  assert.equal(httpsUrl(`https://a.example/${"x".repeat(3000)}`), undefined);
});
