/**
 * What the library answers to a question from Discord. The host decides who
 * someone is and what they may see; this module only asks it.
 */

import type {
  DiscoverBinding,
  DiscoverShelves,
  LibraryBinding,
  PatronsBinding,
  WishlistActivity,
} from "@bookclerk/plugin-sdk/workerd";
import {
  COVER_HOSTS,
  isDiscoverUrl,
  isLibraryUrl,
  isOfferUrl,
  MAX_BOOKS,
  type Answer,
  type AskedBook,
  type Book,
  type Format,
  type Offer,
  type Question,
  type RadarAxis,
  type Refusal,
  type Taste,
} from "./frames.ts";
import { sha256 } from "./connection.ts";
import { oneLine } from "./settings.ts";
import { selections } from "./selections.ts";
import type { LibraryBook } from "./posts.ts";
import type { Agreed, Store } from "./store.ts";

/**
 * How long the stores may take to say what a book costs, in milliseconds. The
 * plugin gets one message after the other, so everyone's next question waits
 * for it; the bot gives a question 20 seconds.
 */
const PRICE_MS = 5000;

/** Most taste dimensions requested for one private comparison. */
const RADAR_LIMIT = 6;

/** Longest title, name or series sent, in UTF-16 code units. */
const MAX_WORDS = 200;

/** Host ABI maxSearchTextBytes for a linked library's BookSearch.query. */
const MAX_SEARCH_TEXT_BYTES = 256;

/** Most authors or narrators sent of a book. */
const MAX_NAMES = 5;

/** Matches counted for a search. */
const MAX_FOUND = 50;

/**
 * Shelves read for one answer. The host allows a plugin 20 such calls a
 * minute, over all patrons.
 */
const MAX_SHELVES = 2;

/** Longest label the host takes for a linked account, in UTF-8 bytes. */
const MAX_LABEL_BYTES = 128;

/**
 * From this match on, a club is told that a member would likely enjoy a book.
 * In a library of 1,750 works, 44% of its owner's books reached it and 14% of
 * others.
 */
const LIKELY = 80;

/** Below this match, a club is told that a member likely would not. */
const UNLIKELY = 40;

/** Enrich only the initial three visible results, keeping search responsive. */
const PREVIEWS = 3;

/** What answering needs. */
export interface Desk {
  /** Who is linked. */
  readonly patrons: PatronsBinding | undefined;
  /** The library's books. */
  readonly library: LibraryBinding | undefined;
  /** What is recommended, when an administrator allowed it. */
  readonly discover: DiscoverBinding | undefined;
  /** Available when the operator granted the optional wishlist write scope. */
  readonly addWish?: WishlistActivity["add"] | undefined;
  /** The plugin's database. */
  readonly store: Store;
  /** Unix milliseconds. */
  readonly now: number;
}

/**
 * A refusal.
 *
 * @param reason - Why.
 * @returns The answer.
 */
function refused(reason: Refusal): Answer {
  return { kind: "refused", reason };
}

/**
 * The code of an error the host threw.
 *
 * @param error - Anything thrown.
 * @returns The code, or an empty string.
 */
export function codeOf(error: unknown): string {
  const code: unknown = (error as { code?: unknown } | null)?.code;
  return typeof code === "string" ? code : "";
}

/**
 * Names as the bot takes them.
 *
 * @param names - The names.
 * @returns At most {@link MAX_NAMES}, without empty ones.
 */
export function namesOf(names: readonly string[]): string[] {
  return names
    .map((name) => oneLine(name, MAX_WORDS))
    .filter((name) => name !== "")
    .slice(0, MAX_NAMES);
}

/**
 * A title as the bot takes it.
 *
 * @param title - The title.
 * @returns The title, never empty.
 */
export function titleOf(title: string): string {
  const line = oneLine(title, MAX_WORDS);
  return line === "" ? "Untitled" : line;
}

/**
 * A listed book with the series and position from the same source row.
 *
 * @param book - The book.
 * @returns The book.
 */
function listed(book: {
  readonly title: string;
  readonly authors?: string;
  readonly series?: string;
  readonly seriesPosition?: string;
  readonly lengthMinutes?: number;
}): Book {
  const series = oneLine(book.series ?? "", MAX_WORDS);
  const seriesPosition = oneLine(book.seriesPosition ?? "", 50);
  const minutes = book.lengthMinutes;
  return {
    title: titleOf(book.title),
    authors: namesOf([book.authors ?? ""]),
    ...(series ? { series, ...(seriesPosition ? { seriesPosition } : {}) } : {}),
    ...(minutes && minutes > 0 && minutes <= 100_000 ? { minutes } : {}),
  };
}

