// Only public storefront metadata in these fixtures. All network calls are stubbed.
import assert from "node:assert/strict";
import { afterEach, describe, it, vi } from "vitest";
import { downpour, isDownpourPage, parseDownpourProduct, parseDownpourSearch } from "./downpour.ts";
import { seed } from "./test-support/fuzz.ts";

/** CD barcode returned by the public catalog for Red Rising. */
const CD = "9781664411425";
/** Barcode of the same recording as a download. */
const DOWNLOAD = "9781470380281";
/** Downpour's product offers both variants. */
const PAGE = "https://downpour.com/products/book-bau5";
/** The canonical variant URL has no predictive search tokens. */
const AUDIO = PAGE + "?variant=50147583328560";
/** Available CD on that product. */
const DISC = PAGE + "?variant=50147583361328";
/** Public product key. */
const candidate = { id: 9695998017840, handle: "book-bau5" };
/** Public ISBN suggestion, restricted to the corresponding variant. */
const search = seed("downpour", "search.json");
/** Product metadata with independent prices and availability. */
const product = seed("downpour", "product.json");

/** Supply a finite closed network and record all attempted requests. */
function network(...responses: Response[]) {
  const fetch = vi.fn(async (_url: string, _init: RequestInit) => {
    const response = responses.shift();
    if (!response) throw new Error("unexpected request");
    return response;
  });
  vi.stubGlobal("fetch", fetch);
  return fetch.mock.calls;
}

afterEach(() => vi.unstubAllGlobals());

