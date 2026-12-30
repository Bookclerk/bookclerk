/**
 * The entrypoint glue: describe, the scan state migrations, the endpoint
 * setting, and each storefront method reaching its module.
 */

import { Entrypoint } from "./sdk.ts";

import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import type {
  FetchTitleParams,
  LoginParams,
  PurchaseHintParams,
} from "@bookclerk/plugin-sdk/workerd";

import { GRAPHQL_URL, installFake, type FakeChirp } from "./fake-chirp.ts";

const main = await import("../src/index.ts");
const { Storefront, default: ChirpPlugin } = main;
const { DEFAULT_GRAPHQL_URL, graphqlUrl } = await import("../src/client.ts");

/** The fake of the running test. */
let fake: FakeChirp | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

/**
 * A storefront for one settings document.
 *
 * @param config - The instance settings.
 * @returns The entrypoint.
 */
function storefront(
  config: Record<string, unknown> = { graphql_url: `${GRAPHQL_URL}/` },
): InstanceType<typeof Storefront> {
  return new Storefront({} as never, { CONFIG: config } as never);
}

test("the main module exports only entrypoint classes", () => {
  // workerd reads every named export of the main module as an entrypoint.
  for (const [name, value] of Object.entries(main)) {
    assert.equal(typeof value, "function", name);
    assert.ok((value as { prototype: unknown }).prototype instanceof Entrypoint, name);
  }
});

test("describe names the store, its sign-in and its catalog", async () => {
  const plugin = new ChirpPlugin({} as never, {} as never);
  const describe = await plugin.describe();
  assert.equal(describe.displayName, "Chirp");
  assert.equal(describe.portalAuthMode, "password");
  assert.equal(describe.sortKey, 3);
  assert.deepEqual(describe.rpcFeatures, ["rpc.scalarLimits", "rpc.streams"]);
  assert.equal(describe.brand?.id, "chirp");
  assert.deepEqual(describe.catalog, {
    detailByIsbn: false,
    priceByIsbn: false,
    priceByAsin: false,
    detailByProductId: true,
    qualityOffers: false,
    seriesListing: true,
    contributorListing: false,
    relatedListing: true,
    feeds: true,
    personalReads: {
      position: true,
      finished: true,
      ratings: true,
      review: true,
      readingStatus: false,
      readingDates: false,
    },
    personalWrites: {
      position: true,
      finished: true,
      ratings: true,
      review: true,
      readingStatus: false,
      readingDates: false,
    },
    personalMatch: "products",
    wantedTitles: false,
    openTitles: false,
    storeRecords: false,
    episodeListing: false,
    showAddresses: false,
    ratingScale: { kind: "wholeStars", steps: 0, dimensions: false },
  });
  assert.ok(plugin.databaseMigrations("SCAN_STATE").length > 0);
  assert.deepEqual(plugin.databaseMigrations("OTHER"), []);
});

test("the endpoint setting overrides Chirp's own", () => {
  assert.equal(graphqlUrl(undefined), DEFAULT_GRAPHQL_URL);
  assert.equal(graphqlUrl({}), DEFAULT_GRAPHQL_URL);
  assert.equal(graphqlUrl({ graphql_url: 7 }), DEFAULT_GRAPHQL_URL);
  assert.equal(graphqlUrl({ graphql_url: "  " }), DEFAULT_GRAPHQL_URL);
  assert.equal(graphqlUrl({ graphql_url: " https://x.test/gql// " }), "https://x.test/gql");
});

test("health and diagnose answer without the store", async () => {
  fake = installFake(() => assert.fail("no request expected"));
  const s = storefront();
  assert.deepEqual(await s.health(), { ok: true, detail: "chirp source plugin ready" });
  assert.deepEqual(await s.diagnose(), ["chirp plugin diagnose: ok"]);
  assert.equal(fake.seen.length, 0);
});

