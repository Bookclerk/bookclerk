// Global catalog ids (docs/adr/global-catalog.md#catalog-ids).
//
// A catalog id is 128 random bits written as a type letter and 26 Crockford
// base32 characters, for example `E0F3K…`. The first 12 bits name one of
// 4,096 buckets; records of one bucket live in the same files, and a work's
// expressions and editions are minted in the work's bucket so they stay
// together.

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
