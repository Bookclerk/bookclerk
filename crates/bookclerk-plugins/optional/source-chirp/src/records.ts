/**
 * Chirp titles as the host's records: library rows (`ScanBook`) and catalog
 * hits (`CatalogHit`), plus the price and title-match rules purchase lookups
 * use.
 */

import {
  abridgementFromFlag,
  creditsFromDisplay,
  identifier,
  normalizeLanguage,
  sampleUrl,
  seriesEntries,
  type CatalogHit,
  type GenreLabel,
  type PurchaseHint,
  type ScanBook,
} from "@bookclerk/plugin-sdk/workerd";

import type { Audiobook, CatalogAudiobook, ProductPricing } from "./client.ts";
import { ifNotBlank, nonBlank, trim } from "./parse.ts";

/** Chirp's web origin, for store pages given as paths. */
export const WEB_ORIGIN = "https://www.chirpbooks.com";

/** Milliseconds in a minute. */
const MINUTE_MS = 60_000;

/**
 * Whole minutes in a duration.
 *
 * @param ms - Milliseconds.
 * @returns The minutes, rounded down.
 */
function minutes(ms: number): bigint {
  return BigInt(Math.floor(ms / MINUTE_MS));
}

/**
 * A Chirp date as RFC 3339 UTC: a full timestamp as given (normalized to
 * UTC), or a `YYYY-MM-DD` day at midnight.
 *
 * @param raw - The date as Chirp sends it.
 * @returns The timestamp, or `undefined` when it is neither form.
 */
export function chirpDate(raw: string): string | undefined {
  const day = /^(\d{4})-(\d{2})-(\d{2})$/.exec(raw);
  if (day) {
    const [, y, m, d] = day;
    const at = new Date(Date.UTC(Number(y), Number(m) - 1, Number(d)));
    // A day that does not exist (2023-02-30) rolls over; refuse it.
    if (at.getUTCDate() !== Number(d) || at.getUTCMonth() !== Number(m) - 1) return undefined;
    return rfc3339(at);
  }
  if (!/^\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2}(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$/.test(raw)) {
    return undefined;
  }
  const at = new Date(raw.replace(" ", "T"));
  return Number.isNaN(at.getTime()) ? undefined : rfc3339(at);
}

/**
 * A time as RFC 3339 UTC with a `Z` and fractional seconds only when present.
 *
 * @param at - The time.
 * @returns E.g. `2005-10-03T00:00:00Z`.
 */
function rfc3339(at: Date): string {
  return at.toISOString().replace(".000Z", "Z");
}

/**
 * One library title as the scan row the host stores.
 *
 * @param book - The title.
 * @param accountId - The account that holds it.
 * @param marketplace - The account's marketplace.
 * @returns The row.
 */
export function scanBook(book: Audiobook, accountId: string, marketplace: string): ScanBook {
  const row: ScanBook = {
    accountId,
    productId: book.id,
    title: book.displayTitle ?? book.id,
    marketplace,
    workKind: "book",
    expressionKind: "narration",
    mediaKind: "audio",
    identifiers: [],
    credits: [
      ...creditsFromDisplay(book.displayAuthors, "author"),
      ...creditsFromDisplay(book.displayNarrators, "narrator"),
    ],
    seriesEntries: [],
    abridgement: abridgementFromFlag(book.abridged),
    genres: [],
    explicitness: "unknown",
    // Bought titles: the account keeps them and can always download them.
    entitlement: "purchase",
    access: "available",
  };
  if (book.publisher !== undefined) row.publisher = book.publisher;
  if (book.durationMs !== undefined) row.lengthMinutes = minutes(book.durationMs);
  if (book.subTitle !== undefined) row.subtitle = book.subTitle;
  const published = book.releasedOn === undefined ? undefined : chirpDate(book.releasedOn);
  if (published !== undefined) row.publishedAt = published;
  const cover = nonBlank(book.coverUrl);
  if (cover !== undefined) row.coverUrl = cover;
  return row;
}

/**
 * A store link as an absolute URL.
 *
 * @param url - A URL or a path on Chirp's site.
 * @returns The URL.
 */
export function absolute(url: string): string {
  return url.startsWith("http") ? url : `${WEB_ORIGIN}${url}`;
}

/**
 * One catalog title as a catalog hit.
 *
 * @param book - The title.
 * @param origin - Where the hit came from, for the operator ("search").
 * @returns The hit.
 */
