/**
 * What the global catalog's routes take and answer
 * (docs/adr/global-catalog.md): identifier normalization and index keys,
 * catalog ids, the sign-in text, and the parsers of the answers.
 *
 * Everything here is a function over values with no I/O, so the unit tests,
 * the fuzz test and the plugin drive the same code. The module names no SDK
 * type, so the catalog service's own tests can import it and check both
 * sides against each other (`tools/catalog/plugin-contract.test.ts`).
 */

/** Origin of the catalog service; the only host `plugin.toml` declares. */
export const ORIGIN = "https://api.bookclerk.app";

/** Paths of the routes the plugin calls. */
export const PATHS = {
  session: "/catalog/v1/session",
  search: "/catalog/v1/search",
  lookup: "/catalog/v1/lookup",
  records: "/catalog/v1/records",
} as const;

/** Most prefixes one request may carry. */
export const MAX_PREFIXES = 50;

/** Leading zero bits the sign-in text's hash needs. */
export const SESSION_WORK_BITS = 18;

/** Hex digits of a prefix: 20 bits of a 128-bit key or id. */
const PREFIX_DIGITS = 5;

/** Most characters kept of one text. */
export const MAX_TEXT = 8000;

/** Most bytes kept of a plot or biography; the service keeps at most 32 KiB. */
export const MAX_ARTICLE_BYTES = 32 * 1024;

/** Most entries kept of one list. */
export const MAX_ITEMS = 64;

/** Most characters of a genre, publisher or other short label. */
export const MAX_LABEL = 200;

/** Longest recording read, in seconds: about 69 days, as the service's claims allow. */
const MAX_SECONDS = 6_000_000;

/** The one licence plots and biographies come under. */
export const ARTICLE_LICENCE = "CC-BY-SA-4.0";

/** A failure the host understands. */
export class ProviderFailure extends Error {
  /** The host error code. */
  readonly code: "unavailable" | "rate_limited";

  /** Milliseconds the catalog asked to wait, for `rate_limited`. */
  readonly retryAfterMs: number | undefined;

  /**
   * Creates a failure.
   *
   * @param code - The host error code.
   * @param message - What went wrong, for the log.
   * @param retryAfterMs - Milliseconds to wait before asking again.
   */
  constructor(code: "unavailable" | "rate_limited", message: string, retryAfterMs?: number) {
    super(message);
    this.name = "ProviderFailure";
    this.code = code;
    this.retryAfterMs = retryAfterMs;
  }
}

/** Identifier schemes the plugin asks by, with the scheme codes index rows carry. */
export const SCHEMES = { isbn: 1, olid: 4, asin: 5 } as const;

/**
 * Scheme codes of the rows of other sources' own ids, by what the id names.
 * One label may name both (Goodreads numbers books and works apart), so a
 * row is found by its code as well as its key.
 */
export const SOURCE_SCHEMES = { edition: 6, work: 9 } as const;

/** Label of the source whose audio editions the plugin reports. */
export const LIBRIVOX = "librivox";

/** A normalized identifier, spelled as the catalog's index keys spell it. */
export type IndexedId =
  | {
      /** Its scheme. */
      readonly scheme: keyof typeof SCHEMES;
      /** Its one normalized spelling. */
      readonly value: string;
    }
  | {
      /** Another source's own id. */
      readonly scheme: "source";
      /** What it names. */
      readonly level: keyof typeof SOURCE_SCHEMES;
      /** The source's label and the id, `label:value`. */
      readonly value: string;
    };

/**
 * The scheme code of the index rows that hold an identifier's key.
 *
 * @param id - A normalized identifier.
 * @returns The code.
 */
export function schemeCode(id: IndexedId): number {
  return id.scheme === "source" ? SOURCE_SCHEMES[id.level] : SCHEMES[id.scheme];
}

/**
 * ISBN-13 check digit.
 *
 * @param digits - At least 12 ASCII digits; the first 12 are read.
 * @returns The check digit.
 */
function isbn13Check(digits: string): string {
  let sum = 0;
  for (let i = 0; i < 12; i++) sum += Number(digits.charAt(i)) * (i % 2 === 0 ? 1 : 3);
  return String((10 - (sum % 10)) % 10);
}

