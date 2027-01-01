// Work details are private. A known holding wins over store metadata,
// including stale quotes from older peers.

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
import { editionOf, isbnSearch, pricedPage, storeLookups, validIsbn } from "./storefronts.ts";

export { editionOf, validIsbn };

/** Short, visible format labels survive wrapping on a narrow phone. */
const LABELS = { audio: "Audio", ebook: "Ebook", print: "Print" } as const;

/** Status and actions for just the person who opened a book. */
export interface Access {
  /** Escaped private status, before the long synopsis. */
  readonly lines: readonly string[];
  /** At most four rows, reserving the last row for navigating to another book. */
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
  const line = `Audio · **${plain(store, 32)}** · ${label} ${plain(cost, 35)}${currency}${credits}${when}`;
  if (!url) return { line };
  const host = new URL(url).host.replace(/^www\./, "");
  return { line, button: linkButton(url, `Audio · ${oneLine(host, 40)} · ${cost}`) };
}

/**
 * Group a format's offers before considering unpriced searches. Verified
 * links always take precedence over searches for the same format.
 *
 * @param details - Only public metadata for the current work.
 * @param format - Which medium to show on each button.
 * @param links - Any links supplied by the reader's library for this format.
 * @returns Store pages and searches for this medium in display order.
 */
function destinations(
  details: BookDetails | undefined,
  format: Format,
  links: LinkComponent[],
): LinkComponent[] {
  if (!details) return links;
  const pages = new Map<string, LinkComponent>();
  if (editionOf(details, format).isbn) {
    for (const offer of details.offers ?? []) {
      if (offer.format !== format) continue;
      const page = pricedPage(offer);
      if (page && !pages.has(page.store))
        pages.set(
          page.store,
          linkButton(page.url, LABELS[format] + " · " + page.store + " · " + page.price),
        );
    }
  }
  if (pages.size || links.length) return [...links, ...pages.values()];
  return storeLookups(details, format).map((page) =>
    linkButton(page.url, LABELS[format] + " · " + page.label),
  );
}

/**
 * Collect the work's links by format. A linked library's prices and
 * samples are for the matched recording. Local lookups supply no catalog
 * metadata and cannot trigger a public storefront search.
 *
 * @param details - Catalog metadata for this work, absent for local results.
 * @param personal - Current reader's fresh library result, if linked.
 * @returns Private status lines and grouped links, or the holding alone.
 */
export function storeAccess(
  details: BookDetails | undefined,
  personal?: { readonly library: string; readonly suits?: Suits },
): Access {
  const suits = personal?.suits;
  if (personal && !suits)
    return {
      lines: ["Your library couldn’t confirm availability or personal prices. Try again later."],
      rows: [],
    };
  const lines: string[] = [];
  if (suits?.percent !== undefined)
    lines.push(`**${String(suits.percent)}%** match with your taste`);
  if (personal && suits?.held) {
    const access = libraryAccess(personal.library, suits.libraryUrl);
    return { ...access, lines: [...access.lines, ...lines] };
  }

  const { asin, isbn } = editionOf(details, "audio");
  const recording = !details || asin || isbn ? suits : undefined;
  const quotes: LinkComponent[] = [];
  if (recording?.offers?.length) {
    const sorted = recording.offers
      .slice(0, 6)
      .sort((a, b) => Number(b.audience === "member") - Number(a.audience === "member"));
    for (const offer of sorted) {
      const { line, button } = quote(offer, offer);
      lines.push(line);
      if (button) quotes.push(button);
    }
  } else if (recording?.price) {
    const { line, button } = quote(recording.price);
    lines.push(line);
    if (button) quotes.push(button);
  }

  const audio = destinations(details, "audio", quotes);
  if (isOfferUrl(recording?.sample) && !audio.some(({ url }) => url === recording.sample)) {
    const host = new URL(recording.sample).host;
    audio.unshift(linkButton(recording.sample, `Hear a sample · ${host}`));
  }
  const groups = [audio, destinations(details, "ebook", []), destinations(details, "print", [])];
  const rows: ActionRow[] = [];
  const seen = new Set<string>();
  for (const links of groups) {
    const distinct = links.filter(({ url }) => {
      if (seen.has(url)) return false;
      seen.add(url);
      return true;
    });
    // At most eight audio links (sample, six quotes and Apple) and
    // two each for the other formats. Keep the extra row for audio.
    const size = distinct.length > 3 ? Math.ceil(distinct.length / 2) : 3;
    for (let i = 0; i < distinct.length; i += size)
      rows.push({ type: 1, components: distinct.slice(i, i + size) });
  }
  if (
    !rows.length &&
    !details?.audio &&
    !details?.formats?.length &&
    !details?.editions?.length &&
    validIsbn(details?.unspecified?.isbn)
  ) {
    const page = isbnSearch(details.unspecified.isbn);
    rows.push({ type: 1, components: [linkButton(page.url, page.label)] });
  }
  return { lines, rows };
}
