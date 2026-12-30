/**
 * The public catalog against a fake Chirp: search, detail, Discover
 * candidates, batched purchase lookups and deals, plus the record rules.
 * Ported from the native guest's wiremock and unit tests.
 */

import "./sdk.ts";

import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import type {
  PurchaseHint,
  PurchaseHintParams,
  SearchCatalogParams,
} from "@bookclerk/plugin-sdk/workerd";

import type { CatalogAudiobook, ProductPricing } from "../src/client.ts";
import { GRAPHQL_URL, installFake, json, type FakeChirp } from "./fake-chirp.ts";
import { PluginError } from "./sdk.ts";

const {
  DEFAULT_SEARCH_LIMIT,
  catalogDetail,
  expandCandidates,
  languageFetchLimit,
  listFeeds,
  listSeries,
  purchaseAnswers,
  readFeed,
  FEED_PAGE_MAX,
  searchCatalog,
} = await import("../src/catalog.ts");
const queries = await import("../src/queries.ts");
const { ChirpClient, slugCandidates } = await import("../src/client.ts");
const {
  applyPricing,
  catalogHit,
  chirpDate,
  isbnFromCoverUrl,
  languageMatches,
  moneyLabelCents,
  primaryAuthor,
  purchaseTitleMatches,
} = await import("../src/records.ts");

/** The fake of the running test. */
let fake: FakeChirp | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

/** A client for the fake's endpoint. */
const client = (): InstanceType<typeof ChirpClient> => new ChirpClient(GRAPHQL_URL);

/**
 * A price query for the Chirp product `id`.
 *
 * @param id - The product id.
 * @returns The query.
 */
function priced(id: string): PurchaseHintParams {
  return {
    productId: id,
    title: `Title ${id}`,
    region: "us",
    withPrice: true,
  } as PurchaseHintParams;
}

/**
 * A title-only price query.
 *
 * @param title - The title.
 * @param authors - Its authors.
 * @returns The query.
 */
function byTitle(title: string, authors?: string): PurchaseHintParams {
  const q = { title, region: "us", withPrice: true } as PurchaseHintParams;
  if (authors !== undefined) q.authors = authors;
  return q;
}

/**
 * Search params.
 *
 * @param over - Fields to change.
 * @returns The params.
 */
function search(over: Partial<SearchCatalogParams>): SearchCatalogParams {
  return {
    query: "title",
    region: "us",
    limit: 10,
    page: 1,
    sort: "relevance",
    field: "any",
    ...over,
  } as SearchCatalogParams;
}

test("a page of titles is priced in one aliased query", async () => {
  fake = installFake((seen) => {
    assert.equal(seen.operation, "BookclerkAudiobookPricings");
    assert.deepEqual(seen.variables, { id0: "1", id1: "2" });
    return {
      data: {
        a0: {
          id: "1",
          currentProduct: {
            id: "p1",
            discountPrice: "$3.99",
            discountedPriceCents: 399,
            listingPrice: "$19.99",
            isFreeListing: false,
          },
        },
        a1: null,
      },
    };
  });
  const answers = await purchaseAnswers(client(), [priced("1"), priced("2")]);
  assert.equal(answers.length, 2);
  assert.equal(answers[0]?.hint?.priceLabel, "$3.99");
  assert.equal(answers[0]?.hint?.priceCents, 399n);
  assert.equal(answers[0]?.hint?.currency, "USD");
  assert.equal(answers[0]?.hint?.url, "https://www.chirpbooks.com/audiobooks/1");
  assert.equal(answers[1]?.hint?.productId, "2");
  assert.equal(answers[1]?.hint?.priceLabel, undefined);
  assert.equal(fake.seen.length, 1);
});

