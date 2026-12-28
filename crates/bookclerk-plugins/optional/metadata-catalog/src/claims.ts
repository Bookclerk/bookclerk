/**
 * The hourly run that contributes what stores say about their editions.
 *
 * It walks the library's store listings once a day (`walk.ts`) and states
 * each one's facts to the catalog, which publishes a fact once two libraries
 * have stated it (docs/adr/global-catalog.md#edition-claims). The library
 * lists only identifiers the store itself gives, never one a lookup found
 * by a likeness of titles. Nothing is sent about who has the edition. Like
 * `protocol.ts`, this module names no SDK type.
 */

import { MAX_CLAIMS, type Claim, type ClaimAnswer, type ClaimData } from "./intake.ts";
import { normalizeAsin, normalizeIsbn, normalizeSource } from "./protocol.ts";
import {
  goOn,
  hashOf,
  Run,
  SETTLED_SECONDS,
  settledKey,
  SKIPPED_SECONDS,
  type RunEnd,
  type RunOptions,
} from "./walk.ts";

/** A store's listing of an edition as the library lists it. */
export interface StoredListing {
  /** The edition's identifiers the store gives. */
  readonly identifiers: readonly { readonly scheme: string; readonly value: string }[];
  /** The public name of the package that read the store; absent for one no other library can have. */
  readonly sourcePackage?: string;
  /** Its carrier. */
  readonly mediaKind: string;
  /** Title. */
  readonly title: string;
  /** Subtitle. */
  readonly subtitle?: string;
  /** Authors' names. */
  readonly authors: readonly string[];
  /** Narrators' names. */
  readonly narrators: readonly string[];
  /** Series it is listed in. */
  readonly series: readonly { readonly name: string; readonly position?: string }[];
  /** Publisher or imprint. */
  readonly publisher?: string;
  /** Publication date as the store writes it. */
  readonly publishedAt?: string;
  /** Runtime in whole minutes. */
  readonly lengthMinutes?: number;
  /** Language as the store writes it. */
  readonly language?: string;
  /** Whether the store calls it abridged. */
  readonly abridgement: string;
}

/** The part of `env.LIBRARY.listings` the run uses. */
export interface ListingSource {
  /**
   * Lists what each store says about each edition.
   *
   * @param query - Where to continue.
   * @returns One page.
   */
  list(query: {
    cursor?: string;
  }): Promise<{ readonly listings: readonly StoredListing[]; readonly cursor?: string }>;
}

/**
 * Turns a store's name of a language into its code.
 *
 * @param raw - Such as `English` or `en-US`.
 * @returns Such as `en`, or `undefined` when it is not known.
 */
export type LanguageReader = (raw: string) => string | undefined;

/** What a run that contributes store facts works with. */
export interface ClaimRunOptions extends RunOptions {
  /** The library's store listings. */
  readonly listings: ListingSource;
  /** Reads the languages stores write. */
  readonly language: LanguageReader;
}

/** What one run did. */
export interface ClaimResult {
  /** How it ended. */
  readonly end: RunEnd;
  /** Editions stated. */
  readonly stated: number;
  /** Editions the catalog did not understand; absent when there were none. */
  readonly skipped?: number;
}

/** What the service takes (`tools/catalog/edition-claim.ts`). */
export const CLAIM_LIMITS = {
  ids: 8,
  title: 500,
  name: 200,
  authors: 16,
  narrators: 64,
  series: 8,
  position: 16,
  minutes: 100_000,
  json: 8192,
  sourceId: 128,
} as const;

/** The public package names the service takes. */
const SOURCE =
  /^(?:(?:bookclerk|cargo|pypi)\/[A-Za-z0-9][A-Za-z0-9._-]{0,127}|npm\/(?:@[a-z0-9~-][a-z0-9._~-]{0,99}\/)?[a-z0-9~-][a-z0-9._~-]{0,99})$/;