/**
 * Normalizes an ISBN-10 or ISBN-13 to ISBN-13, checking its check digit.
 *
 * @param raw - Untrusted text; hyphens and spaces are ignored.
 * @returns The ISBN-13, or `undefined` when it is not a valid ISBN.
 */
export function normalizeIsbn(raw: string): string | undefined {
  const s = raw.replace(/[\s-]/g, "").toUpperCase();
  if (/^97[89]\d{10}$/.test(s)) return isbn13Check(s) === s.charAt(12) ? s : undefined;
  if (!/^\d{9}[\dX]$/.test(s)) return undefined;
  let sum = 0;
  for (let i = 0; i < 10; i++) {
    const c = s.charAt(i);
    sum += (c === "X" ? 10 : Number(c)) * (10 - i);
  }
  if (sum % 11 !== 0) return undefined;
  const body = `978${s.slice(0, 9)}`;
  return body + isbn13Check(body);
}

/**
 * Normalizes an ASIN: ten upper-case letters or digits.
 *
 * @param raw - Untrusted text.
 * @returns The ASIN, or `undefined`.
 */
export function normalizeAsin(raw: string): string | undefined {
  const s = raw.trim();
  return /^[A-Za-z0-9]{10}$/.test(s) ? s.toUpperCase() : undefined;
}

/**
 * Normalizes an Open Library id of one kind.
 *
 * @param raw - Untrusted text, in any letter case.
 * @param kind - `M` for an edition, `W` for a work, `A` for an author.
 * @returns The id such as `OL1M`, or `undefined`.
 */
export function normalizeOlid(raw: string, kind: "M" | "W" | "A"): string | undefined {
  const s = raw.trim();
  if (!/^[Oo][Ll][1-9][0-9]{0,9}[MWAmwa]$/.test(s)) return undefined;
  const id = s.toUpperCase();
  return id.endsWith(kind) ? id : undefined;
}

/**
 * Normalizes another source's id, `label:value`. The host has checked the
 * label and the value; this only refuses what is no such pair.
 *
 * @param raw - Untrusted text.
 * @returns The id, or `undefined`.
 */
export function normalizeSource(raw: string): string | undefined {
  const m = /^([a-z0-9_-]{1,64}):\s*(\S.*)$/.exec(raw.trim());
  return m === null ? undefined : `${m[1]}:${m[2]}`;
}

/**
 * Bytes as lowercase hex.
 *
 * @param bytes - The bytes.
 * @returns Two digits a byte.
 */
function hex(bytes: Uint8Array): string {
  let out = "";
  for (const byte of bytes) out += byte.toString(16).padStart(2, "0");
  return out;
}

/**
 * First 16 bytes of the SHA-256 of a text, as hex.
 *
 * @param text - The text.
 * @returns 32 lowercase hex digits.
 */
async function hash128(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return hex(new Uint8Array(digest, 0, 16));
}

/**
 * Index key of an identifier. It never leaves the plugin; only its first
 * five digits do ({@link prefixOf}).
 *
 * @param id - A normalized identifier.
 * @returns 32 lowercase hex digits.
 */
export function indexKey(id: IndexedId): Promise<string> {
  return hash128(id.scheme === "source" ? id.value : `${id.scheme}:${id.value}`);
}

/**
 * Highest scheme code whose rows hold an edition's id. Code 9 holds a
 * work's, codes from 16 on are names' keys, and any other is not known to
 * hold an edition's.
 */
export const LAST_EDITION_SCHEME = 8;

/** Scheme code of the exact key of a title, in the same index. */
export const TITLE_SCHEME = 16;

/** Longest normalized title, in UTF-16 code units; longer ones are cut at a word. */
const MAX_NAME = 500;

/** Longest text read before normalizing; the rest is ignored. */
const MAX_INPUT = 4 * MAX_NAME;

/** Letters that NFKD leaves whole, spelled out. */
const FOLDS: Readonly<Record<string, string>> = {
  ß: "ss",
  æ: "ae",
  œ: "oe",
  ø: "o",
  đ: "d",
  ð: "d",
  ł: "l",
  þ: "th",
  ı: "i",
  ς: "σ",
};

/**
 * Leading articles dropped while more words follow. Dropping one by mistake
 * only adds candidates, which the caller checks against the full record.
 */
const ARTICLES: ReadonlySet<string> = new Set([
  "the",
  "a",
  "an",
  "le",
  "la",
  "les",
  "l",
  "el",
  "los",
  "las",
  "der",
  "die",
  "das",
]);

