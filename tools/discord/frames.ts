// The protocol between a library and this Worker: JSON text messages over
// the WebSocket the library opened. This module holds the types of both
// directions and the sans-IO parser for what a library sends.
//
// A library sends facts (titles, authors, counts), never a ready message,
// and names people and servers only by Discord id. The Worker writes every
// message itself (render.ts).

import { isSnowflake } from "./interactions.ts";
import { isBase64Url, isObject, parseLibraryName } from "./library-key.ts";

/** Version of this protocol, and the WebSocket subprotocol that names it. */
export const PROTOCOL = "bookclerk-discord.v1";

/** Largest message accepted from a library, in UTF-16 code units. */
export const MAX_FRAME = 16 * 1024;

/** Most books in one answer or post. */
export const MAX_BOOKS = 10;

/** Most authors per book. */
export const MAX_AUTHORS = 5;

/** Most narrators per book. */
export const MAX_NARRATORS = 5;

/** Longest title, name or series accepted, in UTF-16 code units. */
export const MAX_TEXT = 300;

/** Longest cover address accepted, in UTF-16 code units. */
export const MAX_COVER = 500;

/** Longest running time accepted, in minutes. */
export const MAX_MINUTES = 100_000;

/**
 * Where a cover may come from: the image servers of the stores and catalogs
 * Bookclerk reads. A library can name no other picture, so a paired channel
 * never shows one that anybody uploaded.
 */
export const COVER_HOSTS: readonly string[] = [
  "assets.hardcover.app",
  "covers.libro.fm",
  "covers.openlibrary.org",
  "img.chirpbooks.com",
  "m.media-amazon.com",
  "www.graphicaudio.net",
];

/** The library's heartbeat, answered without waking the object. */
export const PING = '{"type":"ping"}';

/** The answer to {@link PING}. */
export const PONG = '{"type":"pong"}';

/** One book as the bot shows it. */
export interface Book {
  /** The title. */
  readonly title: string;
  /** Author names, possibly none. */
  readonly authors: readonly string[];
  /** Narrator names. */
  readonly narrators?: readonly string[];
  /** The series, with the book's place in it. */
  readonly series?: string;
  /** Running time in minutes. */
  readonly minutes?: number;
  /** Address of its cover, on one of {@link COVER_HOSTS}. */
  readonly cover?: string;
}

/** A list of books, and how many more there are. */
export interface BookList {
  /** The books shown. */
  readonly books: readonly Book[];
  /** Matching books beyond those listed. */
  readonly more: number;
}

/** What the Worker asks a library. */
export type Question =
  | {
      /** Search the books this patron may see. */
      readonly kind: "search";
      /** What they typed. */
      readonly query: string;
    }
  | {
      /** This patron's recommendations. */
      readonly kind: "recommend";
    }
  | {
      /** The person confirmed a patron's code: may they be linked? */
      readonly kind: "link";
      /** SHA-256 of the code the library registered. */
      readonly code: string;
      /** The person's name on Discord, to show in Bookclerk. */
      readonly name: string;
    }
  | {
      /** A server manager confirmed a server code: may it be paired? */
      readonly kind: "pair";
      /** SHA-256 of the code the library registered. */
      readonly code: string;
      /** The server. */
      readonly guild: string;
    };

/** A message from the Worker to a library. */
export type ToLibrary =
  | {
      /** A question. The library answers with the same nonce. */
      readonly type: "ask";
      /** Names this question. */
      readonly nonce: string;
      /** Discord id of the person asking. */
      readonly user: string;
      /** The question. */
      readonly question: Question;
    }
  | {
      /** The person unlinked from Discord. */
      readonly type: "unlinked";
      /** Their Discord id. */
      readonly user: string;
    }
  | {
      /** The server is no longer paired. */
      readonly type: "unpaired";
      /** The server. */
      readonly guild: string;
    }
  | {
      /** A request was carried out. */
      readonly type: "done";
      /** The request's id. */
      readonly id: string;
    }
  | {
      /** A request was refused. */
      readonly type: "refused";
      /** The request's id. */
      readonly id: string;
      /** Why. */
      readonly reason: RequestRefusal;
    }
  | {
      /** An answer that came too late: nothing was linked, paired or shown. */
      readonly type: "late";
      /** The question's nonce. */
      readonly nonce: string;
    }
  | {
      /** A message that could not be read. */
      readonly type: "unreadable";
    };

