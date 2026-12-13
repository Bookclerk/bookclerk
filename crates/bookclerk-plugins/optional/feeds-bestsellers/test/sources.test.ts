/** Unit tests for the sans-IO list readers. */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { abaLists, slug } from "../src/aba.ts";
import {
  appleChart,
  appleChartUrl,
  appleListEntries,
  appleLookupUrl,
  coverIsbn,
  lookedUpEbooks,
} from "../src/apple.ts";
import { nytList, nytListUrl } from "../src/nyt.ts";

/**
 * A fixture's text.
 *
 * @param name - File name under `test/fixtures/`.
 * @returns Its text.
 */
function fixture(name: string): string {
  return readFileSync(new URL(`fixtures/${name}`, import.meta.url), "utf8");
}

test("the NYT URL carries the list and the key", () => {
  const url = new URL(nytListUrl("hardcover-fiction", "k&y"));
  assert.equal(url.host, "api.nytimes.com");
  assert.equal(url.pathname, "/svc/books/v3/lists/current/hardcover-fiction.json");
  assert.equal(url.searchParams.get("api-key"), "k&y");
});

test("an NYT answer keeps ranked books with an ISBN-13, by rank", () => {
  const list = nytList(JSON.parse(fixture("nyt.json")));
  assert.ok(list);
  assert.equal(list.listDate, "2026-12-13");
  assert.deepEqual(
    list.entries.map((e) => [e.rank, e.isbn, e.title]),
    [
      [1, "9781954118812", "THE EXAMPLE CLUB"],
      [2, "9780385550345", "SECOND BOOK"],
    ],
  );
  const [first, second] = list.entries;
  assert.equal(first?.previousRank, 3);
  assert.equal(first?.weeksOnList, 12);
  assert.equal(first?.coverUrl, undefined);
  assert.equal(second?.previousRank, undefined);
  assert.equal(second?.authors, "Bea Writer and Cal Writer");
  assert.equal(second?.publisher, "Doubleday");
  assert.equal(second?.coverUrl, "https://static01.example/images/second.jpg");
});

test("an NYT body that is no list answer is refused", () => {
  for (const body of [null, 3, {}, { results: null }, { results: { books: {} } }]) {
    assert.equal(nytList(body), undefined);
  }
  assert.deepEqual(nytList({ results: { books: [], published_date: "2026-13-01" } }), {
    entries: [],
  });
});

test("the IndieBound page gives every captioned list with its date", () => {
  const page = abaLists(fixture("aba.html"));
  assert.equal(page.listDate, "2026-12-09");
  assert.deepEqual([...page.lists.keys()], ["hardcover-fiction", "children-s-interest"]);
  const fiction = page.lists.get("hardcover-fiction") ?? [];
  assert.deepEqual(
    fiction.map((e) => [e.rank, e.isbn, e.title, e.authors, e.publisher]),
    [
      [1, "9781954118812", "The Example Club", "Ann Author", "Example & Sons"],
      [2, "9780385550345", "Second 'Book'", "Bea Writer, Cal Writer", "Doubleday"],
    ],
  );
  assert.equal(fiction[0]?.previousRank, 1);
  assert.equal(fiction[0]?.weeksOnList, 31);
  assert.equal(fiction[0]?.description, "A made-up novel for tests.");
  assert.equal(fiction[1]?.previousRank, undefined);
  assert.equal(fiction[1]?.weeksOnList, 1);
  assert.equal(fiction[1]?.description, undefined);
  const kids = page.lists.get("children-s-interest") ?? [];
  assert.equal(kids[0]?.authors, "Dee Author");
  assert.equal(kids[0]?.publisher, undefined);
  assert.equal(kids[0]?.weeksOnList, undefined);
});

test("a page without tables has no lists and no date", () => {
  const page = abaLists('<html><time datetime="2026-02-30T00:00:00Z"></time></html>');
  assert.equal(page.lists.size, 0);
  assert.equal(page.listDate, undefined);
});

test("captions slug the way the feed ids name them", () => {
  assert.equal(slug("Early & Middle Grade"), "early-middle-grade");
  assert.equal(slug(" Children's Illustrated "), "children-s-illustrated");
});

test("Apple URLs name the country, the chart and at most 100 ISBNs", () => {
  assert.equal(
    appleChartUrl("fr", "topaudiobooks"),
    "https://itunes.apple.com/fr/rss/topaudiobooks/limit=100/json",
  );
  const isbns = Array.from({ length: 120 }, () => "9781954118812");
  const url = new URL(appleLookupUrl("us", isbns));
  assert.equal(url.host, "itunes.apple.com");
  assert.equal(url.searchParams.get("isbn")?.split(",").length, 100);
  assert.equal(url.searchParams.get("country"), "us");
});

