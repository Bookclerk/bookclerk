/**
 * Unit tests for Hardcover request planning and response mapping.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  DEFAULT_LIMIT,
  MAX_EDITION_IDS,
  MAX_GENRES,
  MAX_LIMIT,
  MAX_RETRY_AFTER_MS,
  MAX_TEXT,
  ProviderFailure,
  authorization,
  clampLimit,
  creditRole,
  editionIdentifiers,
  formatKinds,
  graphqlData,
  groupsFromPlacement,
  hardcoverId,
  isbn13,
  normalizeAsin,
  normalizeIsbn,
  planEditions,
  planLookup,
  planSearch,
  recordFromEdition,
  recordFromHit,
  recordsFromLookup,
  recordsFromSearch,
  retryAfterMs,
  text,
  titlesOverlap,
  userAgent,
} from "../src/hardcover.ts";

/** The credential a provider without a lookup account receives. */
const NO_ACCOUNT = { accountId: "", credentials: new Uint8Array(), refreshKeptElsewhere: false };

/**
 * Reads a fixture body.
 *
 * @param name - File name under `test/fixtures/`.
 * @returns The parsed JSON.
 */
function fixture(name: string): unknown {
  return JSON.parse(readFileSync(new URL(`fixtures/${name}`, import.meta.url), "utf8")) as unknown;
}

/**
 * Asserts that `run` throws a `ProviderFailure` of `code`.
 *
 * @param run - The call under test.
 * @param code - Expected failure code.
 * @param message - Pattern the message must match.
 */
function throwsWith(run: () => unknown, code: string, message: RegExp): void {
  assert.throws(run, (err: unknown) => {
    assert.ok(err instanceof ProviderFailure);
    assert.equal(err.code, code);
    assert.match(err.message, message);
    return true;
  });
}

test("retryAfterMs reads seconds and dates and caps the wait", () => {
  assert.equal(retryAfterMs(null, 0), undefined);
  assert.equal(retryAfterMs("7", 0), 7000);
  assert.equal(retryAfterMs("99999", 0), MAX_RETRY_AFTER_MS);
  assert.equal(retryAfterMs("Thu, 01 Jan 1970 00:00:10 GMT", 4000), 6000);
  assert.equal(retryAfterMs("Thu, 01 Jan 1970 00:00:10 GMT", 20_000), 0);
  assert.equal(retryAfterMs("soon", 0), undefined);
});

test("authorization accepts a handed token and refuses others", () => {
  assert.equal(authorization("abcdefgh123"), "Bearer abcdefgh123");
  for (const bad of [undefined, "", "   ", "short", "has space inside", "tök€n-not-ascii"]) {
    throwsWith(() => authorization(bad), "unauthorized", /linked account/);
  }
});

test("userAgent names the plugin and its version", () => {
  assert.equal(userAgent("1.2.3"), "Bookclerk-Hardcover/1.2.3 (https://bookclerk.app)");
});

test("clampLimit keeps limits in range", () => {
  assert.equal(clampLimit(undefined), DEFAULT_LIMIT);
  assert.equal(clampLimit(0), DEFAULT_LIMIT);
  assert.equal(clampLimit(Number.NaN), DEFAULT_LIMIT);
  assert.equal(clampLimit(3.7), 3);
  assert.equal(clampLimit(500), MAX_LIMIT);
});

test("ISBNs and ASINs are normalised", () => {
  assert.equal(normalizeIsbn("978-0-593-13520-4"), "9780593135204");
  assert.equal(normalizeIsbn("0-8044-2957-x"), "080442957X");
  assert.equal(normalizeIsbn("12345"), undefined);
  assert.equal(isbn13("0593135202"), "9780593135204");
  assert.equal(isbn13("080442957X"), "9780804429573");
  assert.equal(isbn13("9780593135204"), "9780593135204");
  assert.equal(normalizeAsin(" b08g9prs1k "), "B08G9PRS1K");
  assert.equal(normalizeAsin("B08G9PRS1"), undefined);
  assert.equal(normalizeAsin("ßßßßßßßßßß"), undefined);
});