test("a deal is priced at its sale price, below what Chirp usually charges", async () => {
  // What Chirp answered for a deal on 2026-12-27.
  fake = installFake(() => ({
    data: {
      a0: {
        id: "1",
        currentProduct: {
          id: "p1",
          discountPrice: "$1.99",
          salePriceCents: 199,
          discountedPriceCents: 1399,
          isFreeListing: false,
          timeLeftInDays: 14,
        },
      },
    },
  }));
  const before = Date.now();
  const [answer] = await purchaseAnswers(client(), [priced("1")]);
  assert.equal(answer?.hint?.priceCents, 199n);
  assert.equal(answer?.hint?.priceLabel, "$1.99");
  assert.equal(answer?.hint?.regularPriceCents, 1399n);
  assert.equal(answer?.hint?.regularPriceLabel, "$13.99");
  const ends = Date.parse(answer?.hint?.saleEndsAt ?? "");
  assert.ok(ends > before + 13 * 86_400_000 && ends < before + 16 * 86_400_000);
});

test("pricing without a deal, or with odd numbers, names no sale", () => {
  const priceOf = (over: Partial<ProductPricing>): PurchaseHint => {
    const hint: PurchaseHint = { productId: "1" };
    applyPricing(hint, { discountPrice: "", isFreeListing: false, ...over }, 0);
    return hint;
  };
  const usual = priceOf({ discountPrice: "$7.99", salePriceCents: 799, discountedPriceCents: 799 });
  assert.deepEqual([usual.priceCents, usual.regularPriceCents], [799n, undefined]);
  // Without a label, the cents are what there is.
  assert.equal(priceOf({ salePriceCents: 299, discountedPriceCents: 899 }).priceLabel, "$2.99");
  assert.equal(priceOf({ discountedPriceCents: 899 }).priceCents, 899n);
  assert.equal(priceOf({}).priceCents, undefined);
  // Free for now, and free always.
  const free = priceOf({ discountPrice: "FREE", discountedPriceCents: 1199, timeLeftInDays: 0 });
  assert.deepEqual([free.priceCents, free.priceLabel], [0n, "FREE"]);
  assert.deepEqual([free.regularPriceCents, free.saleEndsAt], [1199n, "1970-01-01T23:59:59Z"]);
  assert.equal(priceOf({ isFreeListing: true, salePriceCents: 5 }).priceLabel, "FREE");
  for (const timeLeftInDays of [-1, 1e9]) {
    const odd = priceOf({ salePriceCents: 1, discountedPriceCents: 2, timeLeftInDays });
    assert.equal(odd.saleEndsAt, undefined);
  }
});

test("many titles are split across queries", async () => {
  fake = installFake(() => ({ data: {} }));
  const queries = Array.from({ length: 120 }, (_, i) => priced(String(i)));
  const answers = await purchaseAnswers(client(), queries);
  assert.equal(answers.length, 120);
  assert.equal(fake.seen.length, 3);
});

test("a 429 reaches the host with its wait", async () => {
  fake = installFake(() => json({}, 429, { "retry-after": "30" }));
  await assert.rejects(purchaseAnswers(client(), [priced("1")]), {
    code: "rate_limited",
    details: { retryAfterMs: 30_000 },
  });
});

test("a 429 on a title lookup stops the batch at once", async () => {
  let asked = 0;
  fake = installFake(async () => {
    asked += 1;
    // The other lookups are still running when the first is refused.
    if (asked > 1) await new Promise((resolve) => setTimeout(resolve, 5));
    return json({}, 429, { "retry-after": "20" });
  });
  const titles = Array.from({ length: 10 }, (_, i) => byTitle(`Title ${i}`));
  await assert.rejects(purchaseAnswers(client(), titles), {
    code: "rate_limited",
    details: { retryAfterMs: 20_000 },
  });
  assert.equal(fake.seen.length, 4, "no lookup starts after the refusal");
});

test("a failed pricing query leaves the titles unpriced", async () => {
  fake = installFake(() => new Response("oops", { status: 500 }));
  const [answer] = await purchaseAnswers(client(), [priced("1")]);
  assert.equal(answer?.hint?.productId, "1");
  assert.equal(answer?.hint?.priceLabel, undefined);
  assert.equal(answer?.incomplete, true, "the host asks for the price again");
  // Nothing to price asks nothing.
  fake.seen.length = 0;
  const unpriced = { ...priced("1"), withPrice: false };
  assert.equal((await purchaseAnswers(client(), [unpriced])).length, 1);
  assert.equal(fake.seen.length, 0);
});

