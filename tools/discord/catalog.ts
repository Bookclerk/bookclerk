// The global catalog, asked over a private binding (tools/catalog). It has
// no limit of its own there, so the limits are here: per person, per server
// and per day.

import { before, inTime, type Context } from "./answers.ts";
import { allowed, type Env } from "./env.ts";
import { type ClubBook, type Clubs } from "./clubs.ts";
import { isWorkId, type Origin } from "./interactions.ts";
import { validIsbn } from "./storefronts.ts";
import { isObject } from "./library-key.ts";
import { SERIES_PAGE, oneLine } from "./render-parts.ts";

/** Most questions to the catalog a day, over all servers. */
export const DAILY_CALLS = 50_000;

/**
 * How many of them suggestions, searches and themes may use, so that a book someone
 * chose can still be nominated after.
 */
export const DAILY_BROWSING = 40_000;

/** Books asked for as someone types. */
export const SUGGESTIONS = 10;

/** Shortest text worth looking up. */
const MIN_TEXT = 2;

/** Longest title or list of authors kept, in characters. */
export const MAX_BOOK_TEXT = 200;

/** Most authors displayed in the abbreviated byline. */
const MAX_DISPLAY_AUTHORS = 3;

/** Longest description kept, in characters. */
export const MAX_DESCRIPTION = 3000;

/** Most entries read from a list of names or genres. */
export const MAX_LIST = 64;

/** Most books read from one answer. */
export const MAX_BOOKS = 25;

/**
 * How long a suggestion or a lookup may take, in milliseconds. Discord drops
 * an interaction that is not answered within three seconds.
 */
const WAIT_MS = 2000;

/** A cold ranked search may take this long, in milliseconds, after deferring. */
const SEARCH_WAIT_MS = 18_500;

/** Identifier and detail lookups retain the shorter limit, in milliseconds. */
const LOOKUP_MS = 8000;

/** Work and edition reads may take three and seven seconds, plus one for the binding. */
const DEFERRED_DETAILS_MS = 11_000;

/** As how many questions a search counts, for all it reads. */
const SEARCH_COST = 5;

/** Recognize the same identifier forms for one-book and recommendation queries. */
export function catalogIdentifier(text: string): "isbn" | "asin" | "catalog" | undefined {
  if (/^(?:\d{9}[\dX]|97[89]\d{10})$/i.test(text.replaceAll(/[\s-]/g, ""))) return "isbn";
  if (/^[a-z0-9]{10}$/i.test(text)) return "asin";
  return /^[WE][a-z0-9]{26}$/i.test(text) ? "catalog" : undefined;
}

/** The catalog Worker's `CatalogBooks` entrypoint, as far as it is used. */
export interface CatalogBooks {
  /** Public shows and episode matches. Optional during rollout. */
  searchPodcasts?(text: string, kind: "show" | "episode", limit: number): Promise<unknown>;
  /** Public details and a page of episodes for one show. */
  podcast?(show: number, episode?: string, after?: string): Promise<unknown>;
  /**
   * Books whose title starts like a text.
   *
   * @param text - What was typed.
   * @param limit - Most books.
   * @returns A reply for {@link readBooks}.
   */
  suggest(text: string, limit: number): Promise<unknown>;
  /**
   * Books with an ISBN, an ASIN or a catalog id.
   *
   * @param text - What was typed.
   * @param purpose - Read only work metadata for the series of a known title.
   * @param budgetMs - Remaining time after checking the series quota.
   * @returns A reply for {@link readBooks}.
   */
  find(text: string, purpose?: "series", budgetMs?: number): Promise<unknown>;
  /**
   * More about books.
   *
   * @param ids - Work ids, at most 25.
   * @param list - Request only metadata for already named ranked results.
   * @param purpose - Allow extra time for editions when the deferred command has enough left.
   * @param budgetMs - Remaining time for a deferred read, excluding transport.
   * @returns A reply for {@link readDetails}.
   */
  books(
    ids: readonly string[],
    list?: boolean,
    purpose?: "recommend" | "series",
    budgetMs?: number,
  ): Promise<unknown>;
  /**
   * Books about something, by words and by meaning.
   *
   * @param text - What about.
   * @param limit - Most books, at most 50.
   * @returns A reply for {@link readFound}.
   */
  search(
    text: string,
    limit: number,
    options?:
      { readonly recommend: true } | { readonly siblings: true } | { readonly related: true },
  ): Promise<unknown>;
}

