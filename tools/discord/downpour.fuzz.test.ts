// Independent oracles use parsed URL components, own property maps and
// numeric rank keys. No provider URL is a source of destination data.
import assert from "node:assert/strict";
import { it } from "vitest";
import { isDownpourPage, parseDownpourProduct, parseDownpourSearch } from "./downpour.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Product identity returned for either ISBN of this recording. */
const KEY = { id: 9695998017840, handle: "book-bau5" };
/** Only own JSON object fields are usable. */
function fields(value: unknown) {
  return new Map<string, unknown>(
    value && typeof value === "object" && !Array.isArray(value) ? Object.entries(value) : [],
  );
}

/** Read one fixture or a mutation, treating invalid JSON as an absent object. */
function decode(text: string) {
  try {
    return fields(JSON.parse(text));
  } catch {
    return fields(null);
  }
}

/** Verify a book handle by inspecting each character after the fixed prefix. */
function handle(value: unknown): value is string {
  if (typeof value !== "string" || !value.startsWith("book-")) return false;
  const key = value.slice(5);
  return key.length >= 1 && key.length <= 32 && !/[^a-z0-9]/.test(key);
}

/** Reconstruct the exact URL from a browser's interpretation of the path and query. */
function canonical(text: string): boolean {
  try {
    const url = new URL(text);
    const book = url.pathname.split("/")[2];
    if (!handle(book)) return false;
    const id = url.searchParams.get("variant");
    const page = "https://downpour.com/products/" + book;
    if (id === null) return text === page;
    return (
      Number(id) > 0 &&
      Number.isSafeInteger(Number(id)) &&
      text === page + "?variant=" + String(Number(id))
    );
  } catch {
    return false;
  }
}

/** Shopify product or variant stock and purchase conditions. */
function available(row: Map<string, unknown>) {
  return (
    row.get("available") === true &&
    (!row.has("requires_selling_plan") || row.get("requires_selling_plan") === false)
  );
}

/** Whole words of a store credit or title. */
function credit(input: unknown) {
  return typeof input === "string" && input.length <= 512
    ? input
        .normalize("NFKC")
        .toLowerCase()
        .split(/[^\p{L}\p{N}]+/u)
        .filter(Boolean)
        .join(" ")
    : "";
}

/** Numeric representation of a decimal suggestion price. */
function amount(input: unknown) {
  if (typeof input !== "string") return undefined;
  const parts = input.split(".");
  if (
    parts.length !== 2 ||
    !parts[0] ||
    parts[0].length > 5 ||
    parts[1]?.length !== 2 ||
    /[^0-9]/.test(parts.join(""))
  )
    return undefined;
  return Number(parts[0]) * 100 + Number(parts[1]);
}

/** Supported new physical and downloadable editions. */
const AUDIO = new Set<unknown>(["Audiobook", "Audio MP3-CD", "Audio CD"]);

/** Recompute the best price from eligible variants using a numeric preference key. */
function oracle(text: string, product: boolean, title: string) {
  const decoded = decode(text);
  const records = fields(fields(decoded.get("resources")).get("results")).get("products");
  if (!product && (!Array.isArray(records) || records.length !== 1)) return undefined;
  const row = product ? decoded : fields(Array.isArray(records) ? records[0] : undefined);
  const id = row.get("id");
  const key = row.get("handle");
  if (!available(row) || !handle(key) || !Number.isSafeInteger(id) || Number(id) < 1)
    return undefined;
  const identity = { id, handle: key };
  const variants = row.get("variants");
  const tags = row.get("tags");
  const lowest = amount(row.get("price_min"));
  if (product) {
    if (id !== KEY.id || key !== KEY.handle || !Array.isArray(variants) || variants.length > 250)
      return undefined;
  } else if (
    credit(row.get("title")) !== credit(title) ||
    !Array.isArray(tags) ||
    !tags.map(credit).includes("pierce brown") ||
    lowest === undefined
  )
    return identity;
  if (!Array.isArray(variants)) return identity;
  const page = "https://downpour.com/products/" + key;
  let matched = false;
  const ranks = new Map<number, string>();
  if (!product && !variants.length && row.get("price_min") === row.get("price_max"))
    ranks.set(10_000_000 + Number(lowest), page);
  for (const variant of variants.map(fields)) {
    const item = variant.get("id");
    if (!AUDIO.has(variant.get("title")) || !Number.isSafeInteger(item) || Number(item) < 1)
      continue;
    if (variant.get("barcode") === "9781664411425") matched = true;
    if (!available(variant)) continue;
    const raw = variant.get("price");
    const price = product ? raw : amount(raw);
    if (!Number.isSafeInteger(price) || Number(price) < 0 || (product && Number(price) > 1_000_000))
      continue;
    const digital = variant.get("title") === "Audiobook";
    const useDefault = !product && !digital && raw !== row.get("price_min");
    const rank = (digital ? 0 : 10_000_000) + Number(useDefault ? lowest : price);
    if (!ranks.has(rank)) ranks.set(rank, useDefault ? page : page + "?variant=" + String(item));
  }
  const rank = Math.min(...ranks.keys());
  const url = ranks.get(rank);
  const listing = url ? { url, amount: rank % 10_000_000, digital: rank < 10_000_000 } : undefined;
  if (product) return matched ? listing : undefined;
  return listing ? { ...identity, fallback: listing } : identity;
}

it("replays and mutates suggestions, product variants and canonical page URLs", () => {
  const cases = seeds("downpour");
  const rand = rng(0xd077);
  let pages = 0,
    suggestions = 0,
    products = 0;
  for (let i = -cases.length; i < 20_000; i++) {
    const [name, seed] = i < 0 ? cases[-i - 1]! : choose(rand, cases);
    const raw = seed.trim();
    const text =
      i < 0
        ? raw
        : mutate(rand, raw, [
            "0",
            "1",
            "9",
            "a",
            "-",
            ".",
            "&",
            "?",
            "=",
            "../",
            ":",
            "%0a",
            "#",
            "false",
            "null",
            "[]",
            "Audiobook",
            "book-",
            "price",
            "id",
            "variant",
            "9781664411425",
            "requires_selling_plan",
          ]);
    if (name.endsWith(".txt")) {
      assert.equal(isDownpourPage(text), canonical(text), text);
      if (canonical(text)) pages++;
    } else if (name === "product.json") {
      const result = parseDownpourProduct(text, "9781664411425", KEY);
      assert.deepEqual(result, oracle(text, true, ""), text);
      if (result) products++;
    } else {
      const title = name === "single.json" ? "Iron Gold" : "Red Rising";
      const result = parseDownpourSearch(text, title, ["Pierce Brown"]);
      assert.deepEqual(result, oracle(text, false, title), text);
      if (result?.fallback) suggestions++;
    }
  }
  assert.ok(pages > 1 && suggestions > 3 && products > 1);
});
