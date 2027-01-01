// The protocol between a library and this Worker: JSON text messages over
// the WebSocket the library opened. This module holds the types of both
// directions and the sans-IO parser for what a library sends.
//
// A library sends facts (titles, authors, counts), never a ready message,
// and names people and servers only by Discord id. The Worker writes every
// message itself (render.ts).

import { isSelection, isSnowflake } from "./interactions.ts";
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

/**
 * Whether a link is a credential-free public HTTPS address. No local
 * suffixes, literal IP addresses, query strings or fragments cross here.
 *
 * @param value - The proposed URL.
 * @returns Whether a store page or sample may use it.
 */
export function isOfferUrl(value: unknown): value is string {
  if (typeof value !== "string" || value.length > 500 || !URL.canParse(value)) return false;
  const url = new URL(value);
  return (
    url.href === value &&
    url.protocol === "https:" &&
    url.username === "" &&
    url.password === "" &&
    !/[?#]/.test(value) &&
    /^[a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,63}$/.test(url.hostname) &&
    !/\.(?:internal|invalid|local|localhost|lan|home|arpa|intranet|corp|test|onion|localdomain)$/.test(
      url.hostname,
    )
  );
}

/**
 * Whether a patron can be shown a library book link. Only the daemon
 * can establish the configured public origin and verify the holding.
 *
 * @param value - The proposed book URL.
 * @returns Whether the private detail may link to this page.
 */
export function isLibraryUrl(value: unknown): value is string {
  if (!isOfferUrl(value)) return false;
  const url = new URL(value);
  return !url.hostname.endsWith(".example") && /^\/books\/[A-Za-z0-9_-]{1,128}$/.test(url.pathname);
}

/**
 * Accept only a public, credential-free Discover store and product page.
 *
 * @param value - The URL the patron's library supplied for an unheld match.
 * @returns Whether the address is suitable for this reader's private reply.
 */
export function isDiscoverUrl(value: unknown): value is string {
  if (!isOfferUrl(value)) return false;
  const url = new URL(value);
  return (
    !url.hostname.endsWith(".example") &&
    /^\/books\/[A-Za-z0-9_-]{1,128}\/[A-Za-z0-9_-]{1,128}$/.test(url.pathname)
  );
}

/** An edition's confirmed media kind. */
export type Format = "audio" | "ebook" | "print";

/** One book as the bot shows it. */
export interface Book {
  /** Private availability on a fresh recommendation detail only. */
  readonly access?: Suits;
  /** A short-lived sealed selection for this patron. Never a raw library id. */
  readonly workId?: string;
  /** Plain text about the work. */
  readonly description?: string;
  /** The place in the named series, as the source wrote it. */
  readonly seriesPosition?: string;
  /** Known edition formats. */
  readonly formats?: readonly Format[];
  /** Whether this is a holding visible to the patron. Private details only. */
  readonly held?: boolean;
  /** The configured public page of a visible holding. Private details only. */
  readonly libraryUrl?: string;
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

/** A book of the global catalog that a library is asked about. */
export interface AskedBook {
  /** The selected edition's format. Its identifiers must refer to this edition. */
  readonly format?: Format;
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

/** Most books a library is asked about at once. */
export const MAX_ASKED_BOOKS = 48;

/** How a book goes with a patron's taste, as roughly as a club needs it. */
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

/** A quote for the selected edition, for this patron only. */
export interface Offer extends Price {
  /** Storefront name without any account identifiers. */
  readonly store: string;
  /** Whether paying this amount requires a linked account. */
  readonly audience: "public" | "member";
  /** Confirmed redemption cost, never the reader's balance. */
  readonly credits?: number;
  /** When the store quoted this price, in RFC 3339. */
  readonly observedAt?: string;
}

/** One private radar spoke, scaled by the library to a common rim of 1,000. */
export interface RadarAxis {
  /** A scoped display label, never a source work id or profile vector. */
  readonly name: string;
  /** Weight of this interest in the reader's taste. */
  readonly share: number;
  /** Weight of the same interest in the selected book. */
  readonly bookShare: number;
}

/** How one book goes with a patron. */
export interface Suits {
  /** Opaque library selection for saving this unheld book to the linked wishlist. */
  readonly wishlistId?: string;
  /** Only supplied for one reader with a known match. */
  readonly radar?: readonly RadarAxis[];
  /** The library's Discover page for a matched store listing the patron does not hold. */
  readonly discoverUrl?: string;
  /** The configured public page of a visible holding. */
  readonly libraryUrl?: string;
  /** At most six edition-specific quotes for an unheld work. */
  readonly offers?: readonly Offer[];
  /** How well it goes with their taste, 0 to 100; absent when unknown. */
  readonly percent?: number;
  /** Whether their library has it. */
  readonly held: boolean;
  /** The lowest price the library knows for them. */
  readonly price?: Price;
  /** A store's address of an audio sample. */
  readonly sample?: string;
}

/** What the Worker asks a library. */
export type Question =
  /** Add the selected book to the current patron's wishlist. */
  | { readonly kind: "wish"; readonly wishlistId: string }
  /** Look up a private selection, checking the patron's current access again. */
  | { readonly kind: "detail"; readonly workId: string }
  | {
      /** How these books go with this patron's taste, roughly. */
      readonly kind: "tastes";
      /** The books, 1 to {@link MAX_ASKED_BOOKS}. */
      readonly books: readonly AskedBook[];
    }
  | {
      /** How one book goes with this patron, and where they can get it. */
      readonly kind: "suits";
      /** The book. */
      readonly book: AskedBook;
    }
  | {
      /** Search the books this patron may see. */
      readonly kind: "search";
      /** Include fresh ownership for the first work on a private lookup only. */
      readonly withAccess?: true;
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
      /** Someone confirmed a server code. May the server be paired? */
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
      /** How the books go with the patron's taste. */
      readonly kind: "tastes";
      /** One for each book asked about, in the same order. */
      readonly books: readonly Taste[];
    }
  | ({
      /** How one book goes with the patron. */
      readonly kind: "suits";
    } & Suits)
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

/** Every {@link Taste}. */
const TASTES: readonly string[] = ["likely", "neutral", "unlikely", "unknown"] satisfies Taste[];

/** Highest price accepted, in minor units. */
const MAX_AMOUNT = 100_000_000;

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
  if (!isOfferUrl(value) || value.length > MAX_COVER) return false;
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
 * @param personal - Whether the response is private to a patron.
 * @returns The book, or undefined without a title or with bad authors.
 */
function parseBook(value: unknown, personal: boolean): Book | undefined {
  if (!isObject(value)) return undefined;
  const { title, authors, narrators, series, minutes, cover } = value;
  if (!isText(title) || !isNames(authors, MAX_AUTHORS)) return undefined;
  const { workId, description, formats, seriesPosition, held, libraryUrl, access } = value;
  const parsed = personal && isObject(access) ? parseSuits(access) : undefined;
  // Keep the holding as authority. An embedded match may add a score but
  // cannot introduce a second link or revive offers after acquisition.
  const offer =
    held !== true
      ? parsed
      : parsed?.held && parsed.percent !== undefined
        ? { held: true, percent: parsed.percent, ...(parsed.radar ? { radar: parsed.radar } : {}) }
        : undefined;
  const media =
    Array.isArray(formats) && formats.length <= 3
      ? formats.filter(
          (item): item is Format => item === "audio" || item === "ebook" || item === "print",
        )
      : [];
  return {
    title,
    authors,
    ...(personal && isSelection(workId) ? { workId } : {}),
    ...(personal &&
    typeof description === "string" &&
    description.length <= 3000 &&
    VISIBLE.test(description)
      ? { description }
      : {}),
    ...(personal && media.length ? { formats: [...new Set(media)] } : {}),
    ...(personal && isText(series) && isText(seriesPosition) ? { seriesPosition } : {}),
    ...(personal && typeof held === "boolean" ? { held } : {}),
    ...(offer ? { access: offer } : {}),
    ...(personal && held === true && isLibraryUrl(libraryUrl) ? { libraryUrl } : {}),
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
 * @param personal - Never forward private details in an announcement.
 * @returns The list, or undefined.
 */
function parseBooks(json: Record<string, unknown>, personal: boolean): BookList | undefined {
  const { books, more } = json;
  if (!Array.isArray(books) || books.length > MAX_BOOKS) return undefined;
  if (typeof more !== "number" || !Number.isSafeInteger(more) || more < 0) return undefined;
  const out: Book[] = [];
  for (const value of books as unknown[]) {
    const book = parseBook(value, personal);
    if (book === undefined) return undefined;
    out.push(book);
  }
  return { books: out, more };
}

/**
 * Whether a value is the address of a store's page or sample that a person
 * may be shown. Their own library names it and only they see it, so any
 * server will do.
 *
 * @param value - Candidate.
 * @returns True for an `https` address, spelled as a browser would, without
 *   a name or a password in it.
 */
export function isLink(value: unknown): value is string {
  if (typeof value !== "string" || value.length > MAX_COVER || !URL.canParse(value)) return false;
  const url = new URL(value);
  const signedIn = url.username !== "" || url.password !== "";
  return url.href === value && url.protocol === "https:" && !signedIn;
}

/**
 * Reads a price.
 *
 * @param value - Candidate.
 * @returns The price, or undefined.
 */
function parsePrice(value: unknown): Price | undefined {
  if (!isObject(value)) return undefined;
  const { amount, currency, url } = value;
  if (typeof amount !== "number" || !Number.isSafeInteger(amount)) return undefined;
  if (amount < 0 || amount > MAX_AMOUNT) return undefined;
  if (typeof currency !== "string" || !/^[A-Z]{3}$/.test(currency)) return undefined;
  return { amount, currency, ...(isOfferUrl(url) ? { url } : {}) };
}

/**
 * Reads a store quote without treating an unlabeled offer as a member price.
 *
 * @param value - A quote for the selected edition.
 * @returns A confirmed price and any usable optional facts.
 */
function parseOffer(value: unknown): Offer | undefined {
  if (!isObject(value)) return undefined;
  const price = parsePrice(value);
  const { store, audience, credits, observedAt } = value;
  if (!price || !isText(store) || (audience !== "public" && audience !== "member"))
    return undefined;
  return {
    ...price,
    store,
    audience,
    ...(audience === "member" &&
    typeof credits === "number" &&
    Number.isSafeInteger(credits) &&
    credits > 0 &&
    credits <= 100
      ? { credits }
      : {}),
    ...(typeof observedAt === "string" &&
    /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{1,9})?(?:Z|[+-]\d\d:\d\d)$/.test(observedAt) &&
    Number.isFinite(Date.parse(observedAt))
      ? { observedAt }
      : {}),
  };
}

/** A normalized radar radius in thousandths of the drawing radius. */
function radius(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 && value <= 1000;
}

/** Reject the whole shape if a spoke is invalid. Omitting one would rotate the others. */
function readRadar(raw: unknown): RadarAxis[] | undefined {
  if (!Array.isArray(raw) || raw.length < 1 || raw.length > 6) return undefined;
  const axes: RadarAxis[] = [];
  for (const part of raw as unknown[]) {
    if (!isObject(part)) return undefined;
    const { name, share, bookShare } = part;
    if (
      typeof name !== "string" ||
      !name.trim() ||
      name.length > 64 ||
      new TextEncoder().encode(name).length > 64 ||
      /[\p{Cc}\p{Cs}\p{Cf}\p{Zl}\p{Zp}]/u.test(name) ||
      !radius(share) ||
      !radius(bookShare)
    )
      return undefined;
    axes.push({ name: name.trim(), share, bookShare });
  }
  return axes;
}

/**
 * Reads how one book goes with a patron. What a library may leave out and
 * gets wrong is dropped, as in {@link parseBook}.
 *
 * @param json - The answer.
 * @returns What it says, or undefined when it does not say whether the
 *   library has the book.
 */
function parseSuits(json: Record<string, unknown>): Suits | undefined {
  const { percent, held, sample } = json;
  if (typeof held !== "boolean") return undefined;
  const price = held ? undefined : parsePrice(json["price"]);
  const { libraryUrl, discoverUrl, wishlistId } = json;
  const raw = json["offers"];
  const offers =
    !held && Array.isArray(raw) && raw.length <= 6
      ? raw.map(parseOffer).filter((offer) => offer !== undefined)
      : [];
  const known = Number.isInteger(percent) && Number(percent) >= 0 && Number(percent) <= 100;
  const radar = known ? readRadar(json["radar"]) : undefined;
  return {
    ...(known ? { percent: Number(percent) } : {}),
    ...(radar ? { radar } : {}),
    held,
    ...(held && isLibraryUrl(libraryUrl) ? { libraryUrl } : {}),
    ...(!held && isSelection(wishlistId) ? { wishlistId } : {}),
    ...(!held && isDiscoverUrl(discoverUrl) ? { discoverUrl } : {}),
    ...(offers.length > 0 ? { offers } : {}),
    ...(price === undefined ? {} : { price }),
    ...(isOfferUrl(sample) ? { sample } : {}),
  };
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
      const list = parseBooks(value, true);
      return list === undefined ? undefined : { kind: "books", ...list };
    }
    case "tastes": {
      const books = value["books"];
      return Array.isArray(books) &&
        books.length <= MAX_ASKED_BOOKS &&
        books.every((one) => typeof one === "string" && TASTES.includes(one))
        ? { kind: "tastes", books: books as Taste[] }
        : undefined;
    }
    case "suits": {
      const suits = parseSuits(value);
      return suits === undefined ? undefined : { kind: "suits", ...suits };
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
      const list = parseBooks(json, false);
      if (list === undefined || list.books.length === 0 || !isSnowflake(json["guild"]))
        return undefined;
      return { type, id, guild: json["guild"], ...list };
    }
    default:
      return undefined;
  }
}
