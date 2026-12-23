/**
 * Unit tests for the personal-state requests and mappings.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import type { PersonalStateChange, PersonalTitleRef } from "@bookclerk/plugin-sdk/workerd";

import { readPersonal, writePersonal, type ClientOptions } from "../src/client.ts";
import { ProviderFailure } from "../src/hardcover.ts";
import {
  MAX_PERSONAL_TITLES,
  booksFromMatch,
  datesMutation,
  day,
  entriesFor,
  instant,
  knownBook,
  mutationAnswers,
  outcomesOf,
  planMatch,
  planShelf,
  planWrites,
  reviewText,
  rowMutation,
  shelfFromBody,
  type ShelfRow,
} from "../src/personal.ts";

/** A title known only by `identifiers`. */
function title(productId: string, identifiers: PersonalTitleRef["identifiers"], storeRef = "") {
  return { productId, identifiers, storeRef };
}

/** A row on the patron's shelf. */
function row(over: Partial<ShelfRow> = {}): ShelfRow {
  return {
    id: "70",
    bookId: "7",
    status: "reading",
    halves: undefined,
    review: undefined,
    reviewedAtMs: undefined,
    updatedAtMs: 1_000,
    readId: undefined,
    startedOn: undefined,
    finishedOn: undefined,
    ...over,
  };
}

/** A change with `fields` set over nothing. */
function change(
  fields: Partial<PersonalStateChange["fields"]>,
  entry: Partial<PersonalStateChange["entry"]>,
): PersonalStateChange {
  return {
    fields: {
      position: false,
      finished: false,
      ratings: false,
      review: false,
      readingStatus: false,
      readingDates: false,
      ...fields,
    },
    entry: {
      productId: "w1",
      finished: "unknown",
      readingStatus: "unknown",
      storeRef: "7",
      ...entry,
    },
  };
}

test("a title names its book by reference, then by Hardcover book id", () => {
  assert.equal(knownBook(title("w", [{ scheme: "hardcoverBook", value: "9" }], "8")), "8");
  assert.equal(knownBook(title("w", [{ scheme: "hardcoverBook", value: "9" }])), "9");
  assert.equal(knownBook(title("w", [{ scheme: "hardcoverBook", value: "x" }])), undefined);
  assert.equal(knownBook(title("w", [{ scheme: "isbn", value: "0143127748" }])), undefined);
});

test("the match asks only for titles with no known book", () => {
  assert.equal(planMatch([title("w", [], "8")]).graphql, undefined);
  const plan = planMatch([
    title("a", [
      { scheme: "hardcoverEdition", value: "31" },
      { scheme: "isbn", value: "0-14-312774-8" },
      { scheme: "asin", value: "b00abc1234" },
      { scheme: "openLibraryWork", value: "OL1W" },
      { scheme: "hardcoverEdition", value: "nope" },
    ]),
    title("b", [{ scheme: "hardcoverBook", value: "5" }]),
  ]);
  assert.deepEqual(plan.graphql?.variables, {
    editions: [31],
    isbns: ["9780143127741"],
    asins: ["B00ABC1234"],
  });
  assert.throws(
    () => planMatch(Array.from({ length: MAX_PERSONAL_TITLES + 1 }, () => title("w", []))),
    (err: unknown) => err instanceof ProviderFailure && err.code === "invalid_params",
  );
});

test("placed editions, ISBNs and ASINs name the books", () => {
  const titles = [
    title("e", [{ scheme: "hardcoverEdition", value: "31" }]),
    title("i", [{ scheme: "isbn", value: "0143127748" }]),
    title("a", [{ scheme: "asin", value: "B00ABC1234" }]),
    title("k", [{ scheme: "hardcoverBook", value: "4" }]),
    title("none", [{ scheme: "isbn", value: "9780000000002" }]),
  ];
  const plan = planMatch(titles);
  const books = booksFromMatch(
    {
      data: {
        byEdition: [{ id: 31, book_id: 1 }, { id: "x" }, null],
        byIsbn: [
          { isbn_13: "9780143127741", book_id: 2 },
          { isbn_13: 5, book_id: 9 },
        ],
        byAsin: [{ asin: "b00abc1234", book_id: 3 }],
      },
    },
    plan,
  );
  assert.deepEqual(Object.fromEntries(books), { e: "1", i: "2", a: "3", k: "4" });
  assert.deepEqual(
    Object.fromEntries(booksFromMatch(undefined, planMatch([title("k", [], "6")]))),
    { k: "6" },
  );
  // A title the store already matched keeps its book, though a new title
  // listed first names the same book among its identifiers.
  assert.deepEqual(
    Object.fromEntries(
      booksFromMatch(
        undefined,
        planMatch([title("new", [{ scheme: "hardcoverBook", value: "6" }]), title("old", [], "6")]),
      ),
    ),
    { old: "6" },
  );
});

