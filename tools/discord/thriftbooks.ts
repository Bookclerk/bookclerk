// Start with a public print ISBN. Never follow a third-party redirect,
// forward cookies, or publish a retailer-supplied URL.
import type { BookDetails } from "./catalog.ts";
import { isObject } from "./library-key.ts";
import { boundedBody, usd } from "./public-media.ts";
import { validIsbn } from "./storefronts.ts";

/** Origin for the public US storefront. */
const STORE = "https://www.thriftbooks.com";
/** A canonical work path, with no percent escapes or query parameters. */
const WORK = "/w/([a-z0-9_-]{1,200})/([1-9][0-9]{0,11})/";
/** One condition-specific stock item on the work page. */
const ITEM = new RegExp("^" + WORK + "item/[1-9][0-9]{0,11}/$");
/** The ISBN lookup's edition fragment belongs to the browser, never the server. */
const TARGET = new RegExp("^(" + WORK + ")item/#edition=[1-9][0-9]{0,11}$");
/** Bound the HTML after decompression, including any descriptions and reviews. */
const CAP = 1024 * 1024;

/** Public quote for a single print item, with a locally constructed URL. */
type Offer = NonNullable<BookDetails["offers"]>[number];

/** Recognize only condition-specific, untracked product links at render time. */
export function isThriftItem(url: string): boolean {
  return url.startsWith(STORE + "/") && ITEM.test(url.slice(STORE.length));
}

/** Reduce the store's ISBN redirect to one canonical work page. */
export function thriftWork(location: string): string | undefined {
  const path = location.startsWith(STORE + "/") ? location.slice(STORE.length) : location;
  const work = TARGET.exec(path)?.[1];
  return work ? STORE + work : undefined;
}

/**
 * Intersect the retailer's new, in-stock offers with the catalog's confirmed
 * print editions. Keep catalog preference order on ties. The selected SKU
 * pins the condition as well as the edition.
 *
 * @param html - Bounded public product page.
 * @param work - Expected canonical work from the ISBN lookup.
 * @param editions - Validated print ISBNs for the requested work.
 * @returns Lowest verified USD offer or no quote.
 */
export function newPrint(
  html: string,
  work: string,
  editions: readonly string[],
): Offer | undefined {
  if (html.length > CAP || !isThriftItem(work + "item/1/")) return undefined;
  const start = /<script type="application\/ld\+json"[^>]*>/.exec(html);
  if (!start) return undefined;
  const first = start.index + start[0].length;
  const end = html.indexOf("</script>", first);
  if (end < 0) return undefined;
  let data: unknown;
  try {
    data = JSON.parse(html.slice(first, end));
  } catch {
    return undefined;
  }
  if (
    !isObject(data) ||
    data["@id"] !== work ||
    data["url"] !== work ||
    !Array.isArray(data["offers"]) ||
    data["offers"].length > 256
  )
    return undefined;
  let best: { amount: number; rank: number; offer: Offer } | undefined;
  for (const row of data["offers"] as unknown[]) {
    if (
      !isObject(row) ||
      row["@type"] !== "Offer" ||
      row["availability"] !== "https://schema.org/InStock" ||
      row["itemCondition"] !== "https://schema.org/NewCondition" ||
      row["priceCurrency"] !== "USD"
    )
      continue;
    const isbn = row["gtin13"];
    const sku = row["sku"];
    const amount = row["price"];
    if (
      typeof isbn !== "string" ||
      !validIsbn(isbn) ||
      typeof sku !== "string" ||
      !/^[1-9][0-9]{0,11}$/.test(sku) ||
      typeof amount !== "number" ||
      amount <= 0
    )
      continue;
    const rank = editions.indexOf(isbn);
    const price = usd(amount);
    if (
      rank < 0 ||
      !price ||
      (best && (amount > best.amount || (amount === best.amount && rank >= best.rank)))
    )
      continue;
    const url = work + "item/" + sku + "/";
    best = { amount, rank, offer: { format: "print", store: "ThriftBooks", price, url } };
  }
  return best?.offer;
}

/**
 * Resolve a single work, allowing one alternate ISBN on a lookup miss.
 * All reads share a deadline. A challenge page, stale redirect or partial body
 * leaves the bot without a verified item.
 */
export async function thriftBooks(
  isbn: string | undefined,
  others?: readonly string[],
): Promise<Offer | undefined> {
  if (!validIsbn(isbn)) return undefined;
  const editions = [...new Set([isbn, ...(others ?? []).slice(0, 6).filter(validIsbn)])].slice(
    0,
    6,
  );
  const options = {
    redirect: "manual",
    signal: AbortSignal.timeout(1700),
    headers: { "User-Agent": "Bookclerk (https://bookclerk.app)" },
  } as const;
  try {
    let work: string | undefined;
    for (const identifier of editions.slice(0, 2)) {
      const redirect = await fetch(STORE + "/browse/?b.search=" + identifier, options);
      await redirect.body?.cancel();
      if (redirect.status === 404 || redirect.status === 200) continue;
      if (redirect.status !== 302 && redirect.status !== 301) return undefined;
      work = thriftWork(redirect.headers.get("location") ?? "");
      break;
    }
    if (!work) return undefined;
    const page = await fetch(work, options);
    if (page.status !== 200) {
      await page.body?.cancel();
      return undefined;
    }
    const bytes = await boundedBody(page, CAP);
    if (!bytes) return undefined;
    return newPrint(new TextDecoder("utf-8", { fatal: true }).decode(bytes), work, editions);
  } catch {
    return undefined;
  }
}
