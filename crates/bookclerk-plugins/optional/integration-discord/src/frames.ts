/**
 * The protocol with the hosted bot: JSON text messages over the WebSocket
 * this plugin opened. This is the library's side of `tools/discord/frames.ts`;
 * a test sends everything written here through the bot's own parser.
 *
 * The parser is sans-IO, so the fuzz test drives the code the plugin runs.
 */

/** The WebSocket subprotocol, with the protocol's version. */
export const PROTOCOL = "bookclerk-discord.v1";

/** The heartbeat, which the host sends while the plugin sleeps. */
export const PING = '{"type":"ping"}';

/** What the bot answers {@link PING} with. */
export const PONG = '{"type":"pong"}';

/** Largest message either side reads, in UTF-16 code units. */
export const MAX_FRAME = 16 * 1024;

/** Most books in one answer or post. */
export const MAX_BOOKS = 10;

/** The image servers the bot shows covers from; a test compares the lists. */
export const COVER_HOSTS: readonly string[] = [
  "assets.hardcover.app",
  "covers.libro.fm",
  "covers.openlibrary.org",
  "img.chirpbooks.com",
  "m.media-amazon.com",
  "www.graphicaudio.net",
];

/** One book as the bot shows it. */
export interface Book {
  /** The title. */
  readonly title: string;
  /** Author names, at most five. */
  readonly authors: readonly string[];
  /** Narrator names, at most five. */
  readonly narrators?: readonly string[];
  /** The series, with the book's place in it. */
  readonly series?: string;
  /** Running time in minutes. */
  readonly minutes?: number;
  /** Address of its cover, on one of {@link COVER_HOSTS}. */
  readonly cover?: string;
}

/** Books, and how many more there are. */
export interface BookList {
  /** The books, at most {@link MAX_BOOKS}. */
  readonly books: readonly Book[];
  /** How many more there are. */
  readonly more: number;
}

/** A book of the global catalog that the bot asks about. */
export interface AskedBook {
  /** Its title. */
  readonly title: string;
  /** Who wrote it, comma-separated. */
  readonly authors?: string;
  /** Its series, comma-separated. */
  readonly series?: string;
  /** Its genres, comma-separated. */
  readonly genres?: string;
  /** The start of its description. */
  readonly description?: string;
  /** An ASIN of an audiobook of it. */
  readonly asin?: string;
  /** An ISBN of an audiobook of it. */
  readonly isbn?: string;
}

/** Most books the bot asks about at once, as many as the host compares. */
export const MAX_ASKED_BOOKS = 48;

/**
 * How a book goes with a patron's taste, as roughly as a club needs it. The
 * percentage itself is sent only to the patron.
 */
export type Taste = "likely" | "neutral" | "unlikely" | "unknown";

/** What a book costs in a store. */
export interface Price {
  /** The amount in minor units of the currency; 0 is free. */
  readonly amount: number;
  /** ISO 4217 code. */
  readonly currency: string;
  /** The store's page of the book. */
  readonly url?: string;
}

/** How one book goes with a patron. */
export interface Suits {
  /** How well it goes with their taste, 0 to 100; absent when unknown. */
  readonly percent?: number;
  /** Whether the library has it. */
  readonly held: boolean;
  /** The lowest price known for them. */
  readonly price?: Price;
  /** A store's address of an audio sample. */
  readonly sample?: string;
}

/** Why the library did not do what a person asked. */
export type Refusal = "not_linked" | "not_allowed" | "expired" | "failed";

/** The library's answer to a question. */
export type Answer =
  | ({ readonly kind: "books" } & BookList)
  | { readonly kind: "tastes"; readonly books: readonly Taste[] }
  | ({ readonly kind: "suits" } & Suits)
  | { readonly kind: "done" }
  | { readonly kind: "refused"; readonly reason: Refusal };