test("hardcoverId accepts positive safe integers only", () => {
  assert.equal(hardcoverId(42), "42");
  assert.equal(hardcoverId("42"), "42");
  assert.equal(hardcoverId(0), undefined);
  assert.equal(hardcoverId(1.5), undefined);
  assert.equal(hardcoverId("042"), undefined);
  assert.equal(hardcoverId("9999999999999999"), undefined);
  assert.equal(hardcoverId(null), undefined);
});

test("text trims, repairs and caps strings", () => {
  assert.equal(text("  hi "), "hi");
  assert.equal(text("   "), undefined);
  assert.equal(text(5), undefined);
  assert.equal(text("a\uD800b"), "a�b");
  const long = "x".repeat(MAX_TEXT - 1) + "📚";
  assert.equal(text(long)?.length, MAX_TEXT - 1);
  // The cap counts UTF-8 bytes and never splits a character.
  const wide = "書".repeat(3000);
  const capped = text(wide, 8192) ?? "";
  assert.ok(new TextEncoder().encode(capped).byteLength <= 8192);
  assert.equal(capped, "書".repeat(2730));
  assert.equal(text("書".repeat(10), 30), "書".repeat(10));
});

test("creditRole maps Hardcover contributions", () => {
  assert.equal(creditRole(null), "author");
  assert.equal(creditRole(undefined), "author");
  assert.equal(creditRole(""), "author");
  assert.equal(creditRole("Author"), "author");
  assert.equal(creditRole("Narrator"), "narrator");
  assert.equal(creditRole("reader"), "narrator");
  assert.equal(creditRole("Translator"), "translator");
  assert.equal(creditRole("Editor"), "editor");
  assert.equal(creditRole("Illustrations"), "illustrator");
  assert.equal(creditRole("Illustrator"), "illustrator");
  assert.equal(creditRole("Adapter"), "adaptor");
  assert.equal(creditRole("Adaptor"), "adaptor");
  assert.equal(creditRole("Foreword"), undefined);
});

test("formatKinds maps reading formats", () => {
  assert.deepEqual(formatKinds(1), { media: "print", expression: "text" });
  assert.deepEqual(formatKinds(2), { media: "audio", expression: "narration" });
  assert.deepEqual(formatKinds(4), { media: "ebook", expression: "text" });
  assert.equal(formatKinds(3), undefined);
  assert.equal(formatKinds(null), undefined);
  assert.equal(formatKinds(null, "Signed first edition"), undefined);
  assert.deepEqual(formatKinds(null, "Audible Audio"), { media: "audio", expression: "narration" });
  assert.deepEqual(formatKinds(null, "MP3 CD"), { media: "audio", expression: "narration" });
  assert.deepEqual(formatKinds(null, "Kindle Edition"), { media: "ebook", expression: "text" });
  assert.deepEqual(formatKinds(null, "Mass Market Paperback"), {
    media: "print",
    expression: "text",
  });
  assert.deepEqual(formatKinds(2, "Paperback"), { media: "audio", expression: "narration" });
});

test("planLookup asks for ISBN and ASIN editions in one request", () => {
  const plan = planLookup({
    credential: NO_ACCOUNT,
    identifiers: [
      { scheme: "isbn", value: "0-593-13520-2" },
      { scheme: "asin", value: "b08g9prs1k", marketplace: "us" },
      { scheme: "openLibraryWork", value: "OL1W" },
      { scheme: "isbn", value: "not an isbn" },
    ],
    limit: 3,
  });
  assert.equal(plan.limit, 3);
  assert.ok(plan.graphql);
  assert.deepEqual(plan.graphql.variables, {
    limit: 3,
    asins: ["B08G9PRS1K"],
    isbns: ["0593135202", "9780593135204"],
  });
  assert.match(plan.graphql.query, /byAsin: editions/);
  assert.match(plan.graphql.query, /byIsbn: editions/);
  assert.equal(plan.asinMarketplaces.get("B08G9PRS1K"), "us");
});