/**
 * A short preview or a private detail. Keep the holding and link out of lists.
 *
 * @param book - Fresh patron-scoped library data.
 * @param detail - Whether this is an explicit detail request.
 * @returns Only confirmed edition facts, without raw library identifiers.
 */
function facts(book: LibraryBook, detail: boolean): Book {
  const named = (kind: string): string[] =>
    namesOf(book.names.filter((n) => n.kind === kind).map((n) => n.name));
  const [series] = named("series");
  const narrators = named("narrator");
  const seriesPosition = oneLine(book.seriesPosition ?? "", 50);
  const formats = [
    ...new Set(
      book.editions
        .map((e) => e.mediaKind)
        .filter((kind): kind is Format => kind === "audio" || kind === "ebook" || kind === "print"),
    ),
  ];
  const cover = book.editions
    .map((e) => e.coverUrl)
    .find((url) => isOfferUrl(url) && COVER_HOSTS.includes(new URL(url).host));
  const minutes = book.editions.find(
    (e) => e.mediaKind === "audio" && e.durationMinutes,
  )?.durationMinutes;
  const max = detail ? 3000 : 220;
  const text = oneLine(book.description ?? "", max + 1);
  const description =
    text.length <= max ? text : oneLine(text, max - 1).replace(/\s+\S+$/, "") + "…";
  return {
    title: titleOf(book.title),
    authors: named("author"),
    ...(description ? { description } : {}),
    ...(formats.length ? { formats } : {}),
    ...(cover ? { cover } : {}),
    ...(narrators.length ? { narrators } : {}),
    ...(series ? { series, ...(seriesPosition ? { seriesPosition } : {}) } : {}),
    ...(minutes && minutes > 0 && minutes <= 100_000 ? { minutes } : {}),
    ...(detail ? { held: book.held } : {}),
    ...(detail && book.held && isLibraryUrl(book.libraryUrl)
      ? { libraryUrl: book.libraryUrl }
      : {}),
  };
}

/** One reply from the host's private matching service. */
type Match = Awaited<ReturnType<NonNullable<DiscoverBinding["matches"]>>>[number];

/**
 * Project only a real score and the library's bounded comparison.
 * Older hosts supply the score alone. An invalid chart never replaces it.
 *
 * @param match - A single patron's match for this book.
 * @returns Their score and, when complete, up to six display axes.
 */
function comparison(match: Match | undefined) {
  if (match?.known !== true) return undefined;
  const { percent, radar } = match;
  if (!Number.isInteger(percent) || percent < 0 || percent > 100) return undefined;
  if (!Array.isArray(radar) || radar.length < 1 || radar.length > RADAR_LIMIT) return { percent };
  const scale = (value: number) => Number.isInteger(value) && value >= 0 && value <= 1000;
  const bytes = new TextEncoder();
  const axes: RadarAxis[] = [];
  for (const axis of radar) {
    if (
      typeof axis?.name !== "string" ||
      axis.name.length > 64 ||
      !axis.name.trim() ||
      /[\p{Cc}\p{Cs}\p{Cf}\p{Zl}\p{Zp}]/u.test(axis.name) ||
      bytes.encode(axis.name).length > 64 ||
      !scale(axis.share) ||
      !scale(axis.bookShare)
    )
      return { percent };
    axes.push({ name: axis.name.trim(), share: axis.share, bookShare: axis.bookShare });
  }
  return { percent, radar: axes };
}

/**
 * Enrich a verified holding with the patron's taste match. The holding
 * comes from the authorized library read even when the match uses text
 * alone. Never ask stores, send the local work ID or copy a match's links.
 *
 * @param desk - Current bindings.
 * @param patron - Patron whose library view supplied this holding.
 * @param book - Freshly confirmed holding.
 * @returns The private detail with a score when available.
 */
