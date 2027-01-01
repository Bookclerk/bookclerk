// Private detail links. Selecting a format changes the offer set. A known
// holding wins over store metadata, including stale quotes from older peers.

import type { BookDetails } from "./catalog.ts";
import {
  isLibraryUrl,
  isOfferUrl,
  type Format,
  type Offer,
  type Price,
  type Suits,
} from "./frames.ts";
import { oneLine, plain, type ActionRow, type LinkComponent } from "./render-parts.ts";

/** Status and actions for just the person who opened a book. */
export interface Access {
  /** Escaped private status, before the long synopsis. */
  readonly lines: readonly string[];
  /** Up to four pairs of link buttons, leaving a row for format controls. */
  readonly rows: readonly ActionRow[];
}

/**
 * A small link button with an already validated destination.
 *
 * @param url - A canonical URL.
 * @param label - Unformatted text for the control.
 * @returns A button without a callback ID.
 */
function linkButton(url: string, label: string): LinkComponent {
  return { type: 2, style: 5, label: oneLine(label, 80), url };
}

/**
 * Provides the library link only to the reader whose holding was confirmed.
 *
 * @param library - Current linked library name.
 * @param url - A checked destination for the library's own work.
 * @returns An authenticated destination or instructions for local access.
 */
export function libraryAccess(library: string, url: string | undefined): Access {
  const name = `**${plain(library, 80)}**`;
  if (!isLibraryUrl(url))
    return {
      lines: [`In your library · ${name}\nOpen Bookclerk and search for this title.`],
      rows: [],
    };
  return {
    lines: [
      `In your library · ${name}\nSign in at ${plain(new URL(url).host, 80)} to open the book.`,
    ],
    rows: [{ type: 1, components: [linkButton(url, "Open in my library")] }],
  };
}

/**
 * Formats an integer amount in the currency's actual minor units.
 *
 * @param price - A validated store quote.
 * @returns A short label for a link or a line of text.
 */
function money(price: Price): string {
  if (price.amount === 0) return "Free";
  const display = new Intl.NumberFormat("en-US", { style: "currency", currency: price.currency });
  const digits = display.resolvedOptions().maximumFractionDigits ?? 2;
  return display.format(price.amount / 10 ** digits);
}

/**
 * Places a verified member quote before a public price for the same store.
 *
 * @param price - One quoted amount.
 * @param offer - Additional details supplied by newer library plugins.
 * @returns Display lines and, where available, a link labeled with the actual host.
 */
function quote(price: Price, offer?: Offer): { line: string; button?: LinkComponent } {
  const url = isOfferUrl(price.url) ? price.url : undefined;
  const store = offer?.store ?? (url ? new URL(url).hostname : "Your library");
  const cost = money(price);
  const member = offer?.audience === "member";
  const label = offer ? (member ? "Member" : "Public") : "Lowest price";
  const credits =
    member && offer.credits !== undefined
      ? ` or ${String(offer.credits)} ${offer.credits === 1 ? "credit" : "credits"}`
      : "";
  const time = offer?.observedAt ? Date.parse(offer.observedAt) : NaN;
  const when = Number.isFinite(time) ? ` · <t:${String(Math.floor(time / 1000))}:R>` : "";
  const currency = price.amount === 0 ? "" : " " + price.currency;
  const line = `**${plain(store, 32)}** · ${label} ${plain(cost, 35)}${currency}${credits}${when}`;
  if (!url) return { line };
  const host = new URL(url).host.replace(/^www\./, "");
  return { line, button: linkButton(url, `${oneLine(host, 40)} · ${cost}`) };
}

/**
 * Only an edition can tie two identifiers to the same recording. On older
 * cards the first audio ASIN and first audio ISBN can come from different
 * editions. Use one identifier for both pricing and buttons in that case.
 *
 * @param details - One checked catalog record, if available.
 * @param format - Format requested on that record.
 * @returns Identifiers for at most one edition.
 */
export function editionOf(details: BookDetails | undefined, format: Format | undefined) {
  const edition = details?.editions?.find((e) => e.format === format);
  const legacy = !edition && format === "audio" ? details : undefined;
  const asin = edition?.asin ?? legacy?.asin;
  const isbn = edition?.isbn ?? (asin ? undefined : legacy?.isbn);
  return { asin, isbn: validIsbn(isbn) ? isbn : undefined };
}

/** Check a public ISBN before creating any search button. */
export function validIsbn(isbn: string | undefined): isbn is string {
  return (
    !!isbn &&
    /^97[89][0-9]{10}$/.test(isbn) &&
    [...isbn].reduce((sum, n, i) => sum + Number(n) * (i % 2 === 0 ? 1 : 3), 0) % 10 === 0
  );
}

