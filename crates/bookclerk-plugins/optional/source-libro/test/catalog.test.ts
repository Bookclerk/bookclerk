/**
 * The signed-out catalog against a fake Libro.fm: search, detail, Discover
 * candidates and purchase lookups, plus the record rules. Ported from the
 * native guest's wiremock and unit tests.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import type {
  CatalogHit,
  ExpandCandidatesParams,
  PurchaseHintParams,
  SearchCatalogParams,
} from "@bookclerk/plugin-sdk/workerd";

import { BASE, installFake, json, type FakeLibro, type Seen } from "./fake-libro.ts";

const {
  CATALOG_USER_AGENT,
  DEFAULT_SEARCH_LIMIT,
  abridgedFlag,
  catalogDetail,
  expandCandidates,
  exploreSearchPath,
  isbnDigits,
  isbnOrSlug,
  isoDurationMinutes,
  libroHit,
  parseDetails,
  parseSearchPage,
  purchaseAnswer,
  searchCatalog,
  usdCents,
} = await import("../src/catalog.ts");
const { APP_VER } = await import("../src/client.ts");

/** The fake of the running test. */
let fake: FakeLibro | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

/** An answer the fake gives: a JSON body, or a ready response. */
type Answer = unknown;

/** What the fake Libro.fm catalog answers. */
interface Catalog {
  /** Search answers by exact `q`; a query not listed answers `404`. */
  search?: Record<string, Answer>;
  /** Details answers by ISBN; an ISBN not listed answers `404`. */
  details?: Record<string, Answer>;
  /** The answer to any search not listed in `search`. */
  anySearch?: Answer;
}

/**
 * Installs a fake catalog that requires the honest user agent and the
 * app's version header on every call.
 *
 * @param catalog - What it answers.
 * @returns The fake.
 */
function serve(catalog: Catalog): FakeLibro {
  const detailsPrefix = exploreSearchPath().replace("explore/search", "explore/audiobook_details/");
  fake = installFake((seen: Seen) => {
    assert.equal(seen.headers["user-agent"], CATALOG_USER_AGENT);
    assert.equal(seen.headers["x-librofm-appver"], APP_VER);
    assert.equal(seen.headers["authorization"], undefined);
    if (seen.path === exploreSearchPath()) {
      const q = seen.query.get("q") ?? "";
      return catalog.search?.[q] ?? catalog.anySearch;
    }
    if (seen.path.startsWith(detailsPrefix)) {
      return catalog.details?.[decodeURIComponent(seen.path.slice(detailsPrefix.length))];
    }
    return undefined;
  });
  return fake;
}

/**
 * One search row shaped like the live signed-out API.
 *
 * @param isbn - The ISBN, a JSON number as the API sends it.
 * @param title - The title.
 * @param author - The author.
 * @returns The row.
 */
function row(isbn: number, title: string, author: string): Record<string, unknown> {
  return {
    title,
    isbn,
    authors: [author],
    cover_url: `//covers.libro.fm/${isbn}_1120.jpg`,
    catalog_info: { bookseller_pick: false, new_release: false, coming_soon: false },
    audiobook_info: { narrators: ["Nia Narrator"] },
  };
}

/**
 * A search page envelope.
 *
 * @param rows - The rows.
 * @returns The envelope.
 */
function page(rows: unknown[]): Record<string, unknown> {
  return {
    user_info: { signed_in: false },
    audiobook_collection: { page: 1, total_pages: 1, audiobooks: rows },
  };
}

/**
 * A details body with a price, sale flag and related rows.
 *
 * @param isbn - The ISBN.
 * @param title - The title.
 * @param price - The list price, as the API writes it.
 * @param forSale - Whether Libro.fm sells it.
 * @param related - Related rows.
 * @returns The body.
 */
function details(
  isbn: number,
  title: string,
  price: string,
  forSale: boolean,
  related: unknown[] = [],
): Record<string, unknown> {
  return {
    user_info: { signed_in: false },
    data: {
      audiobook: {
        title,
        isbn,
        authors: ["Frank Herbert"],
        description: "<p>Desert planet.</p>",
        publisher: "Macmillan Audio",
        series: "Dune",
        series_num: 1,
        abridged: false,
        genres: [{ name: "Science Fiction" }],
        audiobook_info: { narrators: ["Scott Brick"], duration: 75720 },
      },
      related_audiobooks: related,
      purchase_info: { price, for_sale: forSale, credit_restricted: false },
    },
  };
}