/** A book that a search by words and meaning found. */
export type FoundBook = CatalogBook & {
  /** The catalog resolved the exact identifier, without interpreting it as free text. */
  readonly identified?: boolean;
  /** How well it fits, from 0 to 1. */
  readonly score: number;
};

/** What the catalog knows about a book beyond its title. */
export interface BookDetails {
  /** A validated public cover reference for the outgoing file upload. */
  readonly cover?: string;
  /** Publication date as written. */
  readonly published?: string;
  /** Formats observed on confirmed editions. */
  readonly formats?: readonly ("audio" | "ebook" | "print")[];
  /** A representative edition for each known format. */
  readonly editions?: readonly {
    format: "audio" | "ebook" | "print";
    /** Publisher, date, length and language for this format alone. */
    imprint?: string;
    asin?: string;
    isbn?: string;
  }[];
  /** Public ISBNs from matching editions, in the catalog's preference order. */
  readonly printIsbns?: readonly string[];
  /** Audio alternatives for public store links only, never used to identify an owned copy. */
  readonly audioIsbns?: readonly string[];
  /** Compatible ebook editions for storefront comparisons only. */
  readonly ebookIsbns?: readonly string[];
  /** Store destinations resolved from this work's public identifiers. */
  readonly stores?: {
    /** Confirmed DRM-free audiobook download. */
    readonly libro?: string;
    /** Best available Downpour audio variant. */
    readonly downpour?: string;
    /** Apple Books ebook identified by the edition ISBN. */
    readonly appleEbook?: string;
    /** Apple Books audiobook verified against the public work and author. */
    readonly appleAudio?: string;
    /** Lowest verified new print item. */
    readonly thriftBooks?: string;
  };
  /** Search-only reference for a public edition whose format is unknown. */
  readonly unspecified?: { readonly isbn: string; readonly imprint: string };
  /** The selected recording's duration. */
  readonly minutes?: number;
  /** Names credited for the recording. */
  readonly narrators?: readonly string[];
  /** Verified public offers for the selected edition. */
  readonly offers?: readonly {
    store: string;
    url: string;
    price: string;
    format: "audio" | "ebook" | "print";
  }[];
  /** The start of its description in one line; empty when it has none. */
  readonly description: string;
  /** Reader-facing metadata. Keep the raw tags below for ranking and club taste. */
  readonly display?: {
    /** Series and positions formatted for lists and selects. */
    readonly series: string;
    /** Preferred memberships for resolving a displayed label, including cleaned names. */
    readonly seriesParts?: BookDetails["seriesParts"];
    /** The catalog's preferred genre labels. */
    readonly genres: readonly string[];
  };
  /** Its genres and subjects, each in one line. */
  readonly genres: readonly string[];
  /** Whether an audiobook of it is known. False says nothing. */
  readonly audio: boolean;
  /** The series it is in, comma-separated; empty when none is known. */
  readonly series: string;
  /** All source memberships, including subsets collapsed by the display projection. */
  readonly seriesParts?: readonly {
    /** The entire label, which can itself contain commas or numbers. */
    readonly name: string;
    /** The stated position, if the catalog knows one. */
    readonly place?: string;
  }[];
  /** An ASIN of an audiobook of it. */
  readonly asin?: string;
  /** An ISBN of an audiobook of it. */
  readonly isbn?: string;
}

/** A book of the catalog. */
export type CatalogBook = ClubBook & {
  /** Its work id. */
  readonly work: string;
  /** Individual catalog credits before joining the byline, including commas within names. */
  readonly authorNames?: readonly string[];
};

/**
 * Reads one book.
 *
 * @param entry - A book of an answer.
 * @returns The book, or undefined without a usable id or title.
 */
function readBook(entry: unknown): CatalogBook | undefined {
  if (!isObject(entry) || !isWorkId(entry["id"])) return undefined;
  const title = textOf(entry["title"], MAX_BOOK_TEXT);
  if (title === "") return undefined;
  const authorNames = textsOf(entry["authors"]);
  return {
    work: entry["id"],
    title,
    authorNames,
    authors: oneLine(authorNames.slice(0, MAX_DISPLAY_AUTHORS).join(", "), MAX_BOOK_TEXT),
  };
}