test("planLookup leaves out a field with nothing to ask", () => {
  const isbnOnly = planLookup({
    credential: NO_ACCOUNT,
    identifiers: [{ scheme: "isbn", value: "9780593135204" }],
  });
  assert.doesNotMatch(isbnOnly.graphql?.query ?? "", /byAsin/);
  assert.equal(isbnOnly.limit, DEFAULT_LIMIT);
  const asinOnly = planLookup({
    credential: NO_ACCOUNT,
    identifiers: [{ scheme: "asin", value: "B08G9PRS1K" }],
  });
  assert.doesNotMatch(asinOnly.graphql?.query ?? "", /byIsbn/);
  assert.equal(asinOnly.asinMarketplaces.size, 0);
});

test("planLookup without a served identifier makes no request", () => {
  const plan = planLookup({
    credential: NO_ACCOUNT,
    identifiers: [{ scheme: "openLibraryEdition", value: "OL1M" }],
  });
  assert.equal(plan.graphql, undefined);
  throwsWith(
    () => planLookup({ credential: NO_ACCOUNT, identifiers: [] }),
    "invalid_params",
    /identifier/,
  );
});

test("planSearch searches title and author, and refuses a blank title", () => {
  const plan = planSearch({
    credential: NO_ACCOUNT,
    title: " Project Hail Mary ",
    author: "Andy Weir",
    limit: 2,
  });
  assert.deepEqual(plan.graphql.variables, { query: "Project Hail Mary Andy Weir", perPage: 4 });
  assert.equal(plan.titleFilter, "project hail mary");
  assert.equal(plan.limit, 2);
  assert.deepEqual(
    planSearch({ credential: NO_ACCOUNT, title: "Dune", limit: 20 }).graphql.variables,
    {
      query: "Dune",
      perPage: 25,
    },
  );
  throwsWith(() => planSearch({ credential: NO_ACCOUNT, title: "  " }), "invalid_params", /title/);
});

test("planEditions keys asked identifiers by ISBN-13 or ASIN", () => {
  const a = { scheme: "isbn" as const, value: "0593135202" };
  const b = { scheme: "isbn" as const, value: "9780593135204" };
  const c = { scheme: "asin" as const, value: "B08G9PRS1K" };
  const plan = planEditions({
    credential: NO_ACCOUNT,
    identifiers: [a, b, c, { scheme: "openLibraryWork", value: "OL1W" }],
    mediaKinds: ["audio"],
  });
  assert.deepEqual(plan.asked.get("9780593135204"), [a, b]);
  assert.deepEqual(plan.asked.get("B08G9PRS1K"), [c]);
  assert.deepEqual(plan.graphql?.variables, {
    isbns: ["0593135202", "9780593135204"],
    asins: ["B08G9PRS1K"],
  });
  assert.equal(
    planEditions({
      credential: NO_ACCOUNT,
      identifiers: [{ scheme: "openLibraryWork", value: "OL1W" }],
      mediaKinds: [],
    }).graphql,
    undefined,
  );
  throwsWith(
    () => planEditions({ credential: NO_ACCOUNT, identifiers: [], mediaKinds: [] }),
    "invalid_params",
    /1 to/,
  );
  const many = Array.from({ length: MAX_EDITION_IDS + 1 }, (_, i) => ({
    scheme: "isbn" as const,
    value: String(9780000000000 + i),
  }));
  throwsWith(
    () => planEditions({ credential: NO_ACCOUNT, identifiers: many, mediaKinds: [] }),
    "invalid_params",
    /1 to/,
  );
});

