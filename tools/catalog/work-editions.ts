/** First choices from a work's full set of editions. Only the live records can supply store IDs. */
import { compareBytes } from "./identifiers.ts";
import { formatId, type CatalogId } from "./ids.ts";
import type { RangeReader } from "./search.ts";

/** Keep one edition slot for the preferred recording or the first catalog result. */
export const WORK_SAMPLE = 12;
/** One 4 KiB range covers a 14-bit work prefix. */
export const PRIORITY_PAGE = 4096;
/** Count of immutable pages. */
export const PRIORITY_PAGES = 1 << 14;
/** Each row stores a work ID, a count and up to eleven 16-byte edition IDs. */
export const PRIORITY_ROW = 16 * WORK_SAMPLE + 1;
/** Magic and version for a Bookclerk edition priority page. */
export const PRIORITY_VERSION = 0x42434501;
/** Header includes the version, page number and row count. */
export const PRIORITY_HEADER = 8;
/** Bytes covered by each page's trailing digest. */
export const PRIORITY_PAYLOAD = PRIORITY_PAGE - 32;
/** No page may be truncated during the build. */
export const PRIORITY_CAP = Math.floor((PRIORITY_PAYLOAD - PRIORITY_HEADER) / PRIORITY_ROW);

/** Catalog snapshot whose confirmed edition links were examined. */
export const PRIORITY_GENERATION = "ol-2026-11-30-b";
const PATH = "editions/v1/13a7158343bf3db69247370ba680b31f7ce33d5c858ef900205e7b54e1bbaa22.bin";

/** High fourteen bits of a canonical work id. */
export function priorityPrefix(bytes: Uint8Array) {
  return (bytes[0]! << 6) | (bytes[1]! >>> 2);
}

/** Read an exact work match. Treat malformed, ambiguous and unavailable hints as absent. */
export async function editionPriorities(read: RangeReader, work: CatalogId): Promise<string[]> {
  if (work.kind !== "work" || work.bytes.length !== 16) return [];
  const page = priorityPrefix(work.bytes);
  const bytes = await read(PATH, page * PRIORITY_PAGE, PRIORITY_PAGE);
  return prioritiesInPage(bytes, work);
}

/** Check the complete page and select an exact match, without any network reads. */
export async function prioritiesInPage(bytes: Uint8Array, work: CatalogId): Promise<string[]> {
  if (work.kind !== "work" || work.bytes.length !== 16 || bytes.length !== PRIORITY_PAGE) return [];
  const page = priorityPrefix(work.bytes);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const count = view.getUint16(6);
  if (view.getUint32(0) !== PRIORITY_VERSION || view.getUint16(4) !== page || count > PRIORITY_CAP)
    return [];
  const digest = await crypto.subtle.digest("SHA-256", bytes.subarray(0, PRIORITY_PAYLOAD));
  if (compareBytes(new Uint8Array(digest), bytes.subarray(PRIORITY_PAYLOAD))) return [];
  const result = new Set<string>();
  for (let i = 0; i < count; i++) {
    const offset = PRIORITY_HEADER + i * PRIORITY_ROW;
    if (compareBytes(bytes.subarray(offset, offset + 16), work.bytes)) continue;
    const size = bytes[offset + 16]!;
    if (result.size || !size || size >= WORK_SAMPLE) return [];
    for (let j = 0; j < size; j++) {
      const start = offset + 17 + j * 16;
      result.add(formatId({ kind: "edition", bytes: bytes.subarray(start, start + 16) }));
    }
    if (result.size !== size) return [];
  }
  return [...result];
}