/**
 * Outside text in one line.
 *
 * @param value - Candidate.
 * @param max - Longest result.
 * @returns The text, empty for anything else.
 */
function textOf(value: unknown, max: number): string {
  return typeof value === "string" ? oneLine(value, max) : "";
}

/**
 * The texts of a list.
 *
 * @param value - Candidate.
 * @returns Those that are not empty, each in one line.
 */
function textsOf(value: unknown): string[] {
  return (Array.isArray(value) ? (value as unknown[]) : [])
    .slice(0, MAX_LIST)
    .map((one) => textOf(one, MAX_BOOK_TEXT))
    .filter((one) => one !== "");
}

/**
 * Keep each series name paired with its own position.
 *
 * @param value - Candidate: a list of `{ name }`.
 * @returns Bounded one-line names and positions.
 */
function seriesParts(value: unknown): NonNullable<BookDetails["seriesParts"]> {
  return (Array.isArray(value) ? (value as unknown[]) : []).slice(0, MAX_LIST).flatMap((one) => {
    if (!isObject(one)) return [];
    const name = textOf(one["name"], MAX_BOOK_TEXT);
    const place = textOf(one["place"], 32).replace(/^#/, "");
    return name ? [{ name, ...(place ? { place } : {}) }] : [];
  });
}

/** Format the same validated memberships for the existing book cards. */
function seriesOf(parts: NonNullable<BookDetails["seriesParts"]>): string {
  const names = parts.map(({ name, place }) => (place ? name + " #" + place : name));
  return oneLine(textsOf(names).join(", "), MAX_BOOK_TEXT);
}

/**
 * The value of an answer of the catalog.
 *
 * @param reply - `{ ok: true, value }`, or a refusal.
 * @returns The value, or undefined for a refusal or anything else.
 */
function valueOf(reply: unknown): unknown {
  return isObject(reply) && reply["ok"] === true ? reply["value"] : undefined;
}

/**
 * Reads an answer with books. A book without a usable id or title is left
 * out.
 *
 * @param reply - `{ ok: true, value: [...] }`, or a refusal.
 * @returns The books, or undefined for a refusal or anything else.
 */
export function readBooks(reply: unknown): CatalogBook[] | undefined {
  const value = valueOf(reply);
  if (!Array.isArray(value)) return undefined;
  return (value as unknown[])
    .slice(0, MAX_BOOKS)
    .map(readBook)
    .filter((book) => book !== undefined);
}

/**
 * Reads an answer of a search by theme. A book without a usable id, title
 * or score is left out, and so is one that is there already.
 *
 * @param reply - `{ ok: true, value: { books: [...] } }`, or a refusal.
 * @returns The books, or undefined for a refusal or anything else.
 */
export function readFound(reply: unknown): FoundBook[] | undefined {
  const value = valueOf(reply);
  if (!isObject(value) || !Array.isArray(value["books"])) return undefined;
  const found = new Map<string, FoundBook>();
  for (const entry of (value["books"] as unknown[]).slice(0, MAX_BOOKS)) {
    const book = readBook(entry);
    const score = isObject(entry) ? entry["score"] : undefined;
    if (book === undefined || typeof score !== "number" || !(score >= 0 && score <= 1)) continue;
    // The first is the best. Discord refuses two buttons for one book.
    if (!found.has(book.work)) found.set(book.work, { ...book, score });
  }
  return [...found.values()];
}

/**
 * An identifier of a book.
 *
 * @param entry - The book.
 * @param scheme - Which one.
 * @param shape - What it looks like.
 * @returns The identifier as a field, or no field.
 */
function identifier<K extends "asin" | "isbn">(
  entry: Record<string, unknown>,
  scheme: K,
  shape: RegExp,
): { [key in K]?: string } {
  const value = entry[scheme];
  // An object literal's computed key is typed as any string.
  return (typeof value === "string" && shape.test(value) ? { [scheme]: value } : {}) as {
    [key in K]?: string;
  };
}

/**
 * Reads what is known about books, by work id.
 *
 * @param reply - `{ ok: true, value: [...] }`, or a refusal.
 * @returns The details, or undefined for a refusal or anything else.
 */
export function readDetails(reply: unknown): Map<string, BookDetails> | undefined {
  const value = valueOf(reply);
  if (!Array.isArray(value)) return undefined;
  const details = new Map<string, BookDetails>();
  for (const entry of (value as unknown[]).slice(0, MAX_BOOKS)) {
    if (!isObject(entry) || !isWorkId(entry["id"])) continue;
    const parts = entry["editions"];
    const editions: NonNullable<BookDetails["editions"]>[number][] = [];
    if (Array.isArray(parts))
      for (const part of (parts as unknown[]).slice(0, 3)) {
        if (!isObject(part)) continue;
        const format = part["format"];
        if (format !== "audio" && format !== "ebook" && format !== "print") continue;
        if (editions.some((e) => e.format === format)) continue;
        const imprint = textOf(part["imprint"], 160);
        editions.push({
          format,
          ...(imprint ? { imprint } : {}),
          ...identifier(part, "asin", /^[0-9A-Z]{10}$/),
          ...identifier(part, "isbn", /^[0-9]{13}$/),
        });
      }
    const identifiers = (field: "printIsbns" | "audioIsbns" | "ebookIsbns", cap: number) => {
      const list = entry[field];
      if (!Array.isArray(list)) return [];
      return [
        ...new Set(
          (list as unknown[])
            .slice(0, cap)
            .filter((v): v is string => typeof v === "string" && validIsbn(v)),
        ),
      ];
    };
    const printIsbns = identifiers("printIsbns", 6);
    const audioIsbns = identifiers("audioIsbns", 3);
    const ebookIsbns = identifiers("ebookIsbns", 3);
    const formats = editions.map((e) => e.format);
    if (entry["audio"] === true && !formats.includes("audio")) formats.unshift("audio");
    const extra = entry["unspecified"];
    const unspecified =
      !formats.length &&
      isObject(extra) &&
      typeof extra["isbn"] === "string" &&
      /^97[89][0-9]{10}$/.test(extra["isbn"])
        ? { isbn: extra["isbn"], imprint: textOf(extra["imprint"], 160) }
        : undefined;
    const display = entry["display"];
    const raw = seriesParts(entry["series"]);
    const preferred =
      isObject(display) && Array.isArray(display["series"]) && Array.isArray(display["genres"])
        ? { parts: seriesParts(display["series"]), genres: textsOf(display["genres"]) }
        : undefined;
    const cover = entry["coverId"];
    const minutes = entry["minutes"];
    const published = textOf(entry["published"], 64);
    const narrators = textsOf(entry["narrators"]).slice(0, 4);
    details.set(entry["id"], {
      ...(formats.includes("print") && printIsbns.length ? { printIsbns } : {}),
      ...(formats.includes("audio") && audioIsbns.length ? { audioIsbns } : {}),
      ...(formats.includes("ebook") && ebookIsbns.length ? { ebookIsbns } : {}),
      ...(formats.length ? { formats } : {}),
      ...(unspecified ? { unspecified } : {}),
      ...(editions.length ? { editions } : {}),
      ...(typeof cover === "number" &&
      Number.isSafeInteger(cover) &&
      cover > 0 &&
      cover <= 2_147_483_647
        ? { cover: "attachment://cover-" + cover + ".jpg" }
        : {}),
      ...(typeof minutes === "number" &&
      Number.isSafeInteger(minutes) &&
      minutes > 0 &&
      minutes < 1_000_000
        ? { minutes }
        : {}),
      ...(narrators.length ? { narrators } : {}),
      ...(published ? { published } : {}),
      description: textOf(entry["description"], MAX_DESCRIPTION),
      ...(preferred
        ? {
            display: {
              series: seriesOf(preferred.parts),
              seriesParts: preferred.parts,
              genres: preferred.genres,
            },
          }
        : {}),
      ...(raw.length ? { seriesParts: raw } : {}),
      genres: textsOf(entry["genres"]),
      audio: entry["audio"] === true,
      series: seriesOf(raw),
      ...identifier(entry, "asin", /^[0-9A-Z]{10}$/),
      ...identifier(entry, "isbn", /^[0-9]{13}$/),
    });
  }
  return details;
}

/**
 * Waits for an answer, but not for long.
 *
 * @param answer - The answer.
 * @param read - Reads it.
 * @returns What was read, or undefined when it failed or took too long.
 */
async function within<T>(
  answer: Promise<unknown>,
  read: (reply: unknown) => T | undefined,
  timeout = WAIT_MS,
): Promise<T | undefined> {
  try {
    return read(await inTime(answer, timeout));
  } catch {
    return undefined;
  }
}

/**
 * Books that match what a person is typing.
 *
 * @param env - Bindings.
 * @param clubs - Counts the day's questions.
 * @param user - Who types.
 * @param guild - The server they type in.
 * @param text - What they typed so far.
 * @returns The books; none when a limit is reached or the catalog is away.
 */
export async function suggestBooks(
  env: Env,
  clubs: Clubs,
  user: string,
  guild: string,
  text: string,
): Promise<readonly CatalogBook[]> {
  if (env.CATALOG === undefined || text.length < MIN_TEXT) return [];
  if (!(await allowed(env.LIMIT_SUGGEST, user))) return [];
  if (!(await allowed(env.LIMIT_CLUB, guild))) return [];
  if (!(await clubs.countCall(DAILY_BROWSING))) return [];
  return (await within(env.CATALOG.suggest(text, SUGGESTIONS), readBooks)) ?? [];
}

/**
 * The book with an ISBN, an ASIN or a catalog id.
 *
 * @param env - Bindings.
 * @param clubs - Counts the day's questions.
 * @param guild - The server that asks.
 * @param text - What was typed or chosen.
 * @returns The book, `none` when the catalog knows no such id, or `away`
 *   when it could not be asked.
 */
export async function findBook(
  env: Env,
  clubs: Clubs,
  guild: string,
  text: string,
): Promise<CatalogBook | "none" | "away"> {
  if (env.CATALOG === undefined) return "away";
  // Reserve time for the book read. A late allowance must not start
  // another request after the nomination has already reported a timeout.
  const deadline = Date.now() + WAIT_MS;
  if (!(await allowed(env.LIMIT_CLUB, guild)) || Date.now() >= deadline) return "away";
  if (!(await clubs.countCall(DAILY_CALLS)) || Date.now() >= deadline) return "away";
  let refused = false;
  const reply = env.CATALOG.find(text).then((value) => {
    // "Not an id" is an answer too.
    refused = isObject(value) && value["ok"] === false && value["reason"] === "invalid";
    return value;
  });
  const books = await within(reply, readBooks);
  if (refused) return "none";
  return books === undefined ? "away" : (books[0] ?? "none");
}

/** What to show for a global search. A prefix match is a partial answer. */
export type SearchResult =
  | "limited"
  | "invalid"
  | "unavailable"
  | {
      /** Books in catalog order, including authors when available. */
      readonly books: readonly CatalogBook[];
      /** Whether only the title index could be searched. */
      readonly titlesOnly: boolean;
    };

/**
 * Reserves the server and daily allowance before each catalog read.
 *
 * @param env - Bindings.
 * @param clubs - Counts the day's questions.
 * @param guild - The server in which the command was used, if any.
 * @param cost - Daily units for this read.
 * @param deadline - Last instant for all reads, Unix milliseconds.
 * @returns Whether to go ahead.
 */
async function canBrowse(
  env: Env,
  clubs: Clubs,
  guild: string | undefined,
  cost: number,
  deadline: number,
): Promise<boolean> {
  if (guild !== undefined && !(await before(deadline, () => allowed(env.LIMIT_CLUB, guild))))
    return false;
  return before(deadline, () => clubs.countCall(DAILY_BROWSING, cost));
}

/** Charge private binding calls before sending any podcast query. */
export async function podcastCall(
  context: Context,
  origin: Origin,
  deadline: number,
  search: boolean,
  read: (catalog: CatalogBooks) => Promise<unknown>,
): Promise<unknown> {
  const { env, clubs } = context;
  const catalog = env.CATALOG;
  if (!catalog) return undefined;
  if (
    !(await before(deadline, () => allowed(env.LIMIT_THEMES, origin.user.id))) ||
    !(await canBrowse(env, clubs, origin.server?.guild, search ? SEARCH_COST : 1, deadline))
  )
    return { ok: false, reason: "limited" };
  return before(deadline, () => read(catalog), search ? SEARCH_WAIT_MS : LOOKUP_MS);
}

/**
 * Looks up pasted identifiers first, then asks the ranked search for words.
 * The catalog validates ISBN checksums, ASINs and catalog ids. An ordinary
 * ten-letter word looks like an ASIN too, so a miss there still gets a search.
 *
 * @param env - Bindings.
 * @param clubs - Counts the day's questions.
 * @param user - Who asks, used for the limit only.
 * @param guild - Where they ask, used for the limit only.
 * @param text - What to find.
 * @param deadline - Last instant for all reads, Unix milliseconds.
 * @returns The books or why the search couldn't run.
 */
export async function searchCatalog(
  env: Env,
  clubs: Clubs,
  user: string,
  guild: string | undefined,
  text: string,
  deadline: number,
): Promise<SearchResult> {
  const catalog = env.CATALOG;
  if (catalog === undefined) return "unavailable";
  if (!(await before(deadline, () => allowed(env.LIMIT_THEMES, user)))) return "limited";
  const id = catalogIdentifier(text);
  if (id) {
    if (!(await canBrowse(env, clubs, guild, 1, deadline))) return "limited";
    const reply = await before(deadline, () => catalog.find(text), LOOKUP_MS);
    if (isObject(reply) && reply["ok"] === false && reply["reason"] === "invalid") return "invalid";
    const books = readBooks(reply);
    if (books === undefined) return "unavailable";
    if (books.length > 0 || id !== "asin" || /\d/.test(text)) return { books, titlesOnly: false };
  }
  if (!(await canBrowse(env, clubs, guild, SEARCH_COST, deadline))) return "limited";
  const reply = await before(deadline, () => catalog.search(text, SUGGESTIONS), SEARCH_WAIT_MS);
  if (isObject(reply) && reply["ok"] === false) {
    if (reply["reason"] === "invalid") return "invalid";
    // During publication or rollback the base title index may still work.
    // Never discard a field, exclusion or expression to obtain a match.
    if (
      reply["reason"] === "not_loaded" &&
      /^[\p{L}\p{N}\p{M} '’]+$/u.test(text) &&
      !/\b(?:AND|OR|NOT)\b/.test(text)
    ) {
      if (!(await canBrowse(env, clubs, guild, 1, deadline))) return "limited";
      const books = readBooks(
        await before(deadline, () => catalog.suggest(text, SUGGESTIONS), WAIT_MS),
      );
      if (books !== undefined && books.length > 0) return { books, titlesOnly: true };
    }
    return "unavailable";
  }
  const books = readFound(reply);
  return books === undefined ? "unavailable" : { books, titlesOnly: false };
}

/**
 * Books about something.
 *
 * @param env - Bindings.
 * @param clubs - Counts the day's questions.
 * @param user - Who asks.
 * @param guild - The server that asks, if one does.
 * @param text - What about.
 * @param deadline - Last instant for all reads, Unix milliseconds.
 * @param intent - Expand a plain request, follow a title and author, rank a field or list known siblings.
 * @returns The books, the best first, or undefined when the catalog could not
 *   be asked.
 */
export async function searchTheme(
  env: Env,
  clubs: Clubs,
  user: string,
  guild: string | undefined,
  text: string,
  deadline: number,
  intent: "recommend" | "rank" | "siblings" | "related" = "recommend",
): Promise<readonly FoundBook[] | undefined> {
  const catalog = env.CATALOG;
  if (catalog === undefined) return undefined;
  if (!(await before(deadline, () => allowed(env.LIMIT_THEMES, user)))) return undefined;
  const id = catalogIdentifier(text);
  if (id) {
    if (!(await canBrowse(env, clubs, guild, 1, deadline))) return undefined;
    const hits = readBooks(await before(deadline, () => catalog.find(text), LOOKUP_MS));
    if (!hits || hits.length || id !== "asin" || /\d/.test(text))
      return hits?.map((book) => ({ ...book, score: 1, identified: true }));
  }
  if (!(await canBrowse(env, clubs, guild, SEARCH_COST, deadline))) return undefined;
  return readFound(
    await before(
      deadline,
      () =>
        intent === "rank"
          ? catalog.search(text, MAX_BOOKS)
          : catalog.search(
              text,
              MAX_BOOKS,
              intent === "recommend"
                ? { recommend: true }
                : intent === "related"
                  ? { related: true }
                  : { siblings: true },
            ),
      SEARCH_WAIT_MS,
    ),
  );
}

/**
 * Read the work's own metadata without sampling editions. Charge the
 * same daily unit as a detail batch. A slow probe must leave time to
 * resolve ambiguous titles through the normal edition lookup.
 *
 * @param env - Service bindings.
 * @param clubs - Shared daily quota.
 * @param work - The strongest exact title's public catalog ID.
 * @param deadline - Original series deadline in Unix milliseconds.
 * @returns Metadata for that exact work only, if available.
 */
export async function workMetadata(env: Env, clubs: Clubs, work: string, deadline: number) {
  const catalog = env.CATALOG;
  if (!catalog || !isWorkId(work)) return undefined;
  // Give a cold work block extra time only when the field lookup and
  // sibling details still have eight seconds left on the original clock.
  const now = Date.now();
  const budget = Math.max(WAIT_MS, Math.min(4000, deadline - now - 8000));
  const until = Math.min(deadline, now + budget);
  if (!(await before(until, () => clubs.countCall(DAILY_BROWSING)))) return undefined;
  const reply = await before(until, () =>
    catalog.find(work, "series", Math.max(1, until - Date.now())),
  );
  return readDetails(reply)?.get(work);
}

/**
 * What the catalog knows about books.
 *
 * @param env - Bindings.
 * @param clubs - Counts the day's questions.
 * @param works - Work ids, at most {@link MAX_BOOKS}.
 * @param deadline - Last instant for all reads, Unix milliseconds.
 * @param purpose - Recommendations and confirmed series may use more of the original read budget for editions.
 * @returns The details by work id; without the books it could not read.
 */
export async function bookDetails(
  env: Env,
  clubs: Clubs,
  works: readonly string[],
  deadline: number,
  purpose?: "recommend" | "series",
): Promise<ReadonlyMap<string, BookDetails>> {
  const catalog = env.CATALOG;
  if (catalog === undefined || works.length === 0) return new Map();
  if (!(await before(deadline, () => clubs.countCall(DAILY_BROWSING)))) return new Map();
  const reply = await before(
    deadline,
    () => {
      if (!purpose) return catalog.books(works, true);
      const remaining = Math.min(DEFERRED_DETAILS_MS, deadline - Date.now());
      // Reserve the binding round trip. The catalog can spend unused work
      // lookup time on editions, or return the available facts early.
      const budget = Math.max(1, Math.floor(remaining - 1000));
      return catalog.books(works, true, purpose, budget);
    },
    purpose ? DEFERRED_DETAILS_MS : LOOKUP_MS,
  );
  return readDetails(reply) ?? new Map();
}

/**
 * Refresh a visible page without persisting a search or charging for unseen results.
 *
 * @param env - Service bindings.
 * @param clubs - Shared daily quota.
 * @param user - Reader asking for this page.
 * @param works - Up to five public IDs from the signed select.
 * @returns Names and facts for available books, or undefined at a quota.
 */
export async function bookPage(env: Env, clubs: Clubs, user: string, works: readonly string[]) {
  if (!env.CATALOG || !works.length || works.length > SERIES_PAGE || !works.every(isWorkId))
    return undefined;
  if (
    !(await inTime(allowed(env.LIMIT_THEMES, user), WAIT_MS)) ||
    !(await inTime(clubs.countCall(DAILY_BROWSING), WAIT_MS))
  )
    return undefined;
  const reply = await inTime(env.CATALOG.books(works), LOOKUP_MS);
  const details = readDetails(reply);
  return new Map(
    (readBooks(reply) ?? [])
      .filter((book) => works.includes(book.work))
      .map((book) => [book.work, { book, details: details?.get(book.work) }]),
  );
}

/**
 * One recommended book, looked up again by its id.
 *
 * @param env - Bindings.
 * @param clubs - Counts the day's questions.
 * @param user - Who asks.
 * @param work - Its work id.
 * @returns The book and what is known about it, or undefined when a limit is
 *   reached, the catalog is away or no longer has it.
 */
export async function lookUp(
  env: Env,
  clubs: Clubs,
  user: string,
  work: string,
): Promise<{ book: CatalogBook; details: BookDetails | undefined } | undefined> {
  if (env.CATALOG === undefined) return undefined;
  if (!(await allowed(env.LIMIT_THEMES, user))) return undefined;
  if (!(await clubs.countCall(DAILY_BROWSING))) return undefined;
  return within(
    env.CATALOG.books([work]),
    (reply) => {
      const book = readBooks(reply)?.find((one) => one.work === work);
      return book === undefined ? undefined : { book, details: readDetails(reply)?.get(work) };
    },
    LOOKUP_MS,
  );
}
