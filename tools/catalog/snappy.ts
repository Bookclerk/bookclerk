// Snappy decoding for the Parquet files the Worker reads back from the
// bucket (docs/adr/global-catalog.md#fingerprint-files).
//
// The Parquet library's own decoder trusts the lengths in the stream: a
// damaged length walks it through billions of steps before it gives up,
// seconds of CPU for a page of a few hundred bytes. This one checks every
// length against the input and the output before it acts on it, so its
// work is bounded by the two sizes, and it refuses a stream that does not
// fill the output exactly.

import type { Compressors } from "hyparquet";

/**
 * Most bytes one page of a published file may unpack to. The writers'
 * pages hold one row group of a column, a few megabytes at the very most
 * (256 prints of 256 subjects each in a fingerprint file, 1,500 rows of an
 * index, 250 records).
 */
export const MAX_PAGE_BYTES = 16 * 1024 * 1024;

/** A stream that is not Snappy, or not of the length it was said to be. */
export class SnappyError extends Error {}

/**
 * Decodes one Snappy block.
 *
 * @param input - The compressed bytes.
 * @param outputLength - The length the decoded bytes must have.
 * @returns The decoded bytes.
 * @throws SnappyError when the stream's own length differs from
 *   `outputLength`, an element runs past the input or the output, a copy
 *   reaches back before the output's start, or the output is not filled.
 */
export function snappyDecode(input: Uint8Array, outputLength: number): Uint8Array<ArrayBuffer> {
  const end = input.length;
  let pos = 0;
  // The preamble: the decoded length, seven bits a byte, low bits first.
  let said = 0;
  for (let shift = 0; ; shift += 7) {
    const byte = input[pos++];
    if (byte === undefined || shift > 28) throw new SnappyError("snappy: bad length");
    said += (byte & 0x7f) * 2 ** shift;
    if (byte < 0x80) break;
  }
  if (said !== outputLength) throw new SnappyError("snappy: length differs from the page's");
  const output = new Uint8Array(outputLength);
  let out = 0;
  while (pos < end) {
    const tag = input[pos++] as number;
    const kind = tag & 3;
    if (kind === 0) {
      // A literal: bytes copied from the stream.
      let length = (tag >>> 2) + 1;
      if (length > 60) {
        const bytes = length - 60;
        if (pos + bytes > end) throw new SnappyError("snappy: literal length cut short");
        length = 1;
        for (let i = 0; i < bytes; i++) length += (input[pos + i] as number) * 2 ** (8 * i);
        pos += bytes;
      }
      if (length > end - pos || length > outputLength - out)
        throw new SnappyError("snappy: literal past the end");
      output.set(input.subarray(pos, pos + length), out);
      pos += length;
      out += length;
      continue;
    }
    // A copy: bytes repeated from earlier in the output.
    const width = kind === 1 ? 1 : kind === 2 ? 2 : 4;
    if (pos + width > end) throw new SnappyError("snappy: copy cut short");
    let offset = 0;
    for (let i = 0; i < width; i++) offset += (input[pos + i] as number) * 2 ** (8 * i);
    pos += width;
    let length = (tag >>> 2) + 1;
    if (kind === 1) {
      length = ((tag >>> 2) & 7) + 4;
      offset += (tag >>> 5) * 256;
    }
    if (offset === 0 || offset > out || length > outputLength - out)
      throw new SnappyError("snappy: copy out of range");
    // Byte by byte: a copy may overlap what it writes.
    for (let i = 0; i < length; i++) output[out + i] = output[out + i - offset] as number;
    out += length;
  }
  if (out !== outputLength) throw new SnappyError("snappy: output not filled");
  return output;
}

/**
 * Unpacks pages for every Parquet reader of the Worker. A page whose
 * header claims more than MAX_PAGE_BYTES is refused, because the size is
 * the file's own word; and the bytes are decoded by snappyDecode, whose
 * work is bounded by the page's two sizes whatever the stream says.
 */
export const BOUNDED: Compressors = {
  SNAPPY: (input, outputLength) => {
    if (outputLength > MAX_PAGE_BYTES) throw new SnappyError("a page claims too many bytes");
    return snappyDecode(input, outputLength);
  },
};