async function heldDetail(desk: Desk, patron: string, book: LibraryBook): Promise<Book> {
  const item = facts(book, true);
  const matches = desk.discover?.matches;
  if (!matches || book.kind !== "book") return item;
  // Keep both identifiers tied to one edition, preferring audio.
  const ids =
    book.editions.find((e) => e.mediaKind === "audio" && (e.asin || e.isbn)) ??
    book.editions.find((e) => e.asin || e.isbn);
  const listing = {
    title: item.title,
    authors: item.authors.join(", "),
    genres: oneLine(book.genres.slice(0, 8).join(", "), MAX_WORDS),
    ...(item.series ? { series: item.series } : {}),
    ...(item.description ? { description: item.description } : {}),
    ...(ids?.asin && /^[0-9A-Z]{10}$/.test(ids.asin) ? { asin: ids.asin } : {}),
    ...(ids?.isbn && /^(?:[0-9]{9}[0-9X]|97[89][0-9]{10})$/.test(ids.isbn)
      ? { isbn: ids.isbn }
      : {}),
  };
  const found = await within(
    matches({ patronId: patron, books: [listing], radarLimit: RADAR_LIMIT }).catch(
      (error: unknown) => {
        if (codeOf(error) === "forbidden" || codeOf(error) === "not_found") throw error;
        return undefined;
      },
    ),
    PRICE_MS,
  );
  const fit = comparison(found?.[0]);
  return fit ? { ...item, access: { held: true, ...fit } } : item;
}

/**
 * Reads a fresh detail for one private selection.
 *
 * @param desk - The bindings.
 * @param patron - Current patron.
 * @param user - Current Discord user.
 * @param token - The opaque selection.
 * @returns One authorized book, or a refusal.
 */
async function detail(desk: Desk, patron: string, user: string, token: string): Promise<Answer> {
  const workId = await (await selections(desk.store, desk.now, user, patron))?.open(token);
  if (!workId) return recommendationDetail(desk, patron, user, token);
  const books = desk.library?.books;
  if (!books) return refused("failed");
  const book = await books.get({ book: { workId }, forPatron: patron });
  if (book.workId !== workId || !book.held) return refused("not_allowed");
  return { kind: "books", books: [await heldDetail(desk, patron, book)], more: 0 };
}

/**
 * Finds books in the library that this patron may see.
 *
 * @param desk - The bindings.
 * @param patron - Whose view.
 * @param user - Whose private controls.
 * @param question - The search words and whether the top result opens privately.
 * @returns The first matches, and how many of the next ones there are.
 */
async function search(
  desk: Desk,
  patron: string,
  user: string,
  question: Extract<Question, { kind: "search" }>,
): Promise<Answer> {
  const books = desk.library?.books;
  if (books === undefined) return refused("failed");
  // The catalog takes longer descriptions. Fit the library's UTF-8 budget
  // after folding whitespace, without splitting a code point at the boundary.
  const line = oneLine(question.query, MAX_SEARCH_TEXT_BYTES);
  const { read } = new TextEncoder().encodeInto(line, new Uint8Array(MAX_SEARCH_TEXT_BYTES));
  const words = line.slice(0, read).trimEnd();
  if (words === "") return { kind: "books", books: [], more: 0 };
  const page = await books.search({ query: words, forPatron: patron, limit: MAX_FOUND });
  // The ranked titles remain useful even when detail controls are unavailable.
  const reader = await selections(desk.store, desk.now, user, patron).catch(() => undefined);
  const shown = await Promise.all(
    page.books.slice(0, MAX_BOOKS).map(async (book, rank) => {
      const workId = await reader?.seal(book.workId).catch(() => undefined);
      const row = { ...listed(book), ...(workId ? { workId } : {}) };
      if (rank >= PREVIEWS || !book.workId) return row;
      const read = books.get({ book: { workId: book.workId }, forPatron: patron });
      const full = await within(
        read.catch((error: unknown) => {
          // Refuse the entire answer if the patron lost access mid-search.
          if (codeOf(error) === "forbidden") throw error;
          return undefined;
        }),
        1000,
      );
      if (full?.workId !== book.workId || full.held !== true) return row;
      const details =
        rank === 0 && question.withAccess === true
          ? await heldDetail(desk, patron, full)
          : facts(full, false);
      return { ...row, ...details, title: row.title, authors: row.authors };
    }),
  );
  return {
    kind: "books",
    books: shown,
    more: Math.max(0, page.books.length - MAX_BOOKS),
  };
}