/** A search link carries no price or stock assertion. */
function isbnSearch(isbn: string) {
  return linkButton(`https://www.thriftbooks.com/browse/?b.search=${isbn}`, "Search ThriftBooks");
}

/**
 * Gives unpriced lookup links only for a confirmed format and its own IDs.
 * No title or user-supplied search string goes to a storefront.
 *
 * @param details - Confirmed public editions.
 * @param format - Format currently shown.
 * @returns Identifier-specific store links without a price or availability claim.
 */
function storeLookups(details: BookDetails, format: Format): LinkComponent[] {
  const identifiers = editionOf(details, format);
  const buttons: LinkComponent[] = [];
  // Physical audiobooks can carry their numeric ISBN-10 as the Amazon
  // identifier. It cannot identify a digital recording on Audible.
  const disc = format === "audio" && !!identifiers.asin && /^\d{9}[\dX]$/.test(identifiers.asin);
  if (!disc && identifiers.asin && /^[A-Z0-9]{10}$/.test(identifiers.asin)) {
    buttons.push(
      format === "audio"
        ? linkButton(`https://www.audible.com/pd/${identifiers.asin}`, "View on Audible")
        : linkButton(`https://www.amazon.com/dp/${identifiers.asin}`, "View on Amazon"),
    );
  }
  const { isbn } = identifiers;
  if (!isbn) return buttons;
  // A valid ISBN can be out of print. Offer a search without claiming a listing.
  if (format !== "ebook") buttons.push(isbnSearch(isbn));
  else
    buttons.push(
      linkButton(`https://play.google.com/store/search?q=${isbn}&c=books`, "Search Google Play"),
    );
  return buttons;
}

/**
 * Collects links for one edition, preserving the first quote at each URL.
 *
 * @param details - Catalog metadata for this work only.
 * @param format - Format of this lookup.
 * @param personal - Current reader's fresh library result, if linked.
 * @returns Private status lines plus matching store or library controls.
 */
export function storeAccess(
  details: BookDetails | undefined,
  format: Format | undefined,
  personal: { readonly library: string; readonly suits?: Suits } | undefined,
): Access {
  const suits = personal?.suits;
  if (personal && !suits)
    return {
      lines: ["Your library couldn’t confirm availability or personal prices. Try again later."],
      rows: [],
    };
  const lines: string[] = [];
  const links: LinkComponent[] = [];
  // Older library plugins can only quote an audiobook or supply its sample.
  const allowLegacyAudio = format === "audio" || format === undefined;
  if (suits?.percent !== undefined)
    lines.push(`**${String(suits.percent)}%** match with your taste`);
  if (personal && suits?.held) {
    const access = libraryAccess(personal.library, suits.libraryUrl);
    return { ...access, lines: [...access.lines, ...lines] };
  }
  if (suits?.offers?.length) {
    const sorted = suits.offers
      .slice(0, 6)
      .sort((a, b) => Number(b.audience === "member") - Number(a.audience === "member"));
    for (const offer of sorted) {
      const { line, button } = quote(offer, offer);
      lines.push(line);
      if (button) links.push(button);
    }
  } else if (allowLegacyAudio && suits?.price) {
    const { line, button } = quote(suits.price);
    lines.push(line);
    if (button) links.push(button);
  }
  if (details && format) {
    for (const offer of details.offers ?? []) {
      if (offer.format !== format) continue;
      // The only public query is a single opaque Google Books identifier.
      // Catalog offers cannot add arbitrary target hosts or tracking fields.
      const apple = /^https:\/\/books\.apple\.com\/us\/(book|audiobook)\/id[0-9]+$/.exec(offer.url);
      const google =
        /^https:\/\/play\.google\.com\/store\/books\/details\?id=[a-zA-Z0-9_-]{1,64}$/.test(
          offer.url,
        );
      if (
        format === "audio"
          ? apple?.[1] !== "audiobook"
          : format !== "ebook" || (apple?.[1] !== "book" && !google)
      )
        continue;
      links.push(
        linkButton(offer.url, `${oneLine(offer.store, 34)} · ${oneLine(offer.price, 35)}`),
      );
    }
    if (!links.length) links.push(...storeLookups(details, format));
  }
  if (!format && !links.length && validIsbn(details?.unspecified?.isbn))
    links.push(isbnSearch(details.unspecified.isbn));
  if (allowLegacyAudio && isOfferUrl(suits?.sample)) {
    const host = new URL(suits.sample).host;
    links.unshift(linkButton(suits.sample, `Hear a sample · ${host}`));
  }
  const distinct = links
    .filter((button, index) => links.findIndex((other) => other.url === button.url) === index)
    .slice(0, 8);
  const rows: ActionRow[] = [];
  for (let i = 0; i < distinct.length; i += 2)
    rows.push({ type: 1, components: distinct.slice(i, i + 2) });
  return { lines, rows };
}
