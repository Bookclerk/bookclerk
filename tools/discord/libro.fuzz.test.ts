import assert from "node:assert/strict";
import { it, vi } from "vitest";
import { isLibroPage, libro, parseLibro } from "./libro.ts";
import { storeAccess } from "./render-offers.ts";
import { publicBook } from "./render-public.ts";
import { withStores } from "./store-selection.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

/** Public recorded download and a second ISBN for a physical audio edition. */
const AUDIO = "9781470380281";
const CD = "9781664411425";
/** Direct destinations must not retain any provider-generated parameters. */
const PRODUCT = "https://libro.fm/audiobooks/" + AUDIO;
/** Exact signed-out endpoint for a recorded edition. */
const API = "https://libro.fm/api/v12/explore/audiobook_details/";

/** Read one own field, ignoring non-records and inherited properties. */
function field(record: unknown, name: string): unknown {
  if (!record || Array.isArray(record) || typeof record !== "object") return undefined;
  return new Map(Object.entries(record)).get(name);
}

/** Derive product eligibility and whole minor units independently from the production parser. */
function expected(text: string) {
  let reply: unknown;
  try {
    reply = JSON.parse(text);
  } catch {
    return undefined;
  }
  const data = field(reply, "data");
  const id = field(field(data, "audiobook"), "isbn");
  if (!new Set<unknown>([AUDIO, 9781470380281]).has(id)) return undefined;
  const flags = field(data, "purchase_info");
  if (field(flags, "requires_drm") !== false) return undefined;
  if (field(flags, "for_sale") !== true || field(flags, "purchase_available") !== true)
    return undefined;
  const currency = field(flags, "currency");
  if (
    currency !== undefined &&
    (typeof currency !== "string" || currency.length !== 3 || /[^A-Z]/.test(currency))
  )
    return undefined;
  const price = field(flags, "price");
  if (typeof price !== "string") return undefined;
  const [whole, fraction, ...extra] = price.split(".");
  if (
    !whole ||
    whole.length > 5 ||
    fraction?.length !== 2 ||
    extra.length ||
    /[^0-9]/.test(whole + fraction)
  )
    return undefined;
  return { url: PRODUCT, amount: Number(whole) * 100 + Number(fraction), currency };
}

it("replays and mutates signed-out product responses against eligibility and price rules", () => {
  const corpus = seeds("libro");
  for (const [, raw] of corpus) assert.deepEqual(parseLibro(raw, AUDIO), expected(raw));
  const rand = rng(0x4c4942);
  let accepted = 0;
  for (let index = 0; index < 20_000; index++) {
    const raw = mutate(rand, choose(rand, corpus)[1], [
      AUDIO,
      CD,
      "true",
      "false",
      "USD",
      "0",
      ".",
      " ",
      "[]",
      "null",
    ]);
    const decoded = parseLibro(raw, AUDIO);
    assert.deepEqual(decoded, expected(raw));
    if (decoded) accepted++;
  }
  assert.ok(accepted > 0 && accepted < 20_000);
});

it("requires an exact, in-stock, explicitly DRM-free primary recording", () => {
  const raw = seed("libro", "download.json");
  assert.equal(parseLibro(raw, AUDIO)?.url, PRODUCT);
  assert.equal(parseLibro(raw, CD), undefined);
  for (const text of [
    raw.replace("requires_drm", "other"),
    raw.replace("false", "null"),
    raw.replace('"for_sale": true', '"for_sale": false'),
    raw.replace('"purchase_available": true', '"purchase_available": false'),
    raw.replace("32.54", "32.540"),
    raw.replace("32.54", "-0.01"),
    raw + " ".repeat(96 * 1024),
  ])
    assert.equal(parseLibro(text, AUDIO), undefined);
  assert.ok(isLibroPage(PRODUCT + "-red-rising"));
  assert.ok(isLibroPage(PRODUCT, [CD, AUDIO]));
  assert.ok(!isLibroPage(PRODUCT, [CD]));
  for (const url of [
    PRODUCT + "?tag=shop",
    PRODUCT + "#ref",
    PRODUCT + "/../etc",
    PRODUCT.replace(".fm", ".fm.example.org"),
  ])
    assert.ok(!isLibroPage(url));
});