export function catalogHit(book: CatalogAudiobook, origin: string): CatalogHit {
  const series = book.seriesAudiobook;
  const position =
    series?.displayNumber ?? (series?.number === undefined ? undefined : String(series.number));
  const isbn = book.coverUrl === undefined ? undefined : isbnFromCoverUrl(book.coverUrl);
  const isbnId = isbn === undefined ? undefined : identifier("isbn", isbn);
  const hit: CatalogHit = {
    productId: book.id,
    title:
      book.displayTitle === undefined || book.displayTitle === "" ? book.id : book.displayTitle,
    origin,
    genres: chirpGenres(book),
    abridgement: abridgementFromFlag(book.abridged),
    workKind: "book",
    expressionKind: "narration",
    mediaKind: "audio",
    identifiers: isbnId === undefined ? [] : [isbnId],
    credits: [
      ...creditsFromDisplay(book.displayAuthors, "author"),
      ...creditsFromDisplay(book.displayNarrators, "narrator"),
    ],
    seriesEntries: seriesEntries(series?.series.name, position, series?.series.slug),
    explicitness: "unknown",
  };
  if (book.url !== undefined) hit.url = absolute(book.url);
  const cover = nonBlank(book.coverUrl);
  if (cover !== undefined) hit.coverUrl = cover;
  const subtitle = ifNotBlank(book.subTitle);
  if (subtitle !== undefined) hit.subtitle = subtitle;
  const description = ifNotBlank(book.description);
  if (description !== undefined) hit.description = description;
  const publisher = ifNotBlank(book.publisher);
  if (publisher !== undefined) hit.publisher = publisher;
  if (book.durationMs !== undefined && book.durationMs >= MINUTE_MS) {
    hit.lengthMinutes = minutes(book.durationMs);
  }
  const published = ifNotBlank(book.releasedOn);
  if (published !== undefined) hit.publishedAt = published;
  const language = nonBlank(book.language);
  if (language !== undefined) hit.language = language;
  const sample = book.sampleUrl === undefined ? undefined : sampleUrl(book.sampleUrl);
  if (sample !== undefined) hit.sampleUrl = sample;
  return hit;
}

/**
 * Chirp's genre chips as one-piece genre labels (Chirp's tags are flat).
 *
 * @param book - The title.
 * @returns A label per non-blank chip.
 */
function chirpGenres(book: CatalogAudiobook): GenreLabel[] {
  return book.promotedTags
    .map((tag) => (tag === undefined ? undefined : nonBlank(tag)))
    .filter((name): name is string => name !== undefined)
    .map((name) => ({ path: [{ name }] }));
}

/**
 * The ISBN a cover image is named after (`…/9780306406157.jpg`), when its
 * file name is a valid ISBN-13.
 *
 * @param url - The cover URL.
 * @returns The ISBN-13, or `undefined`.
 */