test("known products resolve before the lookup budget runs out", async () => {
  fake = installFake(() => ({ data: {} }));
  const answers = await purchaseAnswers(
    client(),
    [byTitle("Title Only"), { productId: "42", region: "us" } as PurchaseHintParams],
    0,
  );
  assert.equal(answers[0]?.hint, null);
  assert.deepEqual(answers[0]?.records, []);
  assert.equal(answers[0]?.incomplete, true);
  assert.equal(answers[1]?.hint?.productId, "42");
  assert.equal(answers[1]?.incomplete, false);
  assert.deepEqual(fake.operations(), []);
});

test("title lookups run a few at a time and stop when the time is up", async () => {
  let running = 0;
  let most = 0;
  fake = installFake(async () => {
    running += 1;
    most = Math.max(most, running);
    await new Promise((resolve) => setTimeout(resolve, 5));
    running -= 1;
    return { data: { typeahead: { audiobooks: [], authors: [] } } };
  });
  const titles = Array.from({ length: 10 }, (_, i) => byTitle(`Title ${i}`));
  const answers = await purchaseAnswers(client(), titles);
  assert.equal(most, 4);
  assert.ok(answers.every((a) => a.hint === null && a.incomplete === false));
  fake.restore();
  fake = installFake(() => new Promise(() => undefined));
  const slow = await purchaseAnswers(client(), titles, 20);
  assert.ok(slow.every((a) => a.incomplete === true));
});

test("a search or lookup Chirp did not answer is not an empty answer", async () => {
  fake = installFake(() => new Response("oops", { status: 500 }));
  await assert.rejects(searchCatalog(client(), search({ query: "Dune" })));
  const [answer] = await purchaseAnswers(client(), [byTitle("Dune")]);
  assert.deepEqual(answer, { hint: null, records: [], incomplete: true });
  fake.restore();
  fake = installFake(() => json({}, 429));
  await assert.rejects(searchCatalog(client(), search({ query: "Dune" })), {
    code: "rate_limited",
  });
});

test("a title lookup returns priced records for every match", async () => {
  fake = installFake((seen) => {
    if (seen.operation === "BookclerkTypeahead") {
      assert.equal(seen.variables["searchTerm"], "The Sunlit Man Brandon Sanderson");
      return {
        data: {
          typeahead: {
            audiobooks: [
              {
                id: "cast",
                displayTitle: "The Sunlit Man (Dramatized Adaptation)",
                displayAuthors: "Brandon Sanderson",
                displayNarrators: "a full cast",
                publisher: "GraphicAudio",
              },
              {
                id: "narrated",
                displayTitle: "The Sunlit Man",
                displayAuthors: "Brandon Sanderson",
                displayNarrators: "Joe Jameson",
                url: "/audiobooks/narrated",
              },
              { id: "narrated", displayTitle: "The Sunlit Man" },
            ],
            authors: [],
          },
        },
      };
    }
    assert.equal(seen.operation, "BookclerkAudiobookPricings");
    // Each product priced once, the pick first.
    assert.deepEqual(seen.variables, { id0: "narrated", id1: "cast" });
    return {
      data: {
        a0: {
          id: "narrated",
          currentProduct: {
            id: "p1",
            discountPrice: "$9.99",
            discountedPriceCents: 999,
            isFreeListing: false,
          },
        },
        a1: {
          id: "cast",
          currentProduct: {
            id: "p2",
            discountPrice: "$14.99",
            discountedPriceCents: 1499,
            isFreeListing: false,
          },
        },
      },
    };
  });
  const [answer] = await purchaseAnswers(client(), [
    byTitle("The Sunlit Man", "Brandon Sanderson"),
  ]);
  assert.deepEqual(
    answer?.records.map((r) => [
      r.record.productId,
      r.record.credits.filter((c) => c.role === "narrator").map((c) => c.name),
      r.hint.priceCents,
    ]),
    [
      ["cast", ["a full cast"], 1499n],
      ["narrated", ["Joe Jameson"], 999n],
    ],
  );
  assert.equal(answer?.hint?.productId, "narrated");
  assert.equal(answer?.hint?.priceCents, 999n);
  assert.equal(answer?.hint?.url, "https://www.chirpbooks.com/audiobooks/narrated");
  assert.deepEqual(fake.operations(), ["BookclerkTypeahead", "BookclerkAudiobookPricings"]);
});