/**
 * Cuts text to at most `max` code units without splitting a surrogate pair.
 *
 * @param text - Any string.
 * @param max - Most code units.
 * @returns The cut string.
 */
function cap(text: string, max: number): string {
  if (text.length <= max) return text;
  const code = text.charCodeAt(max - 1);
  return text.slice(0, code >= 0xd800 && code <= 0xdbff ? max - 1 : max);
}

/**
 * Lowercases text, drops its accents and spells out letters such as ß.
 *
 * @param text - Any text.
 * @returns The folded text; its other characters are kept.
 */
export function foldLetters(text: string): string {
  const s = text
    .normalize("NFKD")
    .replace(/\p{M}+/gu, "")
    .toLowerCase();
  // Folding can leave combining marks or new decompositions behind.
  return s
    .replace(/[ßæœøđðłþıς]/g, (c) => FOLDS[c] ?? c)
    .normalize("NFKD")
    .replace(/\p{M}+/gu, "");
}

/**
 * A title in the one spelling the catalog's index hashes: accents, case and
 * punctuation folded away, `&` read as "and", leading articles dropped.
 *
 * @param text - A title.
 * @returns Lowercase words separated by single spaces, or `undefined` when
 *   nothing is left.
 */
export function normalizeTitle(text: string): string | undefined {
  let s = foldLetters(cap(text, MAX_INPUT))
    .replace(/&/g, " and ")
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .trim();
  if (s.length > MAX_NAME) {
    s = cap(s, MAX_NAME);
    const space = s.lastIndexOf(" ");
    if (space > 0) s = s.slice(0, space);
  }
  if (s === "") return undefined;
  const words = s.split(" ");
  while (words.length > 1 && ARTICLES.has(words[0] ?? "")) words.shift();
  return words.join(" ");
}

/**
 * The index key of a title. Only its prefix is ever sent, so the catalog
 * does not see the title.
 *
 * @param title - A title.
 * @returns 32 lowercase hex digits, or `undefined` when the title has no
 *   letter or digit.
 */
export async function titleKey(title: string): Promise<string | undefined> {
  const normalized = normalizeTitle(title);
  return normalized === undefined ? undefined : hash128(`name:title:${normalized}`);
}

/** Type letters of catalog ids the plugin reads: edition, work and person. */
export type IdLetter = "E" | "W" | "P";

/** Crockford base32 alphabet of catalog ids (no I, L, O, U). */
const ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/**
 * A catalog id as text.
 *
 * @param letter - What the id names.
 * @param hexDigits - Its 16 bytes as 32 lowercase hex digits.
 * @returns The type letter and 26 base32 characters.
 */
export function catalogId(letter: IdLetter, hexDigits: string): string {
  let value = BigInt(`0x${hexDigits}`);
  let body = "";
  for (let i = 0; i < 26; i++) {
    body = ALPHABET.charAt(Number(value & 31n)) + body;
    value >>= 5n;
  }
  return letter + body;
}

/**
 * The bytes of a catalog id.
 *
 * @param value - Untrusted value.
 * @param letter - What the id must name.
 * @returns 32 lowercase hex digits, or `undefined` when the value is not
 *   such an id in its one upper-case spelling.
 */
export function catalogIdHex(value: unknown, letter: IdLetter): string | undefined {
  if (typeof value !== "string" || !/^[A-Z][0-9A-HJKMNP-TV-Z]{26}$/.test(value)) return undefined;
  if (value.charAt(0) !== letter) return undefined;
  let bits = 0n;
  for (const c of value.slice(1)) bits = (bits << 5n) | BigInt(ALPHABET.indexOf(c));
  return bits >> 128n === 0n ? bits.toString(16).padStart(32, "0") : undefined;
}

/**
 * The catalog id an Open Library work or author has: the catalog derives
 * it from the Open Library id, so no request is needed to learn it.
 *
 * @param letter - `W` for a work, `P` for a person.
 * @param olid - The normalized Open Library id.
 * @returns The catalog id.
 */
export async function openLibraryCatalogId(letter: "W" | "P", olid: string): Promise<string> {
  return catalogId(letter, await hash128(`bookclerk-catalog:ol:${olid}`));
}

/**
 * The prefix the plugin sends of a key or a catalog id's bytes.
 *
 * @param hexDigits - 32 lowercase hex digits.
 * @returns The first five.
 */
