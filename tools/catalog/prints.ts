// Contributed fingerprints: the bytes a catalog plugin uploads and how two
// prints are compared (docs/adr/global-catalog.md#fingerprint-intake,
// docs/adr/audio-fingerprints.md).
//
// A print on the wire is one byte, Chromaprint's algorithm number, and
// then every 32-bit hash, big-endian. That is exactly what a node hashes
// into a print's digest, so the SHA-256 of an upload's body is the digest
// the offer named, and the Worker checks one against the other without
// trusting either.
//
// The body is untrusted input: parsePrint turns it sans-IO into hashes or a
// reason, and prints.fuzz.test.ts replays and mutates its seed corpus
// against an independent reading.

/** Name of the one algorithm accepted, as nodes store it. */
export const PRINT_ALGORITHM = "chromaprint-1";

/** Chromaprint's own number for PRINT_ALGORITHM, the first byte of a print. */
export const PRINT_ALGORITHM_ID = 1;

/** Most hashes in one print: about 103 hours of audio at 8.08 a second. */
export const MAX_PRINT_HASHES = 3_000_000;

/** Longest print body accepted, in bytes. */
export const MAX_PRINT_BODY = 1 + 4 * MAX_PRINT_HASHES;

/** Microseconds of audio between one hash and the next. */
export const HASH_MICROS = 123_810;

/**
 * Share of differing bits under which two prints are one recording. Over
 * 993 measured books, re-encoded copies differed in at most 9% of their
 * bits and the closest different book in 34%.
 */
export const SAME_RECORDING_ERROR = 0.2;

/** Hashes one print may be shifted against another when they are compared. */
export const COMPARE_SHIFT = 4;

/** Fewest hashes in a clip to match: about seven seconds of audio. */
export const MIN_CLIP_HASHES = 60;

/** Most hashes in a clip to match: about two minutes of audio. */
export const MAX_CLIP_HASHES = 1000;

/** Longest clip body accepted, in bytes. */
export const MAX_CLIP_BODY = 1 + 4 * MAX_CLIP_HASHES;

/** Why a print body was refused. */
export type PrintRefusal = "empty" | "algorithm" | "length" | "too_long";

/** The outcome of parsing a print body. */
export type PrintParse =
  | { readonly ok: true; readonly hashes: Uint32Array }
  | { readonly ok: false; readonly reason: PrintRefusal };

/**
 * Parses a print body.
 *
 * @param body - The request body's bytes.
 * @returns The hashes in order, or why the body was refused: no bytes,
 *   another algorithm's number, no hash or a cut one, or more than
 *   MAX_PRINT_HASHES.
 */
export function parsePrint(body: Uint8Array): PrintParse {
  if (body.length === 0) return { ok: false, reason: "empty" };
  if (body[0] !== PRINT_ALGORITHM_ID) return { ok: false, reason: "algorithm" };
  const bytes = body.length - 1;
  if (bytes === 0 || bytes % 4 !== 0) return { ok: false, reason: "length" };
  const count = bytes / 4;
  if (count > MAX_PRINT_HASHES) return { ok: false, reason: "too_long" };
  const view = new DataView(body.buffer, body.byteOffset + 1, bytes);
  const hashes = new Uint32Array(count);
  for (let i = 0; i < count; i++) hashes[i] = view.getUint32(4 * i);
  return { ok: true, hashes };
}

/** Why a clip body was refused. */
export type ClipRefusal = PrintRefusal | "too_short";

/** The outcome of parsing a clip body. */
export type ClipParse =
  | { readonly ok: true; readonly hashes: Uint32Array }
  | { readonly ok: false; readonly reason: ClipRefusal };

/**
 * Parses a clip to match: a print's bytes, of a stretch of audio rather
 * than a whole file.
 *
 * @param body - The request body's bytes.
 * @returns The hashes in order, or why the body was refused: as parsePrint
 *   refuses a print, or with fewer than MIN_CLIP_HASHES or more than
 *   MAX_CLIP_HASHES hashes.
 */
export function parseClip(body: Uint8Array): ClipParse {
  if (body.length > MAX_CLIP_BODY) return { ok: false, reason: "too_long" };
  const parsed = parsePrint(body);
  if (!parsed.ok) return parsed;
  if (parsed.hashes.length < MIN_CLIP_HASHES) return { ok: false, reason: "too_short" };
  return parsed;
}