test("a zero-limit search returns the default page", async () => {
  fake = installFake((seen) => {
    assert.equal(seen.operation, "BookclerkCatalogSearch");
    assert.equal(seen.variables["pageSize"], DEFAULT_SEARCH_LIMIT);
    assert.equal(seen.variables["page"], 2);
    const objects = Array.from({ length: 25 }, (_, i) => ({
      id: `book-${i}`,
      displayTitle: `Title ${i}`,
    }));
    return { data: { audiobooks: { totalCount: 25, objects } } };
  });
  // Page 2 skips typeahead, so the single request is the catalog search.
  const hits = await searchCatalog(client(), search({ limit: 0, page: 2 }));
  assert.equal(hits.length, DEFAULT_SEARCH_LIMIT);
  assert.equal(hits[0]?.title, "Title 0");
  assert.equal(hits[0]?.rankHint, DEFAULT_SEARCH_LIMIT + 1);
  assert.equal(fake.seen.length, 1);
  const popular = await searchCatalog(client(), search({ limit: 0, page: 2, sort: "popularity" }));
  assert.equal(popular[0]?.rankHint, undefined);
});

test("a first-page search tops typeahead up with full results and filters by language", async () => {
  fake = installFake((seen) => {
    if (seen.operation === "BookclerkTypeahead") {
      return {
        data: {
          typeahead: {
            audiobooks: [
              { id: "1", displayTitle: "One", language: "English" },
              { id: "2", displayTitle: "Dos", language: "Spanish" },
            ],
            authors: [],
          },
        },
      };
    }
    assert.equal(seen.operation, "BookclerkCatalogSearch");
    // A language filter asks for a few more.
    assert.equal(seen.variables["pageSize"], 18);
    return {
      data: {
        audiobooks: {
          objects: [
            { id: "1", displayTitle: "One", language: "English", description: "Full row" },
            { id: "3", displayTitle: "Three" },
          ],
        },
      },
    };
  });
  const hits = await searchCatalog(client(), search({ language: "en-US" }));
  assert.deepEqual(
    hits.map((h) => [h.productId, h.description, h.rankHint]),
    [
      ["1", "Full row", 1],
      ["3", undefined, 2],
    ],
  );
});

test("a series search reads the series page", async () => {
  fake = installFake((seen) => {
    assert.equal(seen.operation, "BookclerkSeriesAudiobooks");
    if (seen.variables["slug"] !== "mistborn-audiobooks") return { data: { series: null } };
    return {
      data: {
        series: {
          id: "s1",
          name: "Mistborn",
          slug: "mistborn-audiobooks",
          paginatedAudiobooks: { objects: [{ id: "7", displayTitle: "The Final Empire" }] },
        },
      },
    };
  });
  const hits = await searchCatalog(client(), search({ query: "Mistborn", field: "series" }));
  assert.deepEqual(
    hits.map((h) => [h.productId, h.origin]),
    [["7", "chirp series (“Mistborn”)"]],
  );
});