it("compares up to three distinct public recordings, without crossing currencies", async () => {
  const sample = seed("libro", "download.json");
  const requests: string[] = [];
  const other = "9781470380410";
  vi.stubGlobal("fetch", async (url: string) => {
    requests.push(url);
    if (url === API + other)
      return new Response(sample.replace(AUDIO, other).replace("32.54", "10.00"));
    if (url === API + CD)
      return new Response(
        sample.replace(AUDIO, CD).replace('"price": "32.54"', '"price": "1.00", "currency": "EUR"'),
      );
    return new Response(sample);
  });
  try {
    assert.equal(await libro(AUDIO + "?tag=reader", ["garbage", "9781470380280"]), undefined);
    assert.deepEqual(requests, []);
    assert.equal(
      await libro(AUDIO, [AUDIO, CD, other, "9781501959790"]),
      "https://libro.fm/audiobooks/" + other,
    );
    assert.deepEqual(requests, [API + AUDIO, API + CD, API + other]);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("keeps the public destination independent of reader details and trusted private prices", async () => {
  const book = {
    title: "Red Rising",
    authors: "Pierce Brown",
    work: "W0F0QKA9T5F2PCDDX54DRPNJAPH",
  };
  const facts = {
    audio: true,
    genres: [],
    description: "",
    series: "",
    editions: [
      { format: "audio" as const, isbn: CD, asin: "B00I2VWW5U" },
      { format: "ebook" as const, isbn: "9780345539793" },
    ],
    audioIsbns: [CD, AUDIO],
  };
  const requests: [string, RequestInit][] = [];
  vi.stubGlobal("fetch", async (url: string, options: RequestInit) => {
    requests.push([url, options]);
    if (url === API + AUDIO) return new Response(seed("libro", "download.json"));
    if (url === "https://itunes.apple.com/lookup?isbn=9780345539793&country=us&limit=2")
      return Response.json({
        resultCount: 1,
        results: [{ kind: "ebook", trackId: 650564636, currency: "USD", price: 5.99 }],
      });
    return new Response(null, { status: 404 });
  });
  try {
    const deadline = Date.now() + 5000;
    const shared = await withStores({}, book, facts, deadline, "public");
    assert.deepEqual(shared?.offers, []);
    const message = publicBook({ book, details: shared }, true);
    const links = message.components.flatMap((row) =>
      row.components.flatMap((button) => ("url" in button ? [button] : [])),
    );
    const card = JSON.stringify(message);
    assert.match(card, /Libro\.fm · DRM-free.*Audible.*Ebook · Apple Books/);
    assert.equal(links.find((link) => link.label.endsWith("Libro.fm · DRM-free"))?.url, PRODUCT);
    assert.equal(
      links.find((link) => link.label === "Ebook · Apple Books")?.url,
      "https://books.apple.com/us/book/id650564636",
    );
    assert.doesNotMatch(card, /US\$|32\.54|5\.99|google/i);
    const sent = requests.filter(([url]) => url.startsWith("https://libro.fm/"));
    assert.deepEqual(
      sent.map(([url]) => url),
      [API + CD, API + AUDIO],
    );
    for (const [, init] of sent) {
      assert.equal(init.redirect, "manual");
      assert.deepEqual([...new Headers(init.headers).keys()].sort(), [
        "accept",
        "user-agent",
        "x-librofm-appver",
      ]);
      assert.equal(init.body, undefined);
    }
    requests.length = 0;
    const receipt = await withStores({}, book, facts, deadline, "prices");
    assert.ok(requests.every(([url]) => url.startsWith("https://itunes.apple.com/lookup?isbn=")));
    assert.match(
      JSON.stringify(storeAccess(receipt, undefined, true)),
      /Ebook · Apple Books · US\$5\.99/,
    );
    assert.doesNotMatch(JSON.stringify(receipt), /32\.54|libro\.fm/);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("declines unavailable, oversized or malformed bodies without retries", async () => {
  const responses = [
    new Response(seed("libro", "download.json"), { status: 429 }),
    new Response(new Uint8Array(96 * 1024 + 1)),
    new Response(new Uint8Array([0xff])),
    new Response(null, { status: 302 }),
    new Error("timeout"),
  ];
  let attempts = 0;
  vi.stubGlobal("fetch", async () => {
    const response = responses[attempts++];
    if (response instanceof Error) throw response;
    return response;
  });
  try {
    for (const _ of responses) assert.equal(await libro(AUDIO), undefined);
    assert.equal(attempts, responses.length);
  } finally {
    vi.unstubAllGlobals();
  }
});
