// Differential seed replay and mutation tests for public sources. Oracles
// use a URL parser for redirects and object maps for store responses.
import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { coverRedirect, parseOffer } from "./public-media.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/**
 * Replays the relevant fixtures and checks twenty thousand deterministic mutations.
 *
 * @param suffix - Media corpus extension.
 * @param fragments - Text to splice into the fixture.
 * @param check - Compares the decoder to its oracle and reports acceptance.
 */
function replay(
  suffix: string,
  fragments: string[],
  check: (name: string, text: string) => boolean,
): void {
  const corpus = seeds("media").filter(([name]) => name.endsWith(suffix));
  for (const [name, text] of corpus) check(name, text.trim());
  const rand = rng(0x5eed);
  let hits = 0;
  for (let i = 0; i < 20_000; i++) {
    const [name, raw] = choose(rand, corpus);
    const text = mutate(rand, raw.trim(), fragments);
    try {
      if (check(name, text)) hits++;
    } catch (error) {
      throw new Error(name + " " + JSON.stringify(text), { cause: error });
    }
  }
  assert.ok(hits > 0, "the mutation should also exercise successful decodes");
}

/**
 * Reconstructs the exact URL from the components of a parsed Archive redirect.
 *
 * @param text - Candidate, including any unexpected URL syntax.
 * @returns The only allowed hop for this cover, or undefined.
 */
function redirect(text: string): number | undefined {
  let url: URL;
  try {
    url = new URL(text);
  } catch {
    return undefined;
  }
  const zip = "m_covers_0012/m_covers_0012_54.zip";
  const file = "0012547191-M.jpg";
  if (text === "https://archive.org/download/" + zip + "/" + file) return 0;
  const host = url.hostname;
  const disk = url.searchParams.get("archive")?.split("/")[1];
  if (!/^ia\d{6}\.us\.archive\.org$/.test(host) || !disk || !/^\d{1,2}$/.test(disk))
    return undefined;
  const path = "/view_archive.php?archive=/" + disk + "/items/" + zip + "&file=" + file;
  return text === "https://" + host + path ? 1 : undefined;
}

/**
 * Reads JSON object fields without prototype lookup.
 *
 * @param x - Untrusted JSON value.
 * @returns Only the object's own fields.
 */
function fields(x: unknown): Map<string, unknown> {
  return new Map(typeof x === "object" && x && !Array.isArray(x) ? Object.entries(x) : []);
}

/**
 * Computes a label using whole cents independently of the production formatter.
 *
 * @param value - Price in US dollars.
 * @returns Label for a valid amount, otherwise undefined.
 */
function dollars(value: unknown): string | undefined {
  if (typeof value !== "number") return undefined;
  const cents = Math.round(value * 100);
  if (cents < 0 || cents > 1_000_000 || cents / 100 !== value) return undefined;
  return "US$" + String(Math.floor(cents / 100)) + "." + String(cents % 100).padStart(2, "0");
}

/**
 * Extracts a single US offer following the provider's schema.
 *
 * @param text - Response body.
 * @param name - Fixture indicating the provider and requested edition.
 * @param isbn - Requested ISBN.
 * @returns Button fields, or undefined for a failed or ambiguous lookup.
 */
function expected(text: string, name: string, isbn: string): unknown {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    return undefined;
  }
  const envelope = fields(raw);
  const google = name === "google.json";
  const list = envelope.get(google ? "items" : "results");
  if (!Array.isArray(list) || list.length !== 1) return undefined;
  const row = fields(list[0]);
  if (google) {
    if (envelope.get("totalItems") !== 1) return undefined;
    const id = row.get("id");
    if (typeof id !== "string" || id.length < 1 || id.length > 64 || /[^\w-]/.test(id))
      return undefined;
    const codes = fields(row.get("volumeInfo")).get("industryIdentifiers");
    if (!Array.isArray(codes)) return undefined;
    const identifiers = codes
      .map(fields)
      .flatMap((code) => (code.get("type") === "ISBN_13" ? [code.get("identifier")] : []));
    if (identifiers.length !== 1 || identifiers[0] !== isbn) return undefined;
    const sale = fields(row.get("saleInfo"));
    if (
      sale.get("isEbook") !== true ||
      sale.get("country") !== "US" ||
      sale.get("saleability") !== "FOR_SALE"
    )
      return undefined;
    const quote = fields(sale.get("retailPrice"));
    const price = dollars(quote.get("amount"));
    if (!price || quote.get("currencyCode") !== "USD") return undefined;
    return {
      store: "Google Play",
      format: "ebook",
      price,
      url: "https://play.google.com/store/books/details?id=" + id,
    };
  }
  if (envelope.get("resultCount") !== 1 || row.get("currency") !== "USD") return undefined;
  if (row.has("country") && !new Set<unknown>(["USA", "US"]).has(row.get("country")))
    return undefined;
  if (row.has("isbn") && row.get("isbn") !== isbn) return undefined;
  const audio = name === "apple.json";
  const type = audio ? "audiobook" : "ebook";
  const wrapper = row.get("wrapperType");
  if ((row.has("kind") ? row.get("kind") : wrapper) !== type) return undefined;
  if (row.has("wrapperType") && wrapper !== type && !(wrapper === "track" && !audio))
    return undefined;
  const id = row.get(audio ? "collectionId" : "trackId");
  const price = dollars(row.get(audio ? "collectionPrice" : "price"));
  if (!price || typeof id !== "number" || !(id > 0 && Number.isSafeInteger(id))) return undefined;
  const path = audio ? "/audiobook/id" : "/book/id";
  return {
    store: "Apple Books",
    format: audio ? "audio" : "ebook",
    price,
    url: "https://books.apple.com/us" + path + String(id),
  };
}

describe("public media seed replay", () => {
  it("limits the archive chain to the requested image on a matching server", () => {
    replay(
      ".txt",
      ["/", ".", ":", "@localhost", "0", "1", "5", "%20", "#", "&token=x", "us."],
      (_, text) => {
        const hop = redirect(text);
        for (const i of [0, 1, 2]) {
          assert.equal(coverRedirect("12547191", i, text), i === hop);
          assert.equal(coverRedirect("012547191", i, text), false);
        }
        return hop !== undefined;
      },
    );
  });
  it("compares exact store links, prices and formats and rejects ambiguous data", () => {
    replay(
      ".json",
      [
        '"kind":"ebook",',
        '"country":"US",',
        '"identifier"',
        "0",
        "1",
        "2",
        "9",
        "-1",
        "{}",
        "[]",
        "/",
        "&",
        "NaN",
        "USD",
      ],
      (name, text) => {
        const audio = name === "apple.json";
        const isbn = audio ? "9781470380281" : "9780316069359";
        const got = parseOffer(
          text,
          isbn,
          audio ? "audio" : "ebook",
          name === "google.json" ? "google" : "apple",
        );
        assert.deepEqual(got, expected(text, name, isbn));
        return got !== undefined;
      },
    );
  });
});
