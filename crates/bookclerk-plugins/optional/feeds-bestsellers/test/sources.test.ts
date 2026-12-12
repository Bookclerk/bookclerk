/** Unit tests for the two sans-IO list readers. */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { abaLists, slug } from "../src/aba.ts";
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
