// Downpour's public Shopify Ajax API. Send only a catalog audio ISBN and a
// validated product handle. Never copy the store's tracked search URLs.
import { isObject } from "./library-key.ts";
import { boundedBody } from "./public-media.ts";
import { validIsbn } from "./storefronts.ts";

/** Only book handles are accepted, never subscriptions or arbitrary paths. */
const HANDLE = /^book-[a-z0-9]{1,32}$/;
/** Downpour's catalog of new audio products. */
const PRODUCTS = "https://downpour.com/products/";
/** Bound each response after decompression, including descriptions and images. */
const MAX_BYTES = 96 * 1024;

/** Store amounts stay internal to this comparison. Only the destination leaves the lookup. */
interface Listing {
  /** Product page or a direct, available variant. */
  readonly url: string;
  /** Shopify price in minor units, without membership discounts. */
  readonly amount: number;
  /** True only for an explicitly downloadable recording. */
  readonly digital: boolean;
}

/** The search API identifies a product but does not return variant barcodes. */
interface Candidate {
  /** Positive Shopify product ID for the second response to confirm. */
  readonly id: number;
  /** A single safe component for the product lookup. */
  readonly handle: string;
  /** Optional independent match by public title, credit and audio format. */
  readonly fallback?: Listing;
}

/** Prefer the least expensive download, then the least expensive physical copy. */
function compare(a: Listing, b: Listing): number {
  return Number(b.digital) - Number(a.digital) || a.amount - b.amount;
}

/** Product and variant IDs must round-trip through a JSON number. */
function validId(id: unknown): id is number {
  return typeof id === "number" && Number.isSafeInteger(id) && id > 0;
}

/** Allow only a canonical product URL and an optional exact variant selection. */
export function isDownpourPage(url: string): boolean {
  if (!url.startsWith(PRODUCTS)) return false;
  const [handle, id, ...extra] = url.slice(PRODUCTS.length).split("?variant=");
  return (
    !!handle &&
    HANDLE.test(handle) &&
    !extra.length &&
    (id === undefined || (validId(Number(id)) && String(Number(id)) === id))
  );
}

/** Parse one bounded JSON object without consulting any links or rich text. */
function object(text: string): Record<string, unknown> | undefined {
  if (text.length > MAX_BYTES) return undefined;
  try {
    const value: unknown = JSON.parse(text);
    return isObject(value) ? value : undefined;
  } catch {
    return undefined;
  }
}

/** Compare whole titles and credits locally, allowing capitalization and punctuation. */
function words(value: unknown): string {
  if (typeof value !== "string" || value.length > 512) return "";
  return (
    value
      .normalize("NFKC")
      .toLowerCase()
      .match(/[\p{L}\p{N}]+/gu)
      ?.join(" ") ?? ""
  );
}

/** Accept only new physical or downloadable audio variants. */
function audio(title: unknown): boolean {
  return title === "Audiobook" || title === "Audio CD" || title === "Audio MP3-CD";
}

/** Require explicit stock and reject subscriptions or malformed subscription markers. */
function buyable(row: Record<string, unknown>): boolean {
  const plan = row["requires_selling_plan"];
  return row["available"] === true && (plan === undefined || plan === false);
}

/**
 * Confirm a unique ISBN suggestion against the public title and an exact author tag.
 * A CD barcode can match a more expensive variant than the download. In that case
 * leave the product's default selection intact. Never quote a promotional price.
 *
 * @param row - The only product suggested for the ISBN.
 * @param title - Public catalog title, compared locally.
 * @param authors - Public author credits, compared locally.
 * @returns A direct product URL only with independent evidence of the work.
 */
function byCredit(
  row: Record<string, unknown>,
  title: string | undefined,
  authors: string | readonly string[] | undefined,
): Listing | undefined {
  const tags = row["tags"];
  const variants = row["variants"];
  const credits = new Set(
    (typeof authors === "string" ? [authors] : (authors ?? [])).map(words).filter(Boolean),
  );
  const name = words(title);
  if (
    !name ||
    name !== words(row["title"]) ||
    !Array.isArray(tags) ||
    !tags.some((tag: unknown) => credits.has(words(tag))) ||
    !Array.isArray(variants)
  )
    return undefined;
  const page = PRODUCTS + String(row["handle"]);
  const minimum = row["price_min"];
  if (typeof minimum !== "string" || !/^\d{1,5}\.\d{2}$/.test(minimum)) return undefined;
  // Downpour omits variant details on a single-price, single-edition result.
  const base = { url: page, amount: Number(minimum.replace(".", "")), digital: false };
  if (!variants.length && row["price_max"] === minimum) return base;
  const listings: Listing[] = [];
  for (const variant of variants) {
    if (
      !isObject(variant) ||
      !validId(variant["id"]) ||
      !buyable(variant) ||
      !audio(variant["title"])
    )
      continue;
    const price = variant["price"];
    if (typeof price !== "string" || !/^\d{1,5}\.\d{2}$/.test(price)) continue;
    const digital = variant["title"] === "Audiobook";
    if (!digital && price !== minimum) listings.push(base);
    else
      listings.push({
        url: page + "?variant=" + String(variant["id"]),
        amount: Number(price.replace(".", "")),
        digital,
      });
  }
  return listings.sort(compare)[0];
}

