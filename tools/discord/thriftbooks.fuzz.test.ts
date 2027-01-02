// Compare public store redirects with a URL parser and independent offer selection.
import assert from "node:assert/strict";
import { it, vi } from "vitest";
import { readDetails } from "./catalog.ts";
import { pricingMessage, storeAccess } from "./render-offers.ts";
import { publicBook } from "./render-public.ts";
import { withStores } from "./store-selection.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";
import { isThriftItem, newPrint, thriftBooks, thriftWork } from "./thriftbooks.ts";

/** Representative edition, paperback and library binding on the same work page. */
const print = ["9780345539786", "9780345539809", "9780606394604"];
/** Retailer inventory record, with the most expensive edition listed before the paperback. */
const work = "https://www.thriftbooks.com/w/red-rising_pierce-brown/917103/";
/** The condition-specific paperback item, without any tracking. */
const item = work + "item/10263180/";
/** Public catalog credit, verified locally only. */
const book = { work: "W0F0QKA9T5F2PCDDX54DRPNJAPH", title: "Red Rising", authors: "Pierce Brown" };
/** Stored regression cases. */
const corpus = new Map(seeds("thriftbooks").map(([name, raw]) => [name, raw.trim()]));
/** Surround structured product data with the same script boundary as the store. */
function page(data: string) {
  return '<script type="application/ld+json" data-next-head="">' + data + "</script>";
}

/** Independent exact path reconstruction including origin, path, and fragment. */
function pathOracle(input: string) {
  const origin = "https://www.thriftbooks.com";
  let url: URL;
  try {
    url = new URL(input, origin);
  } catch {
    return {};
  }
  const [, section, slug, id, segment, sku] = url.pathname.split("/");
  const number = (raw: string | undefined) =>
    !!raw && raw.length <= 12 && raw[0] !== "0" && !/[^0-9]/.test(raw);
  if (
    section !== "w" ||
    !slug ||
    slug.length > 200 ||
    /[^a-z0-9_-]/.test(slug) ||
    !number(id) ||
    segment !== "item"
  )
    return {};
  const base = "/w/" + slug + "/" + id + "/";
  if (number(sku) && input === origin + base + "item/" + sku + "/") return { item: true };
  const fragment = url.hash.slice("#edition=".length);
  const target = base + "item/#edition=" + fragment;
  if (number(fragment) && [target, origin + target].includes(input))
    return { redirect: origin + base };
  return {};
}

/** Return the cheapest eligible item by independently enumerating the allowed editions. */
function lowest(raw: string) {
  const read = (obj: unknown, key: string): unknown =>
    obj && typeof obj === "object" && Object.hasOwn(obj, key) ? Reflect.get(obj, key) : undefined;
  let data: unknown;
  try {
    data = JSON.parse(raw);
  } catch {
    return undefined;
  }
  const rows = read(data, "offers");
  if (
    read(data, "url") !== work ||
    read(data, "@id") !== work ||
    !Array.isArray(rows) ||
    rows.length > 256
  )
    return undefined;
  const entries: { cent: number; link: string }[] = [];
  for (const code of print)
    for (const row of rows as unknown[]) {
      const sku = read(row, "sku"),
        price = read(row, "price");
      if (
        read(row, "gtin13") !== code ||
        read(row, "@type") !== "Offer" ||
        read(row, "priceCurrency") !== "USD" ||
        read(row, "availability") !== "https://schema.org/InStock" ||
        read(row, "itemCondition") !== "https://schema.org/NewCondition" ||
        typeof sku !== "string" ||
        sku.length > 12 ||
        Number(sku) < 1 ||
        !Number.isSafeInteger(Number(sku)) ||
        String(Number(sku)) !== sku ||
        typeof price !== "number" ||
        !(price > 0 && price <= 10000)
      )
        continue;
      const cent = Math.round(price * 100);
      if (cent / 100 === price) entries.push({ cent, link: work + "item/" + sku + "/" });
    }
  const winner = entries.sort((a, b) => a.cent - b.cent)[0];
  if (!winner) return undefined;
  return {
    url: winner.link,
    format: "print",
    store: "ThriftBooks",
    price: "US$" + (winner.cent / 100).toFixed(2),
  };
}

it("replays and mutates work redirects, direct item URLs and stock offers", () => {
  const rand = rng(9047);
  const samples = [...corpus.entries()];
  const check = (name: string, text: string) => {
    if (name.endsWith(".json")) assert.deepEqual(newPrint(page(text), work, print), lowest(text));
    else {
      const expected = pathOracle(text);
      assert.equal(isThriftItem(text), !!expected.item);
      assert.equal(thriftWork(text), expected.redirect);
    }
  };
  for (const [name, text] of samples) check(name, text);
  for (let i = 0; i < 20_000; i++) {
    const [name, raw] = choose(rand, samples);
    check(
      name,
      mutate(rand, raw, [
        "..",
        "?",
        "/",
        "\\",
        "%",
        "0",
        "5",
        "@",
        "USD",
        "UsedCondition",
        "null",
        "23.451",
        "evil.example",
      ]),
    );
  }
});

