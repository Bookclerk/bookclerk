// Verify the directory's public metadata against a fixed, independent credit oracle.
import assert from "node:assert/strict";
import { it, vi } from "vitest";
import { appleRecording, parseAppleWork } from "./apple-work.ts";
import { isObject } from "./library-key.ts";
import { storeAccess } from "./render-offers.ts";
import { withStores } from "./store-selection.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

/** Public book, including the structured credit from the catalog. */
const book = {
  work: "W7Q6Q4RCW21YM7KJ0GPY1AJNMT1",
  title: "Neuromancer",
  authors: "William Gibson",
  authorNames: ["William Gibson"],
};
/** Reduced US store response with a less expensive translation. */
const recording = seed("apple_work", "recording.json");
/** Expected untracked store page. */
const page = "https://books.apple.com/us/audiobook/id1423809017";

/** Independently check the single valid title and byline using fixed patterns. */
function oracle(text: string) {
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (!isObject(data)) return undefined;
  const rows = data["results"];
  if (!Array.isArray(rows) || rows.length > 20 || rows.length !== data["resultCount"])
    return undefined;
  const matches: Record<string, unknown>[] = [];
  for (const row of rows as unknown[]) {
    if (!isObject(row) || row["wrapperType"] !== "audiobook") continue;
    const title = row["collectionName"];
    const by = row["artistName"];
    if (
      typeof title === "string" &&
      typeof by === "string" &&
      /^\s*neuromancer(?:\s+\(unabridged\))?\s*$/i.test(title) &&
      /^\s*william\s+gibson\s*$/i.test(by)
    )
      matches.push(row);
  }
  const row = matches[0];
  if (matches.length !== 1 || !row) return undefined;
  const amount = row["collectionPrice"];
  const id = row["collectionId"];
  if (
    ![undefined, "audiobook"].includes(row["kind"] as string | undefined) ||
    !["US", "USA"].includes(row["country"] as string) ||
    row["currency"] !== "USD" ||
    typeof amount !== "number" ||
    amount < 0 ||
    amount > 10000 ||
    Math.round(amount * 100) / 100 !== amount ||
    typeof id !== "number" ||
    !Number.isInteger(id) ||
    id < 1 ||
    id > Number.MAX_SAFE_INTEGER
  )
    return undefined;
  return {
    format: "audio",
    price: "US$" + amount.toFixed(2),
    store: "Apple Books",
    url: "https://books.apple.com/us/audiobook/id" + String(id),
  };
}

it("replays public recording responses and checks mutated replies against the credit oracle", () => {
  const corpus = seeds("apple_work");
  const check = (text: string) => assert.deepEqual(parseAppleWork(text, book), oracle(text));
  for (const [, text] of corpus) check(text);
  const rand = rng(0x5d076c);
  for (let i = 0; i < 20000; i++) {
    check(
      mutate(rand, choose(rand, corpus)[1], [
        "US",
        "USD",
        "CAD",
        "0",
        "-1",
        "1.001",
        "1e24",
        "null",
        "ebook",
        " ",
        "Study Guide",
        "1",
        "(abridged)",
        "[]",
      ]),
    );
  }
});

it("refuses an ambiguous recording, country mismatch, inexact credit, edition or malformed price", () => {
  assert.equal(parseAppleWork(recording, book)?.url, page);
  for (const text of [
    seed("apple_work", "ambiguous.json"),
    recording.replace("Neuromancer (Unabridged)", "Neuromancer: Book 1"),
    recording.replace("Neuromancer (Unabridged)", "Neuromancer (Abridged)"),
    recording.replaceAll("William Gibson", "Will Gibson"),
    recording.replaceAll("USA", "CAN"),
    recording.replaceAll("USD", "CAD"),
    recording.replaceAll('"wrapperType"', '"kind": "ebook", "wrapperType"'),
    recording.replace("16.99", "16.999"),
    recording.replace("1423809017", "0"),
    recording + " ".repeat(96 * 1024),
  ])
    assert.equal(parseAppleWork(text, book), undefined);
});

it("asks anonymously only for a complete public work, preserving the link when discs lack ISBNs", async () => {
  const calls: [string, RequestInit][] = [];
  vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
    calls.push([url, init]);
    return new Response(recording);
  });
  try {
    for (const row of [
      { ...book, work: "local" },
      { ...book, authorNames: [] },
      { ...book, authors: "Patron" },
      { ...book, authors: "Unknown", authorNames: ["Unknown"] },
      { ...book, title: "www.example.com" },
      { ...book, title: "private@reader.example" },
      { ...book, title: "<@123>" },
      { ...book, title: "x".repeat(181) },
    ])
      assert.equal(await appleRecording(row), undefined);
    assert.equal(calls.length, 0);
    const facts = { audio: true, genres: [], series: "", description: "" };
    const deadline = Date.now() + 3000;
    const details = await withStores({}, book, facts, deadline, "private");
    assert.equal(details?.stores?.appleAudio, page);
    assert.match(JSON.stringify(storeAccess(details)), /Audio · Apple Books · US\$16\.99/);
    assert.deepEqual(storeAccess({ ...facts, offers: details?.offers ?? [] }).rows, []);
    assert.equal(calls.length, 1);
    for (const [url, init] of calls) {
      assert.equal(
        url,
        "https://itunes.apple.com/search?term=Neuromancer+William+Gibson&media=audiobook&entity=audiobook&country=us&limit=10",
      );
      assert.equal(init.redirect, "manual");
      assert.equal(init.headers, undefined);
      assert.equal(init.body, undefined);
    }
    const shared = await withStores({}, book, facts, deadline, "public");
    assert.deepEqual(shared?.offers, []);
    assert.deepEqual(
      storeAccess(shared).rows.flatMap((row) =>
        row.components.flatMap((button) => ("url" in button ? [button.url] : [])),
      ),
      [page],
    );
    assert.doesNotMatch(JSON.stringify(shared), /16\.99/);
    assert.deepEqual(storeAccess(shared, undefined, true).rows, []);
    assert.deepEqual(storeAccess({ ...shared!, audio: false }).rows, []);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("refuses redirect, excessive, non-UTF-8, unavailable or interrupted lookups", async () => {
  for (const response of [
    Response.redirect("https://example.org/"),
    new Response(" ".repeat(96 * 1024) + recording),
    new Response(new Uint8Array([255])),
    new Response(recording, { status: 503 }),
    undefined,
  ]) {
    const network = vi.fn(async () => {
      if (!response) throw Error("offline");
      return response;
    });
    vi.stubGlobal("fetch", network);
    try {
      assert.equal(await appleRecording(book), undefined);
      assert.equal(network.mock.calls.length, 1);
    } finally {
      vi.unstubAllGlobals();
    }
  }
});

it("keeps a verified ebook when an audiobook misses the interaction deadline", async () => {
  const network = vi.fn(async (url: string) => {
    if (url.includes("isbn=9781101146460")) return new Response(seed("media", "book.json"));
    return new Promise<Response>(() => undefined);
  });
  vi.stubGlobal("fetch", network);
  try {
    const result = await withStores(
      {},
      book,
      {
        audio: true,
        genres: [],
        series: "",
        description: "",
        editions: [
          { format: "audio", isbn: "9780307969941" },
          { format: "ebook", isbn: "9781101146460" },
        ],
      },
      Date.now() + 300,
      "prices",
    );
    assert.deepEqual(
      result?.offers?.map((entry) => entry.format),
      ["ebook"],
    );
    assert.equal(network.mock.calls.length, 2);
  } finally {
    vi.unstubAllGlobals();
  }
});