test("the shelf maps statuses, half stars, reviews and the latest read", () => {
  assert.deepEqual(planShelf(["7", "8"]).variables, { books: [7, 8] });
  const shelf = shelfFromBody({
    data: {
      me: [
        {
          user_books: [
            {
              id: 70,
              book_id: 7,
              status_id: 5,
              rating: "4.5",
              review_raw: " Fine. ",
              reviewed_at: "2026-01-05",
              updated_at: "2026-01-06T00:00:00",
              user_book_reads: [{ id: 700, started_at: "2026-01-01", finished_at: "2026-02-30" }],
            },
            { id: 71, book_id: 7, status_id: 1 },
            { id: 72, book_id: 8, status_id: 4, rating: 9 },
            { id: "bad", book_id: 9 },
          ],
        },
      ],
    },
  });
  assert.deepEqual(shelf.get("7"), {
    id: "70",
    bookId: "7",
    status: "didNotFinish",
    halves: 9,
    review: "Fine.",
    reviewedAtMs: Date.parse("2026-01-05T00:00:00Z"),
    updatedAtMs: Date.parse("2026-01-06T00:00:00Z"),
    readId: "700",
    startedOn: "2026-01-01",
    finishedOn: undefined,
  });
  assert.equal(shelf.get("8")?.status, "unknown");
  assert.equal(shelf.get("8")?.halves, undefined);
  assert.equal(shelf.size, 2);
  // A failed or partial read is an error, never an empty shelf.
  for (const body of [
    { data: { me: { user_books: "x" } } },
    { data: { me: null }, errors: [{ message: "resolver failed" }] },
    { data: { me: [] } },
    { data: { me: { user_books: [] } }, errors: [{ message: "partial" }] },
  ]) {
    assert.throws(() => shelfFromBody(body), ProviderFailure);
  }
  assert.equal(shelfFromBody({ data: { me: [{ user_books: [] }] } }).size, 0);
});

test("days and instants refuse what is not a date", () => {
  assert.equal(day("2024-02-29"), "2024-02-29");
  assert.equal(day("2023-02-29"), undefined);
  assert.equal(day("2026-01-02T10:00:00Z"), "2026-01-02");
  assert.equal(day("0999-01-01"), undefined);
  assert.equal(day(20260102), undefined);
  assert.equal(instant("2026-01-02 03:04:05"), Date.parse("2026-01-02T03:04:05Z"));
  assert.equal(instant("2026-01-02T03:04:05+02:00"), Date.parse("2026-01-02T01:04:05Z"));
  assert.equal(instant("soon"), undefined);
  assert.equal(instant("1960-01-01"), undefined);
  assert.equal(instant(5), undefined);
});

test("entries answer every placed title, unshelved ones with no status", () => {
  const titles = [title("w1", []), title("w2", []), title("w3", [])];
  const books = new Map([
    ["w1", "7"],
    ["w2", "8"],
  ]);
  const shelf = new Map([["7", row({ review: "Good.", halves: 6 })]]);
  const entries = entriesFor(titles, books, shelf);
  assert.equal(entries.length, 2);
  assert.equal(entries[0]?.reviewText, "Good.");
  assert.equal(entries[0]?.reviewChangedAtUnixMs, 1_000);
  assert.equal(entries[0]?.ratingSteps, 6);
  assert.deepEqual(entries[1], {
    productId: "w2",
    storeRef: "8",
    finished: "unknown",
    readingStatus: "none",
  });
  const undated = entriesFor(
    [title("w1", [])],
    books,
    new Map([["7", row({ updatedAtMs: undefined })]]),
  );
  assert.equal(undated[0]?.readingStatusChangedAtUnixMs, undefined);
  assert.equal(undated[0]?.ratingSteps, 0);
});