/**
 * A details body whose audio is in `language` (a MARC code, as the live
 * API sends it), priced $14.99.
 *
 * @param isbn - The ISBN.
 * @param title - The title.
 * @param language - The language code.
 * @param forSale - Whether Libro.fm sells it.
 * @returns The body.
 */
function detailsIn(isbn: number, title: string, language: string, forSale: boolean): unknown {
  const body = details(isbn, title, "14.99", forSale);
  const audiobook = (body["data"] as { audiobook: { audiobook_info: Record<string, unknown> } })
    .audiobook;
  audiobook.audiobook_info["audio_language"] = language;
  return body;
}

/**
 * Search parameters.
 *
 * @param query - The query.
 * @param limit - Most hits.
 * @returns The parameters.
 */
function search(query: string, limit: number): SearchCatalogParams {
  return { query, region: "us", limit, page: 1, sort: "relevance", field: "any" };
}

/**
 * A Discover seed with every optional field empty.
 *
 * @param source - The seed's store.
 * @param productId - Its product id.
 * @param title - Its title.
 * @param limit - Most candidates.
 * @param authors - Its authors.
 * @returns The seed.
 */
function seed(
  source: string,
  productId: string,
  title: string,
  limit: number,
  authors?: string,
): ExpandCandidatesParams {
  const s: ExpandCandidatesParams = { source, productId, title, region: "us", limit };
  if (authors !== undefined) s.authors = authors;
  return s;
}

/**
 * A purchase query.
 *
 * @param over - Fields to set.
 * @returns The query.
 */
function hint(over: Partial<PurchaseHintParams> = {}): PurchaseHintParams {
  return { region: "us", withPrice: false, lookup: "unspecified", ...over };
}

/**
 * A hit's narrators.
 *
 * @param hit - The hit.
 * @returns Their names.
 */
function narrators(hit: CatalogHit): string[] {
  return hit.credits.filter((c) => c.role === "narrator").map((c) => c.name);
}

test("search uses the app API with an honest user agent", async () => {
  serve({
    search: {
      dune: page([
        row(9781427201447, "Dune", "Frank Herbert"),
        row(9781427201448, "Dune Messiah", "Frank Herbert"),
      ]),
    },
  });
  const hits = await searchCatalog(BASE, search("dune", 1));
  assert.equal(hits.length, 1);
  assert.equal(hits[0]?.title, "Dune");
  assert.equal(hits[0]?.origin, "search");
  assert.equal(hits[0]?.coverUrl, "https://covers.libro.fm/9781427201447_1120.jpg");
  assert.equal(fake?.seen[0]?.query.get("page"), "1");
});

test("search ranks its hits for relevance, and for no other sort", async () => {
  const rows = [
    row(9781427201447, "Dune", "Frank Herbert"),
    row(9781427201448, "Dune Messiah", "Frank Herbert"),
  ];
  serve({ search: { dune: page(rows) } });
  const ranks = async (over: Partial<SearchCatalogParams>): Promise<(number | undefined)[]> =>
    (await searchCatalog(BASE, { ...search("dune", 5), ...over })).map((hit) => hit.rankHint);
  assert.deepEqual(await ranks({}), [1, 2]);
  assert.deepEqual(await ranks({ page: 3 }), [11, 12]);
  assert.deepEqual(await ranks({ sort: "popularity" }), [undefined, undefined]);
});

test("search with a zero limit returns the default page", async () => {
  const rows = Array.from({ length: 25 }, (_, i) =>
    row(9781427201400 + i, `Dune ${i}`, "Frank Herbert"),
  );
  serve({ search: { dune: page(rows) } });
  const hits = await searchCatalog(BASE, search("dune", 0));
  assert.equal(hits.length, DEFAULT_SEARCH_LIMIT);
  assert.equal(hits[0]?.title, "Dune 0");
});

test("search reports a refusal instead of scraping HTML", async () => {
  serve({ anySearch: new Response("<html>403</html>", { status: 403 }) });
  await assert.rejects(searchCatalog(BASE, search("dune", 5)), (err: unknown) => {
    assert.ok(err instanceof PluginError);
    assert.equal(err.code, "unavailable");
    assert.match(err.message, /403/);
    return true;
  });
  // An empty query never reaches the network.
  assert.deepEqual(await searchCatalog(BASE, search("  ", 5)), []);
  assert.equal(fake?.seen.length, 1);
});