test("a series listing pages the series by slug and places each title in it", async () => {
  const objects = Array.from({ length: 25 }, (_, i) => ({
    id: String(i + 1),
    displayTitle: `Book ${String(i + 1)}`,
    seriesAudiobook: {
      number: i + 1,
      series: { id: "s1", name: "Mistborn", slug: "mistborn-audiobooks" },
    },
  }));
  fake = installFake((seen) => {
    assert.equal(seen.operation, "BookclerkSeriesAudiobooks");
    if (seen.variables["slug"] !== "mistborn-audiobooks") return { data: { series: null } };
    return {
      data: {
        series: {
          id: "s1",
          name: "Mistborn",
          slug: "mistborn-audiobooks",
          paginatedAudiobooks: { objects },
        },
      },
    };
  });
  const base = { storeSeriesId: "mistborn-audiobooks", region: "", limit: 20 };
  const first = await listSeries(client(), { ...base, page: 1 });
  assert.equal(first.found, true);
  assert.equal(first.profile.name, "Mistborn");
  assert.equal(first.hits.length, 20);
  assert.equal(first.nextPage, 2);
  assert.equal(first.total, 25);
  assert.deepEqual(first.hits[0]?.seriesEntries, [
    { name: "Mistborn", position: "1", storeSeriesId: "mistborn-audiobooks" },
  ]);
  const last = await listSeries(client(), { ...base, page: 2 });
  assert.deepEqual(
    last.hits.map((h) => h.productId),
    ["21", "22", "23", "24", "25"],
  );
  assert.equal(last.nextPage, undefined);
  const missing = await listSeries(client(), { ...base, storeSeriesId: "nope", page: 1 });
  assert.deepEqual(missing, { found: false, profile: {}, hits: [] });
});

test("empty requests answer without calling the store", async () => {
  fake = installFake(() => assert.fail("no request expected"));
  assert.deepEqual(await searchCatalog(client(), search({ query: "  " })), []);
  const seed = { source: "chirp", productId: "1", title: "Title", limit: 0 };
  assert.deepEqual(await expandCandidates(client(), seed as never), []);
  assert.equal(listFeeds().feeds.length, 2);
  assert.equal(await catalogDetail(client(), "B08G9PRS1K"), null);
  assert.equal(await catalogDetail(client(), "1".repeat(21)), null);
  assert.equal(fake.seen.length, 0);
});

test("a title detail carries its sample and an unknown id is none", async () => {
  fake = installFake((seen) => {
    assert.equal(seen.operation, "BookclerkAudiobookDetail");
    if (seen.variables["id"] === "287595") {
      return {
        data: {
          audiobook: {
            id: "287595",
            displayTitle: "Dune",
            displayAuthors: "Frank Herbert",
            sampleUrl: "https://audio.chirpbooks.com/audio/1/2.m4a?Expires=1&Signature=x",
          },
        },
      };
    }
    return {
      errors: [{ message: "Audiobook not found", path: ["audiobook"] }],
      data: { audiobook: null },
    };
  });
  const hit = await catalogDetail(client(), " 287595 ");
  assert.equal(hit?.productId, "287595");
  assert.equal(hit?.title, "Dune");
  assert.equal(hit?.origin, "details");
  assert.equal(hit?.sampleUrl, "https://audio.chirpbooks.com/audio/1/2.m4a?Expires=1&Signature=x");
  assert.equal(await catalogDetail(client(), "999999999"), null);
});

test("a feed page holds at most the host's page bound", async () => {
  const many = Array.from({ length: FEED_PAGE_MAX + 5 }, (_, i) => ({ id: String(i + 1) }));
  fake = installFake(() => ({ data: { freeDeals: many } }));
  for (const limit of [0, FEED_PAGE_MAX + 1]) {
    const page = await readFeed(client(), { feedId: "free-deals", region: "", cursor: "", limit });
    assert.equal(page.entries.length, FEED_PAGE_MAX, `limit ${limit}`);
    assert.equal(page.nextCursor, String(FEED_PAGE_MAX), `limit ${limit}`);
  }
  const rest = await readFeed(client(), {
    feedId: "free-deals",
    region: "",
    cursor: String(FEED_PAGE_MAX),
    limit: 0,
  });
  assert.deepEqual(
    rest.entries.map((e) => e.rank),
    [201, 202, 203, 204, 205],
  );
  assert.equal(rest.nextCursor, undefined, "the last page names no next one");
  await assert.rejects(
    readFeed(client(), { feedId: "free-deals", region: "", cursor: "x", limit: 0 }),
    (err: unknown) => err instanceof PluginError && err.code === "invalid_cursor",
  );
});