test("catalog calls reach the configured endpoint", async () => {
  fake = installFake((seen) => {
    switch (seen.operation) {
      case "BookclerkTopDeals":
        assert.equal(seen.variables["count"], 40);
        return { data: { topDealsAudiobooks: [{ id: "1" }] } };
      case "BookclerkFreeDeals":
        return { data: { freeDeals: [] } };
      case "BookclerkAudiobookDetail":
        return { data: { audiobook: { id: "5", displayTitle: "Five" } } };
      case "BookclerkTypeahead":
        return {
          data: { typeahead: { audiobooks: [{ id: "9", displayTitle: "Nine" }], authors: [] } },
        };
      case "BookclerkCatalogSearch":
        return { data: { audiobooks: { objects: [] } } };
      case "BookclerkRelatedAudiobooks":
        return { data: { audiobook: { relatedAudiobooks: [{ id: "7" }] } } };
      case "BookclerkAudiobookPricings":
        return {
          data: {
            a0: {
              id: "9",
              currentProduct: { id: "p", discountedPriceCents: 500, isFreeListing: false },
            },
          },
        };
      default:
        return assert.fail(`unexpected ${seen.operation}`);
    }
  });
  const s = storefront();
  assert.deepEqual(
    (await s.listFeeds()).feeds.map((f) => f.feedId),
    ["top-deals", "free-deals"],
  );
  const top = await s.readFeed({ feedId: "top-deals", region: "us", cursor: "", limit: 0 });
  assert.deepEqual(
    top.entries.map((e) => [e.rank, e.hit.productId]),
    [[1, "1"]],
  );
  assert.equal((await s.catalogDetail({ productId: "5" }))?.title, "Five");
  const hits = await s.searchCatalog({ query: "nine", region: "us", limit: 5, page: 1 } as never);
  assert.deepEqual(
    hits.map((h) => h.productId),
    ["9"],
  );
  const related = await s.expandCandidates({
    source: "chirp",
    productId: "1",
    title: "T",
    limit: 1,
  } as never);
  assert.deepEqual(
    related.map((h) => h.productId),
    ["7"],
  );
  const query = { title: "Nine", region: "us", withPrice: true } as PurchaseHintParams;
  const answer = await s.purchaseHint(query);
  assert.equal(answer.hint?.productId, "9");
  assert.equal(answer.hint?.priceCents, 500n);
  const batch = await s.purchaseHints({
    queries: [query, { region: "us" } as PurchaseHintParams],
  } as never);
  assert.equal(batch.length, 2);
  assert.equal(batch[1] === null ? null : (batch[1] as { hint: unknown }).hint, null);
  assert.ok(fake.seen.every((seen) => seen.url === GRAPHQL_URL));
});

test("a fetch reads the endpoint from its own settings", async () => {
  fake = installFake(() => ({
    data: { audiobook: { id: "ab", tracks: [{ id: "t", mediaUrl: "https://m.test/t.mp3" }] } },
  }));
  // The instance names another endpoint; the fetch's settings win.
  const s = storefront({ graphql_url: "https://wrong.test/graphql" });
  const params = {
    accountId: "1",
    titleId: "ab",
    credentials: new TextEncoder().encode(JSON.stringify({ access_token: "t", email: "e" })),
    sourceConfig: {
      schemaVersion: 1,
      mediaType: "application/json",
      payload: new TextEncoder().encode(JSON.stringify({ graphql_url: GRAPHQL_URL })),
    },
    resume: [],
  } as unknown as FetchTitleParams;
  const fetched = await s.fetchTitle(params);
  assert.deepEqual(
    fetched.files.map((f) => f.key),
    ["part-0001"],
  );
  assert.equal(fake.seen[0]?.url, GRAPHQL_URL);
});

test("login and scan reach the configured endpoint", async () => {
  fake = installFake((seen) =>
    seen.operation === "signIn"
      ? { data: { signIn: { user: { id: "1", token: "t", email: "e@x" } } } }
      : { data: { currentUserAudiobooks: [] } },
  );
  const s = storefront();
  const login = await s.login({ marketplace: "", email: "e@x", password: "p" } as LoginParams);
  assert.equal(login.account.accountId, "1");
  const page = await s.scan({
    accountId: "1",
    pageSize: 0,
    credential: {
      accountId: "1",
      credentials: login.credentials ?? new Uint8Array(),
      refreshKeptElsewhere: false,
    },
    cursor: "",
    syncToken: "",
  } as never);
  assert.equal(page.complete, true);
  assert.deepEqual(fake.operations(), ["signIn", "AndroidCurrentUserAudiobooks"]);
});
