/**
 * Fuzzing for the readers of Libro.fm's catalog answers, as the fuzzing ADR
 * asks of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * Target `libro_catalog`: the input is one catalog answer as the store's app
 * API sends it. The first byte picks the reader: an even byte is an
 * `explore/search` page (the second byte is the row limit), an odd byte an
 * `explore/audiobook_details` body; the rest is the body, read as text the
 * way `Response.text()` reads it. The records reach Discover, purchase links
 * and title dialogs. The seed corpus under `fuzz/` is carried over from the
 * Rust target the TypeScript guest replaces.
 *
 * Each seed is replayed, then seeded mutations of the seeds (byte edits and
 * edits to the parsed JSON tree) are checked against an independent oracle,
 * a walk of `JSON.parse`'s own tree rather than the plugin's mapping:
 *
 * - text that is not JSON is refused;
 * - an answer is accepted exactly when its envelope has the documented
 *   shape: objects where the API sends objects (a search page's
 *   `audiobook_collection` and a details body's `data` may also be absent or
 *   null), and a list (or nothing) where it sends rows;
 * - an accepted page keeps exactly the first `limit` rows that carry an ISBN
 *   (a string, or a safe integer, not blank) and a title (`title`, or `name`
 *   when there is no `title`, a non-blank string), in order;
 * - each hit keeps that row's trimmed ISBN and title, has a non-blank
 *   product id and a storefront URL, and never a scheme-relative cover;
 * - a details body's audiobook, related titles and sale flag follow the same
 *   rows and `purchase_info.for_sale` (missing means for sale); a price
 *   appears only when `purchase_info.price` does, always in USD and, for the
 *   API's `digits.dd` form, exactly that many cents; whether it is sold for
 *   credits is `purchase_info.credit_restricted` turned around, and unsaid
 *   when that is no boolean; the audiobook's sample
 *   is `data.sample_url` trimmed when that is a usable `https` link, and
 *   nothing otherwise;
 * - any refusal is an `unavailable` plugin error, and reading the same
 *   answer twice gives the same result.
 *
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input that reproduce it.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import type { CatalogHit } from "@bookclerk/plugin-sdk/workerd";

const { parseDetails, parseSearchPage } = await import("../src/catalog.ts");

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x11b0);
/** Mutated inputs checked per run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 4000);
/** Largest input worth parsing; a real details body is about 20 KiB. */
const MAX_INPUT_BYTES = 64 * 1024;

/** Lossy UTF-8 decoding, as `Response.text()` decodes. */
const TEXT = new TextDecoder("utf-8");
/** UTF-8 encoding. */
const ENCODER = new TextEncoder();

/**
 * Every seed, by name.
 *
 * @returns Name and bytes, sorted by name.
 */
function seeds(): [string, Uint8Array][] {
  const dir = new URL("../fuzz/libro_catalog/", import.meta.url);
  return readdirSync(dir)
    .sort()
    .map((name) => [name, new Uint8Array(readFileSync(new URL(name, dir)))]);
}

/**
 * A small deterministic PRNG (mulberry32).
 *
 * @param seed - The seed.
 * @returns A function giving floats in `[0, 1)`.
 */