it("chooses the cheapest new edition and excludes missing, unrelated or used inventory", () => {
  const raw = corpus.get("work.json")!;
  assert.equal(newPrint(page(raw), work, print)?.url, item);
  assert.equal(
    newPrint(page(raw.replace("15.8", "35")), work, print)?.url,
    work + "item/10285442/",
  );
  assert.equal(newPrint(page(raw.replace("15.8", "0")), work, print)?.url, work + "item/10285442/");
  for (const html of [
    page(raw.replaceAll("NewCondition", "UsedCondition")),
    page(raw.replaceAll("InStock", "OutOfStock")),
    page(raw.replaceAll("USD", "CAD")),
    page(raw).slice(0, -2),
    page(raw.replaceAll(work, work + "extra/")),
    raw,
    "x".repeat(1048577),
  ]) {
    assert.equal(newPrint(html, work, print), undefined);
  }
  assert.equal(newPrint(page(raw), work, ["9780808610410"]), undefined);
  assert.equal(newPrint(page(raw), "https://example.org/", print), undefined);
});

it("keeps the unpriced paperback and audio download public, and prices private", async () => {
  const responses = new Map(seeds("downpour"));
  const requests: string[] = [];
  vi.stubGlobal("fetch", async (input: string, options: RequestInit) => {
    requests.push(input);
    if (input.endsWith("b.search=" + print[0]))
      return new Response(null, { status: 302, headers: { location: corpus.get("lookup.txt")! } });
    if (input === work) return new Response(page(corpus.get("work.json")!));
    if (input.includes("suggest.json?q="))
      return new Response(
        responses.get(input.includes("9781470380281") ? "download.json" : "search.json"),
      );
    assert.ok(!new Headers(options.headers).has("authorization"));
    return new Response(null, { status: 429 });
  });
  try {
    const details = readDetails(
      JSON.parse(new Map(seeds("details")).get("alternatives.json")!),
    )?.get(book.work);
    assert.ok(details);
    const deadline = Date.now() + 3000;
    const shared = await withStores({}, book, details, deadline, "public");
    const text = JSON.stringify(publicBook({ book, details: shared }, true));
    assert.match(text, /downpour\.com\/products\/book-bau5\?variant=50147583328560/);
    assert.ok(text.includes(item));
    assert.doesNotMatch(text, /US\$|15\.80|ThriftBooks.*b\.search|20108248/);
    assert.equal(requests.filter((url) => url.startsWith("https://libro.fm/")).length, 2);
    assert.deepEqual(
      requests.filter((url) => url.startsWith("https://itunes.apple.com/")),
      [
        "https://itunes.apple.com/lookup?isbn=9781664411425&country=us&limit=2",
        "https://itunes.apple.com/lookup?isbn=9781470380281&country=us&limit=2",
      ],
    );
    assert.equal(requests.length, 9);
    assert.ok(requests.every((url) => !url.includes("Pierce") && !url.includes("Red%20Rising")));
    const receipt = await withStores({}, book, details, deadline, "prices");
    const reply = JSON.stringify(pricingMessage(book.title, receipt));
    assert.ok(reply.includes(item) && reply.includes("US$15.80"));
    assert.doesNotMatch(reply, /Downpour/);
    const full = await withStores({}, book, details, deadline, "private");
    assert.ok(JSON.stringify(storeAccess(full)).includes(item));
    const count = requests.length;
    assert.equal(
      await withStores({ PUBLIC_STORE_PRICES: "off" }, book, details, deadline, "private"),
      details,
    );
    assert.equal(await withStores({}, book, undefined, deadline, "public"), undefined);
    assert.equal(await thriftBooks("9780345539800"), undefined);
    assert.ok(!(await withStores({}, book, details, 0, "public"))?.stores?.downpour);
    assert.equal(requests.length, count);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("does not follow arbitrary redirects, accept a second hop or read an unbounded body", async () => {
  const header = (location: string) => new Response(null, { status: 302, headers: { location } });
  for (const stage of [
    [header("https://example.org/w/other/123/item/#edition=12")],
    [header("https://www.thriftbooks.com.example.org/w/other/123/item/#edition=12")],
    [header(corpus.get("lookup.txt")!), header("https://example.org")],
    [header(corpus.get("lookup.txt")!), new Response("x".repeat(1048577))],
    [new Response(null, { status: 503 })],
    [],
  ]) {
    const expected = Math.max(1, stage.length);
    const network = vi.fn(async () => {
      const next = stage.shift();
      if (!next) throw Error("offline");
      return next;
    });
    vi.stubGlobal("fetch", network);
    try {
      assert.equal(await thriftBooks(print[0]), undefined);
      assert.equal(network.mock.calls.length, expected);
    } finally {
      vi.unstubAllGlobals();
    }
  }
});

it("uses at most one more valid print ISBN after an ordinary lookup miss", async () => {
  for (const status of [200, 404, 429, 503]) {
    const calls: string[] = [];
    vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
      calls.push(url);
      if (init.redirect !== "manual") throw Error("redirects forbidden");
      if (calls.length === 1) return new Response(null, { status });
      if (url === work) return new Response(page(corpus.get("work.json")!));
      return new Response(null, { status: 302, headers: { location: corpus.get("lookup.txt")! } });
    });
    try {
      const quote = await thriftBooks(print[0], ["invalid", ...print]);
      const retry = status === 200 || status === 404;
      const search = "https://www.thriftbooks.com/browse/?b.search=";
      assert.equal(quote?.url, retry ? item : undefined);
      assert.deepEqual(calls, [search + print[0], ...(retry ? [search + print[1], work] : [])]);
    } finally {
      vi.unstubAllGlobals();
    }
  }
});
