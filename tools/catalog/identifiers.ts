// Book identifiers: normalization and the hashed keys of the identifier
// index (docs/adr/global-catalog.md#identifier-index).
//
// Every identifier is normalized to one spelling before hashing, so the
// same book looks up the same key whichever source spelled it: ISBN-10s
// become ISBN-13s, OCLC numbers lose their prefixes and leading zeros,
// LCCNs follow the Library of Congress normalization.

/**
 * Identifier schemes every source shares, with the code an index row
 * stores for each. Their names are reserved: no source may use one as its
 * label.
 */
export const SCHEMES = {
  isbn: 1,
  oclc: 2,
  lccn: 3,
  olid: 4,
  asin: 5,
} as const;

/** One shared scheme. */
export type SharedScheme = keyof typeof SCHEMES;

/** What an identifier names. */
export type Level = "edition" | "work";

/**
 * The row codes of a source's own ids, by what the id names. The source's
 * label is not stored: it is in the row's key, which hashes `label:value`.
 * One source may number editions and works apart, so a reader matches the
 * code as well as the key.
 */
export const SOURCE_CODES: Readonly<Record<Level, number>> = { edition: 6, work: 9 };

/**
 * The sources whose ids are known to be plain numbers. Any other label is
 * accepted too (LABEL_PATTERN), its ids compared exactly.
 */
export const KNOWN_LABELS = [
  "librivox",
  "gutenberg",
  "goodreads",
  "librarything",
  "hardcover",
] as const;

/** A source whose ids are known to be numbers. */
export type KnownLabel = (typeof KNOWN_LABELS)[number];

/**
 * A source's label: lowercase letters, digits, dashes and underscores, so
 * it never holds the colon that parts it from the value.
 */
export const LABEL_PATTERN = /^[a-z0-9][a-z0-9_-]{0,63}$/;

/**
 * Labels no source may use beside the shared schemes' names: Open Library's
 * ids are the scheme `olid`, and the catalog's own ids are not looked up.
 */
export const RESERVED_LABELS: ReadonlySet<string> = new Set(["openlibrary", "catalog"]);

/** Longest id of a source not in KNOWN_LABELS, in UTF-8 bytes. */
export const MAX_SOURCE_ID = 128;

/** A shared scheme's name, or a source's label. */
export type Scheme = SharedScheme | KnownLabel | (string & {});

/** A normalized identifier. */
export interface Identifier {
  /** Its shared scheme, or the label of the source whose id it is. */
  readonly scheme: Scheme;
  /** Its one normalized spelling. */
  readonly value: string;
  /** What it names, when that is not its scheme's usual level (levelOf). */
  readonly level?: Level;
}

/**
 * Whether a scheme is one every source shares.
 *
 * @param scheme - A scheme or label.
 * @returns True for a shared scheme.
 */
export function isSharedScheme(scheme: string): scheme is SharedScheme {
  return Object.hasOwn(SCHEMES, scheme);
}

/**
 * What an identifier names. LibraryThing gives all editions of a book one
 * number, so its ids name works; every other scheme's name editions unless
 * the identifier says otherwise. (An Open Library id names whichever its
 * letter says, and the index holds only editions' own.)
 *
 * @param id - The identifier.
 * @returns The level its index rows' catalog ids have.
 */
export function levelOf(id: Identifier): Level {
  if (isSharedScheme(id.scheme)) return "edition";
  return id.level ?? (id.scheme === "librarything" ? "work" : "edition");
}

/**
 * The code an identifier's index rows store.
 *
 * @param id - The identifier.
 * @returns Its shared scheme's code, or the source code of its level.
 */
export function rowCode(id: Identifier): number {
  return isSharedScheme(id.scheme) ? SCHEMES[id.scheme] : SOURCE_CODES[levelOf(id)];
}

/** Index key length in bytes: a SHA-256 prefix. */
export const KEY_BYTES = 16;

/** Number of identifier index files; a key's first 12 bits pick one. */
export const INDEX_SHARDS = 4096;

/**
 * ISBN-13 check digit of 12 digits.
 *
 * @param digits - Exactly 12 ASCII digits.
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
 * @returns The ISBN-13, or undefined when it is not a valid ISBN.
 */
export function normalizeIsbn(raw: string): string | undefined {
  const s = raw.replace(/[\s-]/g, "").toUpperCase();
  if (/^\d{13}$/.test(s)) {
    if (!s.startsWith("978") && !s.startsWith("979")) return undefined;
    return isbn13Check(s.slice(0, 12)) === s.charAt(12) ? s : undefined;
  }
  if (/^\d{9}[\dX]$/.test(s)) {
    let sum = 0;
    for (let i = 0; i < 10; i++) {
      const c = s.charAt(i);
      sum += (c === "X" ? 10 : Number(c)) * (10 - i);
    }
    if (sum % 11 !== 0) return undefined;
    const body = "978" + s.slice(0, 9);
    return body + isbn13Check(body);
  }
  return undefined;
}

/**
 * Normalizes an OCLC number: drops an ocm/ocn/on or (OCoLC) prefix and
 * leading zeros.
 *
 * @param raw - Untrusted text.
 * @returns The digits, or undefined when it is not an OCLC number.
 */
export function normalizeOclc(raw: string): string | undefined {
  const s = raw
    .trim()
    .replace(/^\(OCoLC\)/i, "")
    .replace(/^(ocm|ocn|on)/i, "");
  if (!/^\d{1,12}$/.test(s)) return undefined;
  const digits = s.replace(/^0+/, "");
  return digits === "" ? undefined : digits;
}

