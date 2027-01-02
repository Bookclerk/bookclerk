// Reader pricing and library actions are private. A known holding wins over store metadata,
// including stale quotes from older peers.

import { RADAR } from "./discovery-layout.ts";
import type { BookDetails } from "./catalog.ts";
import { isLibroPage } from "./libro.ts";
import {
  isDiscoverUrl,
  isLibraryUrl,
  isOfferUrl,
  type Format,
  type Offer,
  type Price,
  type Suits,
} from "./frames.ts";
import {
  message,
  oneLine,
  plain,
  type ActionRow,
  type ButtonComponent,
  type LinkComponent,
  type Message,
} from "./render-parts.ts";
import {
  editionOf,
  excludedStore,
  hasFormat,
  isbnSearch,
  pricedPage,
  storeLookups,
  validIsbn,
  workIsbns,
} from "./storefronts.ts";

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
  if (!isLibraryUrl(url) || excludedStore(url))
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
 * @param compact - Omit the amount on the button when the line directly above it gives the quote.
 * @returns Display lines and, where available, a link labeled with the actual host.
 */
function quote(
  price: Price,
  offer?: Offer,
  compact = false,
): { line: string; button?: LinkComponent } {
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
  return {
    line,
    button: linkButton(url, compact ? oneLine(host, 60) : `Audio · ${oneLine(host, 40)} · ${cost}`),
  };
}

/** A purchase button comparable only within one format and currency. */
interface Choice {
  /** Cash amount in the currency's minor units. */
  readonly amount: number;
  /** ISO 4217 code, never converted across markets. */
  readonly currency: string;
  /** Omitted when the store has no safe direct destination. */
  readonly button: LinkComponent | undefined;
}

/**
 * Combine verified library and public prices for one format. The linked
 * reader gets all lowest-price ties in each currency. A cheaper offer
 * without a safe URL remains in the text and never promotes a higher one.
 *
 * @param details - Public work metadata, absent on local selections.
 * @param format - Medium for this group of prices.
 * @param personal - Library quotes, or undefined for a public-only lookup.
 * @param compact - A price-only follow-up must omit unpriced links.
 * @returns Store buttons, with search fallbacks only for public prices.
 */
function destinations(
  details: BookDetails | undefined,
  format: Format,
  personal?: readonly Choice[],
  compact = false,
): LinkComponent[] {
  const choices = [...(personal ?? [])];
  const byIsbn = workIsbns(details, format).length > 0;
  for (const offer of details?.offers ?? []) {
    if (offer.format !== format) continue;
    if (
      !byIsbn &&
      !(
        format === "audio" &&
        hasFormat(details, format) &&
        details?.stores?.appleAudio === offer.url
      )
    )
      continue;
    const page = pricedPage(offer);
    if (!page) continue;
    // pricedPage accepts only US dollar amounts with exactly two decimals.
    choices.push({
      amount: Number(page.price.replace(/\D/g, "")),
      currency: "USD",
      button: linkButton(page.url, LABELS[format] + " · " + page.store + " · " + page.price),
    });
  }
  if (!compact && !choices.length && details)
    return storeLookups(details, format, !!personal).map((page) =>
      linkButton(page.url, LABELS[format] + " · " + page.label),
    );
  const best = choices.flatMap(({ button, amount, currency }) => {
    if (!button || choices.some((other) => other.currency === currency && other.amount < amount))
      return [];
    return [button];
  });
  // Keep every lowest price. Prefer verified Libro.fm product links among
  // those already selected without trusting a library-supplied display name.
  return best.sort((a, b) => Number(isLibroPage(b.url)) - Number(isLibroPage(a.url)));
}

/**
 * Collect the work's links by format. A linked library's prices and
 * samples are for the matched recording. Local lookups supply no catalog
 * metadata and cannot trigger a public storefront search.
 *
 * @param details - Catalog metadata for this work, absent for local results.
 * @param personal - Current reader's fresh library result, if linked.
 * @param compact - Restrict a pricing follow-up to purchase and access actions.
 * @returns Private status lines and grouped links, or the holding alone.
 */