test("a 429 reaches the host as rate limited", async () => {
  serve({ anySearch: json({}, 429, { "retry-after": "3" }) });
  await assert.rejects(searchCatalog(BASE, search("dune", 5)), { code: "rate_limited" });
  await assert.rejects(catalogDetail(BASE, "9781427201447"), { code: "rate_limited" });
});

test("detail keeps only the exact ISBN", async () => {
  serve({
    search: {
      "9781427201447": page([
        row(9780000000001, "Something Else", "Other"),
        row(9781427201447, "Dune", "Frank Herbert"),
      ]),
      "9780000000099": page([row(9780000000001, "Fuzzy", "Other")]),
    },
  });
  const hit = await catalogDetail(BASE, "9781427201447-dune");
  assert.equal(hit?.title, "Dune");
  assert.equal(hit?.origin, "libro catalog");
  assert.deepEqual(hit === null ? [] : narrators(hit), ["Nia Narrator"]);
  assert.equal(await catalogDetail(BASE, "9780000000099"), null);
  const before = fake?.seen.length;
  assert.equal(await catalogDetail(BASE, "B0ASIN0000"), null);
  assert.equal(fake?.seen.length, before, "an ASIN never reaches the network");
});

test("detail prefers the full details record", async () => {
  serve({ details: { "9781427201447": details(9781427201447, "Dune", "29.99", true) } });
  const hit = await catalogDetail(BASE, "9781427201447");
  assert.equal(hit?.origin, "libro details");
  assert.equal(hit?.description, "<p>Desert planet.</p>");
  assert.deepEqual(hit?.seriesEntries, [{ name: "Dune", position: "1" }]);
  assert.equal(hit?.lengthMinutes, 1262n);
  assert.equal(hit?.priceCents, 2999n);
  assert.equal(hit?.priceLabel, "$29.99");
  assert.deepEqual(hit?.genres, [{ path: [{ name: "Science Fiction" }] }]);
  assert.equal(hit?.abridgement, "unabridged");
  assert.deepEqual(hit === null ? [] : narrators(hit), ["Scott Brick"]);
});

test("detail falls back to search when details fail", async () => {
  serve({
    details: { "9781427201447": json({}, 500) },
    search: { "9781427201447": page([row(9781427201447, "Dune", "Frank Herbert")]) },
  });
  const hit = await catalogDetail(BASE, "9781427201447");
  assert.equal(hit?.origin, "libro catalog");
});

test("an ISBN-10 finds its ISBN-13 search row", async () => {
  serve({
    search: {
      "0306406152": page([row(9780306406157, "Signal Theory", "A. Author")]),
    },
  });
  const hit = await catalogDetail(BASE, "0306406152");
  assert.equal(hit?.title, "Signal Theory");
  const answer = await purchaseAnswer(BASE, hint({ isbn: "0-306-40615-2" }));
  assert.equal(answer.hint?.productId, "9780306406157");
});

test("expand finds more by the author without the seed", async () => {
  serve({
    search: {
      "Frank Herbert": page([
        row(9781427201447, "Dune", "Frank Herbert"),
        row(9781427201448, "Dune Messiah", "Frank Herbert"),
        row(9781427201449, "Children of Dune", "Frank Herbert"),
      ]),
    },
  });
  const hits = await expandCandidates(
    BASE,
    seed("libro", "9781427201447", "Dune", 2, "Frank Herbert, Brian Herbert"),
  );
  assert.deepEqual(
    hits.map((h) => h.title),
    ["Dune Messiah", "Children of Dune"],
  );
  assert.equal(hits[0]?.origin, "libro more by Frank Herbert");
  // A Libro seed without authors has nothing to search for.
  assert.deepEqual(await expandCandidates(BASE, seed("libro", "9781427201447", "Dune", 2)), []);
  assert.deepEqual(
    await expandCandidates(BASE, seed("libro", "9781427201447", "Dune", 0, "A")),
    [],
  );
});

test("expand searches title and author for other stores", async () => {
  serve({ search: { "Dune Frank Herbert": page([row(9781427201447, "Dune", "Frank Herbert")]) } });
  const hits = await expandCandidates(
    BASE,
    seed("audible", "B002V1OF70", "Dune", 3, "Frank Herbert"),
  );
  assert.equal(hits.length, 1);
  assert.ok(hits[0]?.origin.startsWith("libro catalog search"));
});