test("graphqlData reads data and turns errors into failures", () => {
  assert.deepEqual(graphqlData({ data: { a: 1 }, errors: [{ message: "partial" }] }), { a: 1 });
  throwsWith(() => graphqlData([]), "unavailable", /not GraphQL/);
  throwsWith(() => graphqlData({}), "unavailable", /no data/);
  throwsWith(
    () =>
      graphqlData({
        errors: [{ message: "field not found\n", extensions: { code: "validation-failed" } }],
      }),
    "unavailable",
    /field not found/,
  );
  throwsWith(
    () =>
      graphqlData({
        errors: [{ message: "Could not verify JWT", extensions: { code: "invalid-jwt" } }],
      }),
    "unauthorized",
    /refused the API key/,
  );
  throwsWith(
    () => graphqlData({ errors: [{ message: "missing scope read:catalog" }] }),
    "unauthorized",
    /scope/,
  );
});

test("recordsFromLookup maps editions with their book, ASIN matches first", () => {
  const plan = planLookup({
    credential: NO_ACCOUNT,
    identifiers: [
      { scheme: "isbn", value: "9780593135204" },
      { scheme: "asin", value: "B08G9PRS1K", marketplace: "us" },
    ],
  });
  const records = recordsFromLookup(fixture("lookup.json"), plan);
  assert.equal(records.length, 2);
  const [audio, print] = records;
  assert.ok(audio && print);
  assert.deepEqual(audio, {
    title: "Project Hail Mary",
    abridgement: "unknown",
    workKind: "book",
    expressionKind: "narration",
    mediaKind: "audio",
    identifiers: [
      { scheme: "isbn", value: "9780593395561" },
      { scheme: "asin", value: "B08G9PRS1K", marketplace: "us" },
    ],
    credits: [
      { name: "Andy Weir", role: "author", level: "roleDefault", storeContributorId: "204214" },
      { name: "Ray Porter", role: "narrator", level: "roleDefault", storeContributorId: "99881" },
    ],
    seriesEntries: [],
    genres: [
      { path: [{ name: "Science fiction", sourceId: "science-fiction" }] },
      { path: [{ name: "Fiction", sourceId: "fiction" }] },
    ],
    description: "Ryland Grace is the sole survivor on a desperate, last-chance mission.",
    coverUrl: "https://assets.hardcover.app/edition/30410002/cover.jpg",
    url: "https://hardcover.app/books/project-hail-mary",
    publisher: "Audible Studios",
    lengthMinutes: 971,
    publishedAt: "2021-05-04",
    language: "en",
    ratingOverall: 4.52,
    ratingCount: 18234,
  });
  assert.equal(print.mediaKind, "print");
  assert.equal(print.expressionKind, "text");
  assert.deepEqual(print.identifiers, [{ scheme: "isbn", value: "9780593135204" }]);
  assert.equal(print.lengthMinutes, undefined);
  assert.equal(recordsFromLookup(fixture("lookup.json"), { ...plan, limit: 1 }).length, 1);
});

test("recordsFromLookup reads series and falls back to edition authors", () => {
  const plan = planLookup({
    credential: NO_ACCOUNT,
    identifiers: [{ scheme: "isbn", value: "9780547928210" }],
  });
  const [record] = recordsFromLookup(fixture("lookup-series.json"), plan);
  assert.deepEqual(record?.seriesEntries, [
    { name: "The Lord of the Rings", position: "1", storeSeriesId: "437" },
    { name: "Middle-earth Universe", position: "4", storeSeriesId: "9000" },
  ]);
  assert.deepEqual(record?.credits, [
    { name: "J.R.R. Tolkien", role: "author", level: "roleDefault", storeContributorId: "656983" },
  ]);
  const bare = recordFromEdition({
    isbn_13: "9780547928210",
    reading_format_id: 1,
    title: "Bare",
    cached_contributors: [{ author: { name: "Only Edition" } }],
    release_date: "sometime",
    book: { release_year: 1954, title: "Bare", subtitle: "Bare" },
  });
  assert.deepEqual(bare?.credits, [{ name: "Only Edition", role: "author", level: "roleDefault" }]);
  assert.equal(bare?.publishedAt, "1954");
  assert.equal(bare?.subtitle, undefined);
});