/**
 * Normalizes an LCCN as the Library of Congress specifies: no blanks,
 * nothing after a slash, and a hyphenated serial padded to six digits.
 *
 * @param raw - Untrusted text.
 * @returns The normalized LCCN, or undefined when it is not one.
 */
export function normalizeLccn(raw: string): string | undefined {
  let s = raw.replace(/\s/g, "").toLowerCase();
  const slash = s.indexOf("/");
  if (slash >= 0) s = s.slice(0, slash);
  const hyphen = s.indexOf("-");
  if (hyphen >= 0) {
    const serial = s.slice(hyphen + 1);
    if (!/^\d{1,6}$/.test(serial)) return undefined;
    s = s.slice(0, hyphen) + serial.padStart(6, "0");
  }
  return /^[a-z]{0,3}\d{8,10}$/.test(s) ? s : undefined;
}

/**
 * Normalizes an Open Library key or id (`/books/OL1M`, `OL1W`).
 *
 * @param raw - Untrusted text.
 * @returns The bare id such as `OL1M`, or undefined.
 */
export function normalizeOlid(raw: string): string | undefined {
  const m = /^(?:\/(?:books|works|authors)\/)?(OL[1-9]\d{0,9}[MWA])$/.exec(raw.trim());
  return m?.[1];
}

/**
 * Normalizes an ASIN: ten upper-case letters or digits.
 *
 * @param raw - Untrusted text.
 * @returns The ASIN, or undefined.
 */
export function normalizeAsin(raw: string): string | undefined {
  const trimmed = raw.trim();
  // ASCII only: Unicode upper-casing can lengthen a string (ß becomes SS).
  if (!/^[A-Za-z0-9]{10}$/.test(trimmed)) return undefined;
  const s = trimmed.toUpperCase();
  return /^[A-Z0-9]{10}$/.test(s) ? s : undefined;
}

/**
 * Normalizes an id that is a plain number, up to 12 digits without
 * leading zeros: a LibriVox recording, a Project Gutenberg ebook, a
 * Goodreads book (an edition) or a LibraryThing work.
 *
 * @param raw - Untrusted text.
 * @returns The digits, or undefined.
 */
export function normalizeNumber(raw: string): string | undefined {
  const s = raw.trim();
  return /^[1-9]\d{0,11}$/.test(s) ? s : undefined;
}

/** Longest text read as a source's id, in UTF-16 units: more than any valid one takes. */
export const MAX_RAW_SOURCE_ID = 4 * MAX_SOURCE_ID;

/**
 * Normalizes an id of a source not in KNOWN_LABELS: trimmed, in Unicode's
 * composed form (NFC), and otherwise kept as it is.
 *
 * @param raw - Untrusted text.
 * @returns The id, or undefined when it is empty, longer than
 *   MAX_SOURCE_ID, or holds characters that do not print or half a
 *   surrogate pair.
 */
function normalizeSourceId(raw: string): string | undefined {
  // No text this long fits, so none is worth composing.
  if (raw.length > MAX_RAW_SOURCE_ID) return undefined;
  const s = raw.trim().normalize("NFC");
  if (s === "" || /[\p{Cc}\p{Cf}\p{Cs}\p{Zl}\p{Zp}]/u.test(s)) return undefined;
  return new TextEncoder().encode(s).length > MAX_SOURCE_ID ? undefined : s;
}

/**
 * Normalizes an identifier.
 *
 * @param scheme - Its shared scheme, or its source's label.
 * @param raw - Untrusted text.
 * @returns The identifier, or undefined when the text is not valid for the
 *   scheme or the scheme is neither shared nor a label a source may use.
 */
export function normalize(scheme: Scheme, raw: string): Identifier | undefined {
  let value: string | undefined;
  switch (scheme) {
    case "isbn":
      value = normalizeIsbn(raw);
      break;
    case "oclc":
      value = normalizeOclc(raw);
      break;
    case "lccn":
      value = normalizeLccn(raw);
      break;
    case "olid":
      value = normalizeOlid(raw);
      break;
    case "asin":
      value = normalizeAsin(raw);
      break;
    case "librivox":
    case "gutenberg":
    case "goodreads":
    case "librarything":
    case "hardcover":
      value = normalizeNumber(raw);
      break;
    default:
      if (LABEL_PATTERN.test(scheme) && !RESERVED_LABELS.has(scheme))
        value = normalizeSourceId(raw);
      break;
  }
  return value === undefined ? undefined : { scheme, value };
}

/**
 * Index key of an identifier: the first 16 bytes of SHA-256 over
 * `scheme:value`.
 *
 * @param id - A normalized identifier.
 * @returns The 16-byte key.
 */
export async function indexKey(id: Identifier): Promise<Uint8Array> {
  const digest = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(`${id.scheme}:${id.value}`),
  );
  return new Uint8Array(digest, 0, KEY_BYTES);
}

/**
 * Index file a key belongs to: its first 12 bits.
 *
 * @param key - A 16-byte index key.
 * @returns Shard number in [0, 4096).
 */
export function indexShard(key: Uint8Array): number {
  return ((key[0] ?? 0) << 4) | ((key[1] ?? 0) >> 4);
}

/**
 * Compares two byte strings in unsigned lexicographic order.
 *
 * @param a - First.
 * @param b - Second.
 * @returns Negative, zero or positive as a sorts before, with or after b.
 */
export function compareBytes(a: Uint8Array, b: Uint8Array): number {
  const n = Math.min(a.length, b.length);
  for (let i = 0; i < n; i++) {
    const d = (a[i] ?? 0) - (b[i] ?? 0);
    if (d !== 0) return d;
  }
  return a.length - b.length;
}