test("expand searches the title alone without authors", async () => {
  serve({ search: { Dune: page([row(9781427201447, "Dune", "Frank Herbert")]) } });
  const hits = await expandCandidates(BASE, seed("audible", "B002V1OF70", " Dune ", 3));
  assert.equal(hits.length, 1);
  assert.ok(hits[0]?.origin.startsWith("libro catalog search"));
  assert.deepEqual(await expandCandidates(BASE, seed("audible", "B002V1OF70", "  ", 3)), []);
});

test("expand reads each row in full for its language", async () => {
  serve({
    search: {
      "Project Hail Mary Andy Weir": page([
        row(9781603935470, "Project Hail Mary", "Andy Weir"),
        row(9788466372206, "Proyecto Hail Mary", "Andy Weir"),
        row(9781603935471, "Unsold", "Andy Weir"),
        row(9781603935472, "No details", "Andy Weir"),
      ]),
    },
    details: {
      "9781603935470": detailsIn(9781603935470, "Project Hail Mary", "eng", true),
      "9788466372206": detailsIn(9788466372206, "Proyecto Hail Mary", "spa", true),
      "9781603935471": detailsIn(9781603935471, "Unsold", "eng", false),
    },
  });
  const hits = await expandCandidates(
    BASE,
    seed("audible", "B08FHBV4ZX", "Project Hail Mary", 4, "Andy Weir"),
  );
  assert.deepEqual(
    hits.map((h) => [h.title, h.language, h.priceCents]),
    [
      ["Project Hail Mary", "eng", 1499n],
      ["Proyecto Hail Mary", "spa", 1499n],
      ["No details", undefined, undefined],
    ],
  );
  assert.ok(hits.every((h) => h.origin === "libro catalog search (“Project Hail Mary”)"));
});

test("expand uses the app's related titles for Libro.fm seeds, read in full", async () => {
  serve({
    details: {
      "9781427201447": details(9781427201447, "Dune", "29.99", true, [
        row(9781427201447, "Dune", "Frank Herbert"),
        row(9780441013593, "Hyperion", "Dan Simmons"),
        row(9789464303018, "Duin", "Frank Herbert"),
      ]),
      "9789464303018": detailsIn(9789464303018, "Duin", "dut", true),
    },
  });
  const hits = await expandCandidates(BASE, seed("libro", "9781427201447", "Dune", 5));
  assert.deepEqual(
    hits.map((h) => [h.title, h.language]),
    [
      ["Hyperion", undefined],
      ["Duin", "dut"],
    ],
  );
  assert.ok(hits.every((h) => h.origin === "libro related to “Dune”"));
});

test("purchase hints prefer the ISBN, then fall back to the title", async () => {
  serve({
    search: {
      "9781427201447": page([row(9781427201447, "Dune", "Frank Herbert")]),
      "9780000000099": page([]),
      "Dune Frank Herbert": page([row(9781427201450, "Dune (Movie Tie-In)", "Frank Herbert")]),
    },
  });
  const byIsbn = await purchaseAnswer(
    BASE,
    hint({ isbn: "9781427201447", title: "Dune", withPrice: true }),
  );
  assert.equal(byIsbn.hint?.productId, "9781427201447");
  assert.equal(byIsbn.hint?.url, "https://libro.fm/audiobooks/9781427201447");
  assert.equal(byIsbn.hint?.priceCents, undefined);

  const byTitle = await purchaseAnswer(
    BASE,
    hint({ isbn: "9780000000099", title: "Dune", authors: "Frank Herbert" }),
  );
  assert.equal(byTitle.hint?.productId, "9781427201450");
  assert.equal(byTitle.hint?.title, "Dune (Movie Tie-In)");

  // An ASIN is never treated as an ISBN, and no title means no search.
  const asinOnly = await purchaseAnswer(BASE, hint({ productId: "B002V1OF70" }));
  assert.equal(asinOnly.hint, null);
  assert.deepEqual(asinOnly.records, []);
});