test("recordFromEdition refuses rows without a title or identifier", () => {
  assert.equal(recordFromEdition(null), undefined);
  assert.equal(recordFromEdition({ title: "No ids" }), undefined);
  assert.equal(recordFromEdition({ isbn_13: "9780547928210" }), undefined);
  assert.equal(recordFromEdition({ isbn_13: "9780547928210", title: "No format" }), undefined);
  const fromBook = recordFromEdition({
    isbn_13: "9780547928210",
    edition_format: "Hardcover",
    book: { title: "Book title" },
  });
  assert.equal(fromBook?.title, "Book title");
  assert.equal(fromBook?.mediaKind, "print");
});

test("recordFromEdition drops unsafe URLs, odd languages and bad numbers", () => {
  const record = recordFromEdition({
    isbn_13: "9780547928210",
    title: "T",
    cached_image: { url: "http://insecure.example/c.jpg" },
    language: { code2: "english" },
    reading_format_id: 2,
    audio_seconds: 30,
    book: {
      slug: "../../etc",
      cached_image: { url: "https://user:pw@example.org/c.jpg" },
      rating: 0,
      ratings_count: 1.5,
      cached_tags: { Genre: [{ tag: "A" }, { tag: "A" }, { tag: 5 }] },
    },
  });
  assert.equal(record?.coverUrl, undefined);
  assert.equal(record?.url, undefined);
  assert.equal(record?.language, undefined);
  assert.equal(record?.lengthMinutes, undefined);
  assert.equal(record?.ratingOverall, undefined);
  assert.equal(record?.ratingCount, undefined);
  assert.deepEqual(record?.genres, [{ path: [{ name: "A" }] }]);
  const badUrl = recordFromEdition({
    isbn_13: "9780547928210",
    reading_format_id: 1,
    title: "T",
    cached_image: { url: "https://exa mple.org/x" },
  });
  assert.equal(badUrl?.coverUrl, undefined);
  const unparsable = recordFromEdition({
    isbn_13: "9780547928210",
    reading_format_id: 1,
    title: "T",
    cached_image: { url: "https://[bad" },
  });
  assert.equal(unparsable?.coverUrl, undefined);
});

test("genres are capped", () => {
  const tags = Array.from({ length: MAX_GENRES + 5 }, (_, i) => ({ tag: `G${i}` }));
  const record = recordFromEdition({
    isbn_13: "9780547928210",
    reading_format_id: 1,
    title: "T",
    book: { cached_tags: { Genre: tags } },
  });
  assert.equal(record?.genres.length, MAX_GENRES);
});

test("editionIdentifiers prefers ISBN-13 and converts ISBN-10", () => {
  assert.deepEqual(editionIdentifiers({ isbn_10: "0593135202" }), [
    { scheme: "isbn", value: "9780593135204" },
  ]);
  assert.deepEqual(editionIdentifiers({ isbn_13: "junk", isbn_10: "junk", asin: "x" }), []);
});

test("recordsFromSearch keeps hits whose title overlaps the asked one", () => {
  const plan = planSearch({ credential: NO_ACCOUNT, title: "Project Hail Mary", limit: 5 });
  const records = recordsFromSearch(fixture("search.json"), plan);
  assert.deepEqual(
    records.map((r) => r.title),
    ["Project Hail Mary", "Project Hail Mary: A Study Guide"],
  );
  const [first, second] = records;
  assert.equal(first?.mediaKind, "print");
  assert.equal(first?.expressionKind, "text");
  assert.deepEqual(first?.identifiers, []);
  assert.equal(first?.url, "https://hardcover.app/books/project-hail-mary");
  assert.equal(first?.coverUrl, "https://assets.hardcover.app/books/427578/cover.jpg");
  assert.equal(first?.publishedAt, "2021");
  assert.deepEqual(first?.genres, [
    { path: [{ name: "Science fiction" }] },
    { path: [{ name: "Fiction" }] },
  ]);
  assert.deepEqual(second?.credits, [{ name: "Somebody", role: "author", level: "roleDefault" }]);
  assert.deepEqual(second?.seriesEntries, [
    { name: "Study Guides", position: "2", storeSeriesId: "55" },
  ]);
  assert.equal(recordsFromSearch(fixture("search.json"), { ...plan, limit: 1 }).length, 1);
});

