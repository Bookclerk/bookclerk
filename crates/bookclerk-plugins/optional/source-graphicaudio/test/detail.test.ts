/**
 * Product pages read as full catalog records, ported from the native
 * guest's tests, with the readers' edge cases.
 */

import "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const { decimalCents, genreLabels, isStandAlone, parseProductDetail, releaseDate, runningMinutes } =
  await import("../src/detail.ts");

/** The parts of a real product page (Mistborn 1, part 1 of 3) the reader uses. */
const PAGE = readFileSync(new URL("./fixtures/product-1716.html", import.meta.url), "utf8");

test("a product page reads as a full record", () => {
  const hit = parseProductDetail(PAGE);
  assert.ok(hit);
  assert.equal(hit.productId, "1716");
  assert.equal(hit.title, "Mistborn 1: The Final Empire 1 of 3");
  const authors = hit.credits.filter((c) => c.role === "author").map((c) => c.name);
  assert.deepEqual(authors, ["Brandon Sanderson"]);
  const narrators = hit.credits.filter((c) => c.role === "narrator").map((c) => c.name);
  assert.deepEqual(narrators.slice(0, 2), ["Terence Aselford", "David Jourdan"]);
  assert.deepEqual(hit.identifiers, [{ scheme: "isbn", value: "9781648812989" }]);
  assert.deepEqual(hit.seriesEntries, [
    {
      name: "Mistborn",
      position: "1",
      storeSeriesId: "our-productions/series/k-r/mistborn.html",
    },
  ]);
  assert.equal(hit.lengthMinutes, 360n);
  assert.equal(hit.publishedAt, "2013-12-01");
  assert.deepEqual(hit.genres, [{ path: [{ name: "Fantasy" }] }]);
  assert.equal(hit.publisher, "GraphicAudio");
  assert.equal(hit.ratingOverall, 4.92);
  assert.equal(hit.ratingCount, 86n);
  assert.equal(hit.priceCents, 990n);
  assert.equal(hit.currency, "USD");
  assert.equal(hit.priceLabel, "$9.90");
  assert.equal(hit.url, "https://www.graphicaudio.net/mistborn-1-the-final-empire-1-of-3.html");
  assert.equal(
    hit.coverUrl,
    "https://www.graphicaudio.net/media/catalog/product/9/7/9781648812989_3.jpg",
  );
  const synopsis = hit.description ?? "";
  assert.ok(synopsis.startsWith("Brandon Sanderson, fantasy's newest master"));
  assert.ok(synopsis.includes("\n\nFor a thousand years the ash fell"));
  assert.ok(!synopsis.includes("<"));
  assert.equal(hit.expressionKind, "dramatisation");
  // The page links the shared S3 host; the manifest asks only for the bucket's own.
  assert.equal(hit.sampleUrl, "https://graphicaudiosamples.s3.amazonaws.com/MISTBORN0101.mp3");
});

test("a sample outside the store's bucket keeps its address", () => {
  const other = "https://s3.amazonaws.com/graphicaudiosamples-other/MISTBORN0101.mp3";
  const hit = parseProductDetail(
    PAGE.replaceAll("https://s3.amazonaws.com/graphicaudiosamples/MISTBORN0101.mp3", other),
  );
  assert.equal(hit?.sampleUrl, other);
});

test("a page without its own sample player has no sample", () => {
  const hit = parseProductDetail(PAGE.replaceAll("product-media-player", "elsewhere"));
  assert.equal(hit?.sampleUrl, undefined);
});

test("a page without a product is none", () => {
  assert.equal(parseProductDetail(""), undefined);
  assert.equal(parseProductDetail("<html><body><h1>Search results</h1></body></html>"), undefined);
  // An id but no title is not a record either.
  assert.equal(parseProductDetail('<div data-product-id="12"></div>'), undefined);
  // Nor is an id that is not digits, or longer than twenty.
  assert.equal(
    parseProductDetail(
      '<div data-product-id="x1"></div><h1><span class="episode-name">T</span></h1>',
    ),
    undefined,
  );
  assert.equal(
    parseProductDetail(`catalog_product_view_id_${"9".repeat(21)}<meta name="title" content="T">`),
    undefined,
  );
});