export function prefixOf(hexDigits: string): string {
  return hexDigits.slice(0, PREFIX_DIGITS);
}

/** Fewest books whose records are read together. */
export const COVER = 4;

/**
 * The neighbours one item is read with, so that reading what it links to
 * does not single it out.
 *
 * The items of one answer are cut, in order, into fixed runs of at least
 * {@link COVER}; the last run takes what is left over. Everyone who wants
 * any item of a run asks for the whole run, so the catalog learns the run
 * and never which of its items was wanted, however often it is asked.
 *
 * @param items - Everything one prefix answered, in the order of its keys.
 * @param index - The wanted item's place.
 * @returns The run that holds it; every item when there are fewer than two runs.
 */
export function coverOf<T>(items: readonly T[], index: number): readonly T[] {
  const runs = Math.max(1, Math.floor(items.length / COVER));
  const run = Math.min(Math.floor(index / COVER), runs - 1);
  return items.slice(run * COVER, run === runs - 1 ? items.length : (run + 1) * COVER);
}

/**
 * The text a sign-in hashes and signs.
 *
 * @param url - The address the request goes to.
 * @param key - The public key as sent.
 * @param at - When the request is signed, whole seconds since the Unix epoch.
 * @param nonce - The number being tried.
 * @returns The text.
 */
export function sessionText(url: string, key: string, at: number, nonce: number): string {
  return `bookclerk-catalog-session:v1:${url}:${key}:${at}:${nonce}`;
}

/**
 * Bytes as base64url without padding.
 *
 * @param bytes - The bytes.
 * @returns The text.
 */
