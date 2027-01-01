// Store destinations use the catalog's public edition identifiers only.
// No reader, library, search text or attribution data belongs in these URLs.
import type { BookDetails } from "./catalog.ts";
import { isDownpourPage } from "./downpour.ts";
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
 * @returns Store-specific destinations without a price or availability claim.
 */
export function storeLookups(details: BookDetails, format: Format): Destination[] {
  const { asin, isbn } = editionOf(details, format);
  const links: Destination[] = [];
  if (asin && DIGITAL_ASIN.test(asin))
    links.push(
      format === "audio"
        ? { label: "Audible", url: "https://www.audible.com/pd/" + asin }
        : { label: "Amazon", url: "https://www.amazon.com/dp/" + asin },
    );
  if (!isbn) return links;
  switch (format) {
    case "audio":
      if (details.stores?.downpour && isDownpourPage(details.stores.downpour))
        links.push({ label: "Downpour", url: details.stores.downpour });
      else if (!details.stores) {
        links.push({ label: "Search Downpour", url: "https://downpour.com/search?q=" + isbn });
        if (asin && /^\d{9}[\dX]$/.test(asin)) links.push(isbnSearch(isbn));
      }
      break;
    case "ebook":
      links.push({
        label: "Search Google Play",
        url: "https://play.google.com/store/search?q=" + isbn + "&c=books",
      });
      break;
    case "print":
      if (details.stores?.thriftBooks && isThriftItem(details.stores.thriftBooks))
        links.push({ label: "ThriftBooks · New", url: details.stores.thriftBooks });
      else if (!details.stores) links.push(isbnSearch(isbn));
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

/** The sole parameter names a Google volume, never a tracking code. */
export function googlePage(id: string): string {
  return "https://play.google.com/store/books/details?id=" + id;
}

/**
 * Check the provider, country, format and exact spelling of a public quote link.
 *
 * @param offer - One independently verified public price.
 * @returns The canonical store name and price or no destination.
 */
export function pricedPage(offer: PublicOffer) {
  const { format, url, price } = offer;
  if (!/^(?:US)?\$\d{1,5}\.\d\d$/.test(price)) return undefined;
  if (format === "print")
    return isThriftItem(url) ? { store: "ThriftBooks · New", price, url } : undefined;
  const apple = Number(url.split("/id").at(-1));
  if (Number.isSafeInteger(apple) && apple > 0 && url === applePage(format, apple))
    return { store: "Apple Books", price, url };
  const google = url.split("?id=").at(-1);
  if (
    format === "ebook" &&
    google &&
    /^[A-Za-z0-9_-]{1,64}$/.test(google) &&
    url === googlePage(google)
  )
    return { store: "Google Play", price, url };
  return undefined;
}