/** A date's leading year, month and day, where a time may follow. */
const DATE = /^(\d{4}(?:-(?:0[1-9]|1[0-2])(?:-(?:0[1-9]|[12]\d|3[01]))?)?)(?:$|[T ])/;

/** Sources whose ids are numbers. */
const NUMBERED: ReadonlySet<string> = new Set(["librivox", "gutenberg", "goodreads", "hardcover"]);

/**
 * Labels that name no source of edition ids: the schemes every source
 * shares, Open Library and the catalog itself, whose ids are found by
 * looking up, and LibraryThing, which numbers works.
 */
const NO_LABEL: ReadonlySet<string> = new Set([
  "isbn",
  "asin",
  "oclc",
  "lccn",
  "olid",
  "openlibrary",
  "catalog",
  "librarything",
]);

/**
 * The packages whose word the service takes on a label whose recordings it
 * imports by itself (`LABEL_SOURCES` in `tools/catalog/edition-claim.ts`).
 */
export const LABEL_SOURCES: ReadonlyMap<string, readonly string[]> = new Map([
  ["librivox", ["bookclerk/bookclerk-plugin-source-librivox"]],
]);

/** Key of the walk's place. */
const WALK_KEY = "walk:listings";

/**
 * Cleans a line of text the way the service does, so that a claim says the
 * same before and after it is sent.
 *
 * @param value - The store's text.
 * @param max - Most UTF-16 code units.
 * @returns The text, or `undefined` when it is empty, broken or too long. It
 *   is never cut: a cut text is not what the store says.
 */
function line(value: string | undefined, max: number): string | undefined {
  if (value === undefined || value.length > 4 * max || /\p{Cs}/u.test(value)) return undefined;
  const text = value
    .replace(/\s+/g, " ")
    .replace(/(?![\u200c\u200d])[\p{Cc}\p{Cf}]/gu, "")
    .normalize("NFC")
    .replace(/ {2,}/g, " ")
    .trim();
  return text === "" || text.length > max ? undefined : text;
}

/**
 * Cleans a list of names.
 *
 * @param values - The store's names; blank ones are passed over.
 * @param max - Most names.
 * @returns The names, or `undefined` when there are none or too many, or one
 *   is too long: part of a cast is not what the store says.
 */
function names(values: readonly string[], max: number): string[] | undefined {
  const out: string[] = [];
  for (const value of values) {
    if (value.trim() === "") continue;
    const name = line(value, CLAIM_LIMITS.name);
    if (name === undefined) return undefined;
    out.push(name);
  }
  return out.length === 0 || out.length > max ? undefined : out;
}

/**
 * The series a listing names.
 *
 * @param series - The store's series.
 * @returns Them, or `undefined` when there are none the service takes.
 */
function seriesOf(series: StoredListing["series"]): ClaimData["series"] {
  const out = series.flatMap(({ name, position }) => {
    const title = line(name, CLAIM_LIMITS.name);
    if (title === undefined) return [];
    const place = line(position, CLAIM_LIMITS.position);
    return [place === undefined ? { name: title } : { name: title, position: place }];
  });
  return out.length === 0 || out.length > CLAIM_LIMITS.series ? undefined : out;
}

/**
 * Reads an id a store numbers its editions by.
 *
 * @param raw - `label:value`.
 * @returns `[label, value]`, or `undefined` when the service takes no such id.
 */
function sourceId(raw: string): readonly [string, string] | undefined {
  const pair = normalizeSource(raw);
  if (pair === undefined) return undefined;
  const at = pair.indexOf(":");
  const label = pair.slice(0, at);
  const value = pair.slice(at + 1).normalize("NFC");
  if (!/^[a-z0-9]/.test(label) || NO_LABEL.has(label)) return undefined;
  const valid = NUMBERED.has(label)
    ? /^[1-9]\d{0,11}$/.test(value)
    : !/[\p{Cc}\p{Cf}\p{Cs}\p{Zl}\p{Zp}]/u.test(value) &&
      new TextEncoder().encode(value).length <= CLAIM_LIMITS.sourceId;
  return valid ? [label, value] : undefined;
}

