/**
 * Unit tests for the pure planning and mapping in `wikipedia.ts`.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  DEFAULT_RETRY_AFTER_MS,
  MAX_OL_IDS,
  MAX_PASSAGE_BYTES,
  MAX_RETRY_AFTER_MS,
  MIN_PLOT_CHARS,
  articleFromQuery,
  factsFromEntities,
  hyphenations,
  hyphenations10,
  isbn10,
  isbnQueryUrl,
  itemsFromIsbnQuery,
  isbn13,
  itemsFromSearch,
  passageOf,
  pickArticles,
  planItems,
  plotSection,
  retryAfterMs,
  userAgent,
  wikiLanguage,
  workItems,
} from "../src/wikipedia.ts";

test("isbn13 checks digits and converts ISBN-10", () => {
  assert.equal(isbn13("978-0-593-13520-4"), "9780593135204");
  assert.equal(isbn13("9780593135205"), undefined);
  assert.equal(isbn13("0-441-17271-7"), "9780441172719");
  assert.equal(isbn13("080442957X"), "9780804429573");
  assert.equal(isbn13("0441172718"), undefined);
  assert.equal(isbn13("abc"), undefined);
});

test("every hyphenation keeps the digits and the parts", () => {
  const forms = hyphenations("9780593135204");
  assert.equal(forms.length, 25);
  assert.equal(new Set(forms).size, 25);
  assert.ok(forms.includes("978-0-593-13520-4"));
  for (const form of forms) {
    assert.equal(form.replace(/-/g, ""), "9780593135204");
    assert.equal(form.split("-").length, 5);
  }
});

test("isbn10 gives the ISBN-10 of a 978 ISBN-13 and none for 979", () => {
  assert.equal(isbn10("9780441172719"), "0441172717");
  assert.equal(isbn10("9780804429573"), "080442957X");
  assert.equal(isbn10("9791032305690"), undefined);
  const forms = hyphenations10("080442957X");
  assert.equal(forms.length, 25);
  assert.ok(forms.includes("0-8044-2957-X"));
  for (const form of forms) assert.equal(form.replace(/-/g, ""), "080442957X");
});

test("the ISBN query asks both statements in one URL Wikimedia accepts", () => {
  const plan = planItems({
    identifiers: [
      { scheme: "isbn", value: "9780441172719" },
      { scheme: "isbn", value: "9791032305690" },
      { scheme: "isbn", value: "080442957X" },
    ],
    languages: ["en"],
  });
  const url = isbnQueryUrl(plan) ?? "";
  assert.ok(url.startsWith("https://query.wikidata.org/sparql?"));
  // Three ISBNs, 25 ISBN-13 forms each and 25 ISBN-10 forms for the two 978s.
  const sparql = new URL(url).searchParams.get("query") ?? "";
  assert.equal(sparql.match(/"[\dX-]+"/g)?.length, 125);
  assert.ok(url.length < 7000, `URL of ${url.length} characters`);
  assert.equal(isbnQueryUrl(planItems({ identifiers: [], languages: [] })), undefined);
  const only979 = isbnQueryUrl(
    planItems({ identifiers: [{ scheme: "isbn", value: "9791032305690" }], languages: [] }),
  );
  assert.doesNotMatch(new URL(only979 ?? "").searchParams.get("query") ?? "", /P957/);
});

test("ISBN query answers are ranked by the plan's ISBN order", () => {
  const plan = planItems({
    identifiers: [
      { scheme: "isbn", value: "9780441172719" },
      { scheme: "isbn", value: "9780593135204" },
    ],
    languages: [],
  });
  const row = (item: unknown, isbn: unknown): unknown => ({
    item: { value: item },
    isbn: { value: isbn },
  });
  const body = {
    results: {
      bindings: [
        row("http://www.wikidata.org/entity/Q2", "978-0-593-13520-4"),
        row("http://www.wikidata.org/entity/Q1", "0-441-17271-7"),
        row("http://www.wikidata.org/entity/Q1", "978-0-441-17271-9"),
        row("http://www.wikidata.org/entity/Q3", "978-1-111-11111-1"),
        row("http://example.org/Q4", "978-0-441-17271-9"),
        row("http://www.wikidata.org/entity/L5", "978-0-441-17271-9"),
        "noise",
        { item: 1 },
      ],
    },
  };
  assert.deepEqual(itemsFromIsbnQuery(body, plan), ["Q1", "Q2"]);
  assert.deepEqual(itemsFromIsbnQuery({ results: { bindings: {} } }, plan), []);
  assert.deepEqual(itemsFromIsbnQuery(null, plan), []);
});

test("planItems keeps usable ids and languages, capped", () => {
  const plan = planItems({
    identifiers: [
      ...Array.from({ length: MAX_OL_IDS + 2 }, (_, i) => ({
        scheme: "openLibraryWork" as const,
        value: `OL${i + 1}W`,
      })),
      { scheme: "openLibraryEdition", value: "OL5M" },
      { scheme: "openLibraryWork", value: "OL5" },
      { scheme: "isbn", value: "9780593135204" },
      { scheme: "isbn", value: "978-0-593-13520-4" },
      { scheme: "asin", value: "B0" },
    ],
    languages: ["EN-gb", "en", "zh_Hant", "1x", "de", "fr"],
  });
  assert.equal(plan.openLibrary.length, MAX_OL_IDS);
  assert.deepEqual(plan.isbns, ["9780593135204"]);
  assert.deepEqual(plan.languages, ["en", "zh", "de"]);
  assert.deepEqual(planItems({ identifiers: [], languages: [] }).languages, ["en"]);
  assert.equal(wikiLanguage("toolong"), undefined);
});

test("retryAfterMs reads seconds and dates, defaulting to five seconds", () => {
  assert.equal(retryAfterMs("2", 0), 2000);
  assert.equal(retryAfterMs(null, 0), DEFAULT_RETRY_AFTER_MS);
  assert.equal(retryAfterMs("soon", 0), DEFAULT_RETRY_AFTER_MS);
  assert.equal(retryAfterMs("99999", 0), MAX_RETRY_AFTER_MS);
  assert.equal(retryAfterMs(new Date(10_000).toUTCString(), 4_000), 6_000);
  assert.equal(retryAfterMs(new Date(0).toUTCString(), 4_000), 0);
});

test("userAgent carries a plausible contact only", () => {
  assert.equal(
    userAgent("1.2.3", " ops@example.org "),
    "Bookclerk-Wikipedia/1.2.3 (ops@example.org; https://bookclerk.app)",
  );
  assert.equal(userAgent("1.2.3", "a)b@c"), "Bookclerk-Wikipedia/1.2.3 (https://bookclerk.app)");
  assert.equal(userAgent("1.2.3", 7), "Bookclerk-Wikipedia/1.2.3 (https://bookclerk.app)");
});

test("itemsFromSearch keeps distinct item ids only", () => {
  assert.deepEqual(
    itemsFromSearch({
      query: {
        search: [{ title: "Q1" }, { title: "Q1" }, { title: "Property:P1" }, 3, { title: "Q2" }],
      },
    }),
    ["Q1", "Q2"],
  );
  assert.deepEqual(itemsFromSearch({ query: { search: "x" } }), []);
  assert.deepEqual(itemsFromSearch(null), []);
  assert.deepEqual(
    itemsFromSearch({
      query: { search: Array.from({ length: 20 }, (_, i) => ({ title: `Q${i + 1}` })) },
    }).length,
    10,
  );
});

test("factsFromEntities reads edition links and wanted sitelinks", () => {
  const facts = factsFromEntities(
    {
      entities: {
        Q1: {
          claims: {
            P629: [
              { mainsnak: { datavalue: { value: { id: "Q2" } } } },
              { mainsnak: { datavalue: { value: { id: "Q2" } } } },
              { mainsnak: { datavalue: { value: "Q3" } } },
              "junk",
            ],
          },
          sitelinks: {
            enwiki: { title: "Dune" },
            dewiki: { title: "Bad|Title" },
            frwiki: { title: "Dune (roman)" },
          },
        },
        Q9: { missing: "" },
        P1: { claims: {} },
        Q4: "junk",
      },
    },
    ["en", "de"],
  );
  assert.deepEqual([...facts.keys()], ["Q1"]);
  assert.deepEqual(facts.get("Q1")?.editionOf, ["Q2"]);
  assert.deepEqual([...(facts.get("Q1")?.articles ?? new Map())], [["en", "Dune"]]);
  assert.equal(factsFromEntities({}, ["en"]).size, 0);
});

test("workItems follows editions to works and lists the ones to read", () => {
  const facts = factsFromEntities(
    {
      entities: {
        Q1: { claims: { P629: [{ mainsnak: { datavalue: { value: { id: "Q2" } } } }] } },
        Q3: { sitelinks: { enwiki: { title: "Three" } } },
      },
    },
    ["en"],
  );
  assert.deepEqual(workItems(["Q1", "Q3", "Q5"], facts), { works: ["Q2", "Q3"], unread: ["Q2"] });
  assert.deepEqual(pickArticles(["Q2", "Q3"], facts, ["de", "en"]), [
    { lang: "en", title: "Three" },
  ]);
});

test("articleFromQuery needs a title, a text and a positive revision", () => {
  const page = { title: "X", extract: "text", revisions: [{ revid: 12 }] };
  assert.deepEqual(articleFromQuery({ query: { pages: [page] } }), {
    title: "X",
    revision: "12",
    extract: "text",
  });
  for (const broken of [
    { ...page, revisions: [{ revid: 0 }] },
    { ...page, revisions: [{ revid: 1.5 }] },
    { ...page, revisions: [] },
    { ...page, extract: 3 },
    { ...page, title: "" },
    { ...page, invalid: "" },
  ]) {
    assert.equal(articleFromQuery({ query: { pages: [broken] } }), undefined);
  }
  assert.equal(articleFromQuery({ query: { pages: {} } }), undefined);
  assert.equal(articleFromQuery({}), undefined);
});

test("plotSection takes the named section with its subsections and drops markup lines", () => {
  const plot = "Words of the plot. ".repeat(20).trim();
  const extract = `Intro.\n\n\n== Characters ==\nA.\n\n\n== Plot summary ==\n${plot}\n\n\n=== Part two ===\nMore\u0007 plot.\n\n\n== Reception ==\nGood.`;
  const text = plotSection(extract, "en");
  assert.ok(text?.startsWith("Words of the plot."));
  assert.ok(text?.endsWith("More  plot."));
  assert.equal(plotSection(extract, "de"), undefined, "German headings differ");
  assert.equal(plotSection("== Plot ==\nshort", "en"), undefined);
  assert.ok(plotSection(`== Handlung ==\n${plot}`, "de"));
  assert.ok(plotSection(`== Plot ==\n${plot}`, "xx"), "unknown languages use English headings");
});

test("plotSection cuts at a paragraph end within the byte cap", () => {
  const paragraph = "é".repeat(10_000);
  const extract = `== Plot ==\n${Array.from({ length: 8 }, () => paragraph).join("\n\n")}`;
  const text = plotSection(extract, "en") ?? "";
  assert.ok(new TextEncoder().encode(text).length <= MAX_PASSAGE_BYTES);
  assert.equal(text.split("\n\n").length, 3);
  assert.ok(text.length >= MIN_PLOT_CHARS);
});

test("passageOf credits the revision and refuses oversized fields", () => {
  const extract = `== Plot ==\n${"A plot sentence. ".repeat(20)}`;
  const passage = passageOf("en", { title: "A B", revision: "9", extract });
  assert.equal(passage?.sourceUrl, "https://en.wikipedia.org/w/index.php?title=A+B&oldid=9");
  assert.equal(passage?.kind, "plot");
  assert.equal(passageOf("en", { title: "x".repeat(3000), revision: "9", extract }), undefined);
  assert.equal(passageOf("en", { title: "A", revision: "9", extract: "none" }), undefined);
});