test("a stand-alone title has no series", () => {
  const page = PAGE.replace(
    '<span aria-hidden="trie">Mistborn</span>',
    '<span aria-hidden="trie">Stand-Alone Title</span>',
  );
  assert.notEqual(page, PAGE, "the fixture names its series");
  assert.deepEqual(parseProductDetail(page)?.seriesEntries, []);
  assert.ok(isStandAlone("Stand-Alone Title"));
  assert.ok(!isStandAlone("Mistborn"));
});

test("a sparse page falls back to the episode name and the data attribute", () => {
  const page = `<div data-product-id="77"></div>
    <h1><span class="series-name">Saga</span><span class="episode-name">12 : Part Two <span>sr</span></span></h1>
    <meta property="product:price:amount" content="5"><meta property="product:price:currency" content="EUR">
    <meta property="og:url" content="http://insecure.test/p">
    <div class="aw-ar-rating-container" title="7 of 5"></div>
    <div class="product-description">  One <br> <br><br> Two <b>bold</b>  </div>`;
  const hit = parseProductDetail(page);
  assert.ok(hit);
  assert.equal(hit.productId, "77");
  assert.equal(hit.title, "12 : Part Two sr");
  assert.deepEqual(hit.seriesEntries, [{ name: "Saga", position: "12" }]);
  assert.equal(hit.priceCents, 500n);
  assert.equal(hit.currency, "EUR");
  assert.equal(hit.priceLabel, undefined);
  assert.equal(hit.url, undefined);
  assert.equal(hit.ratingOverall, undefined);
  assert.equal(hit.description, "One\n\nTwo bold");
});

test("a review count needs a score and stays in range", () => {
  const base = '<meta name="title" content="T [Dramatized Adaptation]"><i data-product-id="5"></i>';
  const score = '<div class="aw-ar-rating-container" title="4.5 out of 5"></div>';
  const count = (n: string): string =>
    `<div class="aw-advanced-reviews-summary-container"><a class="action view">none</a><a class="action view">Reviews (${n})</a></div>`;
  assert.equal(parseProductDetail(base)?.title, "T");
  const both = parseProductDetail(base + score + count("12"));
  assert.equal(both?.ratingOverall, 4.5);
  assert.equal(both?.ratingCount, 12n);
  assert.equal(parseProductDetail(base + count("12"))?.ratingCount, undefined);
  assert.equal(parseProductDetail(base + score + count("999999999"))?.ratingCount, undefined);
});

test("running times read in minutes", () => {
  assert.equal(runningMinutes("6 Hours"), 360);
  assert.equal(runningMinutes("6.5 Hours"), 390);
  assert.equal(runningMinutes("5 Hours 30 Minutes"), 330);
  assert.equal(runningMinutes("45 min"), 45);
  assert.equal(runningMinutes("about six hours"), undefined);
  assert.equal(runningMinutes("0 Hours"), undefined);
  assert.equal(runningMinutes("100000 Hours"), undefined);
  assert.equal(runningMinutes("-3 Hours"), undefined);
  assert.equal(runningMinutes("NaN Hours"), undefined);
  // A unit it does not know is skipped, not misread as minutes.
  assert.equal(runningMinutes("3 days"), undefined);
  assert.equal(runningMinutes("2 Hours 3 days"), 120);
});

test("prices read in cents", () => {
  assert.equal(decimalCents("9.9"), 990);
  assert.equal(decimalCents("24.99"), 2499);
  assert.equal(decimalCents("10"), 1000);
  assert.equal(decimalCents("10."), 1000);
  assert.equal(decimalCents("1.999"), undefined);
  assert.equal(decimalCents("-1"), undefined);
  assert.equal(decimalCents("1e3"), undefined);
  assert.equal(decimalCents(".5"), undefined);
});

test("release dates read as ISO", () => {
  assert.equal(releaseDate("Dec 1, 2013"), "2013-12-01");
  assert.equal(releaseDate("December 1, 2013"), "2013-12-01");
  assert.equal(releaseDate("12/01/2013"), "2013-12-01");
  assert.equal(releaseDate("2013-12-1"), "2013-12-01");
  assert.equal(releaseDate("Feb 30, 2013"), undefined);
  assert.equal(releaseDate("Smarch 1, 2013"), undefined);
  assert.equal(releaseDate("soon"), undefined);
});

test("genre lines split into flat labels", () => {
  assert.deepEqual(genreLabels("Fantasy, Science Fiction, "), [
    { path: [{ name: "Fantasy" }] },
    { path: [{ name: "Science Fiction" }] },
  ]);
  assert.deepEqual(genreLabels(undefined), []);
});
