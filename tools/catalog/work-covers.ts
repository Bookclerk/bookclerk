import type { CatalogId } from "./ids.ts";
import type { RangeReader } from "./search.ts";
import { compareBytes } from "./identifiers.ts";

/** Each of the 65,536 possible two-byte work prefixes gets one immutable page. */
export const COVER_PAGE = 4096;
/** BCJ v1, followed by the two-byte page number and two-byte row count (big endian). */
export const COVER_VERSION = 0x42434a01;
/** Fourteen remaining work bytes and a positive Open Library cover number. */
export const COVER_ROW = 18;
/** A SHA-256 checksum closes each page, including the padding. */
export const COVER_PAYLOAD = COVER_PAGE - 32;
/** Reserved header length in bytes. */
export const COVER_HEADER = 8;
/** Overflow invalidates the build, so a missing lookup always means absent. */
export const COVER_CAPACITY = Math.floor((COVER_PAYLOAD - COVER_HEADER) / COVER_ROW);

/** First 16 bits of an exact work ID, in network order. */
export function coverPrefix(id: Uint8Array): number {
  return (id[0]! << 8) | id[1]!;
}

/** A snapshot can use only its own verified projection. Rotate these values together. */
export const COVER_GENERATION = "ol-2026-11-30-b";
const COVER_PATH = "covers/v1/28f0ae847ef9110502ea3a1f6d4a897740c38f186ec2800d0e50486b45fd06d6.bin";

/**
 * Read an exact work match, checking the page identity and digest before using any row.
 *
 * @param bytes - One complete page with its trailing SHA-256 digest.
 * @param work - Work whose first two bytes select this page.
 * @returns The public jacket number when present on a valid page.
 */
export async function coverInPage(bytes: Uint8Array, work: CatalogId): Promise<number | undefined> {
  if (work.kind !== "work" || work.bytes.length !== 16 || bytes.length !== COVER_PAGE) return;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const count = view.getUint16(6);
  if (
    view.getUint32(0) !== COVER_VERSION ||
    view.getUint16(4) !== coverPrefix(work.bytes) ||
    count > COVER_CAPACITY
  )
    return;
  const digest = await crypto.subtle.digest("SHA-256", bytes.subarray(0, COVER_PAYLOAD));
  if (compareBytes(new Uint8Array(digest), bytes.subarray(COVER_PAYLOAD)) !== 0) return;
  const key = work.bytes.subarray(2);
  let result: number | undefined;
  for (let i = 0; i < count; i++) {
    const start = COVER_HEADER + i * COVER_ROW;
    const end = start + COVER_ROW - 4;
    if (compareBytes(bytes.subarray(start, end), key) !== 0) continue;
    const id = view.getUint32(end);
    if (result !== undefined || id === 0 || id > 2147483647) return;
    result = id;
  }
  return result;
}

/**
 * One cached range per work. The request contains no title, query or patron identity.
 *
 * @param read - The catalog's immutable range reader.
 * @param work - A validated, live work with a title.
 * @returns Its exact work jacket, if present.
 */
export async function workCover(read: RangeReader, work: CatalogId) {
  const page = await read(COVER_PATH, coverPrefix(work.bytes) * COVER_PAGE, COVER_PAGE);
  return coverInPage(page, work);
}