/** What the bot asks. */
export type Question =
  | { readonly kind: "search"; readonly query: string }
  | { readonly kind: "recommend" }
  /** How these books go with the patron's taste, for a book club. */
  | { readonly kind: "tastes"; readonly books: readonly AskedBook[] }
  /** How one book goes with the patron, for the patron. */
  | { readonly kind: "suits"; readonly book: AskedBook }
  | {
      /** Someone confirmed a patron's code: may they be linked? */
      readonly kind: "link";
      /** SHA-256 of the code. */
      readonly code: string;
      /** What they are called on Discord. */
      readonly name: string;
    }
  | {
      /** Someone who manages a server confirmed the library's code. */
      readonly kind: "pair";
      /** SHA-256 of the code. */
      readonly code: string;
      /** The server. */
      readonly guild: string;
    };

/** A message from the bot. */
export type FromBot =
  | {
      /** A question, answered with the same nonce. */
      readonly type: "ask";
      /** Names the question. */
      readonly nonce: string;
      /** Discord id of the person asking. */
      readonly user: string;
      /** The question. */
      readonly question: Question;
    }
  /** The person ended their link on Discord. */
  | { readonly type: "unlinked"; readonly user: string }
  /** The server was disconnected on Discord. */
  | { readonly type: "unpaired"; readonly guild: string }
  /** A request was carried out. */
  | { readonly type: "done"; readonly id: string }
  /** A request was refused. */
  | { readonly type: "refused"; readonly id: string; readonly reason: RequestRefusal }
  /** An answer came too late, so it changed nothing on the bot's side. */
  | { readonly type: "late"; readonly nonce: string }
  /** The bot could not read a message. */
  | { readonly type: "unreadable" };

/** Why the bot refused a request. */
export type RequestRefusal = "code" | "not_paired" | "forbidden" | "later";

/** Every {@link RequestRefusal}. */
const REFUSALS: readonly string[] = [
  "code",
  "not_paired",
  "forbidden",
  "later",
] satisfies RequestRefusal[];

/** A message to the bot. */
export type ToBot =
  | { readonly type: "hello"; readonly name: string }
  | {
      readonly type: "code";
      readonly id: string;
      readonly kind: "patron" | "server";
      readonly hash: string;
    }
  | { readonly type: "answer"; readonly nonce: string; readonly answer: Answer }
  | ({ readonly type: "added"; readonly id: string; readonly guild: string } & BookList);

/**
 * Whether a value names a request or a question.
 *
 * @param value - Candidate.
 * @returns True for 1 to 32 base64url characters.
 */
function isId(value: unknown): value is string {
  return typeof value === "string" && /^[A-Za-z0-9_-]{1,32}$/.test(value);
}

/**
 * Whether a value is a Discord id.
 *
 * @param value - Candidate.
 * @returns True for a decimal number of 1 to 20 digits.
 */
function isSnowflake(value: unknown): value is string {
  return typeof value === "string" && /^[0-9]{1,20}$/.test(value);
}

/**
 * Whether a value is the SHA-256 of a code.
 *
 * @param value - Candidate.
 * @returns True for 43 base64url characters; the host checks the rest.
 */
export function isCodeHash(value: unknown): value is string {
  return typeof value === "string" && /^[A-Za-z0-9_-]{43}$/.test(value);
}

/**
 * Whether a value is a JSON object.
 *
 * @param value - Parsed JSON.
 * @returns True for an object that is no array.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Reads a book the bot asks about.
 *
 * @param value - Candidate.
 * @returns The book, or `undefined` without a title or with a field that is
 *   no text.
 */
function parseAsked(value: unknown): AskedBook | undefined {
  if (!isObject(value) || typeof value["title"] !== "string" || value["title"] === "")
    return undefined;
  const book: Record<string, string> & { title: string } = { title: value["title"] };
  for (const field of ["authors", "series", "genres", "description", "asin", "isbn"]) {
    const text = value[field];
    if (text === undefined) continue;
    if (typeof text !== "string") return undefined;
    book[field] = text;
  }
  return book;
}