describe("direct Downpour pages", () => {
  it("uses one public ISBN with no search text, byline, key or redirect, under one deadline", async () => {
    const calls = network(new Response(search), new Response(product));
    assert.equal(await downpour(CD, "Red Rising", ["Pierce Brown"]), AUDIO);
    assert.deepEqual(
      calls.map(([url]) => url),
      [
        "https://downpour.com/search/suggest.json?q=9781664411425&resources%5Btype%5D=product&resources%5Blimit%5D=2",
        PAGE + ".js",
      ],
    );
    for (const [, init] of calls) {
      assert.equal(init.redirect, "manual");
      assert.equal(init.headers, undefined);
      assert.equal(init.body, undefined);
      assert.ok(init.signal);
      assert.equal(init.signal, calls[0]?.[1].signal);
    }
  });

  it("requires valid public identifiers before contacting the store", async () => {
    const calls = network();
    for (const isbn of [undefined, "", CD + "#x", "9781664411426", "book-bau5", "1234567890123"]) {
      assert.equal(await downpour(isbn), undefined);
    }
    assert.equal(calls.length, 0);
  });

  it("compares available new one-time purchases, favoring downloads", () => {
    assert.equal(parseDownpourProduct(product, CD, candidate)?.url, AUDIO);
    assert.equal(parseDownpourProduct(product, DOWNLOAD, candidate)?.url, AUDIO);
    assert.equal(parseDownpourProduct(product.replace("5999", "3099"), CD, candidate)?.url, AUDIO);
    assert.equal(parseDownpourProduct(product.replace("5999", "2999"), CD, candidate)?.url, AUDIO);
    for (const invalid of [
      '"price":-1',
      '"price":1.25',
      '"price":"1.00"',
      '"price":1000001',
      '"requires_selling_plan":true,"price":1',
      '"requires_selling_plan":"false","price":1',
    ])
      assert.equal(
        parseDownpourProduct(product.replace('"price":3099', invalid), CD, candidate)?.url,
        DISC,
      );
    for (const invalid of ["Used Audio CD", "Ebook", "Paperback", "Rental", "Membership"])
      assert.equal(
        parseDownpourProduct(product.replace("Audiobook", invalid), CD, candidate)?.url,
        DISC,
      );
    assert.equal(
      parseDownpourProduct(
        product.replace('"available":true,"price":3099', '"available":false,"price":3099'),
        CD,
        candidate,
      )?.url,
      DISC,
    );
  });

  it("compares three distinct public ISBNs at most, fetching each product once", async () => {
    const download = seed("downpour", "download.json");
    const alternate = download
      .replace("book-bau5", "book-other")
      .replace("9695998017840", "10")
      .replace("50147583328560", "20")
      .replaceAll("30.99", "24.99");
    const calls = network(
      new Response(search),
      new Response(download),
      new Response(alternate),
      new Response(null, { status: 429 }),
      new Response(null, { status: 429 }),
    );
    const url = await downpour(
      CD,
      "Red Rising",
      ["Pierce Brown"],
      [CD, "not a code", DOWNLOAD, "9781470380410", "9781501959790"],
    );
    assert.equal(url, "https://downpour.com/products/book-other?variant=20");
    const urls = calls.map(([address]) => new URL(address));
    assert.deepEqual(
      urls.slice(0, 3).map((target) => target.searchParams.get("q")),
      [CD, DOWNLOAD, "9781470380410"],
    );
    assert.deepEqual(
      urls.slice(3).map((target) => target.pathname),
      ["/products/book-bau5.js", "/products/book-other.js"],
    );
    assert.ok(calls.every(([, init]) => init.signal === calls[0]?.[1].signal));
  });

  it("prefers the verified download from a second ISBN on the same product", async () => {
    const calls = network(
      new Response(search),
      new Response(seed("downpour", "download.json")),
      new Response(null, { status: 429 }),
    );
    assert.equal(await downpour(CD, "Red Rising", ["Pierce Brown"], [CD, DOWNLOAD]), AUDIO);
    assert.equal(calls.length, 3);
  });

  it("rejects related titles, conflicting identifiers and untrusted product paths", () => {
    for (const text of [
      seed("downpour", "ambiguous.json"),
      search.replace("book-bau5", "book-bau5/../other"),
      search.replace("book-bau5", "https://example.com/"),
      search.replace("book-bau5", "book-bau5?ref=tracking"),
      search.replace('"available":true', '"available":false'),
      search.replace("9695998017840", "9007199254740993"),
    ])
      assert.equal(parseDownpourSearch(text), undefined);
    for (const text of [
      product.replace(CD, "9781470380410"),
      product.replace("book-bau5", "book-bj42"),
      product.replace("9695998017840", "3"),
      product.replaceAll('"available":true', '"available":false'),
    ])
      assert.equal(parseDownpourProduct(text, CD, candidate), undefined);
    for (const url of [PAGE, AUDIO, DISC]) assert.ok(isDownpourPage(url));
    for (const url of [
      PAGE.replace("downpour.com", "downpour.com@evil.test"),
      PAGE + "../books",
      PAGE + "?variant=01",
      PAGE + "?variant=1.0",
      PAGE + "?variant=9007199254740992",
      AUDIO + "&ref=publisher",
      AUDIO + "?variant=2",
      AUDIO + "#private",
    ])
      assert.equal(isDownpourPage(url), false);
  });

  it("never forces the more expensive CD when only the verified suggestion is available", async () => {
    for (const [name, isbn, title, expected] of [
      ["search.json", CD, "Red Rising", PAGE],
      ["download.json", DOWNLOAD, "red rising", AUDIO],
      ["single.json", "9781501959790", "Iron Gold", "https://downpour.com/products/book-ci9h"],
    ] as const) {
      const calls = network(
        new Response(seed("downpour", name)),
        new Response(null, { status: 429 }),
      );
      assert.equal(await downpour(isbn, title, "Pierce Brown"), expected);
      assert.equal(calls.length, 2);
    }
    for (const [title, author] of [
      ["Red Rising", "Brown"],
      ["Red", "Pierce Brown"],
      ["Red Rising", ""],
    ]) {
      network(new Response(search), new Response(null, { status: 503 }));
      assert.equal(await downpour(CD, title, author), undefined);
    }
  });

  it("does not substitute a search result when the product is missing or contradicts the match", async () => {
    for (const reply of [
      new Response(null, { status: 404 }),
      new Response(""),
      new Response("{"),
      new Response(new Uint8Array([255])),
      new Response("x".repeat(96 * 1024 + 1)),
      new Response(product.replace(CD, "9781470380410")),
    ]) {
      network(new Response(search), reply);
      assert.equal(await downpour(CD, "Red Rising", "Pierce Brown"), undefined);
    }
    const calls = network(new Response(null, { status: 429 }));
    assert.equal(await downpour(CD, "Red Rising", "Pierce Brown"), undefined);
    assert.equal(calls.length, 1);
  });
});
