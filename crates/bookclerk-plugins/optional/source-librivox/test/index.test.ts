import "./sdk.ts";
import { book, serve } from "./fake.ts";

import assert from "node:assert/strict";
import { afterEach, mock, test } from "node:test";

const { default: LibriVoxPlugin, Storefront } = await import("../src/index.ts");

afterEach(() => mock.restoreAll());

/** The storefront with no bindings. */
const store = new Storefront({} as never, {} as never);

test("describe offers free titles with no sign-in", async () => {
  const about = await new LibriVoxPlugin({} as never, {} as never).describe();
  assert.equal(about.displayName, "LibriVox");
  assert.equal(about.portalAuthMode, "none");
  assert.equal(about.catalog?.openTitles, true);
  assert.equal(about.catalog?.detailByProductId, true);
});

test("each storefront method answers", async () => {
  serve((url) =>
    url.pathname.startsWith("/metadata/")
      ? {}
      : { books: [book({ id: "86", title: "Emma novel" })] },
  );
  assert.equal((await store.health()).ok, true);
  assert.equal((await store.diagnose()).length, 1);
  assert.equal((await store.catalogDetail({ productId: "86" } as never))?.productId, "86");
  assert.equal(
    (await store.searchCatalog({ query: "emma novel", field: "any", limit: 5, page: 1 } as never))
      .length,
    1,
  );
  assert.deepEqual(await store.expandCandidates(), []);
  assert.equal((await store.purchaseHint({ productId: "86" } as never)).hint?.priceCents, 0n);
  assert.equal((await store.purchaseHints({ queries: [{ productId: "x" }] } as never)).length, 1);
  assert.equal((await store.listFeeds()).feeds.length, 1);
  const config = {
    payload: new TextEncoder().encode(JSON.stringify({ quality: "64" })),
  };
  const got = await store.fetchTitle({
    titleId: "86",
    accountId: "a",
    resume: [],
    sourceConfig: config,
  } as never);
  assert.equal(got.files.length, 3);
  assert.equal(
    (await store.readFeed({ feedId: "new", cursor: "", limit: 0 } as never)).entries.length,
    1,
  );
});