/**
 * Reads the books the bot asks about.
 *
 * @param value - Candidate.
 * @returns The books, or `undefined` when there are none, too many or one
 *   cannot be read.
 */
function parseAskedBooks(value: unknown): AskedBook[] | undefined {
  if (!Array.isArray(value) || value.length === 0 || value.length > MAX_ASKED_BOOKS)
    return undefined;
  const books: AskedBook[] = [];
  for (const one of value as unknown[]) {
    const book = parseAsked(one);
    if (book === undefined) return undefined;
    books.push(book);
  }
  return books;
}

/**
 * Reads a question.
 *
 * @param value - The `question` object.
 * @returns The question, or `undefined`.
 */
function parseQuestion(value: unknown): Question | undefined {
  if (!isObject(value)) return undefined;
  const { kind, query, code, name, guild } = value;
  switch (kind) {
    case "search":
      return typeof query === "string" ? { kind, query } : undefined;
    case "recommend":
      return { kind };
    case "tastes": {
      const books = parseAskedBooks(value["books"]);
      return books === undefined ? undefined : { kind, books };
    }
    case "suits": {
      const book = parseAsked(value["book"]);
      return book === undefined ? undefined : { kind, book };
    }
    case "link":
      return isCodeHash(code) && typeof name === "string" ? { kind, code, name } : undefined;
    case "pair":
      return isCodeHash(code) && isSnowflake(guild) ? { kind, code, guild } : undefined;
    default:
      return undefined;
  }
}

/**
 * Reads one message from the bot.
 *
 * @param text - The message.
 * @returns The message, or `undefined` for one that is malformed or unknown,
 *   such as one a newer bot sends.
 */
export function parseFrame(text: string): FromBot | undefined {
  if (text.length > MAX_FRAME) return undefined;
  let json: unknown;
  try {
    json = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (!isObject(json)) return undefined;
  const { type, nonce, user, guild, id, reason } = json;
  switch (type) {
    case "ask": {
      const question = parseQuestion(json["question"]);
      return question !== undefined && isId(nonce) && isSnowflake(user)
        ? { type, nonce, user, question }
        : undefined;
    }
    case "unlinked":
      return isSnowflake(user) ? { type, user } : undefined;
    case "unpaired":
      return isSnowflake(guild) ? { type, guild } : undefined;
    case "done":
      return isId(id) ? { type, id } : undefined;
    case "refused":
      return isId(id) && typeof reason === "string" && REFUSALS.includes(reason)
        ? { type, id, reason: reason as RequestRefusal }
        : undefined;
    case "late":
      return isId(nonce) ? { type, nonce } : undefined;
    case "unreadable":
      return { type };
    default:
      return undefined;
  }
}

/**
 * Counts books instead of naming them until the message fits. Books with
 * many long names can be too much for one message together, never alone.
 *
 * @param frame - The message.
 * @param list - Its books.
 * @param rebuild - Makes the message with fewer books.
 * @returns The message's text.
 */
function fitting(frame: ToBot, list: BookList, rebuild: (list: BookList) => ToBot): string {
  let text = JSON.stringify(frame);
  for (let kept = list.books.length - 1; text.length > MAX_FRAME && kept > 0; kept--) {
    const more = list.more + list.books.length - kept;
    text = JSON.stringify(rebuild({ books: list.books.slice(0, kept), more }));
  }
  return text;
}

/**
 * Writes a message to the bot.
 *
 * @param frame - The message.
 * @returns Its text, at most {@link MAX_FRAME} long; books that do not fit
 *   are only counted.
 */
export function write(frame: ToBot): string {
  if (frame.type === "added") return fitting(frame, frame, (list) => ({ ...frame, ...list }));
  if (frame.type === "answer" && frame.answer.kind === "books") {
    const { nonce, answer } = frame;
    return fitting(frame, answer, (list) => ({
      type: "answer",
      nonce,
      answer: { kind: "books", ...list },
    }));
  }
  return JSON.stringify(frame);
}