/** A current private Discover result before any filtering for Discord. */
type ShelfRow = Awaited<ReturnType<DiscoverShelves["get"]>>["books"][number];

/** Collect distinct recommendations in shelf order, retaining identifiers only in the plugin. */
async function shelfRows(shelves: DiscoverShelves, patron: string) {
  const found = new Map<string, ShelfRow>();
  const some = (await shelves.list(patron)).filter((shelf) => shelf.books > 0);
  for (const { shelfId } of some.slice(0, MAX_SHELVES)) {
    if (found.size >= MAX_BOOKS) break;
    let page;
    try {
      page = await shelves.get({ patronId: patron, shelfId, limit: MAX_BOOKS });
    } catch (error) {
      // A new ranking can end a shelf. After another failure, some books are
      // better than none.
      if (codeOf(error) === "not_found") continue;
      if (found.size > 0) break;
      throw error;
    }
    for (const row of page.books) {
      const book = listed(row);
      const key = JSON.stringify([book.title, book.authors]);
      if (found.size < MAX_BOOKS && !found.has(key)) found.set(key, row);
    }
  }
  return [...found.values()];
}

/** Bind a button to an edition on the patron's shelves, never a moving rank. */
async function choice(row: ShelfRow): Promise<string> {
  const { workId, title, authors, asin, isbn } = row;
  return (await sha256(JSON.stringify([workId, title, authors, asin, isbn]))).slice(0, 36);
}

/** Identify an audiobook only when its shelf entry has recording metadata or an Audible listing. */
function shelfListing(row: ShelfRow): Book {
  const book = listed(row);
  const narrators = namesOf([row.narrators ?? ""]);
  const audio =
    narrators.length ||
    book.minutes ||
    row.listings.some(
      ({ pluginKey, productId }) =>
        /^platform:bookclerk\/(?:source-)?audible$/.test(pluginKey) && productId === row.asin,
    );
  return {
    ...book,
    ...(narrators.length ? { narrators } : {}),
    ...(audio ? { formats: ["audio"] as const } : {}),
  };
}

/** Only a matching library reply can confirm either ownership or its absence. */
async function holding(desk: Desk, patron: string, row: ShelfRow) {
  const books = desk.library?.books;
  if (!row.workId || !books) return undefined;
  const full = await within(
    books.get({ book: { workId: row.workId }, forPatron: patron }).catch(() => undefined),
    1000,
  );
  return full?.workId === row.workId && typeof full.held === "boolean" ? full : undefined;
}

/** Display private previews, keeping quotes and links off the list. */
async function recommend(desk: Desk, patron: string, user: string): Promise<Answer> {
  const shelves = desk.discover?.shelves;
  if (!shelves) return refused("not_allowed");
  const rows = await shelfRows(shelves, patron);
  const reader = await selections(desk.store, desk.now, user, patron, "shelf").catch(
    () => undefined,
  );
  const books = await Promise.all(
    rows.map(async (row, i) => {
      const workId = await reader?.seal(await choice(row)).catch(() => undefined);
      const full = i < PREVIEWS ? await holding(desk, patron, row) : undefined;
      return {
        ...shelfListing(row),
        ...(full?.held ? facts(full, false) : {}),
        ...(workId ? { workId } : {}),
      };
    }),
  );
  return { kind: "books", books, more: 0 };
}

/** Re-read the shelf so a stale selection cannot disclose another book or another patron's price. */
async function recommendationDetail(
  desk: Desk,
  patron: string,
  user: string,
  token: string,
): Promise<Answer> {
  const key = await (await selections(desk.store, desk.now, user, patron, "shelf"))?.open(token);
  if (!key) return refused("expired");
  const shelves = desk.discover?.shelves;
  if (!shelves) return refused("not_allowed");
  for (const row of await shelfRows(shelves, patron)) {
    if ((await choice(row)) !== key) continue;
    const full = await holding(desk, patron, row);
    // A shelf work ID requires an authoritative answer before shopping.
    // Store-only entries without a library ID still use Discover.matches.
    if (row.workId && !full) return refused("failed");
    if (full?.held)
      return { kind: "books", books: [await heldDetail(desk, patron, full)], more: 0 };
    const item = shelfListing(row);
    const asin = row.asin && /^[0-9A-Z]{10}$/.test(row.asin) ? row.asin : undefined;
    const isbn = row.isbn && validIsbn(row.isbn) ? row.isbn : undefined;
    // A shelf can identify the edition even without confirming it is audio.
    // Offer a wish in that case without requesting audiobook prices.
    const audio = item.formats?.includes("audio");
    if ((!audio && !desk.addWish) || (!asin && !isbn))
      return { kind: "books", books: [item], more: 0 };
    const reply = await suits(
      desk,
      patron,
      user,
      {
        title: item.title,
        ...(item.authors.length ? { authors: item.authors.join(", ") } : {}),
        ...(item.series ? { series: item.series } : {}),
        ...(audio ? { format: "audio" as const } : {}),
        ...(asin ? { asin } : {}),
        ...(isbn ? { isbn } : {}),
      },
      audio ? "prices" : "match",
    );
    const access = reply.kind === "suits" ? reply : undefined;
    return {
      kind: "books",
      books: [{ ...item, ...(access ? { access } : {}) }],
      more: 0,
    };
  }
  return refused("expired");
}

