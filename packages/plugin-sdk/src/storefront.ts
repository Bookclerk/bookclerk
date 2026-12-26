/**
 * Record helpers for storefront plugins: the same name splitting, entity
 * decoding, identifier and language normalization the Rust storefront crate
 * (`bookclerk-storefront`, over `bookclerk-resolve`) and the Python SDK's
 * `storefront` module apply, so a store listed by a plugin in any language
 * produces the same credits, identifiers and languages.
 *
 * The shared vectors in `scripts/fixtures/storefront-text-vectors.json`
 * check all three implementations.
 *
 * @module
 */

import type { Abridgement, CreditRole, IdentifierScheme } from "./abi.js";
import type { Credit, Identifier, SeriesEntry } from "./generated.js";
import { namedEntity } from "./html-entities.js";

/** Joins a name and its suffix ("Martin King, Jr."). */
export const NAME_SEPARATOR = ", ";

/**
 * Labels no source id may carry: each names a kind of identifier that has a
 * scheme of its own.
 */
export const RESERVED_SOURCE_LABELS: readonly string[] = [
  "asin",
  "catalog",
  "hardcover",
  "isbn",
  "lccn",
  "oclc",
  "olid",
  "openlibrary",
];

/** Labels whose values are numbers: digits without a leading zero. */
const NUMBERED_SOURCE_LABELS: readonly string[] = [
  "goodreads",
  "gutenberg",
  "librarything",
  "librivox",
];

/** The length and characters of a source id's label. */
export const SOURCE_LABEL = /^[a-z0-9_-]{1,64}$/;

/** Longest value of a source id, in UTF-8 bytes. */
const MAX_SOURCE_VALUE_BYTES = 128;

/** Pieces that finish the name before them instead of starting a new one. */
const NAME_SUFFIXES = new Set([
  "jr",
  "jr.",
  "sr",
  "sr.",
  "ii",
  "iii",
  "iv",
  "phd",
  "ph.d.",
  "md",
  "m.d.",
  "esq",
  "esq.",
]);

/** One `&…;` reference: no `&` or `;` inside. */
const ENTITY = /&([^&;]*);/g;

/**
 * Unicode `White_Space`, the set Rust's `char::is_whitespace` (and so `trim`
 * and `split_whitespace`) uses. JavaScript's `\s` differs: it adds U+FEFF
 * and leaves out U+0085.
 */
const WS =
  "\\t\\n\\v\\f\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000";

/** A run of white space. */
const WS_RUN = new RegExp(`[${WS}]+`, "u");

/** Leading or trailing white space. */
const WS_EDGES = new RegExp(`^[${WS}]+|[${WS}]+$`, "gu");

/** Any white space or control character (Rust's `is_whitespace || is_control`). */
const WS_OR_CONTROL = new RegExp(`[${WS}\\p{Cc}]`, "u");

/** Measures language codes the way Rust does: in UTF-8 bytes. */
const UTF8 = new TextEncoder();

/**
 * Decodes HTML character references that end in `;`: named ones from the
 * WHATWG table, decimal (`&#39;`) and hex (`&#x27;`). A reference that does
 * not decode (an unknown name, a surrogate, a control character other than
 * tab, line feed, form feed or carriage return) is left as written.
 *
 * @param raw - Text as the store sent it.
 * @returns The decoded text.
 */
export function decodeHtmlEntities(raw: string): string {
  if (!raw.includes("&")) return raw;
  return raw.replace(ENTITY, (whole, body: string) => decodeReference(body) ?? whole);
}

/**
 * The text one reference body stands for.
 *
 * @param body - What sits between `&` and `;`.
 * @returns The decoded text, or `undefined` when it does not decode.
 */
function decodeReference(body: string): string | undefined {
  if (body.startsWith("#x") || body.startsWith("#X")) {
    const digits = body.slice(2);
    return /^[0-9A-Fa-f]+$/.test(digits) ? character(parseInt(digits, 16)) : undefined;
  }
  if (body.startsWith("#")) {
    const digits = body.slice(1);
    return /^[0-9]+$/.test(digits) ? character(Number(digits)) : undefined;
  }
  return namedEntity(body);
}

/**
 * The character a numeric reference names.
 *
 * @param code - The code point.
 * @returns The character, or `undefined` for a surrogate, a value past
 * U+10FFFF or past `u32`, or a C0 control other than tab, LF, FF and CR.
 */
function character(code: number): string | undefined {
  if (!Number.isSafeInteger(code) || code > 0x10ffff) return undefined;
  if (code >= 0xd800 && code <= 0xdfff) return undefined;
  if (code < 0x20 && code !== 0x09 && code !== 0x0a && code !== 0x0c && code !== 0x0d) {
    return undefined;
  }
  return String.fromCodePoint(code);
}

