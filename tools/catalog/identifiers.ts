// Book identifiers: normalization and the hashed keys of the identifier
// index (docs/adr/global-catalog.md#identifier-index).
//
// Every identifier is normalized to one spelling before hashing, so the
// same book looks up the same key whichever source spelled it: ISBN-10s
// become ISBN-13s, OCLC numbers lose their prefixes and leading zeros,
// LCCNs follow the Library of Congress normalization.

/** Identifier schemes the index holds. The number is the stored scheme code. */
export const SCHEMES = {
  isbn: 1,
  oclc: 2,
  lccn: 3,
  olid: 4,
  asin: 5,
  librivox: 6,
  gutenberg: 7,
  goodreads: 8,
  librarything: 9,
} as const;

/** One identifier scheme. */
export type Scheme = keyof typeof SCHEMES;

/**
 * Whether a scheme numbers works rather than editions. LibraryThing gives
 * all editions of a book one number, so its index rows hold the id of the
 * work; every other scheme's hold an edition's. (An Open Library id names
 * whichever its letter says, and the index holds only editions' own.)
 *
 * @param scheme - The scheme.
 * @returns True for a scheme whose index rows hold work ids.
 */
export function isWorkScheme(scheme: Scheme): boolean {
  return scheme === "librarything";
}

/** A normalized identifier. */
export interface Identifier {
  /** Its scheme. */
  readonly scheme: Scheme;
  /** Its one normalized spelling. */
  readonly value: string;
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
 * Normalizes an id that is a plain number, up to nine digits without
 * leading zeros: a LibriVox recording, a Project Gutenberg ebook, a
 * Goodreads book (an edition) or a LibraryThing work.
 *
 * @param raw - Untrusted text.
 * @returns The digits, or undefined.
 */
export function normalizeNumber(raw: string): string | undefined {
  const s = raw.trim();
  return /^[1-9]\d{0,8}$/.test(s) ? s : undefined;
}

/**
 * Normalizes an identifier of a scheme.
 *
 * @param scheme - Its scheme.
 * @param raw - Untrusted text.
 * @returns The identifier, or undefined when the text is not valid for the scheme.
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
      value = normalizeNumber(raw);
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