/**
 * Read a single available book suggestion, ignoring provider-supplied URLs.
 *
 * @param text - UTF-8 predictive search JSON.
 * @param title - Public title for optional local verification.
 * @param authors - Whole public author names for the same comparison.
 * @returns A bounded product key, or undefined if ambiguous or invalid.
 */
export function parseDownpourSearch(
  text: string,
  title?: string,
  authors?: string | readonly string[],
): Candidate | undefined {
  const resources = object(text)?.["resources"];
  const results = isObject(resources) && resources["results"];
  const products = isObject(results) && results["products"];
  if (!Array.isArray(products) || products.length !== 1 || !isObject(products[0])) return undefined;
  const row = products[0];
  const handle = row["handle"];
  const id = row["id"];
  if (!buyable(row) || !validId(id) || typeof handle !== "string" || !HANDLE.test(handle))
    return undefined;
  const fallback = byCredit(row, title, authors);
  return { id, handle, ...(fallback ? { fallback } : {}) };
}

/**
 * Verify a barcode on the suggested product, then compare all its new audio
 * variants. Require a one-time purchase and prefer the cheapest download.
 *
 * @param text - UTF-8 product JSON from the Ajax Product API.
 * @param isbn - Public ISBN-13 that led to the suggestion.
 * @param candidate - Validated Shopify identity of the suggestion.
 * @returns A canonical variant and comparable cost, or undefined without proof.
 */
export function parseDownpourProduct(
  text: string,
  isbn: string,
  candidate: Candidate,
): Listing | undefined {
  const row = object(text);
  const variants = row?.["variants"];
  if (
    !validIsbn(isbn) ||
    !validId(candidate.id) ||
    !HANDLE.test(candidate.handle) ||
    !row ||
    row["id"] !== candidate.id ||
    row["handle"] !== candidate.handle ||
    !buyable(row) ||
    !Array.isArray(variants) ||
    variants.length > 250
  )
    return undefined;
  let matched = false;
  const listings: Listing[] = [];
  for (const variant of variants) {
    if (!isObject(variant) || !audio(variant["title"])) continue;
    const { id, price, barcode } = variant;
    if (!validId(id)) continue;
    if (barcode === isbn) matched = true;
    if (
      !buyable(variant) ||
      typeof price !== "number" ||
      !Number.isSafeInteger(price) ||
      price < 0 ||
      price > 1_000_000
    )
      continue;
    listings.push({
      url: PRODUCTS + candidate.handle + "?variant=" + String(id),
      amount: price,
      digital: variant["title"] === "Audiobook",
    });
  }
  return matched ? listings.sort(compare)[0] : undefined;
}

/**
 * Read one bounded response from the public API.
 *
 * @param url - Fixed store URL built from the ISBN or validated handle.
 * @param signal - Shared deadline for search and product.
 * @returns UTF-8 JSON, null on a temporary failure, undefined for missing or malformed data.
 */
async function read(url: string, signal: AbortSignal): Promise<string | null | undefined> {
  try {
    const response = await fetch(url, {
      redirect: "manual",
      signal,
      cf: { cacheEverything: true, cacheTtlByStatus: { "200": 600, "300-599": 0 } },
    });
    if (response.status !== 200) {
      await response.body?.cancel();
      return response.status === 429 || response.status >= 500 ? null : undefined;
    }
    const body = await boundedBody(response, MAX_BYTES);
    if (!body) return undefined;
    return new TextDecoder("utf-8", { fatal: true }).decode(body);
  } catch {
    return signal.aborted ? null : undefined;
  }
}

/**
 * Check at most three public audio ISBNs. Two editions often share one product.
 * Deduplicate product reads and apply one deadline to all requests.
 *
 * @param isbn - Public audio edition ISBN. Never send private or free-form text.
 * @param title - Optional catalog title for local comparison only.
 * @param authors - Optional catalog author credits for local comparison only.
 * @param audioIsbns - Other public audio ISBNs for this work, in catalog order.
 * @returns A direct store page without tracking, pricing, or library information.
 */
export async function downpour(
  isbn: string | undefined,
  title?: string,
  authors?: string | readonly string[],
  audioIsbns: readonly string[] = [],
): Promise<string | undefined> {
  const codes = [...new Set([isbn, ...audioIsbns].filter(validIsbn))].slice(0, 3);
  if (!codes.length) return undefined;
  const signal = AbortSignal.timeout(1300);
  const products = new Map<string, ReturnType<typeof read>>();
  const listings = await Promise.all(
    codes.map(async (code) => {
      const search = await read(
        "https://downpour.com/search/suggest.json?q=" +
          code +
          "&resources%5Btype%5D=product&resources%5Blimit%5D=2",
        signal,
      );
      if (!search) return undefined;
      const product = parseDownpourSearch(search, title, authors);
      if (!product) return undefined;
      const cached =
        products.get(product.handle) ?? read(PRODUCTS + product.handle + ".js", signal);
      products.set(product.handle, cached);
      const reply = await cached;
      if (reply === null) return product.fallback;
      return reply ? parseDownpourProduct(reply, code, product) : undefined;
    }),
  );
  return listings.filter((entry) => entry !== undefined).sort(compare)[0]?.url;
}