test("a malformed deal list fails the feed read instead of reading empty", async () => {
  fake = installFake(() => ({ data: { freeDeals: [{ id: "1" }, {}] } }));
  await assert.rejects(
    readFeed(client(), { feedId: "free-deals", region: "", cursor: "", limit: 0 }),
  );
  fake = installFake(() => ({ data: { topDealsAudiobooks: null } }));
  await assert.rejects(
    readFeed(client(), { feedId: "top-deals", region: "", cursor: "", limit: 0 }),
  );
  fake = installFake(() => ({ data: { freeDeals: [] } }));
  const empty = await readFeed(client(), {
    feedId: "free-deals",
    region: "",
    cursor: "",
    limit: 0,
  });
  assert.equal(empty.entries.length, 0);
});

test("deal feeds rank each product once, in Chirp's order", async () => {
  fake = installFake((seen) => {
    if (seen.operation === "BookclerkTopDeals") {
      assert.equal(seen.variables["count"], 40);
      return { data: { topDealsAudiobooks: [{ id: "1" }, { id: "2" }, { id: "1" }] } };
    }
    assert.equal(seen.operation, "BookclerkFreeDeals");
    return { data: { freeDeals: [{ id: "2" }, { id: "3" }, { id: "4" }] } };
  });
  const top = await readFeed(client(), { feedId: "top-deals", region: "us", cursor: "", limit: 0 });
  assert.deepEqual(
    top.entries.map((e) => [e.rank, e.hit.productId, e.hit.origin]),
    [
      [1, "1", "chirp top deals"],
      [2, "2", "chirp top deals"],
    ],
  );
  assert.equal(top.nextCursor, undefined);
  const free = await readFeed(client(), { feedId: "free-deals", region: "", cursor: "", limit: 2 });
  assert.deepEqual(
    free.entries.map((e) => [e.rank, e.hit.productId]),
    [
      [1, "2"],
      [2, "3"],
    ],
  );
  assert.equal(free.nextCursor, "2", "a page that leaves products names the next one");
  const freeRest = await readFeed(client(), {
    feedId: "free-deals",
    region: "",
    cursor: "2",
    limit: 2,
  });
  assert.deepEqual(
    freeRest.entries.map((e) => [e.rank, e.hit.productId]),
    [[3, "4"]],
  );
  assert.equal(freeRest.nextCursor, undefined);
  await assert.rejects(
    readFeed(client(), { feedId: "nope", region: "", cursor: "", limit: 0 }),
    (err: unknown) => err instanceof PluginError && err.code === "not_found",
  );
  const feeds = listFeeds().feeds;
  assert.deepEqual(
    feeds.map((f) => [f.feedId, f.kind, f.attribution.label]),
    [
      ["top-deals", "deals", "Chirp"],
      ["free-deals", "deals", "Chirp"],
    ],
  );
});

test("Discover candidates for a Chirp seed come from related titles, then its series", async () => {
  fake = installFake((seen) => {
    switch (seen.operation) {
      case "BookclerkRelatedAudiobooks":
        return {
          data: {
            audiobook: {
              relatedAudiobooks: [{ id: "10" }, { id: "11" }],
              seriesAudiobook: { series: { id: "s", name: "Saga", slug: "saga-audiobooks" } },
            },
          },
        };
      case "BookclerkSeriesAudiobooks":
        return {
          data: {
            series: {
              id: "s",
              name: "Saga",
              slug: "saga-audiobooks",
              paginatedAudiobooks: { objects: [{ id: "11" }, { id: "12" }, { id: "13" }] },
            },
          },
        };
      default:
        return assert.fail(`unexpected ${seen.operation}`);
    }
  });
  const hits = await expandCandidates(client(), {
    source: "Chirp",
    productId: "1",
    title: "Seed",
    limit: 3,
  } as never);
  assert.deepEqual(
    hits.map((h) => [h.productId, h.origin]),
    [
      ["10", "chirp related to “Seed”"],
      ["11", "chirp related to “Seed”"],
      ["12", "chirp series (“Saga”)"],
    ],
  );
});