/** Why a library's request was refused. */
export type RequestRefusal =
  /** The code is in use, or the library has too many waiting. */
  | "code"
  /** The server is not paired with this library, or no longer exists. */
  | "not_paired"
  /** The bot may not post in the channel. */
  | "forbidden"
  /** Too many posts, or Discord is busy: try again later. */
  | "later";

/** Why a library did not do what a person asked. */
export type AnswerRefusal =
  /** The library does not know this person: the link is gone. */
  | "not_linked"
  /** The patron may not do this. */
  | "not_allowed"
  /** The code is unknown to the library or has run out. */
  | "expired"
  /** It went wrong. */
  | "failed";

/** A library's answer to a question. */
export type Answer =
  | ({
      /** Books. */
      readonly kind: "books";
    } & BookList)
  | {
      /** Agreed to a link or a pairing. */
      readonly kind: "done";
    }
  | {
      /** Refused. */
      readonly kind: "refused";
      /** Why. */
      readonly reason: AnswerRefusal;
    };

/** A message from a library to the Worker. */
export type FromLibrary =
  | {
      /** The library's current name. */
      readonly type: "hello";
      /** The name. */
      readonly name: string;
    }
  | {
      /** Registers a linking code. */
      readonly type: "code";
      /** Names this request. */
      readonly id: string;
      /** Whom the code is for. */
      readonly kind: CodeKind;
      /** SHA-256 of the code, base64url. */
      readonly hash: string;
    }
  | {
      /** Answers a question. */
      readonly type: "answer";
      /** The question's nonce. */
      readonly nonce: string;
      /** The answer. */
      readonly answer: Answer;
    }
  | {
      /** Ends a person's link. */
      readonly type: "unlink";
      /** Names this request. */
      readonly id: string;
      /** Discord id. */
      readonly user: string;
    }
  | {
      /** Ends a server's pairing. */
      readonly type: "unpair";
      /** Names this request. */
      readonly id: string;
      /** Server id. */
      readonly guild: string;
    }
  | ({
      /** Posts recently added books in a paired server's channel. */
      readonly type: "added";
      /** Names this request, and keeps a repeat from posting twice. */
      readonly id: string;
      /** Server id. */
      readonly guild: string;
    } & BookList);

/** What a code links: a patron to a person, or a library to a server. */
export type CodeKind = "patron" | "server";

/** Something other than spaces, control and format characters. */
const VISIBLE = /[^\p{Cc}\p{Cf}\p{Cs}\p{Z}]/u;

/** Refusals an answer may carry. */
const ANSWER_REFUSALS: readonly string[] = [
  "not_linked",
  "not_allowed",
  "expired",
  "failed",
] satisfies AnswerRefusal[];

/**
 * Whether a value is a request id.
 *
 * @param value - Candidate.
 * @returns True for 1 to 32 base64url characters.
 */
function isRequestId(value: unknown): value is string {
  return typeof value === "string" && /^[A-Za-z0-9_-]{1,32}$/.test(value);
}

/**
 * Whether a value is text the bot may show.
 *
 * @param value - Candidate.
 * @returns True for a string with something visible in it, within bounds.
 */
function isText(value: unknown): value is string {
  return typeof value === "string" && value.length <= MAX_TEXT && VISIBLE.test(value);
}

/**
 * Whether a value is a list of names the bot may show.
 *
 * @param value - Candidate.
 * @param max - Most names.
 * @returns True for a list within bounds, also an empty one.
 */
function isNames(value: unknown, max: number): value is string[] {
  return Array.isArray(value) && value.length <= max && value.every(isText);
}

/**
 * Whether a value is the address of a cover the bot may show.
 *
 * @param value - Candidate.
 * @returns True for an `https` address, spelled as a browser would, on one
 *   of {@link COVER_HOSTS}.
 */