/**
 * How books go with this patron's taste, for a club. Only a rough word per
 * book leaves the library, never the match itself, what it has or a title.
 *
 * @param desk - The bindings.
 * @param patron - Whose taste.
 * @param books - The books.
 * @returns A word for each book, in their order.
 */
async function tastes(desk: Desk, patron: string, books: readonly AskedBook[]): Promise<Answer> {
  const matches = desk.discover?.matches;
  if (matches === undefined) return refused("not_allowed");
  const found = await matches({ patronId: patron, books: [...books] });
  const word = ({ known, percent }: (typeof found)[number]): Taste => {
    if (!known) return "unknown";
    if (percent >= LIKELY) return "likely";
    return percent < UNLIKELY ? "unlikely" : "neutral";
  };
  return { kind: "tastes", books: found.map(word) };
}

/**
 * Waits for something, but not for long.
 *
 * @param work - What to wait for. When it fails later, nobody hears of it.
 * @param ms - How long.
 * @returns Its result, or `undefined` when it took too long.
 */
async function within<T>(work: Promise<T>, ms: number): Promise<T | undefined> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<undefined>((done) => {
    timer = setTimeout(() => done(undefined), ms);
  });
  try {
    return await Promise.race([work, late]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Select the lowest available price in the first quote's currency.
 * Keep all currencies in the detailed offers. At equal prices prefer a
 * link to the store, then a member quote.
 *
 * @param quotes - Edition quotes this patron can use.
 * @returns A single price for readers of the compact reply.
 */
function lowestQuote(quotes: readonly Offer[]): Offer | undefined {
  const currency = quotes[0]?.currency;
  return quotes
    .filter((quote) => quote.currency === currency)
    .sort(
      (a, b) =>
        a.amount - b.amount ||
        Number(!!b.url) - Number(!!a.url) ||
        Number(b.audience === "member") - Number(a.audience === "member"),
    )[0];
}

/** Check the ISBN's book prefix and check digit before using it in a write. */
function validIsbn(value: string): boolean {
  if (/^[0-9]{9}[0-9X]$/.test(value))
    return (
      [...value].reduce((sum, n, i) => sum + (n === "X" ? 10 : Number(n)) * (10 - i), 0) % 11 === 0
    );
  return (
    /^97[89][0-9]{10}$/.test(value) &&
    [...value].reduce((sum, n, i) => sum + Number(n) * (i % 2 === 0 ? 1 : 3), 0) % 10 === 0
  );
}

/** Pack only the edition's two exact identifiers into a private selection. */
function wishEdition(asin: string | undefined, isbn: string | undefined): string | undefined {
  if (!asin && !isbn) return undefined;
  if (asin && !/^[0-9A-Z]{10}$/.test(asin)) return undefined;
  if (isbn && !validIsbn(isbn)) return undefined;
  return (asin ?? "") + "_" + (isbn ?? "");
}

/**
 * Resolve only an edition sealed for this library, reader and action.
 * Recheck both identifiers independently in case a holding arrived after
 * the quote. A wishlist change names an edition by exactly one of them.
 *
 * @param desk - Current bindings.
 * @param patron - Patron currently linked to the Discord reader.
 * @param user - Discord reader pressing the control.
 * @param token - Short-lived private edition selection.
 * @returns Success for a new or existing wish, otherwise a refusal.
 */
async function wish(desk: Desk, patron: string, user: string, token: string): Promise<Answer> {
  const matches = desk.discover?.matches;
  if (!desk.addWish || !matches) return refused("not_allowed");
  const value = await (await selections(desk.store, desk.now, user, patron, "wish"))?.open(token);
  if (!value) return refused("expired");
  const [asin, isbn] = value.split("_");
  if (wishEdition(asin, isbn) !== value) return refused("expired");
  const books = [
    ...(asin ? [{ title: asin, asin }] : []),
    ...(isbn ? [{ title: isbn, isbn }] : []),
  ];
  const fresh = await within(matches({ patronId: patron, books }), PRICE_MS);
  if (!fresh || fresh.length !== books.length) return refused("failed");
  if (fresh.some((match) => match.held !== false)) return refused("not_allowed");
  if ((await desk.patrons?.linked(user)) !== patron) return refused("not_linked");
  const book = asin ? { asin } : { isbn: isbn! };
  const outcome = await desk.addWish({ patronId: patron, book });
  return outcome === "saved" || outcome === "unchanged" ? { kind: "done" } : refused("failed");
}

/**
 * How one book goes with this patron, whether they have it, and what it
 * costs when they do not. Only they are shown it. Without the price when the
 * stores are slow.
 *
 * @param desk - The bindings.
 * @param patron - Who asked.
 * @param user - Discord reader, binding any wishlist control to this person.
 * @param book - The book.
 * @param mode - Omit store calls for shelves without a confirmed recording.
 * @returns What is known.
 */
async function suits(
  desk: Desk,
  patron: string,
  user: string,
  book: AskedBook,
  mode: "prices" | "match" = "prices",
): Promise<Answer> {
  const matches = desk.discover?.matches;
  if (matches === undefined) return refused("not_allowed");
  const query = { patronId: patron, books: [book], radarLimit: RADAR_LIMIT };
  const recording = book.format === "audio" && !!(book.asin || book.isbn);
  const priced =
    mode === "prices" && (book.format === undefined || recording)
      ? await within(matches({ ...query, withOffers: true }), PRICE_MS)
      : undefined;
  const [found] = priced ?? (await matches(query));
  if (found === undefined) return refused("failed");
  const { held, offers, sampleUrl, discoverUrl } = found;
  const edition = held === false && desk.addWish ? wishEdition(book.asin, book.isbn) : undefined;
  const wishlistId = edition
    ? await selections(desk.store, desk.now, user, patron, "wish")
        .then((reader) => reader?.seal(edition))
        .catch(() => undefined)
    : undefined;
  const usable = !held && priced ? offers.slice(0, 6) : [];
  const quotes: Offer[] = [];
  for (const offer of usable) {
    const { audience, credits, observedAt, url } = offer;
    if (audience !== "public" && audience !== "member") continue;
    // A registry key includes its host, and a path key a local directory.
    // Use only a platform package label, with a generic fallback elsewhere.
    const store =
      /^platform:bookclerk\/(?:source-)?([a-z0-9_-]{1,80})$/.exec(offer.pluginKey)?.[1] ?? "Store";
    quotes.push({
      store,
      audience,
      amount: offer.priceCents,
      currency: offer.currency,
      ...(isOfferUrl(url) ? { url } : {}),
      ...(audience === "member" && credits && credits > 0 ? { credits } : {}),
      ...(observedAt && Number.isFinite(Date.parse(observedAt)) ? { observedAt } : {}),
    });
  }
  const offer = usable[0];
  const price =
    lowestQuote(quotes) ??
    (offer && book.format === undefined
      ? {
          amount: offer.priceCents,
          currency: offer.currency,
          ...(isOfferUrl(offer.url) ? { url: offer.url } : {}),
        }
      : undefined);
  return {
    kind: "suits",
    ...comparison(found),
    held,
    ...(wishlistId ? { wishlistId } : {}),
    ...(price
      ? {
          price: {
            amount: price.amount,
            currency: price.currency,
            ...(price.url ? { url: price.url } : {}),
          },
        }
      : {}),
    ...(quotes.length ? { offers: quotes } : {}),
    ...(held && isLibraryUrl(found.libraryUrl) ? { libraryUrl: found.libraryUrl } : {}),
    ...(!held && priced && recording && isDiscoverUrl(discoverUrl) ? { discoverUrl } : {}),
    ...(isOfferUrl(sampleUrl) && priced ? { sample: sampleUrl } : {}),
  };
}

/**
 * What the host should call a linked Discord account.
 *
 * @param name - The name Discord gave.
 * @returns One line the host accepts.
 */
export function labelOf(name: string): string {
  let label = "";
  let bytes = 0;
  for (const char of oneLine(name, MAX_LABEL_BYTES)) {
    bytes += new TextEncoder().encode(char).length;
    if (bytes > MAX_LABEL_BYTES) break;
    label += char;
  }
  return label.trim() === "" ? "Discord" : label.trim();
}

/**
 * Whether agreeing to a question would add something. A person or a server
 * that is there already stays when the bot does not get the answer, unless
 * it never got the one that added them either.
 *
 * @param desk - The bindings.
 * @param patrons - Who is linked.
 * @param question - The question.
 * @param user - Discord id of the person.
 * @returns Whether it would.
 */
async function added(
  desk: Desk,
  patrons: PatronsBinding,
  question: Extract<Question, { code: string }>,
  user: string,
): Promise<boolean> {
  if (question.kind === "pair") return !(await desk.store.servers()).includes(question.guild);
  try {
    return (await patrons.linked(user)) === undefined;
  } catch {
    // Linked to someone the host refuses now, such as a disabled patron.
    return false;
  }
}

/**
 * Uses a code up: links the person who confirmed it, or connects their
 * server. What that adds is written down first, so that it can be taken back
 * when the bot does not get the answer in time.
 *
 * @param desk - The bindings.
 * @param nonce - The question's nonce.
 * @param user - Discord id of the person.
 * @param question - The question.
 * @returns Agreed, or that the code does not work.
 */
async function redeem(
  desk: Desk,
  nonce: string,
  user: string,
  question: Extract<Question, { code: string }>,
): Promise<Answer> {
  const { patrons, store } = desk;
  if (patrons === undefined) return refused("failed");
  const { code: codeHash } = question;
  const agreed: Agreed =
    question.kind === "pair" ? { kind: "pair", who: question.guild } : { kind: "link", who: user };
  await store.agree(nonce, agreed, await added(desk, patrons, question, user), desk.now);
  try {
    if (question.kind === "link") {
      await patrons.redeemCode({
        kind: "patron",
        codeHash,
        externalId: user,
        label: labelOf(question.name),
      });
    } else {
      await patrons.redeemCode({ kind: "library", codeHash });
      await store.addServer(question.guild);
    }
  } catch (error) {
    await store.takeAgreed(nonce);
    if (codeOf(error) === "not_found") return refused("expired");
    throw error;
  }
  return { kind: "done" };
}

/**
 * Answers a question. It never throws: the person on Discord is waiting.
 *
 * @param desk - The bindings.
 * @param nonce - The question's nonce.
 * @param user - Discord id of the person asking.
 * @param question - The question.
 * @returns The answer.
 */
export async function answer(
  desk: Desk,
  nonce: string,
  user: string,
  question: Question,
): Promise<Answer> {
  try {
    if (question.kind === "link" || question.kind === "pair")
      return await redeem(desk, nonce, user, question);
    // Asked each time: the patron can end the link in Bookclerk.
    const patron = await desk.patrons?.linked(user);
    if (patron === undefined) return refused("not_linked");
    let reply: Answer;
    switch (question.kind) {
      case "search":
        reply = await search(desk, patron, user, question);
        break;
      case "detail":
        reply = await detail(desk, patron, user, question.workId);
        break;
      case "recommend":
        reply = await recommend(desk, patron, user);
        break;
      case "tastes":
        reply = await tastes(desk, patron, question.books);
        break;
      case "suits":
        reply = await suits(desk, patron, user, question.book);
        break;
      case "wish":
        // wish rechecks the link immediately before the write. A later
        // unlink cannot undo the save or make its bare receipt private data.
        return await wish(desk, patron, user, question.wishlistId);
    }
    return (await desk.patrons?.linked(user)) === patron ? reply : refused("not_linked");
  } catch (error) {
    const code = codeOf(error);
    // The host refuses a patron who was disabled or removed.
    if (code === "forbidden" || code === "not_found") return refused("not_allowed");
    // The kind and the code only: the rest may repeat what someone typed.
    console.warn(`could not answer a ${question.kind} from Discord (${code || "error"})`);
    return refused("failed");
  }
}