test("recordsFromSearch tolerates empty and odd answers", () => {
  const plan = planSearch({ credential: NO_ACCOUNT, title: "x" });
  assert.deepEqual(recordsFromSearch({ data: { search: null } }, plan), []);
  assert.deepEqual(recordsFromSearch({ data: { search: { results: { hits: 5 } } } }, plan), []);
  throwsWith(
    () => recordsFromSearch({ data: { search: "x" } }, plan),
    "unavailable",
    /not an object/,
  );
  assert.equal(recordFromHit({ title: " " }), undefined);
  const hit = recordFromHit({
    title: "x",
    subtitle: "y",
    featured_series: { series: { name: "S" }, position: 1.5 },
  });
  assert.equal(hit?.subtitle, "y");
  assert.deepEqual(hit?.seriesEntries, [{ name: "S", position: "1.5" }]);
});

test("titlesOverlap matches either way, ignoring case", () => {
  assert.ok(titlesOverlap("dune", "Dune Messiah"));
  assert.ok(titlesOverlap("dune messiah", "DUNE"));
  assert.ok(!titlesOverlap("dune", "Foundation"));
});

test("groupsFromPlacement lists a book's editions per asked identifier", () => {
  const asked = { scheme: "isbn" as const, value: "0-593-13520-2" };
  const plan = planEditions({
    credential: NO_ACCOUNT,
    identifiers: [asked],
    mediaKinds: ["audio"],
  });
  const groups = groupsFromPlacement(fixture("placement.json"), plan);
  assert.equal(groups.length, 1);
  const [group] = groups;
  assert.deepEqual(group?.identifier, asked);
  assert.deepEqual(group?.workIdentifiers, []);
  assert.deepEqual(
    group?.editions.map((e) => [e.mediaKind, e.identifiers]),
    [
      [
        "audio",
        [
          { scheme: "isbn", value: "9780593395561" },
          { scheme: "asin", value: "B08G9PRS1K" },
        ],
      ],
    ],
  );
  assert.deepEqual(group?.otherIdentifiers, [{ scheme: "isbn", value: "9781529100624" }]);

  const every = groupsFromPlacement(
    fixture("placement.json"),
    planEditions({ credential: NO_ACCOUNT, identifiers: [asked], mediaKinds: [] }),
  );
  assert.deepEqual(
    every[0]?.editions.map((e) => e.mediaKind),
    ["print", "audio", "ebook"],
  );
});

test("groupsFromPlacement places each identifier once and skips strangers", () => {
  const plan = planEditions({
    credential: NO_ACCOUNT,
    identifiers: [{ scheme: "asin", value: "B08G9PRS1K" }],
    mediaKinds: [],
  });
  const body = {
    data: {
      editions: [
        null,
        { isbn_13: "9780000000002", book: { editions: [] } },
        {
          asin: "B08G9PRS1K",
          book: {
            editions: [
              { id: 1, title: "A", asin: "B08G9PRS1K", reading_format_id: 2 },
              { id: 1, title: "A", asin: "B08G9PRS1K", reading_format_id: 2 },
              "x",
              { reading_format_id: 2 },
            ],
          },
        },
        { asin: "B08G9PRS1K", book: null },
      ],
    },
  };
  const groups = groupsFromPlacement(body, plan);
  assert.equal(groups.length, 1);
  assert.equal(groups[0]?.editions.length, 1);
  assert.deepEqual(groupsFromPlacement({ data: { editions: null } }, plan), []);
});