/**
 * Splits a store's display list of names ("Jane Doe, John Roe & Ann Poe") into
 * names, after decoding HTML entities.
 *
 * Names split on `,`, `;`, `&` and the word `and`; a suffix such as `Jr.`
 * stays with the name before it. Whitespace runs read as one space.
 *
 * @param display - The list as the store shows it.
 * @returns The names, trimmed, in order; empty pieces are dropped.
 */
export function splitDisplayNames(display: string): string[] {
  const text = decodeHtmlEntities(display).split(WS_RUN).filter(Boolean).join(" ");
  const names: string[] = [];
  for (const part of text.split(/[,;&]/)) {
    for (const raw of splitOnAnd(part)) {
      const piece = trim(raw);
      if (piece === "") continue;
      const last = names.length - 1;
      if (last >= 0 && NAME_SUFFIXES.has(asciiLower(piece))) {
        names[last] += NAME_SEPARATOR + piece;
      } else {
        names.push(piece);
      }
    }
  }
  return names;
}

/**
 * Splits on the word ` and ` in any ASCII case.
 *
 * @param part - One comma-separated piece.
 * @returns The pieces around each ` and `.
 */
function splitOnAnd(part: string): string[] {
  const lower = asciiLower(part);
  const pieces: string[] = [];
  let start = 0;
  for (let at = lower.indexOf(" and "); at >= 0; at = lower.indexOf(" and ", start)) {
    pieces.push(part.slice(start, at));
    start = at + " and ".length;
  }
  pieces.push(part.slice(start));
  return pieces;
}

/**
 * Lowercases ASCII letters only, the way Rust's `to_ascii_lowercase` does.
 *
 * @param text - The input.
 * @returns The input with `A`-`Z` lowered.
 */
function asciiLower(text: string): string {
  return text.replace(/[A-Z]/g, (c) => c.toLowerCase());
}

/**
 * Whitespace as Rust's `str::trim` sees it (Unicode `White_Space`).
 *
 * @param text - The input.
 * @returns The input without leading or trailing white space.
 */
function trim(text: string): string {
  return text.replace(WS_EDGES, "");
}

/**
 * One credit at the role's default level, or none for a blank name.
 *
 * @param name - The person's name.
 * @param role - What they did.
 * @returns The credit, or `undefined` when the name is blank.
 */
export function credit(name: string, role: CreditRole): Credit | undefined {
  const trimmed = trim(name);
  return trimmed === "" ? undefined : { name: trimmed, role, level: "roleDefault" };
}

/**
 * Credits for a list of names, all with one role.
 *
 * @param names - The names.
 * @param role - What they did.
 * @returns A credit per non-blank name, in order.
 */
export function creditsFromNames(names: Iterable<string>, role: CreditRole): Credit[] {
  const out: Credit[] = [];
  for (const name of names) {
    const made = credit(name, role);
    if (made) out.push(made);
  }
  return out;
}

/**
 * Credits for a store's display list ("Jane Doe & John Roe").
 *
 * @param display - The list, if the store sent one.
 * @param role - What they did.
 * @returns A credit per name {@link splitDisplayNames} finds.
 */
export function creditsFromDisplay(display: string | null | undefined, role: CreditRole): Credit[] {
  return display == null ? [] : creditsFromNames(splitDisplayNames(display), role);
}

/**
 * An identifier, or none for a blank value.
 *
 * @param scheme - The identifier's scheme.
 * @param value - Its value.
 * @param marketplace - The marketplace it belongs to (ASINs), if any.
 * @returns The identifier with value and marketplace trimmed.
 */
export function identifier(
  scheme: IdentifierScheme,
  value: string,
  marketplace?: string | null,
): Identifier | undefined {
  const trimmed = trim(value);
  if (trimmed === "") return undefined;
  const market = marketplace == null ? "" : trim(marketplace);
  return market === ""
    ? { scheme, value: trimmed }
    : { scheme, value: trimmed, marketplace: market };
}

/**
 * An identifier in the form the library compares: ASINs upper-cased, ISBNs
 * without separators and as ISBN-13 when they are a valid ISBN-10, catalog
 * ids upper-cased. A source id is `label:value`, its value kept but for
 * Unicode composition (NFC).
 *
 * @param scheme - The identifier's scheme.
 * @param raw - The value as the store gave it.
 * @returns The normalized value, or `undefined` when blank or a catalog or
 *   source id that is not in its form.
 */