export function isbnFromCoverUrl(url: string): string | undefined {
  const path = url.split(/[?#]/)[0] ?? "";
  const file = path.slice(path.lastIndexOf("/") + 1);
  const dot = file.lastIndexOf(".");
  const stem = dot >= 0 ? file.slice(0, dot) : file;
  if (!/^97[89][0-9]{10}$/.test(stem)) return undefined;
  let weighted = 0;
  for (let i = 0; i < 12; i++) weighted += Number(stem[i]) * (i % 2 === 0 ? 1 : 3);
  return (10 - (weighted % 10)) % 10 === Number(stem[12]) ? stem : undefined;
}

/**
 * Whether a hit's language fits the person's preferred language.
 *
 * @param hitLanguage - The hit's language, if known.
 * @param preferred - The preferred language code, if one was asked for.
 * @returns True without a preference, for an unknown language, or a match.
 */
export function languageMatches(
  hitLanguage: string | undefined,
  preferred: string | undefined,
): boolean {
  if (preferred === undefined) return true;
  const code = hitLanguage === undefined ? undefined : normalizeLanguage(hitLanguage);
  return code === undefined || code === preferred;
}

/**
 * The first author of a display list.
 *
 * @param authors - The list, if any.
 * @returns The first non-blank name before `,`, `;` or `&`.
 */
export function primaryAuthor(authors: string | undefined): string | undefined {
  if (authors === undefined) return undefined;
  return authors
    .split(/[,;&]/)
    .map(trim)
    .find((name) => name !== "");
}

/**
 * Whether a search hit's title is the title a person asked to price: equal
 * once punctuation and ASCII case are set aside, or one containing the other
 * as whole words when the shorter has at least 8 characters and 55% of the
 * longer's length.
 *
 * @param query - The title asked for.
 * @param hitTitle - The hit's title.
 * @returns True when they name the same title.
 */
export function purchaseTitleMatches(query: string, hitTitle: string): boolean {
  const norm = (s: string): string =>
    Array.from(s, (c) => (/^[A-Za-z0-9]$/.test(c) ? c.toLowerCase() : " "))
      .join("")
      .split(" ")
      .filter(Boolean)
      .join(" ");
  const q = norm(query);
  const h = norm(hitTitle);
  if (q === "" || h === "") return false;
  if (q === h) return true;
  const [shorter, longer] = q.length <= h.length ? [q, h] : [h, q];
  if (shorter.length < 8) return false;
  return (
    shorter.length / longer.length >= 0.55 &&
    (longer.startsWith(`${shorter} `) ||
      longer.endsWith(` ${shorter}`) ||
      longer.includes(` ${shorter} `))
  );
}

/**
 * The purchase hint a catalog record stands for.
 *
 * @param record - The record.
 * @returns A hint naming its product, title and store page.
 */
export function listingHint(record: CatalogHit): PurchaseHint {
  const hint: PurchaseHint = {
    productId: record.productId,
    url: record.url ?? `${WEB_ORIGIN}/audiobooks/${record.productId}`,
  };
  if (record.title !== "") hint.title = record.title;
  return hint;
}

/** Largest price believed, in cents. */
const MAX_PRICE_CENTS = 10_000_000;

/** Most days ahead a deal's end is believed. */
const MAX_DEAL_DAYS = 3660;

/**
 * The time a deal ends. Chirp gives whole days left, so it is the end of
 * that day (UTC).
 *
 * @param days - Whole days left.
 * @param now - The time now, in milliseconds.
 * @returns An RFC 3339 time, or `undefined` for a count that makes no sense.
 */
function dealEnd(days: number, now: number): string | undefined {
  if (days < 0 || days > MAX_DEAL_DAYS) return undefined;
  const last = new Date(now + days * 86_400_000).toISOString().slice(0, 10);
  return `${last}T23:59:59Z`;
}

/**
 * A dollar label for whole cents (`$4.99`).
 *
 * @param cents - The price.
 * @returns The label.
 */
function usdLabel(cents: number): string {
  return `$${Math.floor(cents / 100)}.${String(cents % 100).padStart(2, "0")}`;
}

/**
 * Sets a hint's price from Chirp's pricing: free listings as `FREE`, else
 * the price the label states, else `salePriceCents`. Chirp's
 * `discountedPriceCents` is what it charges outside deals, so it is the
 * regular price while a deal is below it, and the price itself only when
 * Chirp sent no other. An amount below zero or above $100,000 counts as not
 * sent, and a pricing with no price leaves the hint as it is.
 *
 * @param hint - The hint, changed in place.
 * @param pricing - The title's pricing.
 * @param now - The time now in milliseconds, which a deal's end counts from.
 */
export function applyPricing(hint: PurchaseHint, pricing: ProductPricing, now = Date.now()): void {
  const label = trim(pricing.discountPrice);
  const plausible = (cents: number | undefined): number | undefined =>
    cents !== undefined && cents >= 0 && cents <= MAX_PRICE_CENTS ? cents : undefined;
  const usual = plausible(pricing.discountedPriceCents);
  const stated = plausible(moneyLabelCents(label));
  const cents = pricing.isFreeListing ? 0 : (stated ?? plausible(pricing.salePriceCents) ?? usual);
  if (cents === undefined) return;
  hint.priceCents = BigInt(cents);
  hint.currency = "USD";
  hint.priceLabel = cents === 0 ? "FREE" : stated === undefined ? usdLabel(cents) : label;
  if (usual !== undefined && usual > cents) {
    hint.regularPriceCents = BigInt(usual);
    hint.regularPriceLabel = usdLabel(usual);
    const days = pricing.timeLeftInDays;
    const ends = days === undefined ? undefined : dealEnd(days, now);
    if (ends !== undefined) hint.saleEndsAt = ends;
  }
  if (pricing.purchaseUrl !== undefined) hint.url = absolute(pricing.purchaseUrl);
}

/**
 * The cents a price label states ("$4.99", "1,299.00", "free").
 *
 * @param raw - The label.
 * @returns Whole cents, or `undefined` when it states no amount.
 */
export function moneyLabelCents(raw: string): number | undefined {
  const s = trim(raw);
  if (s === "") return undefined;
  const lower = s.replace(/[A-Z]/g, (c) => c.toLowerCase());
  if (lower === "free" || lower === "free!") return 0;
  let num = "";
  let seenDot = false;
  for (const c of s) {
    if (c >= "0" && c <= "9") num += c;
    else if (c === "." && !seenDot) {
      num += ".";
      seenDot = true;
    } else if (c === ",") continue;
    else if (num !== "") break;
  }
  if (num === "" || num === ".") return undefined;
  const amount = Number(num);
  if (!Number.isFinite(amount)) return undefined;
  const cents = Math.round(amount * 100);
  return Number.isSafeInteger(cents) ? cents : undefined;
}
