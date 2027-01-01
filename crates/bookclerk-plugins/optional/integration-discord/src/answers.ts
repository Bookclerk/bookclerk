/**
 * What the library answers to a question from Discord. The host decides who
 * someone is and what they may see; this module only asks it.
 */

import type {
  DiscoverBinding,
  DiscoverShelves,
  LibraryBinding,
  PatronsBinding,
} from "@bookclerk/plugin-sdk/workerd";
import {
  COVER_HOSTS,
  isLibraryUrl,
  isOfferUrl,
  MAX_BOOKS,
  type Answer,
  type AskedBook,
  type Book,
  type Format,
  type Offer,
  type Question,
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

/** Longest title, name or series sent, in UTF-16 code units. */
const MAX_WORDS = 200;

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
  return { kind: "books", books: [facts(book, true)], more: 0 };
}

/**
 * Finds books in the library that this patron may see.
 *
 * @param desk - The bindings.
 * @param patron - Whose view.
 * @param user - Whose private controls.
 * @param query - What they typed.
 * @returns The first matches, and how many of the next ones there are.
 */
async function search(desk: Desk, patron: string, user: string, query: string): Promise<Answer> {
  const books = desk.library?.books;
  if (books === undefined) return refused("failed");
  const words = oneLine(query, MAX_WORDS);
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
        read.catch(() => undefined),
        1000,
      );
      if (full?.workId !== book.workId || !full.held) return row;
      const preview = facts(full, false);
      return { ...row, ...preview, title: row.title, authors: row.authors };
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
    if (full?.held) return { kind: "books", books: [facts(full, true)], more: 0 };
    const item = shelfListing(row);
    const asin = row.asin && /^[0-9A-Z]{10}$/.test(row.asin) ? row.asin : undefined;
    const isbn =
      row.isbn &&
      /^97[89][0-9]{10}$/.test(row.isbn) &&
      [...row.isbn].reduce((sum, n, i) => sum + Number(n) * (i % 2 === 0 ? 1 : 3), 0) % 10 === 0
        ? row.isbn
        : undefined;
    // These are audiobook store listings. Without a confirmed identifier
    // the book can still be shown but a price could be for another edition.
    if (!item.formats?.includes("audio") || (!asin && !isbn))
      return { kind: "books", books: [item], more: 0 };
    const reply = await suits(desk, patron, {
      title: item.title,
      format: "audio",
      ...(asin ? { asin } : {}),
      ...(isbn ? { isbn } : {}),
    });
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
 * How one book goes with this patron, whether they have it, and what it
 * costs when they do not. Only they are shown it. Without the price when the
 * stores are slow.
 *
 * @param desk - The bindings.
 * @param patron - Who asked.
 * @param book - The book.
 * @returns What is known.
 */
async function suits(desk: Desk, patron: string, book: AskedBook): Promise<Answer> {
  const matches = desk.discover?.matches;
  if (matches === undefined) return refused("not_allowed");
  const query = { patronId: patron, books: [book] };
  const askPrices =
    book.format === undefined || (book.format === "audio" && !!(book.asin || book.isbn));
  const [found] =
    (askPrices ? await within(matches({ ...query, withOffers: true }), PRICE_MS) : undefined) ??
    (await matches(query));
  if (found === undefined) return refused("failed");
  const { known, percent, held, offers, sampleUrl } = found;
  const usable = !held && askPrices ? offers.slice(0, 6) : [];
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
    quotes[0] ??
    (offer && book.format === undefined
      ? {
          amount: offer.priceCents,
          currency: offer.currency,
          ...(isOfferUrl(offer.url) ? { url: offer.url } : {}),
        }
      : undefined);
  return {
    kind: "suits",
    ...(known ? { percent } : {}),
    held,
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
    ...(isOfferUrl(sampleUrl) && askPrices ? { sample: sampleUrl } : {}),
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
        reply = await search(desk, patron, user, question.query);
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
        reply = await suits(desk, patron, question.book);
        break;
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