/**
 * The identifiers an edition is stated under.
 *
 * @param listing - The listing.
 * @param source - The package it was read through.
 * @returns `[scheme, value]` pairs, normalized, distinct and sorted, ASIN and
 *   ISBN first, at most the service's cap.
 */
function idsOf(listing: StoredListing, source: string): (readonly [string, string])[] {
  const ids = new Map<string, readonly [string, string]>();
  for (const { scheme, value } of listing.identifiers) {
    let id: readonly [string, string | undefined] | undefined;
    if (scheme === "asin") id = ["asin", normalizeAsin(value)];
    else if (scheme === "isbn") id = ["isbn", normalizeIsbn(value)];
    else if (scheme === "sourceEdition") id = sourceId(value);
    if (id?.[1] === undefined) continue;
    if (LABEL_SOURCES.get(id[0])?.includes(source) === false) continue;
    const rank = ["asin", "isbn"].indexOf(id[0]);
    ids.set(`${rank < 0 ? 2 : rank}:${id.join(":")}`, [id[0], id[1]]);
  }
  return [...ids.entries()]
    .sort(([a], [b]) => (a < b ? -1 : 1))
    .slice(0, CLAIM_LIMITS.ids)
    .map(([, id]) => id);
}

/**
 * What a listing is stated as.
 *
 * @param listing - The listing.
 * @param language - Reads the language the store writes.
 * @returns The claim; `undefined` for one that is not contributed, which is
 *   one of a plugin without a public name, without an identifier the store
 *   gives or without a title the service takes. A fact the service would not
 *   take is left out.
 */
export function claimOf(listing: StoredListing, language: LanguageReader): Claim | undefined {
  const { sourcePackage: source, lengthMinutes: minutes } = listing;
  if (source === undefined || !SOURCE.test(source)) return undefined;
  const ids = idsOf(listing, source);
  const title = line(listing.title, CLAIM_LIMITS.title);
  if (ids.length === 0 || title === undefined) return undefined;
  const subtitle = line(listing.subtitle, CLAIM_LIMITS.title);
  const authors = names(listing.authors, CLAIM_LIMITS.authors);
  const narrators = names(listing.narrators, CLAIM_LIMITS.narrators);
  const publisher = line(listing.publisher, CLAIM_LIMITS.name);
  const published = DATE.exec(listing.publishedAt?.trim() ?? "")?.[1];
  const code = language(listing.language ?? "");
  const series = seriesOf(listing.series);
  const { abridgement, mediaKind: media } = listing;
  const data: { -readonly [Name in keyof ClaimData]: ClaimData[Name] } = {
    title,
    ...(subtitle === undefined ? {} : { subtitle }),
    ...(authors === undefined ? {} : { authors }),
    ...(narrators === undefined ? {} : { narrators }),
    ...(publisher === undefined ? {} : { publisher }),
    ...(published === undefined ? {} : { published }),
    ...(minutes !== undefined &&
    Number.isInteger(minutes) &&
    minutes >= 1 &&
    minutes <= CLAIM_LIMITS.minutes
      ? { minutes }
      : {}),
    ...(code !== undefined && /^[a-z]{2,3}$/.test(code) ? { language: code } : {}),
    ...(abridgement === "abridged" || abridgement === "unabridged"
      ? { abridged: abridgement === "abridged" }
      : {}),
    ...(media === "audio" || media === "ebook" || media === "print" ? { media } : {}),
    ...(series === undefined ? {} : { series }),
  };
  for (const longest of ["narrators", "authors", "series"] as const)
    if (JSON.stringify(data).length > CLAIM_LIMITS.json) delete data[longest];
  return { kind: "edition", source, ids, data };
}

/** One thing said of an edition: its hash and when, in milliseconds since the Unix epoch. */
type Said = readonly [hash: string, at: number];

/** Most things said of an edition that its note keeps. */
const MAX_SAID = 8;