export function normalizeIdentifier(scheme: IdentifierScheme, raw: string): string | undefined {
  const value = trim(raw);
  if (value === "") return undefined;
  let out: string;
  switch (scheme) {
    case "asin":
      out = value.replace(/[a-z]/g, (c) => c.toUpperCase());
      break;
    case "isbn": {
      // Escaped, because one character past Latin-1 makes V8 keep the whole
      // module at two bytes per character.
      const compact = value
        .replace(/[- \u2010-\u2015]/g, "")
        .replace(/[a-z]/g, (c) => c.toUpperCase());
      out = isbn10To13(compact) ?? compact;
      break;
    }
    case "openLibraryEdition":
    case "openLibraryWork":
    case "hardcoverBook":
    case "hardcoverEdition":
      out = value;
      break;
    case "catalogEdition":
    case "catalogWork": {
      out = value.replace(/[a-z]/g, (c) => c.toUpperCase());
      const letter = scheme === "catalogEdition" ? "E" : "W";
      if (out[0] !== letter || !/^.[0-7][0-9A-HJKMNP-TV-Z]{25}$/.test(out)) return undefined;
      break;
    }
    case "sourceEdition":
    case "sourceWork":
      return sourceId(value);
  }
  return out === "" ? undefined : out;
}

/**
 * A source id, `label:value`, in its one spelling.
 *
 * @param raw - The id, without space around it.
 * @returns The id, or `undefined` when its label is reserved or has another
 *   form, or its value is blank, longer than 128 bytes, holds a control
 *   character, or is not a number where the label's ids are numbers.
 */
function sourceId(raw: string): string | undefined {
  const colon = raw.indexOf(":");
  if (colon < 0) return undefined;
  const label = raw.slice(0, colon);
  if (!SOURCE_LABEL.test(label) || RESERVED_SOURCE_LABELS.includes(label)) return undefined;
  const value = trim(raw.slice(colon + 1)).normalize("NFC");
  if (value === "" || /\p{Cc}/u.test(value)) return undefined;
  if (new TextEncoder().encode(value).length > MAX_SOURCE_VALUE_BYTES) return undefined;
  if (NUMBERED_SOURCE_LABELS.includes(label) && !/^[1-9][0-9]{0,11}$/.test(value)) return undefined;
  return `${label}:${value}`;
}

/**
 * The ISBN-13 for a valid ISBN-10.
 *
 * @param isbn10 - Nine digits and a digit or `X` check.
 * @returns The `978` ISBN-13, or `undefined` when not a valid ISBN-10.
 */
function isbn10To13(isbn10: string): string | undefined {
  if (!/^[0-9]{9}[0-9X]$/.test(isbn10)) return undefined;
  let sum10 = 0;
  for (let i = 0; i < 10; i++) {
    const c = isbn10[i] ?? "";
    sum10 += (10 - i) * (c === "X" ? 10 : Number(c));
  }
  if (sum10 % 11 !== 0) return undefined;
  const body = `978${isbn10.slice(0, 9)}`;
  let sum13 = 0;
  for (let i = 0; i < 12; i++) sum13 += Number(body[i]) * (i % 2 === 0 ? 1 : 3);
  return `${body}${(10 - (sum13 % 10)) % 10}`;
}

/**
 * The series a title belongs to, as a list of at most one entry.
 *
 * @param name - The series name, if any.
 * @param position - The title's place in it ("3", "1.5"), if any.
 * @param storeSeriesId - The store's own id for the series, if it has one;
 * the host lists the series by it (`listSeries`).
 * @returns One entry for a non-blank name, else none.
 */
export function seriesEntries(
  name: string | null | undefined,
  position?: string | null,
  storeSeriesId?: string | null,
): SeriesEntry[] {
  const series = name == null ? "" : trim(name);
  if (series === "") return [];
  const entry: SeriesEntry = { name: series };
  const place = position == null ? "" : trim(position);
  if (place !== "") entry.position = place;
  const id = storeSeriesId == null ? "" : trim(storeSeriesId);
  if (id !== "") entry.storeSeriesId = id;
  return [entry];
}

/** Most books one page of a `listSeries` / `listContributor` reply may carry. */
export const MAX_ENTITY_PAGE = 100;

/** Books per entity page when the host sends no page size. */
export const DEFAULT_ENTITY_PAGE = 20;

/** The slice of a store's full entity list that one page names. */
export interface EntityPageWindow {
  /** First index on the page. */
  start: number;
  /** One past the last index on the page. */
  end: number;
  /** The page to ask for next, when items follow this page. */
  nextPage?: number;
}