/**
 * The bytes of a print, as a node uploads them.
 *
 * @param hashes - The hashes in order.
 * @returns The algorithm byte and the hashes, big-endian.
 */
export function printBytes(hashes: Uint32Array): Uint8Array<ArrayBuffer> {
  const bytes = new Uint8Array(1 + 4 * hashes.length);
  bytes[0] = PRINT_ALGORITHM_ID;
  const view = new DataView(bytes.buffer);
  hashes.forEach((hash, i) => view.setUint32(1 + 4 * i, hash));
  return bytes;
}

/**
 * Set bits in a 32-bit value.
 *
 * @param value - The value.
 * @returns How many of its bits are one.
 */
function popcount(value: number): number {
  let v = value >>> 0;
  v -= (v >>> 1) & 0x55555555;
  v = (v & 0x33333333) + ((v >>> 2) & 0x33333333);
  return (((v + (v >>> 4)) & 0x0f0f0f0f) * 0x01010101) >>> 24;
}

/**
 * Whether two hash counts can belong to one recording: within one percent
 * of the longer, or within twice COMPARE_SHIFT for short prints.
 *
 * @param a - Hashes in one print.
 * @param b - Hashes in the other.
 * @returns True when the lengths agree that closely.
 */
export function comparableLengths(a: number, b: number): boolean {
  return Math.abs(a - b) <= Math.max(2 * COMPARE_SHIFT, Math.max(a, b) / 100);
}

/**
 * The smallest share of differing bits between two prints over the
 * shifts tried: one print slid up to COMPARE_SHIFT hashes either way
 * against the other, compared where they overlap.
 *
 * @param a - One print's hashes.
 * @param b - The other's.
 * @returns The share from 0 to 1, or 1 when the lengths cannot belong to
 *   one recording or no shift leaves an overlap.
 */
export function printError(a: Uint32Array, b: Uint32Array): number {
  if (!comparableLengths(a.length, b.length)) return 1;
  let best = 1;
  for (let shift = -COMPARE_SHIFT; shift <= COMPARE_SHIFT; shift++) {
    // Hash i of a sits beside hash i + shift of b.
    const from = Math.max(0, -shift);
    const to = Math.min(a.length, b.length - shift);
    if (to <= from) continue;
    let differing = 0;
    for (let i = from; i < to; i++) differing += popcount((a[i] ?? 0) ^ (b[i + shift] ?? 0));
    best = Math.min(best, differing / (32 * (to - from)));
  }
  return best;
}

/**
 * Whether two prints are one recording.
 *
 * @param a - One print's hashes.
 * @param b - The other's.
 * @returns True when fewer than SAME_RECORDING_ERROR of their bits differ.
 */
export function sameRecording(a: Uint32Array, b: Uint32Array): boolean {
  return printError(a, b) < SAME_RECORDING_ERROR;
}

/**
 * The smallest share of differing bits between a clip and a stretch of a
 * print, with the clip slid up to COMPARE_SHIFT hashes either way from
 * where the index placed it.
 *
 * @param clip - The clip's hashes.
 * @param stretch - Hashes of the print around the place.
 * @param at - Where in `stretch` the clip's first hash is expected; it may
 *   be negative when the clip starts before the stretch.
 * @returns The share from 0 to 1, and the clip's start in `stretch` at the
 *   shift that gave it; a share of 1 when no shift leaves MIN_CLIP_HASHES
 *   hashes of overlap.
 */
export function clipError(
  clip: Uint32Array,
  stretch: Uint32Array,
  at: number,
): { readonly error: number; readonly start: number } {
  let best = { error: 1, start: at };
  for (let shift = -COMPARE_SHIFT; shift <= COMPARE_SHIFT; shift++) {
    // Hash i of the clip sits beside hash start + i of the stretch.
    const start = at + shift;
    const from = Math.max(0, -start);
    const to = Math.min(clip.length, stretch.length - start);
    if (to - from < MIN_CLIP_HASHES) continue;
    let differing = 0;
    for (let i = from; i < to; i++)
      differing += popcount((clip[i] ?? 0) ^ (stretch[start + i] ?? 0));
    const error = differing / (32 * (to - from));
    if (error < best.error) best = { error, start };
  }
  return best;
}