test("a lookup Libro.fm did not answer is not finished, a miss is", async () => {
  serve({ anySearch: json({}, 500) });
  const unanswered = { hint: null, records: [], incomplete: true };
  assert.deepEqual(await purchaseAnswer(BASE, hint({ title: "Dune" })), unanswered);
  const byIsbn = hint({ isbn: "9781427201447", lookup: "isbn" });
  assert.deepEqual(await purchaseAnswer(BASE, byIsbn), unanswered);
  fake?.restore();
  serve({ anySearch: page([]) });
  const miss = await purchaseAnswer(BASE, byIsbn);
  assert.deepEqual([miss.hint, miss.incomplete], [null, undefined]);
});

test("a rate limit during a purchase lookup reaches the host", async () => {
  serve({ anySearch: json({}, 429), details: { "9781427201447": json({}, 429) } });
  await assert.rejects(purchaseAnswer(BASE, hint({ title: "Dune" })), { code: "rate_limited" });
  await assert.rejects(purchaseAnswer(BASE, hint({ isbn: "9781427201447" })), {
    code: "rate_limited",
  });
});

test("purchase hints carry the list price from details", async () => {
  serve({
    details: {
      "9781427201447": details(9781427201447, "Dune", "29.99", true),
      "9780000000099": details(9780000000099, "Dune (Region Locked)", "9.99", false),
    },
    search: { Dune: page([row(9781427201447, "Dune", "Frank Herbert")]) },
  });
  const priced = await purchaseAnswer(BASE, hint({ isbn: "9781427201447", withPrice: true }));
  assert.equal(priced.hint?.priceCents, 2999n);
  assert.equal(priced.hint?.listPriceLabel, "$29.99");
  assert.equal(priced.hint?.currency, "USD");
  assert.equal(priced.hint?.creditSale, "accepted");
  assert.equal(priced.hint?.creditPrice, undefined, "Libro.fm does not say how many");

  const unpriced = await purchaseAnswer(BASE, hint({ isbn: "9781427201447" }));
  assert.equal(unpriced.hint?.priceCents, undefined);
  assert.equal(unpriced.hint?.creditSale, undefined);

  const viaTitle = await purchaseAnswer(
    BASE,
    hint({ isbn: "9780000000099", title: "Dune", withPrice: true }),
  );
  assert.equal(viaTitle.hint?.productId, "9781427201447");
  assert.equal(viaTitle.hint?.priceCents, 2999n);
});

test("purchase hints never offer an edition details refused", async () => {
  serve({
    details: {
      "9780000000099": details(9780000000099, "Dune (Region Locked)", "9.99", false),
      "9780000000098": details(9780000000098, "Dune Messiah", "9.99", false),
    },
    search: {
      // The title search ranks the refused edition first.
      Dune: page([
        row(9780000000099, "Dune (Region Locked)", "Frank Herbert"),
        row(9781427201450, "Dune (Movie Tie-In)", "Frank Herbert"),
      ]),
      "Dune Messiah": page([row(9780000000098, "Dune Messiah", "Frank Herbert")]),
      "Dune Messiah Frank Herbert": page([
        row(9780000000098, "Dune Messiah", "Frank Herbert"),
        row(9780000000097, "Dune Messiah (Anniversary)", "Frank Herbert"),
      ]),
    },
  });
  const next = await purchaseAnswer(BASE, hint({ isbn: "9780000000099", title: "Dune" }));
  assert.equal(next.hint?.productId, "9781427201450");

  // A URL-only caller skips an unavailable title match for the next row.
  const skipped = await purchaseAnswer(
    BASE,
    hint({ title: "Dune Messiah", authors: "Frank Herbert" }),
  );
  assert.equal(skipped.hint?.productId, "9780000000097");
  assert.equal(skipped.hint?.priceCents, undefined);

  // A title match whose own details say it is not for sale gives no hint.
  const refused = await purchaseAnswer(BASE, hint({ title: "Dune Messiah", withPrice: true }));
  assert.equal(refused.hint, null);
});

test("purchase hints fall back to the title when the ISBN lookup fails", async () => {
  serve({
    details: { "9781427201447": json({}, 500) },
    search: {
      "9781427201447": json({}, 503),
      Dune: page([row(9781427201450, "Dune (Movie Tie-In)", "Frank Herbert")]),
    },
  });
  const answer = await purchaseAnswer(BASE, hint({ isbn: "9781427201447", title: "Dune" }));
  assert.equal(answer.hint?.productId, "9781427201450");
});