test("writes add, change and remove rows, and date the latest read", () => {
  const shelf = new Map([
    ["7", row({ readId: "700" })],
    ["8", row({ id: "80", bookId: "8" })],
  ]);
  const { steps, refused } = planWrites(
    [
      change(
        { readingStatus: true, ratings: true, review: true },
        { readingStatus: "read", ratingSteps: 7, reviewText: "Yes." },
      ),
      change({ readingStatus: true }, { productId: "w2", storeRef: "8", readingStatus: "none" }),
      change(
        { ratings: true, readingDates: true },
        { productId: "w3", storeRef: "9", ratingSteps: 0, finishedOn: "2026-02-03" },
      ),
      change({ readingDates: true }, { productId: "w4", storeRef: "7", startedOn: "bad" }),
      change({ readingStatus: true }, { productId: "w5", storeRef: "" }),
      change({ readingStatus: true }, { productId: "w6", storeRef: "10", readingStatus: "none" }),
      change({}, { productId: "w7", storeRef: "11" }),
    ],
    shelf,
    "2026-03-01",
  );
  assert.deepEqual(
    refused.map((o) => [o.productId, o.status, o.code]),
    [["w5", "refused", "not_matched"]],
  );
  assert.deepEqual(steps[0]?.row, {
    kind: "update",
    id: "70",
    object: { status_id: 3, rating: 3.5, review_markdown: "Yes.", reviewed_at: "2026-03-01" },
  });
  assert.deepEqual(steps[1]?.row, { kind: "delete", id: "80" });
  assert.deepEqual(steps[2]?.row, {
    kind: "insert",
    object: { rating: null, status_id: 3, book_id: 9 },
  });
  assert.deepEqual(steps[2]?.dates, {
    kind: "insert",
    dates: { started_at: null, finished_at: "2026-02-03" },
  });
  assert.deepEqual(steps[3]?.row, { kind: "none" });
  assert.deepEqual(steps[3]?.dates, {
    kind: "update",
    id: "700",
    dates: { started_at: null, finished_at: null },
  });
  assert.deepEqual(steps[4]?.row, { kind: "none" }, "no row to remove");
  assert.deepEqual(steps[5]?.row, { kind: "none" }, "nothing asked");

  const rows = rowMutation(steps);
  assert.match(rows?.query ?? "", /r0: update_user_book\(id: \$i0, object: \$o0\)/);
  assert.match(rows?.query ?? "", /r1: delete_user_book\(id: \$i1\)/);
  assert.match(rows?.query ?? "", /\$o2: UserBookCreateInput!/);
  assert.equal(rowMutation([steps[3]!]), undefined);

  const dates = datesMutation(steps, new Map([["9", "90"]]));
  assert.match(dates?.query ?? "", /d2: insert_user_book_read\(user_book_id: \$u2/);
  assert.match(dates?.query ?? "", /d3: update_user_book_read\(id: \$i3/);
  assert.equal(dates?.variables["u2"], 90);
  assert.equal(datesMutation([steps[2]!], new Map()), undefined, "no row yet");
});

test("outcomes follow each step's answers", () => {
  const { steps } = planWrites(
    [
      change({ readingStatus: true }, { productId: "a", readingStatus: "reading" }),
      change({ readingStatus: true }, { productId: "b", readingStatus: "read", storeRef: "8" }),
      change(
        { readingDates: true },
        { productId: "c", storeRef: "9", startedOn: "2026-01-01", finishedOn: "2026-01-02" },
      ),
      change({}, { productId: "d" }),
    ],
    new Map(),
    "2026-03-01",
  );
  const answers = mutationAnswers(
    {
      data: { r0: { id: 1, error: null }, r1: { id: null, error: "Book \u0007 locked" }, r2: "x" },
    },
    "r",
    steps.length,
  );
  const outcomes = outcomesOf(steps, answers, new Map(), true);
  assert.deepEqual(
    outcomes.map((o) => o.status),
    ["applied", "refused", "failed", "applied"],
  );
  assert.equal(outcomes[1]?.message, "Hardcover refused the change: Book ? locked");
  assert.equal(
    outcomesOf([steps[2]!], new Map([[0, { id: "1", error: undefined }]]), new Map(), false)[0]
      ?.status,
    "failed",
  );
});

/**
 * Client options whose `fetch` answers each request with the next body.
 *
 * @param bodies - The answers, in order.
 * @returns The options and the request bodies seen.
 */
function scripted(bodies: unknown[]): { options: ClientOptions; seen: unknown[] } {
  const seen: unknown[] = [];
  return {
    options: {
      fetch: (_url, init) => {
        seen.push(JSON.parse(String(init.body)) as unknown);
        return Promise.resolve(new Response(JSON.stringify(bodies.shift())));
      },
      version: "0.1.0",
      accessToken: "test-token-123",
    },
    seen,
  };
}

test("a read with nothing placed asks once and answers nothing", async () => {
  const { options, seen } = scripted([{ data: { byEdition: [], byIsbn: [], byAsin: [] } }]);
  assert.deepEqual(
    await readPersonal(options, [title("w", [{ scheme: "isbn", value: "0143127748" }])]),
    [],
  );
  assert.equal(seen.length, 1);
});

test("a write reads the shelf, changes rows, then dates", async () => {
  const { options, seen } = scripted([
    { data: { me: [{ user_books: [{ id: 70, book_id: 7, status_id: 2 }] }] } },
    { data: { r0: { id: 70, error: null } } },
  ]);
  const outcomes = await writePersonal(
    options,
    [change({ readingStatus: true }, { readingStatus: "read" })],
    "2026-03-01",
  );
  assert.deepEqual(outcomes, [{ productId: "w1", status: "applied" }]);
  assert.equal(seen.length, 2);
  const none = scripted([]);
  assert.deepEqual(
    await writePersonal(
      none.options,
      [change({ readingStatus: true }, { storeRef: "" })],
      "2026-03-01",
    ),
    [
      {
        productId: "w1",
        status: "refused",
        code: "not_matched",
        message: "Hardcover has not matched this title to a book",
      },
    ],
  );
  assert.equal(none.seen.length, 0);
});

test("dates go on the read Hardcover opened with the shelf change, else on a new one", async () => {
  const reading = change(
    { readingStatus: true, readingDates: true },
    { readingStatus: "reading", startedOn: "2026-02-27" },
  );
  const shelved = (reads: unknown[]) => ({
    data: { me: [{ user_books: [{ id: 70, book_id: 7, status_id: 2, user_book_reads: reads }] }] },
  });
  const wanted = { data: { me: [{ user_books: [{ id: 70, book_id: 7, status_id: 1 }] }] } };
  const moved = { data: { r0: { id: 70, error: null } } };
  const dated = { data: { d0: { id: 9, error: null } } };
  for (const [reads, call] of [
    [[{ id: 9, started_at: "2026-03-01" }], "update_user_book_read(id: $i0"],
    [[], "insert_user_book_read(user_book_id: $u0"],
  ] as const) {
    const { options, seen } = scripted([wanted, moved, shelved([...reads]), dated]);
    assert.deepEqual(await writePersonal(options, [reading], "2026-03-01"), [
      { productId: "w1", status: "applied" },
    ]);
    assert.equal(seen.length, 4);
    const sent = seen[3] as { query: string; variables: Record<string, unknown> };
    assert.ok(sent.query.includes(call), sent.query);
    assert.deepEqual(sent.variables["d0"], { started_at: "2026-02-27", finished_at: null });
  }
});

test("one book answers for one title", () => {
  const titles = [
    title("w1", [{ scheme: "isbn", value: "9780000000002" }]),
    title("w2", [{ scheme: "isbn", value: "9780000000002" }]),
    title("w3", [], "7"),
    title("w4", [{ scheme: "isbn", value: "9780000000019" }]),
  ];
  const plan = planMatch(titles);
  const books = booksFromMatch(
    {
      data: {
        byIsbn: [
          { isbn_13: "9780000000002", book_id: 5 },
          { isbn_13: "9780000000019", book_id: 7 },
        ],
      },
    },
    plan,
  );
  assert.equal(books.get("w1"), "5");
  assert.equal(books.has("w2"), false, "the second work on book 5 stays unmatched");
  assert.equal(books.get("w3"), "7", "a known book is claimed first");
  assert.equal(books.has("w4"), false, "book 7 is taken");
});

test("a rating for a book on no shelf is refused, not shelved by guess", () => {
  const { steps, refused } = planWrites(
    [change({ ratings: true }, { productId: "w1", storeRef: "5", ratingSteps: 8 })],
    new Map(),
    "2026-03-01",
  );
  assert.equal(steps.length, 0);
  assert.equal(refused[0]?.code, "not_shelved");
});

test("a review reads back from the field a write sets", () => {
  const rows = shelfFromBody({
    data: {
      me: {
        user_books: [
          {
            id: 1,
            book_id: 5,
            status_id: 3,
            review_markdown: "**Loved** it",
            review_raw: "Loved it",
          },
          { id: 2, book_id: 6, status_id: 3, review_raw: "Older review" },
        ],
      },
    },
  });
  assert.equal(rows.get("5")?.review, "**Loved** it");
  assert.equal(rows.get("6")?.review, "Older review");
});

test("reviews lose stray control characters and keep tabs and line breaks", () => {
  assert.equal(reviewText("First\u000csecond\tthird\nfourth\u0085"), "First second\tthird\nfourth");
  assert.equal(reviewText("\u0001\u0002"), undefined);
  assert.equal(reviewText(7), undefined);
});
