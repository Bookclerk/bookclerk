// Global catalog ids (docs/adr/global-catalog.md#catalog-ids).
//
// A catalog id is 128 bits written as a type letter and 26 Crockford
// base32 characters, for example `E0F3K…`. The first 12 bits name one of
// 4,096 buckets; records of one bucket live in the same files, and a work's
// expressions and editions are minted in the work's bucket so they stay
// together. Records first seen from nodes get random ids (mintId); records
// an import brings in get ids derived from their own source key alone
// (derivedId), so a rebuilt base gives every record the id it had before,
// even when Open Library has moved an edition to another work.

/** The kind of record a catalog id names, by its type letter. */
export type CatalogKind = "work" | "expression" | "edition" | "person" | "series";

/** Type letter for each kind. */
const KIND_LETTER: Readonly<Record<CatalogKind, string>> = {
  work: "W",
  expression: "X",
  edition: "E",
  person: "P",
  series: "S",
};

/** Kind for each type letter. */
const LETTER_KIND: ReadonlyMap<string, CatalogKind> = new Map(
  (Object.entries(KIND_LETTER) as [CatalogKind, string][]).map(([kind, letter]) => [letter, kind]),
);

/** Crockford base32 alphabet (no I, L, O, U). */
const ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/** Number of buckets; a bucket is the id's first 12 bits. */
export const BUCKET_COUNT = 4096;

/** Characters after the type letter: 26 × 5 bits = 130, the top 2 always zero. */
const BODY_LENGTH = 26;

/** A parsed catalog id. */
export interface CatalogId {
  /** What the id names. */
  readonly kind: CatalogKind;
  /** The 16 id bytes, big-endian. */
  readonly bytes: Uint8Array;
}

/**
 * Bucket of a 16-byte id: its first 12 bits.
 *
 * @param bytes - The id's 16 bytes.
 * @returns Bucket number in [0, 4096).
 */
export function bucketOf(bytes: Uint8Array): number {
  return ((bytes[0] ?? 0) << 4) | ((bytes[1] ?? 0) >> 4);
}

/**
 * Mints a new id of a kind.
 *
 * @param kind - What the id names.
 * @param bucket - Bucket to mint in (a work's own bucket for its
 *   expressions and editions); a random bucket when omitted.
 * @param random - Source of random bytes; crypto.getRandomValues by default.
 * @returns The new id.
 * @throws RangeError when bucket is outside [0, 4096).
 */
export function mintId(
  kind: CatalogKind,
  bucket?: number,
  random: (bytes: Uint8Array) => void = (b) => crypto.getRandomValues(b),
): CatalogId {
  const bytes = new Uint8Array(16);
  random(bytes);
  if (bucket !== undefined) {
    if (!Number.isInteger(bucket) || bucket < 0 || bucket >= BUCKET_COUNT) {
      throw new RangeError(`bucket ${bucket} is outside [0, ${BUCKET_COUNT})`);
    }
    bytes[0] = bucket >> 4;
    bytes[1] = ((bucket & 0x0f) << 4) | ((bytes[1] ?? 0) & 0x0f);
  }
  return { kind, bytes };
}

/**
 * Writes an id as text: its type letter and 26 base32 characters.
 *
 * @param id - The id.
 * @returns The id's text form.
 */
export function formatId(id: CatalogId): string {
  let value = 0n;
  for (const byte of id.bytes) value = (value << 8n) | BigInt(byte);
  let body = "";
  for (let i = 0; i < BODY_LENGTH; i++) {
    body = ALPHABET.charAt(Number(value & 31n)) + body;
    value >>= 5n;
  }
  return KIND_LETTER[id.kind] + body;
}

/**
 * Parses an id's text form. Lower case is accepted, as Crockford allows;
 * the confusable letters I, L and O are not, so every id has one spelling.
 *
 * @param text - Untrusted text.
 * @returns The id, or undefined when the text is not one.
 */
export function parseId(text: string): CatalogId | undefined {
  // ASCII only: Unicode upper-casing can lengthen a string (ß becomes SS).
  if (text.length !== BODY_LENGTH + 1 || !/^[\x21-\x7e]+$/.test(text)) return undefined;
  const upper = text.toUpperCase();
  const kind = LETTER_KIND.get(upper.charAt(0));
  if (kind === undefined) return undefined;
  let value = 0n;
  for (let i = 1; i < upper.length; i++) {
    const digit = ALPHABET.indexOf(upper.charAt(i));
    if (digit < 0) return undefined;
    value = (value << 5n) | BigInt(digit);
  }
  if (value >> 128n !== 0n) return undefined;
  const bytes = new Uint8Array(16);
  for (let i = 15; i >= 0; i--) {
    bytes[i] = Number(value & 0xffn);
    value >>= 8n;
  }
  return { kind, bytes };
}

/** Domain prefix of the hashes derived ids come from. */
const DERIVED_DOMAIN = "bookclerk-catalog:";

/**
 * First 16 bytes of SHA-256 over the domain prefix and a source key.
 *
 * @param source - Source key, such as `ol:OL1M`.
 * @returns The 16 bytes.
 */
async function sourceHash(source: string): Promise<Uint8Array> {
  const digest = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(DERIVED_DOMAIN + source),
  );
  return new Uint8Array(digest, 0, 16);
}

/**
 * The id of a record an import brings in, derived from its source key: the
 * first 16 bytes of SHA-256 over `bookclerk-catalog:<source>`, with the
 * bucket bits taken from another key's hash when the record belongs with
 * one (an edition with its work).
 *
 * @param kind - What the id names.
 * @param source - The record's source key, such as `ol:OL1M`.
 * @param bucketSource - Source key whose bucket the id shares, such as the
 *   edition's work `ol:OL1W`; the id's own bucket when omitted.
 * @returns The id; the same inputs always give the same id.
 */
export async function derivedId(
  kind: CatalogKind,
  source: string,
  bucketSource?: string,
): Promise<CatalogId> {
  const bytes = await sourceHash(source);
  if (bucketSource !== undefined) {
    const bucket = bucketOf(await sourceHash(bucketSource));
    bytes[0] = bucket >> 4;
    bytes[1] = ((bucket & 0x0f) << 4) | ((bytes[1] ?? 0) & 0x0f);
  }
  return { kind, bytes };
}

/**
 * Id of an Open Library edition, in a bucket of its own: Open Library moves
 * editions between works and merges works, and the id must not change when
 * it does.
 *
 * @param olid - The edition's id, such as `OL1M`.
 * @returns The id.
 */
export function openLibraryEditionId(olid: string): Promise<CatalogId> {
  return derivedId("edition", `ol:${olid}`);
}

/**
 * Id of an Open Library work.
 *
 * @param olid - The work's id, such as `OL1W`.
 * @returns The id.
 */
export function openLibraryWorkId(olid: string): Promise<CatalogId> {
  return derivedId("work", `ol:${olid}`);
}

/**
 * Id of an Open Library author.
 *
 * @param olid - The author's id, such as `OL1A`.
 * @returns The id.
 */
export function openLibraryPersonId(olid: string): Promise<CatalogId> {
  return derivedId("person", `ol:${olid}`);
}