export function isCover(value: unknown): value is string {
  if (typeof value !== "string" || value.length > MAX_COVER || !URL.canParse(value)) return false;
  const url = new URL(value);
  return (
    url.href === value && url.origin === `https://${url.hostname}` && COVER_HOSTS.includes(url.host)
  );
}

/**
 * Reads one book. What a library may leave out and gets wrong is dropped
 * rather than refused: a post without its cover beats no post.
 *
 * @param value - The book.
 * @returns The book, or undefined without a title or with bad authors.
 */
function parseBook(value: unknown): Book | undefined {
  if (!isObject(value)) return undefined;
  const { title, authors, narrators, series, minutes, cover } = value;
  if (!isText(title) || !isNames(authors, MAX_AUTHORS)) return undefined;
  return {
    title,
    authors,
    ...(isNames(narrators, MAX_NARRATORS) && narrators.length > 0 ? { narrators } : {}),
    ...(isText(series) ? { series } : {}),
    ...(typeof minutes === "number" &&
    Number.isSafeInteger(minutes) &&
    minutes > 0 &&
    minutes <= MAX_MINUTES
      ? { minutes }
      : {}),
    ...(isCover(cover) ? { cover } : {}),
  };
}

/**
 * Reads a list of books.
 *
 * @param json - The object with `books` and `more`.
 * @returns The list, or undefined.
 */
function parseBooks(json: Record<string, unknown>): BookList | undefined {
  const { books, more } = json;
  if (!Array.isArray(books) || books.length > MAX_BOOKS) return undefined;
  if (typeof more !== "number" || !Number.isSafeInteger(more) || more < 0) return undefined;
  const out: Book[] = [];
  for (const value of books as unknown[]) {
    const book = parseBook(value);
    if (book === undefined) return undefined;
    out.push(book);
  }
  return { books: out, more };
}

/**
 * Reads an answer.
 *
 * @param value - The `answer` object.
 * @returns The answer, or undefined.
 */
function parseAnswer(value: unknown): Answer | undefined {
  if (!isObject(value)) return undefined;
  switch (value["kind"]) {
    case "books": {
      const list = parseBooks(value);
      return list === undefined ? undefined : { kind: "books", ...list };
    }
    case "done":
      return { kind: "done" };
    case "refused": {
      const reason = value["reason"];
      return typeof reason === "string" && ANSWER_REFUSALS.includes(reason)
        ? { kind: "refused", reason: reason as AnswerRefusal }
        : undefined;
    }
    default:
      return undefined;
  }
}

/**
 * Parses one message from a library.
 *
 * @param text - The message.
 * @returns The message, or undefined when it is malformed or unknown.
 */
export function parseFrame(text: string): FromLibrary | undefined {
  if (text.length > MAX_FRAME) return undefined;
  let json: unknown;
  try {
    json = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (!isObject(json)) return undefined;
  const { type, id } = json;
  if (type === "hello") {
    const name = parseLibraryName(json["name"]);
    return name === undefined ? undefined : { type, name };
  }
  if (type === "answer") {
    const nonce = json["nonce"];
    const answer = parseAnswer(json["answer"]);
    if (!isRequestId(nonce) || answer === undefined) return undefined;
    return { type, nonce, answer };
  }
  if (!isRequestId(id)) return undefined;
  switch (type) {
    case "code": {
      const { kind, hash } = json;
      if (kind !== "patron" && kind !== "server") return undefined;
      if (typeof hash !== "string" || !isBase64Url(hash, 32)) return undefined;
      return { type, id, kind, hash };
    }
    case "unlink":
      return isSnowflake(json["user"]) ? { type, id, user: json["user"] } : undefined;
    case "unpair":
      return isSnowflake(json["guild"]) ? { type, id, guild: json["guild"] } : undefined;
    case "added": {
      const list = parseBooks(json);
      if (list === undefined || list.books.length === 0 || !isSnowflake(json["guild"]))
        return undefined;
      return { type, id, guild: json["guild"], ...list };
    }
    default:
      return undefined;
  }
}