/**
 * Reads what was said of an edition.
 *
 * @param text - The stored note, or null.
 * @returns What was said, the latest first; nothing when the note cannot be
 *   read.
 */
export function parseSaid(text: string | null): Said[] {
  let value: unknown;
  try {
    value = JSON.parse(text ?? "[]");
  } catch {
    return [];
  }
  return (Array.isArray(value) ? value : []).filter(
    (said): said is Said =>
      Array.isArray(said) && typeof said[0] === "string" && typeof said[1] === "number",
  );
}

/** A claim waiting to be sent. */
interface Queued {
  /** Key of its edition's `settledKey` note. */
  readonly note: string;
  /** What the note holds once the claim is answered. */
  readonly said: string;
  /** The claim. */
  readonly claim: Claim;
}

/** One run's claims. */
class ClaimRun extends Run<Queued, ClaimAnswer> {
  /** The note of a claim. */
  protected override noteOf({ note }: Queued): string {
    return note;
  }

  /** Notes what was not understood, so that a change to it is sent at once. */
  protected override skippedNote({ said }: Queued): string {
    return said;
  }

  /** States some claims. */
  protected override send(items: readonly Queued[]): Promise<ClaimAnswer[]> {
    return this.options.intake.claim(items.map(({ claim }) => claim));
  }

  /** Settles a claim; one the catalog has no room for is stated again in a week. */
  protected override async settle(item: Queued, answer: ClaimAnswer | undefined): Promise<boolean> {
    await this.note(item, item.said, answer === "later" ? SKIPPED_SECONDS : SETTLED_SECONDS);
    return true;
  }

  /**
   * What an edition's note holds once a claim is answered.
   *
   * @param text - The note, or null.
   * @param hash - The claim's hash.
   * @returns The note's new text; `undefined` when the claim is not to be
   *   sent. The catalog keeps the last claim a library makes, so one is sent
   *   when it differs from the last. Two listings of one edition that
   *   disagree would then replace each other every day, so what was said in
   *   the last week is not said again.
   */
  private saying(text: string | null, hash: string): string | undefined {
    const now = this.options.now();
    const said = parseSaid(text);
    const recent = said.filter(([, at]) => Math.abs(now - at) < SKIPPED_SECONDS * 1000);
    if (said[0]?.[0] === hash || recent.some(([was]) => was === hash)) return undefined;
    return JSON.stringify([[hash, now], ...recent].slice(0, MAX_SAID));
  }

  /**
   * States every listing of a page that is not settled. Of two listings
   * that one source has for one edition, the first speaks.
   *
   * @param listings - The page.
   * @param language - Reads the languages stores write.
   * @returns Whether the page is done; false when the run ended first.
   */
  async page(listings: readonly StoredListing[], language: LanguageReader): Promise<boolean> {
    const { key, notes } = this.options;
    const seen = new Set<string>();
    const queue: Queued[] = [];
    for (const listing of listings) {
      const claim = claimOf(listing, language);
      if (claim === undefined) continue;
      // What the catalog files a claim under: its first identifier and its source.
      const note = await settledKey(key, "edition", claim.source, claim.ids[0]);
      if (seen.has(note)) continue;
      seen.add(note);
      const said = this.saying(await notes.get(note), await hashOf(claim));
      if (said !== undefined) queue.push({ note, said, claim });
    }
    return this.batches(queue, MAX_CLAIMS);
  }
}

/**
 * Runs once: goes on with the walk over the store listings where the last
 * run left it.
 *
 * @param options - What the run works with.
 * @returns What it did.
 * @throws Whatever the library or its notes fail with.
 */
export async function claimListings(options: ClaimRunOptions): Promise<ClaimResult> {
  const { listings, language } = options;
  const run = new ClaimRun(options);
  const end = await goOn(options, {
    key: WALK_KEY,
    list: (query) => listings.list(query),
    page: (page) => run.page(page.listings, language),
    more: () => run.more(),
  });
  return { end, stated: run.offered, ...(run.skipped > 0 ? { skipped: run.skipped } : {}) };
}
