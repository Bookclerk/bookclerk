/**
 * Unit tests for the "Want to read" shelf requests and mappings.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import { listWanted, type ClientOptions } from "../src/client.ts";
import { ProviderFailure } from "../src/hardcover.ts";
import {
  MAX_WANTED_IDENTIFIERS,
  WANTED_PAGE,
  planWantedBooks,
  planWantedRows,
  wantedRowsFromBody,
  wantedTitlesFromBody,
} from "../src/wanted.ts";

/** A shelf answer with `rows`. */
function shelf(rows: unknown): unknown {
  return { data: { me: [{ user_books: rows }] } };
}

/** `count` shelf rows from row id `from` on, each for its own book. */
function rows(from: number, count: number): { id: number; book_id: number }[] {
  return Array.from({ length: count }, (_, n) => ({ id: from + n, book_id: 1000 + from + n }));
}

/** Client options that answer `bodies` in turn, and what was asked. */
function scripted(bodies: unknown[]): {
  options: ClientOptions;
  seen: { variables: Record<string, unknown> }[];
} {
  const seen: { variables: Record<string, unknown> }[] = [];
  return {
    options: {
      fetch: (_url, init) => {
        seen.push(JSON.parse(String(init.body)) as { variables: Record<string, unknown> });
        return Promise.resolve(new Response(JSON.stringify(bodies.shift())));
      },
      version: "0.1.0",
      accessToken: "test-token-123",
    },
    seen,
  };
}

test("the shelf is paged by row id", async () => {
  assert.deepEqual(planWantedRows("").variables, { after: 0 });
  assert.deepEqual(planWantedRows("119").variables, { after: 119 });
  for (const bad of ["0", "-1", "x", "1e3"]) {
    assert.throws(() => planWantedRows(bad), ProviderFailure);
  }
  const first = rows(70, WANTED_PAGE);
  const { options, seen } = scripted([
    shelf(first),
    { data: { books: [{ id: 1070, title: "First" }] } },
    shelf([]),
  ]);
  const page = await listWanted(options, "");
  assert.equal(page.nextCursor, "119");
  assert.deepEqual(
    page.titles.map((title) => title.storeRef),
    ["1070"],
    "a book Hardcover does not describe is left out",
  );
  assert.deepEqual(
    seen[1]?.variables,
    planWantedBooks(first.map((row) => String(row.book_id))).variables,
  );
  assert.deepEqual(await listWanted(options, page.nextCursor), { titles: [], nextCursor: "" });
  assert.equal(seen.length, 3, "an empty page asks for no books");
});

test("a partial or unordered shelf answer fails the page", () => {
  const partial = { ...(shelf(rows(1, 1)) as object), errors: [{ message: "timeout" }] };
  assert.throws(() => wantedRowsFromBody(partial, ""), /with an error/);
  assert.throws(() => wantedRowsFromBody({ data: { me: [] } }, ""), /no shelf/);
  assert.throws(() => wantedRowsFromBody(shelf(rows(1, WANTED_PAGE)), "50"), /out of order/);
  assert.throws(() => wantedTitlesFromBody({ data: { books: null } }, []), /no books/);
  assert.throws(
    () => wantedTitlesFromBody({ data: { books: [] }, errors: [{ message: "x" }] }, []),
    /with an error/,
  );
});

test("a book lists its audiobook identifiers, and the others apart", () => {
  const book = {
    id: 7,
    title: " A\nBook ",
    cached_contributors: [
      { author: { id: 1, name: "Jess\u0007Marlow" }, contribution: null },
      { author: { id: 2, name: "Alex Reed" }, contribution: "Narrator" },
      { author: { id: 3, name: "\u0000" }, contribution: null },
    ],
    cached_image: { url: "https://assets.hardcover.app/x.jpg" },
    audio: [
      { id: 90, isbn_10: null, isbn_13: "978-0-593-13520-4", asin: "b08g9prs1k" },
      { id: 91, isbn_10: "0593135202", isbn_13: null, asin: null },
    ],
    other: [{ isbn_10: "0143127748", isbn_13: null, asin: "not an asin" }],
  };
  assert.deepEqual(wantedTitlesFromBody({ data: { books: [book, book] } }, ["8", "7"]), [
    {
      storeRef: "7",
      title: "A Book",
      authors: ["Jess Marlow"],
      identifiers: [
        { scheme: "hardcoverBook", value: "7" },
        { scheme: "hardcoverEdition", value: "90" },
        { scheme: "isbn", value: "9780593135204" },
        { scheme: "asin", value: "B08G9PRS1K" },
        { scheme: "hardcoverEdition", value: "91" },
      ],
      otherIdentifiers: [{ scheme: "isbn", value: "9780143127741" }],
      coverUrl: "https://assets.hardcover.app/x.jpg",
    },
  ]);
  for (const [url, kept] of [
    ["https://covers.example.com:8443/x.jpg", true],
    ["https://[::1]/x.jpg", false],
    ["https://[::1/x.jpg", false],
    ["https://127.1/x.jpg", false],
    ["https://a_b.example.com/x.jpg", false],
    ["https://a..example.com/x.jpg", false],
  ] as const) {
    const [title] = wantedTitlesFromBody(
      { data: { books: [{ id: 7, title: "Cover", cached_image: { url } }] } },
      ["7"],
    );
    assert.equal(title?.title, "Cover");
    assert.equal(title.coverUrl, kept ? url : undefined, url);
  }
  const many = {
    id: 7,
    title: "Many",
    audio: Array.from({ length: 13 }, (_, n) => ({ id: 100 + n, asin: `B00000000${n % 10}` })),
  };
  const [capped] = wantedTitlesFromBody({ data: { books: [many] } }, ["7"]);
  assert.equal(capped?.identifiers.length, MAX_WANTED_IDENTIFIERS);
});