test("purchase hints search titles when details lack the audiobook", async () => {
  serve({
    details: { "9781427201447": { data: { purchase_info: { for_sale: true, price: "9.99" } } } },
    search: { Dune: page([row(9781427201450, "Dune (Movie Tie-In)", "Frank Herbert")]) },
  });
  const answer = await purchaseAnswer(
    BASE,
    hint({ isbn: "9781427201447", title: "Dune", withPrice: true }),
  );
  assert.equal(answer.hint?.productId, "9781427201450");
  assert.equal(answer.hint?.priceCents, undefined);
});

test("purchase hints offer a title match without a valid ISBN", async () => {
  serve({ search: { Odd: page([{ isbn: "12345", title: "Odd" }]) } });
  const answer = await purchaseAnswer(BASE, hint({ title: "Odd" }));
  assert.equal(answer.hint?.productId, "12345");
});

test("an ISBN lookup never falls back to a title search", async () => {
  serve({
    details: { "9780000000099": details(9780000000099, "Dune (Region Locked)", "9.99", false) },
    search: { Dune: page([row(9781427201447, "Dune", "Frank Herbert")]) },
  });
  const exact = await purchaseAnswer(
    BASE,
    hint({ isbn: "9780000000099", title: "Dune", withPrice: true, lookup: "isbn" }),
  );
  assert.equal(exact.hint, null);
  assert.deepEqual(exact.records, []);
  assert.ok(!fake?.paths().includes(exploreSearchPath()));
});

test("a title search returns every for-sale row as a record", async () => {
  serve({
    search: {
      "Dune Frank Herbert": page([
        row(9781427201447, "Dune", "Frank Herbert"),
        row(9780000000099, "Dune (Region Locked)", "Frank Herbert"),
        row(9781250000001, "Dune (Full Cast)", "Frank Herbert"),
        row(9781250000002, "Dune (Unlisted)", "Frank Herbert"),
      ]),
    },
    details: {
      "9781427201447": details(9781427201447, "Dune", "29.99", true),
      "9780000000099": details(9780000000099, "Dune (Region Locked)", "9.99", false),
      "9781250000001": details(9781250000001, "Dune (Full Cast)", "39.99", true),
    },
  });
  const answer = await purchaseAnswer(
    BASE,
    hint({ title: "Dune", authors: "Frank Herbert", withPrice: true, lookup: "title" }),
  );
  assert.deepEqual(
    answer.records.map((p) => [
      p.record.productId,
      p.record.identifiers.find((id) => id.scheme === "isbn")?.value,
      p.hint.priceCents,
    ]),
    [
      ["9781427201447", "9781427201447", 2999n],
      ["9781250000001", "9781250000001", 3999n],
      ["9781250000002", "9781250000002", undefined],
    ],
  );
  assert.equal(answer.records[0]?.record.publisher, "Macmillan Audio");
  assert.equal(answer.hint?.productId, "9781427201447");
  assert.equal(answer.hint?.priceCents, 2999n);
});

test("search pages and details refuse answers of the wrong shape", () => {
  assert.throws(() => parseSearchPage("[]", 5), { code: "unavailable" });
  assert.throws(() => parseSearchPage("{", 5), { code: "unavailable" });
  assert.throws(() => parseSearchPage('{"audiobook_collection":3}', 5), { code: "unavailable" });
  assert.deepEqual(parseSearchPage('{"audiobook_collection":null}', 5), []);
  assert.deepEqual(parseSearchPage("{}", 5), []);
  assert.throws(() => parseDetails("1"), { code: "unavailable" });
  assert.throws(() => parseDetails('{"data":[]}'), { code: "unavailable" });
  assert.deepEqual(parseDetails("{}"), { related: [], forSale: true });
});