export function storeAccess(
  details: BookDetails | undefined,
  personal?: { readonly library: string; readonly suits?: Suits },
  compact = false,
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
  const quotes: Choice[] = [];
  const sorted = recording?.offers
    ?.slice(0, 6)
    .filter((offer) => !excludedStore(offer.url, offer.store))
    .sort((a, b) => Number(b.audience === "member") - Number(a.audience === "member"));
  if (sorted?.length) {
    for (const offer of sorted) {
      const { line, button } = quote(offer, offer, compact);
      // A price check needs only the best cash quotes in each currency.
      // Preserve verified credit alternatives even when their cash price is higher.
      if (
        !compact ||
        offer.credits ||
        !sorted.some(
          (other) =>
            other.currency === offer.currency &&
            (other.amount < offer.amount ||
              (other.amount === offer.amount &&
                other.store === offer.store &&
                other.audience === "member" &&
                offer.audience === "public")),
        )
      )
        lines.push(line);
      quotes.push({ ...offer, button });
    }
  } else if (
    recording?.price &&
    !excludedStore(recording.price.url) &&
    // An anonymous legacy amount cannot safely replace an excluded store's quote.
    (!recording.offers?.length || isOfferUrl(recording.price.url))
  ) {
    const { line, button } = quote(recording.price, undefined, compact);
    lines.push(line);
    quotes.push({ ...recording.price, button });
  }

  const pricedOnly = !!suits || compact;
  const audio = destinations(details, "audio", pricedOnly ? quotes : undefined, compact);
  const ebooks = destinations(details, "ebook", pricedOnly ? [] : undefined, compact);
  const print = destinations(details, "print", pricedOnly ? [] : undefined, compact);
  const actions: (ButtonComponent | LinkComponent)[] = [];
  if (suits?.wishlistId && !suits.held) {
    actions.push({
      type: 2,
      style: 1,
      label: "Add to wishlist",
      custom_id: "wish:" + suits.wishlistId,
    });
  }
  if (isDiscoverUrl(recording?.discoverUrl) && !excludedStore(recording.discoverUrl)) {
    actions.push(linkButton(recording.discoverUrl, "Open in Discover"));
  }
  if (
    !compact &&
    isOfferUrl(recording?.sample) &&
    !excludedStore(recording.sample) &&
    !audio.some(({ url }) => url === recording.sample)
  ) {
    const host = new URL(recording.sample).host;
    actions.push(linkButton(recording.sample, `Hear a sample · ${host}`));
  }
  if (pricedOnly && !quotes.length && !audio.length && !ebooks.length && !print.length)
    lines.push("No verified store prices are available right now.");
  const groups =
    compact && audio.length === 1 && actions.length < 2
      ? [[...actions, ...audio], ebooks, print]
      : actions.length && audio.length > 3 && ebooks.length && print.length
        ? [actions, audio, [...ebooks, ...print]]
        : [actions, audio, ebooks, print];
  const rows: ActionRow[] = [];
  const seen = new Set<string>();
  for (const links of groups) {
    const distinct = links.filter((link) => {
      if (!("url" in link)) return true;
      const { url } = link;
      if (seen.has(url)) return false;
      seen.add(url);
      return true;
    });
    // Up to seven audio links take two rows. A pair of tied ebooks and
    // a new print item fit in one, leaving room for actions and a menu.
    const size = distinct.length > 3 ? Math.ceil(distinct.length / 2) : 3;
    for (let i = 0; i < distinct.length; i += size)
      rows.push({ type: 1, components: distinct.slice(i, i + size) });
  }
  if (
    !pricedOnly &&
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

/**
 * A private receipt for a work already visible on the original card.
 *
 * @param title - Book name to disambiguate successive price checks.
 * @param details - Verified catalog facts when the item is public.
 * @param personal - Access rights freshly resolved for the person pressing the button.
 * @returns Price or ownership, without another synopsis, cover or menu.
 */
export function pricingMessage(
  title: string,
  details: BookDetails | undefined,
  personal?: Parameters<typeof storeAccess>[1],
): Message {
  const access = storeAccess(details, personal, true);
  const content = ["**" + plain(title, 96) + "**", ...access.lines].join("\n");
  const radar = personal?.suits?.percent !== undefined ? personal.suits.radar : undefined;
  return {
    ...message(content),
    components: access.rows,
    ...(radar?.length ? { [RADAR]: radar } : {}),
  };
}