function prng(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * True for a JSON object.
 *
 * @param value - Any value.
 * @returns Whether it is a plain object.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * The oracle's white space: Unicode `White_Space`, written out by code point.
 *
 * @param c - One code point.
 * @returns Whether it is white space.
 */
function isSpace(c: number): boolean {
  return (
    (c >= 0x09 && c <= 0x0d) ||
    c === 0x20 ||
    c === 0x85 ||
    c === 0xa0 ||
    c === 0x1680 ||
    (c >= 0x2000 && c <= 0x200a) ||
    c === 0x2028 ||
    c === 0x2029 ||
    c === 0x202f ||
    c === 0x205f ||
    c === 0x3000
  );
}

/**
 * The oracle's trim: white space off both ends.
 *
 * @param text - The text.
 * @returns The trimmed text.
 */
function oracleTrim(text: string): string {
  const points = [...text];
  let start = 0;
  let end = points.length;
  while (start < end && isSpace(points[start]?.codePointAt(0) ?? 0)) start++;
  while (end > start && isSpace(points[end - 1]?.codePointAt(0) ?? 0)) end--;
  return points.slice(start, end).join("");
}

/**
 * Whether `raw`, trimmed, is a sample link a record may carry.
 *
 * @param raw - The `sample_url` text.
 * @returns Whether it is usable.
 */
function usableSample(raw: string): boolean {
  const url = oracleTrim(raw);
  if (!url.startsWith("https://")) return false;
  let host = url.slice("https://".length);
  for (const stop of ["/", "?", "#"]) {
    const at = host.indexOf(stop);
    if (at >= 0) host = host.slice(0, at);
  }
  const dirty = [...url].some((ch) => {
    const c = ch.codePointAt(0) ?? 0;
    return isSpace(c) || c < 0x20 || (c >= 0x7f && c <= 0x9f);
  });
  return host !== "" && !dirty;
}

/** The ISBN and title a row must yield. */
type Row = readonly [isbn: string, title: string];

/**
 * The ISBN and title a row must yield.
 *
 * @param row - The row.
 * @returns Them, or `undefined` when the row is skipped.
 */
function expectedRow(row: unknown): Row | undefined {
  if (!isObject(row) || !("isbn" in row)) return undefined;
  const rawIsbn = row["isbn"];
  let isbn: string;
  if (typeof rawIsbn === "string") isbn = oracleTrim(rawIsbn);
  else if (typeof rawIsbn === "number" && Number.isSafeInteger(rawIsbn)) isbn = String(rawIsbn);
  else return undefined;
  const rawTitle = "title" in row ? row["title"] : row["name"];
  if (typeof rawTitle !== "string") return undefined;
  const title = oracleTrim(rawTitle);
  return isbn !== "" && title !== "" ? [isbn, title] : undefined;
}

/**
 * The rows a list field yields.
 *
 * @param object - The envelope.
 * @param key - The field.
 * @returns Absent is none, a list its rows, anything else `undefined` (a refusal).
 */
function rowsOf(object: Record<string, unknown>, key: string): Row[] | undefined {
  if (!(key in object)) return [];
  const value = object[key];
  if (!Array.isArray(value)) return undefined;
  return value.map(expectedRow).filter((row): row is Row => row !== undefined);
}

/**
 * Checks one hit against the row it came from.
 *
 * @param hit - The hit.
 * @param row - The row's ISBN and title.
 */
function checkHit(hit: CatalogHit, [isbn, title]: Row): void {
  assert.equal(hit.title, title, "title differs from the row");
  assert.ok(
    hit.identifiers.some((id) => id.scheme === "isbn" && id.value === isbn),
    `ISBN ${isbn} not kept`,
  );
  assert.notEqual(oracleTrim(hit.productId), "", "blank product id");
  assert.ok(hit.url !== undefined && hit.url !== "", "hit without a storefront URL");
  if (hit.coverUrl !== undefined) {
    assert.ok(!hit.coverUrl.startsWith("//"), `scheme-relative cover ${hit.coverUrl}`);
  }
}

/**
 * Checks hits against the rows the oracle expects, in order.
 *
 * @param hits - The hits.
 * @param rows - The rows.
 */
function checkHits(hits: CatalogHit[], rows: Row[]): void {
  assert.equal(hits.length, rows.length, `kept ${hits.length} of ${rows.length} rows`);
  hits.forEach((hit, at) => checkHit(hit, rows[at] as Row));
}

/**
 * Cents of a price written exactly as one to twelve digits, a dot and two
 * digits, read digit by digit.
 *
 * @param text - The price.
 * @returns The cents, or `undefined` for any other form.
 */
function plainCents(text: string): bigint | undefined {
  const dot = text.length - 3;
  if (dot < 1 || dot > 12 || text[dot] !== ".") return undefined;
  let cents = 0n;
  for (let i = 0; i < text.length; i++) {
    if (i === dot) continue;
    const c = text.charCodeAt(i) - 0x30;
    if (c < 0 || c > 9) return undefined;
    cents = cents * 10n + BigInt(c);
  }
  return cents;
}

/**
 * Runs a reader, or returns the error it threw (which must be a refusal).
 *
 * @param read - The reader.
 * @returns Its result, or `{ error }`.
 */
function attempt<T>(read: () => T): T | { error: string } {
  try {
    return read();
  } catch (err) {
    assert.ok(
      err instanceof PluginError,
      `unexpected error: ${err instanceof Error ? err.stack : String(err)}`,
    );
    assert.equal(err.code, "unavailable");
    return { error: err.message };
  }
}

/**
 * Whether a reader's result is a refusal.
 *
 * @param result - The result.
 * @returns Whether it is `{ error }`.
 */
function refused(result: unknown): result is { error: string } {
  return isObject(result) && typeof result["error"] === "string" && !("related" in result);
}

/**
 * Parses the body the oracle walks.
 *
 * @param body - The text.
 * @returns The tree, or `undefined` when it is not JSON.
 */
function tree(body: string): { value: unknown } | undefined {
  try {
    return { value: JSON.parse(body) as unknown };
  } catch {
    return undefined;
  }
}

/**
 * Search invariants on one body.
 *
 * @param body - The text.
 * @param limit - Most rows.
 */
function checkSearch(body: string, limit: number): void {
  const hits = attempt(() => parseSearchPage(body, limit));
  assert.deepEqual(
    attempt(() => parseSearchPage(body, limit)),
    hits,
    "search not deterministic",
  );
  const parsed = tree(body);
  let rows: Row[] | undefined;
  if (parsed !== undefined && isObject(parsed.value)) {
    const collection = parsed.value["audiobook_collection"];
    if (collection === undefined || collection === null) rows = [];
    else if (isObject(collection)) rows = rowsOf(collection, "audiobooks");
  }
  if (rows === undefined) {
    assert.ok(refused(hits), "a malformed search page was accepted");
    return;
  }
  assert.ok(
    !refused(hits),
    `a documented search page was refused: ${refused(hits) ? hits.error : ""}`,
  );
  checkHits(hits, rows.slice(0, limit));
}

/**
 * Details invariants on one body.
 *
 * @param body - The text.
 */
function checkDetails(body: string): void {
  const details = attempt(() => parseDetails(body));
  assert.deepEqual(
    attempt(() => parseDetails(body)),
    details,
    "details not deterministic",
  );
  const parsed = tree(body);
  if (parsed === undefined || !isObject(parsed.value)) {
    assert.ok(refused(details), "a malformed details body was accepted");
    return;
  }
  const data = parsed.value["data"];
  if (data === undefined || data === null) {
    assert.deepEqual(details, { related: [], forSale: true }, "details from no data");
    return;
  }
  const related = isObject(data) ? rowsOf(data, "related_audiobooks") : undefined;
  if (related === undefined || !isObject(data)) {
    assert.ok(refused(details), "a malformed details body was accepted");
    return;
  }
  assert.ok(
    !refused(details),
    `a documented details body was refused: ${refused(details) ? details.error : ""}`,
  );
  const purchase = isObject(data["purchase_info"]) ? data["purchase_info"] : {};
  const forSale = typeof purchase["for_sale"] === "boolean" ? purchase["for_sale"] : true;
  assert.equal(details.forSale, forSale, "sale flag differs");
  checkHits(details.related, related);
  const row = expectedRow(data["audiobook"]);
  assert.equal(details.audiobook !== undefined, row !== undefined, "audiobook");
  if (details.audiobook === undefined || row === undefined) return;
  const hit = details.audiobook;
  checkHit(hit, row);
  const price = purchase["price"];
  if (hit.priceCents !== undefined) {
    assert.ok("price" in purchase, "a price without purchase_info.price");
    assert.equal(hit.currency, "USD", "price not in USD");
    assert.ok(hit.priceCents > 0n, "a non-positive price");
  }
  const cents = typeof price === "string" ? plainCents(price) : undefined;
  if (cents !== undefined && cents > 0n) assert.equal(hit.priceCents, cents, "list price differs");
  const restricted = purchase["credit_restricted"];
  assert.equal(
    hit.creditSale,
    typeof restricted === "boolean" ? (restricted ? "refused" : "accepted") : undefined,
    "whether it is sold for credits",
  );
  const sample = typeof data["sample_url"] === "string" ? data["sample_url"] : undefined;
  if (sample !== undefined && usableSample(sample)) {
    assert.equal(hit.sampleUrl, oracleTrim(sample), "sample differs from sample_url");
  } else {
    assert.equal(hit.sampleUrl, undefined, `unusable sample kept: ${String(sample)}`);
  }
}

/**
 * Checks every invariant on one input.
 *
 * @param bytes - The input.
 */
function check(bytes: Uint8Array): void {
  if (bytes.length > MAX_INPUT_BYTES || bytes.length === 0) return;
  const selector = bytes[0] ?? 0;
  if (selector % 2 === 0) {
    if (bytes.length < 2) return;
    checkSearch(TEXT.decode(bytes.subarray(2)), bytes[1] ?? 0);
  } else {
    checkDetails(TEXT.decode(bytes.subarray(1)));
  }
}

/** Replacement values the JSON mutator draws from. */
const VALUES: unknown[] = [
  null,
  true,
  false,
  0,
  -1,
  1.5,
  9007199254740993,
  1e300,
  "",
  "   ",
  " 9781427201447\u0085",
  "x",
  "9781427201447",
  "0306406152",
  "33.59",
  "0.00",
  "7.",
  "-1.00",
  "999999999999.99",
  "//covers.libro.fm/a.jpg",
  "https://samples.libro.fm/a.mp3",
  "  https://samples.libro.fm/a.mp3\t",
  "https://",
  "https://a b/",
  "https://host/\u0007",
  "http://samples.libro.fm/a.mp3",
  [],
  {},
  { isbn: "1", title: "t" },
  { isbn: 9781427201447, name: "Dune", slug: " " },
  [{ isbn: "1", title: "t" }, 3, { title: "no isbn" }],
];

/** Keys the mutator adds to objects. */
const KEYS = [
  "isbn",
  "title",
  "name",
  "slug",
  "cover_url",
  "audiobooks",
  "audiobook_collection",
  "data",
  "audiobook",
  "related_audiobooks",
  "purchase_info",
  "price",
  "for_sale",
  "sample_url",
];

/**
 * One mutation of a seed.
 *
 * @param seed - The seed.
 * @param random - The PRNG.
 * @returns The mutated input.
 */
function mutate(seed: Uint8Array, random: () => number): Uint8Array {
  const pick = <T>(items: readonly T[]): T => items[Math.floor(random() * items.length)] as T;
  const head = seed.length > 0 && (seed[0] ?? 0) % 2 === 0 ? 2 : 1;
  const prefix = seed.subarray(0, head);
  const parsed = tree(TEXT.decode(seed.subarray(head)));
  if (parsed !== undefined && random() < 0.7) {
    const value = parsed.value;
    const nodes: [Record<string, unknown> | unknown[], string | number][] = [];
    const walk = (node: unknown): void => {
      if (Array.isArray(node)) {
        node.forEach((child, at) => {
          nodes.push([node, at]);
          walk(child);
        });
      } else if (isObject(node)) {
        for (const key of Object.keys(node)) {
          nodes.push([node, key]);
          walk(node[key]);
        }
      }
    };
    walk(value);
    if (nodes.length > 0) {
      const [parent, slot] = pick(nodes);
      const roll = random();
      if (roll < 0.15) {
        if (Array.isArray(parent)) parent.splice(slot as number, 1);
        else delete parent[slot as string];
      } else if (roll < 0.3 && isObject(parent)) {
        parent[pick(KEYS)] = structuredClone(pick(VALUES));
      } else {
        (parent as Record<string | number, unknown>)[slot] = structuredClone(pick(VALUES));
      }
    }
    const body = ENCODER.encode(JSON.stringify(value));
    const out = new Uint8Array(prefix.length + body.length);
    out.set(prefix);
    out.set(body, prefix.length);
    if (random() < 0.1 && out.length > 1) out[head - 1] = Math.floor(random() * 256);
    return out;
  }
  const out = new Uint8Array(seed);
  if (out.length > 0) out[Math.floor(random() * out.length)] = Math.floor(random() * 256);
  return out;
}

test("libro_catalog seeds and their mutations hold the oracle", () => {
  const corpus = seeds();
  assert.ok(corpus.length >= 15, "the seed corpus is present");
  for (const [name, bytes] of corpus) {
    try {
      check(bytes);
    } catch (err) {
      assert.fail(`seed ${name}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  const random = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const [name, seed] = corpus[Math.floor(random() * corpus.length)] as [string, Uint8Array];
    let input = mutate(seed, random);
    if (random() < 0.3) input = mutate(input, random);
    try {
      check(input);
    } catch (err) {
      const text = new TextDecoder().decode(input);
      assert.fail(
        `FUZZ_SEED=${SEED} iteration ${i} (from ${name}) input ${JSON.stringify(text)}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }
});

test("named libro_catalog seeds keep their meaning", () => {
  const body = (name: string): { bytes: Uint8Array; text: (from: number) => string } => {
    const bytes = new Uint8Array(
      readFileSync(new URL(`../fuzz/libro_catalog/${name}`, import.meta.url)),
    );
    return { bytes, text: (from) => TEXT.decode(bytes.subarray(from)) };
  };
  const live = body("search_live_circe");
  const hits = parseSearchPage(live.text(2), live.bytes[1] ?? 0);
  assert.ok(hits.length > 0);
  assert.ok(hits.every((h) => h.coverUrl === undefined || h.coverUrl.startsWith("https://")));
  assert.deepEqual(parseSearchPage(body("search_limit_zero").text(2), 0), []);
  assert.equal(parseSearchPage(body("search_limit_one").text(2), 1).length, 1);
  assert.throws(() => parseSearchPage(body("search_not_json").text(2), 5), { code: "unavailable" });
  assert.throws(() => parseSearchPage(body("search_struct_as_list").text(2), 5), {
    code: "unavailable",
  });
  const circe = parseDetails(body("details_live_circe").text(1));
  assert.ok(circe.audiobook !== undefined && circe.audiobook.priceCents !== undefined);
  assert.equal(circe.audiobook.currency, "USD");
  assert.equal(parseDetails(body("details_not_for_sale").text(1)).forSale, false);
  assert.deepEqual(parseDetails(body("details_null_data").text(1)), {
    related: [],
    forSale: true,
  });
  assert.throws(() => parseDetails(body("details_related_null").text(1)), { code: "unavailable" });
  assert.throws(() => parseDetails(body("details_audiobook_as_list").text(1)), {
    code: "unavailable",
  });
  assert.ok(
    parseDetails(body("details_sample").text(1)).audiobook?.sampleUrl?.startsWith("https://"),
  );
  assert.equal(
    parseDetails(body("details_credit_restricted").text(1)).audiobook?.creditSale,
    "refused",
  );
  assert.equal(
    parseDetails(body("details_sample_unusable").text(1)).audiobook?.sampleUrl,
    undefined,
  );
  const outside = parseDetails(body("regression_price_outside_purchase_info").text(1));
  assert.equal(outside.audiobook?.priceCents, undefined);
});