test("a row needs an ISBN and a title, and reads every field spelling", () => {
  assert.equal(libroHit({ title: "No ISBN" }), undefined);
  assert.equal(libroHit({ isbn: "978", title: "  " }), undefined);
  assert.equal(libroHit("row"), undefined);
  const hit = libroHit({
    isbn: " 9781427201447 ",
    name: "Dune",
    slug: "9781427201447-dune",
    author: { name: "Frank Herbert" },
    readBy: "Scott Brick, Euan Morton",
    series: { name: "Dune Chronicles" },
    series_number: "1",
    image_url: "https://covers.example/dune.jpg",
    subtitle: " Book One ",
    publisher: { name: "Macmillan" },
    datePublished: "2007-01-01",
    inLanguage: "en",
    genre: "Science Fiction",
    abridged: "unabridged",
    duration: "PT21H2M",
  });
  assert.ok(hit);
  assert.equal(hit.productId, "9781427201447-dune");
  assert.equal(hit.url, "https://libro.fm/audiobooks/9781427201447-dune");
  assert.deepEqual(narrators(hit), ["Scott Brick", "Euan Morton"]);
  assert.deepEqual(
    hit.credits.filter((c) => c.role === "author").map((c) => c.name),
    ["Frank Herbert"],
  );
  assert.deepEqual(hit.seriesEntries, [{ name: "Dune Chronicles", position: "1" }]);
  assert.equal(hit.coverUrl, "https://covers.example/dune.jpg");
  assert.equal(hit.subtitle, "Book One");
  assert.equal(hit.publisher, "Macmillan");
  assert.equal(hit.publishedAt, "2007-01-01");
  assert.equal(hit.language, "en");
  assert.deepEqual(hit.genres, [{ path: [{ name: "Science Fiction" }] }]);
  assert.equal(hit.abridgement, "unabridged");
  assert.equal(hit.lengthMinutes, 1262n);
  assert.equal(libroHit({ isbn: 1, title: "t", length_minutes: 90 })?.lengthMinutes, 90n);
  assert.equal(libroHit({ isbn: 1, title: "t", duration: 6000 })?.lengthMinutes, 100n);
  assert.equal(libroHit({ isbn: 1, title: "t", duration: 600 })?.lengthMinutes, undefined);
});

test("a details answer carries its price and sample onto the audiobook", () => {
  const body = details(9781427201447, "Dune", "0", true) as { data: Record<string, unknown> };
  body.data["sample_url"] = "https://samples.libro.fm/dune.mp3";
  const free = parseDetails(JSON.stringify(body));
  assert.equal(free.audiobook?.priceCents, undefined);
  assert.equal(free.audiobook?.sampleUrl, "https://samples.libro.fm/dune.mp3");
  body.data["sample_url"] = "http://insecure.example/dune.mp3";
  assert.equal(parseDetails(JSON.stringify(body)).audiobook?.sampleUrl, undefined);
});

test("ISBNs and slugs are told apart from other ids", () => {
  assert.equal(isbnOrSlug(" 9781427201447 "), "9781427201447");
  assert.equal(isbnOrSlug("978-1-4272-0144-7"), "978-1-4272-0144-7");
  assert.equal(isbnOrSlug("9781427201447-dune"), "9781427201447-dune");
  assert.equal(isbnOrSlug("030640615x"), "030640615x");
  assert.equal(isbnOrSlug("B002V1OF70"), undefined);
  assert.equal(isbnOrSlug(""), undefined);
  assert.equal(isbnOrSlug("9781427201447-"), "9781427201447-");
  assert.equal(isbnDigits("9781427201447-dune"), "9781427201447");
  assert.equal(isbnDigits("0-306-40615-x"), "030640615X");
  assert.equal(isbnDigits("dune"), undefined);
});

test("flags, durations and prices read as the API writes them", () => {
  assert.equal(abridgedFlag(true), true);
  assert.equal(abridgedFlag(0), false);
  assert.equal(abridgedFlag(1.5), undefined);
  assert.equal(abridgedFlag(" Abridged "), true);
  assert.equal(abridgedFlag("no"), false);
  assert.equal(abridgedFlag("maybe"), undefined);
  assert.equal(abridgedFlag(null), undefined);
  assert.equal(isoDurationMinutes("PT11H19M21S"), 679);
  assert.equal(isoDurationMinutes("pt45s"), 0);
  assert.equal(isoDurationMinutes("PT"), undefined);
  assert.equal(isoDurationMinutes("PT0S"), undefined);
  assert.equal(isoDurationMinutes("P1D"), undefined);
  assert.equal(usdCents("33.59"), 3359n);
  assert.equal(usdCents(" 7.5 "), 750n);
  assert.equal(usdCents("7."), 700n);
  assert.equal(usdCents(12), 1200n);
  assert.equal(usdCents("-1"), undefined);
  assert.equal(usdCents("1.999"), undefined);
  assert.equal(usdCents("92233720368547758.08"), undefined);
  assert.equal(usdCents(null), undefined);
  assert.equal(usdCents(Number.NaN), undefined);
});