test("a cover file name gives a valid ISBN-13 only", () => {
  const base = "https://is1-ssl.mzstatic.com/image/thumb/Publication1/v4/aa";
  assert.equal(coverIsbn(`${base}/9781954118812.jpg/0x170bb.png`), "9781954118812");
  assert.equal(coverIsbn(`${base}/9781954118812.png`), "9781954118812");
  assert.equal(coverIsbn(`${base}/9781954118812.d.jpg/0x170bb.png`), "9781954118812");
  assert.equal(coverIsbn(`${base}/9781954118812-frontcover.jpg/0x170bb.png`), "9781954118812");
  assert.equal(coverIsbn(`${base}/97819541188120.jpg/0x170bb.png`), undefined, "a longer number");
  assert.equal(coverIsbn(`${base}/9781954118813.jpg/0x170bb.png`), undefined, "check digit");
  assert.equal(coverIsbn(`${base}/x9781954118812.jpg/0x170bb.png`), undefined);
  assert.equal(coverIsbn(`${base}/cover.jpg/0x170bb.png`), undefined);
});

test("an Apple chart keeps entries with an id and a title, by position", () => {
  const chart = appleChart(JSON.parse(fixture("apple-ebooks.json")));
  assert.ok(chart);
  assert.equal(chart.listDate, "2026-12-12");
  assert.deepEqual(
    chart.entries.map((e) => [e.rank, e.appleId, e.coverIsbn, e.title]),
    [
      [1, "1000000001", "9781954118812", "The Example Club"],
      [2, "1000000002", undefined, "No ISBN Cover"],
      [3, "1000000003", "9780385550345", "Second Book"],
      [4, "1000000004", "9781111111113", "Wrong Cover"],
    ],
  );
  assert.equal(chart.entries[0]?.authors, "Ann Author & Bo Author");
  assert.ok(chart.entries[0]?.coverUrl?.endsWith("/0x170bb.png"), "the largest cover");
  assert.equal(chart.entries[1]?.publisher, undefined);
});

test("an Apple chart of one entry, none, or broken items still reads", () => {
  const item = {
    "im:name": { label: "Only" },
    id: { attributes: { "im:id": "42" } },
  };
  assert.deepEqual(
    appleChart({ feed: { entry: item } })?.entries.map((e) => e.appleId),
    ["42"],
  );
  assert.deepEqual(appleChart({ feed: {} }), { entries: [] });
  const broken = [
    item,
    item,
    { ...item, id: { attributes: { "im:id": "0" } } },
    { ...item, id: { attributes: { "im:id": 43 } } },
    { ...item, "im:name": { label: " " } },
    {
      ...item,
      id: { attributes: { "im:id": "44" } },
      "im:image": [{ label: "http://x/9781954118812.jpg" }],
    },
    null,
  ];
  const chart = appleChart({ feed: { entry: broken, updated: { label: "2026-02-30" } } });
  // The repeat, the bad ids and the blank title go; positions stay.
  assert.deepEqual(
    chart?.entries.map((e) => [e.rank, e.appleId, e.coverUrl]),
    [
      [1, "42", undefined],
      [6, "44", undefined],
    ],
  );
  assert.equal(chart?.listDate, undefined);
  for (const body of [null, [], { feed: null }, { feed: [] }, { feed: "x" }]) {
    assert.equal(appleChart(body), undefined);
  }
});

test("a lookup confirms the ebooks it answered, by Apple id", () => {
  assert.deepEqual(
    [...(lookedUpEbooks(JSON.parse(fixture("apple-lookup.json"))) ?? [])],
    ["1000000001", "1000000003", "1999999999"],
  );
  assert.deepEqual(
    [
      ...(lookedUpEbooks({
        results: [
          { kind: "song", trackId: 1 },
          { kind: "ebook", trackId: "2" },
          { kind: "ebook", trackId: -3 },
          { kind: "ebook", trackId: 4.5 },
          { kind: "ebook", trackId: 5 },
        ],
      }) ?? []),
    ],
    ["5"],
  );
  assert.equal(lookedUpEbooks({ results: [] })?.size, 0);
  assert.equal(lookedUpEbooks({ errorMessage: "no" }), undefined);
  assert.equal(lookedUpEbooks(null), undefined);
});

test("chart entries become list entries with their ISBN and Apple id", () => {
  const chart = appleChart(JSON.parse(fixture("apple-ebooks.json")));
  assert.ok(chart);
  // Without a confirmation set every cover ISBN is kept (audiobooks).
  assert.deepEqual(
    appleListEntries(chart.entries).map((e) => [e.rank, e.isbn, e.productId]),
    [
      [1, "9781954118812", "1000000001"],
      [3, "9780385550345", "1000000003"],
      [4, "9781111111113", "1000000004"],
    ],
  );
  assert.deepEqual(
    appleListEntries(chart.entries, new Set(["1000000003"])).map((e) => e.isbn),
    ["9780385550345"],
  );
  const [first] = appleListEntries(chart.entries);
  assert.equal(first?.publisher, "Example & Sons");
  assert.equal(first?.description, "A made-up novel for tests.");
});
