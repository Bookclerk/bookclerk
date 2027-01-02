// Store destinations use the catalog's public edition identifiers only.
// No reader, library, search text or attribution data belongs in these URLs.
import type { BookDetails } from "./catalog.ts";
import { isDownpourPage } from "./downpour.ts";
import { isLibroPage } from "./libro.ts";
import { isThriftItem } from "./thriftbooks.ts";
import type { Format } from "./frames.ts";

/** A public store quote confirmed by a provider lookup. */
type PublicOffer = NonNullable<BookDetails["offers"]>[number];

/** A store page or a search explicitly labeled as such. */
interface Destination {
  /** The store name, optionally qualified by a price or a search verb. */
  readonly label: string;
  /** A public HTTPS URL built for one store. */
  readonly url: string;
}

/** Check an ISBN-13, including its book prefix and check digit. */
export function validIsbn(isbn: string | undefined): isbn is string {
  return (
    !!isbn &&
    /^97[89][0-9]{10}$/.test(isbn) &&
    [...isbn].reduce((sum, n, i) => sum + Number(n) * (i % 2 === 0 ? 1 : 3), 0) % 10 === 0
  );
}

/**
 * Keep both identifiers only if the same edition supplies them. Older
 * audio records can give the ASIN of one recording and the ISBN of another.
 *
 * @param details - Public catalog facts, never a library record.
 * @param format - One positively identified format.
 * @returns Identifiers for at most one edition.
 */
export function editionOf(details: BookDetails | undefined, format: Format | undefined) {
  const edition = details?.editions?.find((e) => e.format === format);
  const legacy =
    !edition && format === "audio" && (details?.audio || details?.formats?.includes("audio"))
      ? details
      : undefined;
  const asin = edition?.asin ?? legacy?.asin;
  const isbn = edition?.isbn ?? (asin ? undefined : legacy?.isbn);
  return { asin, isbn: validIsbn(isbn) ? isbn : undefined };
}

/** Check for explicit evidence of a format before looking up another edition. */
export function hasFormat(details: BookDetails | undefined, format: Format): boolean {
  return (
    !!details &&
    ((format === "audio" && details.audio) ||
      !!details.formats?.includes(format) ||
      !!details.editions?.some((edition) => edition.format === format))
  );
}

/**
 * Collect the catalog's compatible public editions for a single medium.
 * Keep this separate from editionOf, which also identifies the recording
 * a linked library is authorized to check for ownership and member prices.
 *
 * @param details - One public work, never a private library result.
 * @param format - The medium being priced.
 * @returns Distinct valid ISBNs, preserving preference order.
 */
export function workIsbns(details: BookDetails | undefined, format: Format): string[] {
  if (!details || !hasFormat(details, format)) return [];
  const more =
    format === "audio"
      ? details.audioIsbns
      : format === "ebook"
        ? details.ebookIsbns
        : details.printIsbns;
  const ids = [editionOf(details, format).isbn, ...(more ?? [])].filter(validIsbn);
  return [...new Set(ids)].slice(0, format === "print" ? 6 : 3);
}

/** Numeric ISBN-10 values on audio CDs do not identify Audible recordings. */
const DIGITAL_ASIN = /^B[A-Z0-9]{9}$/;

/** Searches make no claim about the price or stock of an edition. */
export function isbnSearch(isbn: string): Destination {
  return {
    label: "Search ThriftBooks",
    url: "https://www.thriftbooks.com/browse/?b.search=" + isbn,
  };
}

/**
 * Provide searches appropriate to the medium when we have no verified quote.
 * Downpour indexes both digital recordings and physical audiobook ISBNs.
 *
 * @param details - Public catalog facts for this work.
 * @param format - The row receiving these links.
 * @param verifiedOnly - For linked readers, require a verified product, never a search shortcut.
 * @returns Store-specific destinations without a price or availability claim.
 */
export function storeLookups(
  details: BookDetails,
  format: Format,
  verifiedOnly = false,
): Destination[] {
  if (!hasFormat(details, format)) return [];
  const { asin } = editionOf(details, format);
  const codes = workIsbns(details, format);
  const isbn = codes[0];
  const links: Destination[] = [];
  if (!verifiedOnly && asin && DIGITAL_ASIN.test(asin))
    links.push(
      format === "audio"
        ? { label: "Audible", url: "https://www.audible.com/pd/" + asin }
        : { label: "Amazon", url: "https://www.amazon.com/dp/" + asin },
    );
  switch (format) {
    case "audio": {
      const apple = details.stores?.appleAudio;
      if (apple && isApplePage(format, apple)) links.push({ label: "Apple Books", url: apple });
      if (!isbn) break;
      if (details.stores?.downpour && isDownpourPage(details.stores.downpour))
        links.unshift({ label: "Downpour", url: details.stores.downpour });
      else if (!verifiedOnly && !details.stores) {
        links.push({ label: "Search Downpour", url: "https://downpour.com/search?q=" + isbn });
        if (asin && /^\d{9}[\dX]$/.test(asin)) links.push(isbnSearch(isbn));
      }
      const url = details.stores?.libro;
      if (url && isLibroPage(url, codes)) links.unshift({ label: "Libro.fm · DRM-free", url });
      break;
    }
    case "ebook": {
      const url = details.stores?.appleEbook;
      if (isbn && url && isApplePage(format, url)) links.unshift({ label: "Apple Books", url });
      break;
    }
    case "print":
      if (!isbn) break;
      if (details.stores?.thriftBooks && isThriftItem(details.stores.thriftBooks))
        links.push({ label: "ThriftBooks · New", url: details.stores.thriftBooks });
      else if (!verifiedOnly && !details.stores) links.push(isbnSearch(isbn));
      break;
  }
  return links;
}

/** The public lookup response supplies the store's own product ID. */
export function applePage(format: Format, id: number): string {
  return (
    "https://books.apple.com/us/" + (format === "audio" ? "audiobook" : "book") + "/id" + String(id)
  );
}

/** Match a positive Apple product ID in the correct US storefront. */
function isApplePage(format: Format, url: string): boolean {
  const id = Number(url.split("/id").at(-1));
  return Number.isSafeInteger(id) && id > 0 && url === applePage(format, id);
}

/**
 * Exclude Google Play before comparing prices, including older libraries
 * that still supply a quote, a stripped link, or only a storefront name.
 *
 * @param url - A library or catalog destination, if provided.
 * @param store - Display name or plugin key, when known.
 * @returns Whether this store must be omitted.
 */
export function excludedStore(url?: string, store?: string): boolean {
  const label = store
    ?.normalize("NFKC")
    .toLowerCase()
    .replace(/[^a-z]/g, "");
  if (label && /^google$|google(?:play|books)|(?:play|books)google/.test(label)) return true;
  return (
    !!url &&
    URL.canParse(url) &&
    /(?:^|\.)google\.(?:(?:com|co)\.)?(?:com|[a-z]{2})$/.test(new URL(url).hostname)
  );
}

/**
 * Check the provider, country, format and exact spelling of a public quote link.
 *
 * @param offer - One independently verified public price.
 * @returns The canonical store name and price or no destination.
 */
export function pricedPage(offer: PublicOffer) {
  const { format, url, price } = offer;
  if (excludedStore(url, offer.store) || !/^(?:US)?\$\d{1,5}\.\d\d$/.test(price)) return undefined;
  if (format === "print")
    return isThriftItem(url) ? { store: "ThriftBooks · New", price, url } : undefined;
  if (isApplePage(format, url)) return { store: "Apple Books", price, url };
  return undefined;
}