export function base64Url(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

/**
 * Whether a hash starts with enough zero bits.
 *
 * @param digest - The hash.
 * @param bits - Zero bits needed, at most 32.
 * @returns True when it does.
 */
export function hasLeadingZeros(digest: Uint8Array, bits: number): boolean {
  const [a = 0, b = 0, c = 0, d = 0] = digest;
  return Math.clz32((a << 24) | (b << 16) | (c << 8) | d) >= bits;
}

/** A sign-in answer. */
export interface SessionAnswer {
  /** The bearer token. */
  readonly token: string;
  /** Seconds it lasts. */
  readonly seconds: number;
}

/**
 * Returns `value` when it is a JSON object.
 *
 * @param value - Untrusted JSON value.
 * @returns The object, or `undefined`.
 */
function object(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

/**
 * The failure of an answer that is not what the route promises.
 *
 * @param route - The route's name, for the log.
 * @returns The failure to throw.
 */
function malformed(route: string): ProviderFailure {
  return new ProviderFailure("unavailable", `The catalog's ${route} answer is not in its format`);
}

/**
 * Reads a sign-in answer.
 *
 * @param body - Parsed JSON body.
 * @returns The token and its life.
 * @throws {ProviderFailure} `unavailable` when the body holds no usable token.
 */
export function parseSession(body: unknown): SessionAnswer {
  const b = object(body);
  const token = b?.token;
  const seconds = b?.expires_in;
  // The token goes into a header, so only the characters tokens use pass.
  if (typeof token !== "string" || !/^[A-Za-z0-9._-]{1,500}$/.test(token))
    throw malformed("sign-in");
  if (typeof seconds !== "number" || !Number.isInteger(seconds) || seconds < 1 || seconds > 86_400)
    throw malformed("sign-in");
  return { token, seconds };
}

/** One row of the identifier index. */
export interface IndexRow {
  /** The identifier's whole key, 32 hex digits. */
  readonly key: string;
  /** Its scheme code. */
  readonly scheme: number;
  /** The catalog id of its edition, 32 hex digits. */
  readonly cid: string;
}

/**
 * Reads the rows a lookup answered for one prefix.
 *
 * @param body - Parsed JSON body.
 * @param prefix - The prefix that was asked.
 * @returns The well-formed rows under the prefix, sorted by key, scheme
 *   and id; rows of schemes the plugin does not know stay, as cover.
 * @throws {ProviderFailure} `unavailable` when the body is not a lookup answer.
 */
export function parseRows(body: unknown, prefix: string): IndexRow[] {
  const rows = object(object(body)?.rows);
  if (rows === undefined) throw malformed("lookup");
  const list = Object.hasOwn(rows, prefix) ? rows[prefix] : [];
  if (!Array.isArray(list)) throw malformed("lookup");
  const out: IndexRow[] = [];
  for (const row of list as unknown[]) {
    if (!Array.isArray(row)) continue;
    const [key, scheme, cid] = row as unknown[];
    if (typeof key !== "string" || !/^[0-9a-f]{32}$/.test(key) || !key.startsWith(prefix)) continue;
    if (typeof cid !== "string" || !/^[0-9a-f]{32}$/.test(cid)) continue;
    if (typeof scheme !== "number" || !Number.isInteger(scheme)) continue;
    out.push({ key, scheme, cid });
  }
  const order = (r: IndexRow): string => `${r.key}:${r.scheme}:${r.cid}`;
  return out.sort((a, b) => (order(a) < order(b) ? -1 : order(a) > order(b) ? 1 : 0));
}

/** A plot summary or biography read from a Wikipedia article. */
export interface Article {
  /** The text. */
  readonly text: string;
  /** The article's title. */
  readonly article: string;
  /** The revision the text was read from, a decimal id. */
  readonly revision: string;
}

/** A series a record says its book belongs to. */
export interface SeriesPlace {
  /** The series' name. */
  readonly name: string;
  /** The book's place in it, as written. */
  readonly place?: string;
}

/** One of a work's audio editions, as the work's record lists it. */
export interface AudioEdition {
  /** Its catalog id. */
  readonly id: string;
  /** Its identifiers the plugin knows, normalized. */
  readonly identifiers: readonly IndexedId[];
}

/**
 * One catalog record as far as the plugin uses it. Every list is empty and
 * every other field absent when the catalog does not say.
 */
export interface CatalogRecord {
  /** Its catalog id. */
  readonly id: string;
  /** What it describes, as the id's type letter. */
  readonly letter: IdLetter;
  /** Title of an edition or work, name of a person. */
  readonly name?: string;
  /** An edition's subtitle. */
  readonly subtitle?: string;
  /** An edition's publishers. */
  readonly publishers: readonly string[];
  /** Publication date as written. */
  readonly published?: string;
  /** An edition's carrier. */
  readonly media?: "print" | "ebook" | "audio";
  /** An edition's work, as a catalog id. */
  readonly work?: string;
  /**
   * The work a translated work was translated from, as a catalog id. The
   * catalog keeps the two as separate works; they are one book.
   */
  readonly original?: string;
  /** Authors, as catalog ids. */
  readonly authors: readonly string[];
  /** An edition's authors by name, when libraries state them. */
  readonly authorNames: readonly string[];
  /** A recording's narrators by name. */
  readonly narrators: readonly string[];
  /** A recording's length in whole minutes. */
  readonly minutes?: number;
  /** Whether an edition's text is shortened, when it is known. */
  readonly abridged?: boolean;
  /** Series and places. */
  readonly series: readonly SeriesPlace[];
  /** Whether libraries state the series, which then goes before the work's. */
  readonly seriesStated: boolean;
  /** Genres, best source first. */
  readonly genres: readonly string[];
  /** An edition's languages. */
  readonly languages: readonly string[];
  /** Open Library cover ids. */
  readonly covers: readonly number[];
  /** An edition's identifiers the plugin knows, normalized. */
  readonly identifiers: readonly IndexedId[];
  /** A work's audio editions. */
  readonly audio: readonly AudioEdition[];
  /** Description. */
  readonly description?: string;
  /** Plot summary of an edition or work. */
  readonly plot?: Article;
  /** Biography of a person. */
  readonly bio?: Article;
  /** Other names of a person. */
  readonly otherNames: readonly string[];
}

/** A UTF-16 surrogate with no partner. */
const LONE_SURROGATE = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g;

/** Control characters other than tab and line breaks. */
const CONTROLS = /[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F]/g;

/**
 * Cleans an untrusted text: well-formed UTF-16, no control characters,
 * trimmed and cut without splitting a surrogate pair.
 *
 * @param value - Untrusted JSON value.
 * @param max - Most UTF-16 code units kept.
 * @returns The text, or `undefined` when nothing is left.
 */
function text(value: unknown, max: number): string | undefined {
  if (typeof value !== "string") return undefined;
  let s = value.replace(LONE_SURROGATE, "\uFFFD").replace(CONTROLS, "").trim();
  if (s.length > max) {
    s = s.slice(0, max);
    if (/[\uD800-\uDBFF]$/.test(s)) s = s.slice(0, -1);
    s = s.trimEnd();
  }
  return s === "" ? undefined : s;
}

/**
 * Cleans a one-line text.
 *
 * @param value - Untrusted JSON value.
 * @returns The text with every run of white space one space, at most
 *   {@link MAX_LABEL} code units, or `undefined`.
 */
function label(value: unknown): string | undefined {
  return typeof value === "string" ? text(value.replace(/\s+/g, " "), MAX_LABEL) : undefined;
}

/**
 * The usable entries of an untrusted list.
 *
 * @param value - Untrusted JSON value.
 * @param read - Reads one entry; `undefined` skips it.
 * @returns At most {@link MAX_ITEMS} distinct entries, in order.
 */
function list<T>(value: unknown, read: (item: unknown) => T | undefined): T[] {
  if (!Array.isArray(value)) return [];
  const out: T[] = [];
  for (const item of value as unknown[]) {
    const entry = read(item);
    if (entry !== undefined && !out.includes(entry)) out.push(entry);
    if (out.length >= MAX_ITEMS) break;
  }
  return out;
}

/**
 * Reads a plot or biography. Without its article, revision or licence it
 * could not be credited, so it is dropped.
 *
 * @param value - Untrusted JSON value.
 * @returns The article text and its credit, or `undefined`.
 */
function article(value: unknown): Article | undefined {
  const a = object(value);
  if (a === undefined || a.licence !== ARTICLE_LICENCE) return undefined;
  const body = text(a.text, MAX_ARTICLE_BYTES);
  const title = label(a.article);
  if (body === undefined || title === undefined) return undefined;
  if (new TextEncoder().encode(body).length > MAX_ARTICLE_BYTES) return undefined;
  if (typeof a.revision !== "string" || !/^[1-9][0-9]{0,19}$/.test(a.revision)) return undefined;
  return { text: body, article: title, revision: a.revision };
}

/**
 * Reads one identifier of an edition.
 *
 * @param value - Untrusted `[scheme, value]` pair.
 * @returns The normalized identifier, or `undefined` when the plugin does
 *   not use its scheme or the value is not valid for it.
 */
function identifier(value: unknown): IndexedId | undefined {
  if (!Array.isArray(value)) return undefined;
  const [scheme, raw] = value as unknown[];
  if (typeof raw !== "string") return undefined;
  switch (scheme) {
    case "isbn": {
      const isbn = normalizeIsbn(raw);
      return isbn === undefined ? undefined : { scheme, value: isbn };
    }
    case "asin": {
      const asin = normalizeAsin(raw);
      return asin === undefined ? undefined : { scheme, value: asin };
    }
    case "olid": {
      const olid = normalizeOlid(raw, "M");
      return olid === undefined ? undefined : { scheme, value: olid };
    }
    case LIBRIVOX: {
      const number = /^[1-9][0-9]{0,8}$/.exec(raw.trim())?.[0];
      return number === undefined
        ? undefined
        : { scheme: "source", level: "edition", value: `${LIBRIVOX}:${number}` };
    }
    default:
      return undefined;
  }
}

/**
 * Reads one of a work's audio editions.
 *
 * @param value - Untrusted `{id, identifiers}` entry.
 * @returns The edition, or `undefined` when its id is not an edition's.
 */
function audioEdition(value: unknown): AudioEdition | undefined {
  const e = object(value);
  if (e === undefined || catalogIdHex(e.id, "E") === undefined) return undefined;
  return { id: e.id as string, identifiers: list(e.identifiers, identifier) };
}

/** Type letter of each record type the plugin reads. */
const LETTERS: ReadonlyMap<unknown, IdLetter> = new Map([
  ["edition", "E"],
  ["work", "W"],
  ["person", "P"],
]);

/**
 * The value of a resolved field (`{value, source}`).
 *
 * @param value - Untrusted JSON value.
 * @returns The inner value, or `undefined`.
 */
function resolvedValue(value: unknown): unknown {
  return object(value)?.value;
}

/**
 * A language tag as the service takes it from libraries: a code of two or
 * three letters and what narrows it, such as `pt-br`.
 */
const LANGUAGE_TAG = /^[a-z]{2,3}(?:-[a-z0-9]{2,8}){0,3}$/;

/**
 * Reads one record.
 *
 * The service folds its sources into `resolved` (what libraries contribute
 * about an edition leads, then Wikidata), so those values are taken as they
 * are; what one source alone says is read only where `resolved` is silent.
 * Fields and record types the plugin does not know are passed over, since
 * the catalog adds some over time.
 *
 * @param value - Untrusted entry of a records answer.
 * @returns The record, or `undefined` when it is not one the plugin reads.
 */
export function parseRecord(value: unknown): CatalogRecord | undefined {
  const r = object(value);
  const letter = LETTERS.get(r?.type);
  if (r === undefined || letter === undefined || catalogIdHex(r.id, letter) === undefined)
    return undefined;
  const data = object(r.data) ?? {};
  const resolved = object(r.resolved) ?? {};
  const wikidata = object(r.wikidata) ?? {};
  const id = (kind: IdLetter) => (item: unknown) =>
    catalogIdHex(item, kind) === undefined ? undefined : (item as string);
  const seriesOf = (name: unknown, place: unknown): SeriesPlace | undefined => {
    const series = label(name);
    if (series === undefined) return undefined;
    const at = label(place);
    return at === undefined ? { name: series } : { name: series, place: at };
  };
  const genres = list(resolved.genres, (g) => label(resolvedValue(g)));
  const series = list(resolved.series, (s) => {
    const v = object(resolvedValue(s));
    return seriesOf(v?.name, v?.place);
  });
  const media = resolvedValue(resolved.media) ?? data.media;
  // Wikidata names a work or person whose own record has no name.
  const name =
    (letter === "E" ? label(resolvedValue(resolved.title)) : undefined) ??
    label(letter === "P" ? data.name : data.title) ??
    (letter === "E" ? undefined : label(wikidata.label));
  const stated = (value: unknown): string[] =>
    letter === "E" ? list([resolvedValue(value)], label) : [];
  const subtitle = stated(resolved.subtitle)[0] ?? label(data.subtitle);
  const names = (value: unknown): string[] =>
    letter === "E" ? list(value, (name) => label(resolvedValue(name))) : [];
  const seconds = letter === "E" ? resolvedValue(resolved.seconds) : undefined;
  const minutes =
    typeof seconds === "number" && seconds <= MAX_SECONDS ? Math.round(seconds / 60) : 0;
  const abridged = letter === "E" ? resolvedValue(resolved.abridged) : undefined;
  const published = label(resolvedValue(resolved.published) ?? data.published);
  const work = id("W")(data.work);
  const translated = letter === "W" ? id("W")(object(r.translationOf)?.id) : undefined;
  const original = translated === r.id ? undefined : translated;
  const description = text(object(r.description)?.text, MAX_TEXT);
  const plot = letter === "P" ? undefined : article(r.plot);
  const bio = letter === "P" ? article(r.bio) : undefined;
  return {
    id: r.id as string,
    letter,
    ...(name === undefined ? {} : { name }),
    ...(subtitle === undefined ? {} : { subtitle }),
    publishers: [...new Set([...stated(resolved.publisher), ...list(data.publishers, label)])],
    ...(published === undefined ? {} : { published }),
    ...(media === "print" || media === "ebook" || media === "audio" ? { media } : {}),
    ...(work === undefined ? {} : { work }),
    ...(original === undefined ? {} : { original }),
    authors: list(data.authors, id("P")),
    authorNames: names(resolved.authors),
    narrators: names(resolved.narrators),
    ...(minutes >= 1 ? { minutes } : {}),
    ...(typeof abridged === "boolean" ? { abridged } : {}),
    series:
      series.length > 0
        ? series
        : list(data.inSeries, (s) => seriesOf(object(s)?.name, object(s)?.position)),
    seriesStated:
      letter === "E" &&
      list(resolved.series, (s) => (object(s)?.source === "contributed" ? true : undefined))
        .length > 0,
    genres: genres.length > 0 ? genres : list(data.subjects, label),
    languages: [...new Set([...stated(resolved.language), ...list(data.languages, label)])].filter(
      (l) => LANGUAGE_TAG.test(l),
    ),
    covers: list(data.covers, (c) =>
      typeof c === "number" && Number.isSafeInteger(c) && c > 0 ? c : undefined,
    ),
    identifiers: list(data.identifiers, identifier),
    audio: letter === "W" ? list(r.audio, audioEdition) : [],
    ...(description === undefined ? {} : { description }),
    ...(plot === undefined ? {} : { plot }),
    ...(bio === undefined ? {} : { bio }),
    otherNames: [
      ...list(data.alternateNames, label),
      ...list(wikidata.pseudonyms, label),
      ...list([wikidata.label], label),
    ],
  };
}

/** A records answer. */
export interface RecordsAnswer {
  /** The records by catalog id, in the order of the ids' bytes. */
  readonly records: Map<string, CatalogRecord>;
  /**
   * Asked prefixes the service stopped reading before their end: a record
   * missing under one of these may still exist.
   */
  readonly truncated: ReadonlySet<string>;
}

/**
 * Reads a records answer.
 *
 * @param body - Parsed JSON body.
 * @param prefixes - The prefixes that were asked; others are passed over.
 * @returns The records.
 * @throws {ProviderFailure} `unavailable` when the body is not a records answer.
 */
export function parseRecords(body: unknown, prefixes: ReadonlySet<string>): RecordsAnswer {
  const answered = object(object(body)?.records);
  if (answered === undefined) throw malformed("records");
  const found: CatalogRecord[] = [];
  for (const prefix of prefixes) {
    const entries = Object.hasOwn(answered, prefix) ? answered[prefix] : [];
    if (!Array.isArray(entries)) throw malformed("records");
    for (const entry of entries as unknown[]) {
      const record = parseRecord(entry);
      const digits = record && catalogIdHex(record.id, record.letter);
      if (record !== undefined && digits !== undefined && prefixOf(digits) === prefix)
        found.push(record);
    }
  }
  found.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  const cut = object(body)?.truncated;
  return {
    records: new Map(found.map((r) => [r.id, r])),
    truncated: new Set(
      (Array.isArray(cut) ? (cut as unknown[]) : []).filter(
        (p): p is string => typeof p === "string" && prefixes.has(p),
      ),
    ),
  };
}

/** Read a complete optional title expansion, falling back to ordinary rows as a unit. */
export function parseTitleRecords(body: unknown): Map<string, CatalogRecord> | undefined {
  const entries = object(body)?.titles;
  if (!Array.isArray(entries)) return undefined;
  const records = new Map<string, CatalogRecord>();
  for (const entry of entries as unknown[]) {
    const record = parseRecord(entry);
    if (!record || record.letter === "E" || records.has(record.id)) return undefined;
    records.set(record.id, record);
  }
  return records;
}

/** Public fields returned by an explicit global search, in rank order. */
export interface RankedBooks {
  /** Whether the catalog used semantic retrieval for this query. */
  meaning: boolean;
  /** One entry per work. */
  books: {
    /** Stable catalog work id. */
    id: string;
    /** Display title. */
    title: string;
    /** Display names in credit order. */
    authors: string[];
    /** Catalog score in the unit interval. */
    score: number;
  }[];
}

/**
 * Check a whole ranked page. Never forward arbitrary server JSON to the CLI.
 *
 * @param body - Untrusted search answer.
 * @param limit - Number of works requested.
 * @returns The public display fields in server order.
 * @throws ProviderFailure if the page is inconsistent or oversized.
 */
export function parseSearch(body: unknown, limit: number): RankedBooks {
  const page = object(body);
  if (
    !page ||
    typeof page.meaning !== "boolean" ||
    !Array.isArray(page.books) ||
    page.books.length > limit ||
    page.books.length > 50
  )
    throw malformed("search");
  const seen = new Set<string>();
  const books: RankedBooks["books"] = [];
  for (const raw of page.books) {
    const book = object(raw);
    if (
      !book ||
      typeof book.id !== "string" ||
      !catalogIdHex(book.id, "W") ||
      seen.has(book.id) ||
      typeof book.score !== "number" ||
      !Number.isFinite(book.score) ||
      book.score < 0 ||
      book.score > 1 ||
      !Array.isArray(book.authors) ||
      book.authors.length > MAX_ITEMS
    )
      throw malformed("search");
    const title = text(book.title, 2048);
    if (!title) throw malformed("search");
    const authors = book.authors.map((name: unknown) => {
      const author = label(name);
      if (!author) throw malformed("search");
      return author;
    });
    books.push({ id: book.id, title, authors, score: book.score });
    seen.add(book.id);
  }
  return { meaning: page.meaning, books };
}