/**
 * The slice of a list of `total` books that a `listSeries` /
 * `listContributor` request names, for a store that answers the whole list
 * at once.
 *
 * @param total - How many books the store listed.
 * @param page - The page asked for (1-based; 0 is read as 1).
 * @param limit - The page size asked for; 0 is {@link DEFAULT_ENTITY_PAGE},
 * and it never exceeds {@link MAX_ENTITY_PAGE}.
 * @returns The slice, and the next page when one follows.
 */
export function entityPageWindow(total: number, page: number, limit: number): EntityPageWindow {
  const size = limit <= 0 ? DEFAULT_ENTITY_PAGE : Math.min(limit, MAX_ENTITY_PAGE);
  const index = Math.max(1, page) - 1;
  const start = Math.min(index * size, total);
  const end = Math.min(start + size, total);
  return end < total ? { start, end, nextPage: index + 2 } : { start, end };
}

/**
 * A sample link, kept only when it is an absolute `https://` URL with a host
 * and no whitespace or control characters.
 *
 * @param raw - The link as the store gave it.
 * @returns The trimmed link, or `undefined`.
 */
export function sampleUrl(raw: string): string | undefined {
  const url = trim(raw);
  if (!url.startsWith("https://")) return undefined;
  const host = url.slice("https://".length).split(/[/?#]/)[0] ?? "";
  const clean = !WS_OR_CONTROL.test(url);
  return clean && host !== "" ? url : undefined;
}

/** Store spellings of a language, by primary subtag, to its code. */
const LANGUAGE_NAMES: ReadonlyMap<string, string> = new Map(
  (
    [
      ["en", "english eng"],
      ["es", "spanish español espanol spa"],
      ["fr", "french français francais fra fre"],
      ["de", "german deutsch deu ger"],
      ["it", "italian italiano ita"],
      ["pt", "portuguese português portugues por"],
      ["ja", "japanese 日本語 jpn"],
      [
        "zh",
        "chinese 中文 chi zho mandarin cantonese chinese_simplified chinese_traditional " +
          "simplified_chinese traditional_chinese",
      ],
      ["ko", "korean 한국어 kor"],
      ["nl", "dutch nederlands nld dut"],
      ["sv", "swedish svenska swe"],
      ["da", "danish dansk dan"],
      ["no", "norwegian norsk nor"],
      ["fi", "finnish suomi fin"],
      ["pl", "polish polski pol"],
      ["ru", "russian русский rus"],
      ["ar", "arabic العربية ara"],
      ["hi", "hindi हिन्दी hin"],
      ["tr", "turkish türkçe turkce tur"],
    ] as const
  ).flatMap(([code, names]) => names.split(" ").map((name) => [name, code] as const)),
);

/**
 * A language as a two- or three-letter code: BCP 47 tags keep their primary
 * subtag, common names and MARC codes map to ISO 639-1 ("English", "eng",
 * "fre"), and any other two- or three-byte subtag stays as it is.
 *
 * @param raw - The language as the store gave it.
 * @returns The code, lowercased, or `undefined` when unknown or blank.
 */
export function normalizeLanguage(raw: string): string | undefined {
  const lower = asciiLower(trim(raw));
  if (lower === "") return undefined;
  const primary = trim(lower.split(/[-_]/)[0] ?? "");
  if (primary === "") return undefined;
  const named = LANGUAGE_NAMES.get(primary);
  if (named !== undefined) return named;
  const bytes = UTF8.encode(primary).length;
  return bytes === 2 || bytes === 3 ? primary : undefined;
}

/** The language a person is assumed to want when they set none. */
export const DEFAULT_PREFERRED_LANGUAGE = "en";

/**
 * How well a listing's language fits a preference, for ordering hits.
 *
 * @param hitLanguage - The listing's language, if known.
 * @param preferred - The person's preferred language.
 * @returns `0` for the preferred language, `1` for unknown, `2` for another.
 */
export function languageRank(hitLanguage: string | null | undefined, preferred: string): 0 | 1 | 2 {
  const pref = normalizeLanguage(preferred) ?? DEFAULT_PREFERRED_LANGUAGE;
  const code = hitLanguage == null ? undefined : normalizeLanguage(hitLanguage);
  if (code === undefined) return 1;
  return code === pref ? 0 : 2;
}

/**
 * Whether an edition is abridged, from a store's flag.
 *
 * @param isAbridged - The store's flag, if it sent one.
 * @returns `unknown` without a flag, else `abridged` or `unabridged`.
 */
export function abridgementFromFlag(isAbridged: boolean | null | undefined): Abridgement {
  if (isAbridged == null) return "unknown";
  return isAbridged ? "abridged" : "unabridged";
}