test("a seed naming only a Chirp product answers its related list alone", async () => {
  fake = installFake((seen) => {
    switch (seen.operation) {
      case "BookclerkRelatedAudiobooks":
        return {
          data: {
            audiobook: {
              relatedAudiobooks: [{ id: "10" }, { id: "11" }],
              seriesAudiobook: { series: { id: "s", name: "Saga", slug: "saga-audiobooks" } },
            },
          },
        };
      default:
        return assert.fail(`unexpected ${seen.operation}`);
    }
  });
  const hits = await expandCandidates(client(), {
    source: "chirp",
    productId: "1",
    title: "",
    limit: 24,
  } as never);
  assert.deepEqual(
    hits.map((h) => h.productId),
    ["10", "11"],
  );
  // Only the related list was asked for, not the series.
  assert.deepEqual(fake.operations(), ["BookclerkRelatedAudiobooks"]);
});

test("Discover candidates for another store's seed search by author and title", async () => {
  fake = installFake((seen) => {
    switch (seen.operation) {
      case "BookclerkTypeahead":
        return {
          data: {
            typeahead: {
              audiobooks: [],
              authors: [{ id: "a", name: "Jane Doe", slug: "jane-doe" }],
            },
          },
        };
      case "BookclerkAuthorSummary":
        assert.equal(seen.variables["slug"], "jane-doe");
        return {
          data: {
            author: {
              id: "a",
              name: "Jane Doe",
              slug: "jane-doe",
              summaryAudiobooks: [{ id: "20" }],
            },
          },
        };
      case "BookclerkCatalogSearch":
        assert.equal(seen.variables["query"], "Seed Jane Doe");
        return { data: { audiobooks: { objects: [{ id: "20" }, { id: "21" }] } } };
      default:
        return assert.fail(`unexpected ${seen.operation}`);
    }
  });
  const hits = await expandCandidates(client(), {
    source: "audible",
    productId: "B0",
    title: "Seed",
    authors: "Jane Doe, John Roe",
    limit: 5,
  } as never);
  assert.deepEqual(
    hits.map((h) => [h.productId, h.origin]),
    [
      ["20", "chirp author (Jane Doe)"],
      ["21", "chirp catalog search (“Seed”)"],
    ],
  );
});

test("language over-fetch never drops below the page", () => {
  assert.equal(languageFetchLimit(10, false), 10);
  assert.equal(languageFetchLimit(10, true), 18);
  assert.equal(languageFetchLimit(35, true), 40);
  assert.equal(languageFetchLimit(50, true), 50);
});

test("a catalog hit maps genres, language, abridgement and sample", () => {
  const book: CatalogAudiobook = {
    id: "249058",
    displayTitle: "The Black Ice",
    displayAuthors: "Michael Connelly",
    displayNarrators: "Dick Hill",
    url: "/audiobooks/249058",
    publisher: "Brilliance Audio",
    durationMs: 40_260_000,
    language: "English",
    abridged: false,
    sampleUrl: "https://audio.chirpbooks.com/audio/1/2.m4a?Expires=1&Signature=x",
    promotedTags: ["Thrillers", "Crime Fiction & Mysteries", " "],
  };
  const hit = catalogHit(book, "search");
  assert.deepEqual(hit.genres, [
    { path: [{ name: "Thrillers" }] },
    { path: [{ name: "Crime Fiction & Mysteries" }] },
  ]);
  assert.equal(hit.language, "English");
  assert.equal(hit.abridgement, "unabridged");
  assert.equal(hit.lengthMinutes, 671n);
  assert.equal(hit.url, "https://www.chirpbooks.com/audiobooks/249058");
  assert.equal(hit.sampleUrl, "https://audio.chirpbooks.com/audio/1/2.m4a?Expires=1&Signature=x");
});

test("every query that reads a cover asks for the large one", () => {
  const sizes = Object.entries(queries).flatMap(([name, text]) =>
    [...text.matchAll(/sizePixels: (\d+)/g)].map((match) => [name, match[1]]),
  );
  assert.ok(sizes.length >= 10);
  assert.deepEqual(
    sizes.filter(([, size]) => size !== "700"),
    [],
  );
});

test("a cover named after an ISBN gives the hit that ISBN", () => {
  assert.equal(
    isbnFromCoverUrl(
      "https://img.chirpbooks.com/image/upload/f_jpg,q_auto:eco,w_200,h_200/v1790151929/cover_images/hachette/9781600245497.jpg",
    ),
    "9781600245497",
  );
  assert.equal(
    isbnFromCoverUrl("https://img.chirpbooks.com/x/cover_images/podium/9798895397145.jpg?v=2"),
    "9798895397145",
  );
  // Chirp's own ids, a bad check digit and a non-ISBN prefix give none.
  for (const url of [
    "https://img.chirpbooks.com/x/cover_images/spotify/170469.jpg",
    "https://img.chirpbooks.com/x/9781600245498.jpg",
    "https://img.chirpbooks.com/x/1231600245497.jpg",
    "https://img.chirpbooks.com/x/grmmdbcdmbalonsmlzgi.jpg",
    "",
  ]) {
    assert.equal(isbnFromCoverUrl(url), undefined, url);
  }
  const hit = catalogHit(
    {
      id: "279927",
      coverUrl:
        "https://img.chirpbooks.com/image/upload/v1/cover_images/hachette/9781600245497.jpg",
      promotedTags: [],
    },
    "search",
  );
  assert.deepEqual(hit.identifiers, [{ scheme: "isbn", value: "9781600245497" }]);
});

test("language matching drops Spanish when English is preferred", () => {
  assert.equal(languageMatches("English", "en"), true);
  assert.equal(languageMatches("Spanish", "en"), false);
  assert.equal(languageMatches(undefined, "en"), true);
  assert.equal(languageMatches("Spanish", undefined), true);
});

test("slug candidates include the audiobooks suffix", () => {
  const c = slugCandidates("Mistborn Saga");
  assert.ok(c.includes("mistborn-saga-audiobooks"));
  assert.ok(c.includes("mistborn-saga"));
  assert.deepEqual(slugCandidates(" !! "), []);
});

test("purchase title matching", () => {
  assert.equal(purchaseTitleMatches("The Sunlit Man", "the sunlit man!"), true);
  assert.equal(
    purchaseTitleMatches("The Sunlit Man", "The Sunlit Man (Dramatized Adaptation)"),
    false,
  );
  assert.equal(purchaseTitleMatches("Project Hail Mary", "Project Hail Mary: A Novel"), true);
  assert.equal(purchaseTitleMatches("Dune", "Dune Messiah"), false);
  assert.equal(purchaseTitleMatches("", "x"), false);
  assert.equal(primaryAuthor(" , Jane Doe & John"), "Jane Doe");
  assert.equal(primaryAuthor(undefined), undefined);
});

test("prices and price labels", () => {
  assert.equal(moneyLabelCents("$4.99"), 499);
  assert.equal(moneyLabelCents("1,299.00"), 129_900);
  assert.equal(moneyLabelCents("Free!"), 0);
  assert.equal(moneyLabelCents("n/a"), undefined);
  assert.equal(moneyLabelCents(""), undefined);
  const hint = (): PurchaseHint => ({ productId: "1", url: "u" });
  const free = hint();
  applyPricing(free, { discountPrice: "Free", isFreeListing: false });
  assert.deepEqual(free, {
    productId: "1",
    url: "u",
    priceCents: 0n,
    currency: "USD",
    priceLabel: "FREE",
  });
  const cents = hint();
  applyPricing(cents, {
    discountPrice: "",
    discountedPriceCents: 1205,
    isFreeListing: false,
    purchaseUrl: "/buy/1",
  });
  assert.equal(cents.priceLabel, "$12.05");
  assert.equal(cents.url, "https://www.chirpbooks.com/buy/1");
  const none = hint();
  applyPricing(none, { discountPrice: "soon", isFreeListing: false });
  assert.deepEqual(none, hint());
});

test("Chirp dates become RFC 3339", () => {
  assert.equal(chirpDate("2005-10-03"), "2005-10-03T00:00:00Z");
  assert.equal(chirpDate("2023-02-30"), undefined);
  assert.equal(chirpDate("2024-05-01T10:20:30+02:00"), "2024-05-01T08:20:30Z");
  assert.equal(chirpDate("2024-05-01 10:20:30.5Z"), "2024-05-01T10:20:30.500Z");
  assert.equal(chirpDate("May 1"), undefined);
});
