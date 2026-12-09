// Resumable gzip/DEFLATE decoding (RFC 1951, RFC 1952) for the Open Library
// import (docs/adr/global-catalog.md#open-library-import).
//
// A monthly dump is gigabytes of gzip, far more than one Workflow step can
// decode inside its CPU limit, and the runtime's DecompressionStream cannot
// stop and resume across steps. This decoder works on a byte range at a
// time and stops only at DEFLATE block boundaries, returning a small
// checkpoint: the bit offset of the next block, the last 32 KiB of output
// (the back-reference window), the running CRC-32 and size. The next step
// fetches the dump from that offset and carries on.
//
// It is sans-IO: input bytes in, output bytes and a checkpoint out. The
// dump is untrusted, so every length and distance is checked and malformed
// data raises InflateError rather than reading out of bounds.

/** Window size DEFLATE back-references may reach. */
export const WINDOW = 32_768;

/**
 * Most output one call may hold beyond its maxOutput. Output is cut only at
 * block boundaries, and one DEFLATE block can expand about a thousand times,
 * so this bounds the memory a hostile block can take; a block that goes
 * past it is refused as invalid. Real dumps' blocks are far smaller.
 */
export const BLOCK_OUTPUT_LIMIT = 32 * 1024 * 1024;

/** Decoding failed because the data is not valid gzip or DEFLATE. */
export class InflateError extends Error {
  override name = "InflateError";
}

/** Where to resume decoding. Plain data, so a Workflow step can return it. */
export interface Checkpoint {
  /** Absolute bit offset, in the whole file, of the next DEFLATE block. */
  readonly bit: number;
  /** The last WINDOW bytes of output (fewer near the start). */
  readonly window: Uint8Array;
  /** CRC-32 of all output so far. */
  readonly crc: number;
  /** Bytes of output so far. */
  readonly size: number;
  /** True once the final block is decoded; bit is then byte-aligned at the gzip trailer. */
  readonly done: boolean;
}

/** One decoding call's result. */
export interface InflateStep {
  /** Output of the blocks decoded in this call. */
  readonly output: Uint8Array;
  /** Where the next call starts. */
  readonly checkpoint: Checkpoint;
}

/** Thrown inside the decoder when the input ends mid-block; never escapes. */
const OUT_OF_INPUT = Symbol("out of input");

/** Length base for codes 257..285. */
const LBASE = [
  3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
  163, 195, 227, 258,
];
/** Extra length bits for codes 257..285. */
const LEXT = [
  0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
/** Distance base for codes 0..29. */
const DBASE = [
  1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049,
  3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
/** Extra distance bits for codes 0..29. */
const DEXT = [
  0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13,
];
/** Order of code length code lengths in a dynamic block header. */
const CLORDER = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/** Bits the fast decoding table resolves at once. */
const FAST_BITS = 9;

/** A canonical Huffman code. */
interface Huffman {
  /** Codes of each length, index 0..15. */
  readonly count: Uint16Array;
  /** Symbols ordered by code. */
  readonly symbol: Uint16Array;
  /** Bit-reversed FAST_BITS-bit prefix → (symbol << 4) | length, 0 when longer. */
  readonly fast: Uint16Array;
}

/**
 * Which code a table is: the code-length code of a dynamic block header,
 * a literal/length or distance code, or the fixed distance code (30 of its
 * 32 five-bit codes are used, so it is incomplete by design).
 */
type CodeKind = "lengths" | "symbols" | "any";

/**
 * Builds a canonical Huffman code from code lengths.
 *
 * @param lengths - Code length of each symbol, 0 for unused.
 * @param mode - Which code this is, which decides when an incomplete code is valid.
 * @returns The code.
 * @throws InflateError when the lengths over-subscribe the code, or leave it
 *   incomplete where that is not allowed.
 */
function buildHuffman(lengths: ArrayLike<number>, mode: CodeKind): Huffman {
  const count = new Uint16Array(16);
  for (let i = 0; i < lengths.length; i++) count[lengths[i] ?? 0]! += 1;
  count[0] = 0;
  let left = 1;
  for (let len = 1; len <= 15; len++) {
    left = (left << 1) - (count[len] ?? 0);
    if (left < 0) throw new InflateError("over-subscribed Huffman code");
  }
  // As zlib's inflate_table does: an incomplete code is valid only when its
  // longest code is one bit (a single code), or when it has no codes at all,
  // and never for the code-length code.
  let maxLen = 0;
  for (let len = 1; len <= 15; len++) if ((count[len] ?? 0) > 0) maxLen = len;
  if (left > 0 && mode !== "any" && maxLen !== 0 && (mode === "lengths" || maxLen !== 1)) {
    throw new InflateError("incomplete Huffman code");
  }
  const offs = new Uint16Array(16);
  for (let len = 1; len < 15; len++) offs[len + 1] = (offs[len] ?? 0) + (count[len] ?? 0);
  const symbol = new Uint16Array(lengths.length);
  for (let s = 0; s < lengths.length; s++) {
    const len = lengths[s] ?? 0;
    if (len !== 0) symbol[offs[len]!++] = s;
  }
  // Fast table: walk codes in canonical order, assigning code values.
  const fast = new Uint16Array(1 << FAST_BITS);
  let code = 0;
  let index = 0;
  for (let len = 1; len <= FAST_BITS; len++) {
    for (let k = 0; k < (count[len] ?? 0); k++) {
      const sym = symbol[index++] ?? 0;
      let rev = 0;
      for (let b = 0; b < len; b++) rev |= ((code >> b) & 1) << (len - 1 - b);
      for (let fill = rev; fill < 1 << FAST_BITS; fill += 1 << len) fast[fill] = (sym << 4) | len;
      code++;
    }
    code <<= 1;
  }
  return { count, symbol, fast };
}

/** Fixed literal/length code. */
const FIXED_LEN = buildHuffman(
  Array.from({ length: 288 }, (_, i) => (i < 144 ? 8 : i < 256 ? 9 : i < 280 ? 7 : 8)),
  "symbols",
);
/** Fixed distance code (30 codes, two unused symbols are never valid). */
const FIXED_DIST = buildHuffman(new Array<number>(30).fill(5), "any");

/** CRC-32 table (IEEE). */
const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

/**
 * Continues a CRC-32 over more bytes.
 *
 * @param crc - CRC of the bytes before.
 * @param bytes - More bytes.
 * @returns The CRC including them.
 */
export function crc32(crc: number, bytes: Uint8Array): number {
  let c = ~crc >>> 0;
  for (let i = 0; i < bytes.length; i++)
    c = (CRC_TABLE[(c ^ (bytes[i] ?? 0)) & 0xff] ?? 0) ^ (c >>> 8);
  return ~c >>> 0;
}

/** Bit reader and output buffer for one call. */
class Decoder {
  /** Input bytes. */
  readonly input: Uint8Array;
  /** Absolute byte offset of input[0] in the file. */
  readonly base: number;
  /** Next input byte. */
  pos = 0;
  /** Buffered bits, least significant first. */
  bitbuf = 0;
  /** Number of buffered bits. */
  bitcnt = 0;
  /** Window then new output. */
  out: Uint8Array;
  /** Bytes used in out. */
  outLen: number;
  /** Largest outLen allowed; past it the block is refused. */
  limit = Infinity;

  /**
   * @param input - Input bytes.
   * @param base - Absolute byte offset of input[0].
   * @param window - Output window carried over.
   */
  constructor(input: Uint8Array, base: number, window: Uint8Array) {
    this.input = input;
    this.base = base;
    this.out = new Uint8Array(Math.max(1 << 16, window.length * 2));
    this.out.set(window);
    this.outLen = window.length;
  }

  /** Absolute bit offset of the next unread bit. */
  get bit(): number {
    return (this.base + this.pos) * 8 - this.bitcnt;
  }

  /**
   * Ensures n buffered bits (n ≤ 16).
   *
   * @param n - Bits needed.
   */
  need(n: number): void {
    while (this.bitcnt < n) {
      if (this.pos >= this.input.length) throw OUT_OF_INPUT;
      this.bitbuf |= (this.input[this.pos++] ?? 0) << this.bitcnt;
      this.bitcnt += 8;
    }
  }

  /**
   * Reads n bits (n ≤ 16).
   *
   * @param n - Bits to read.
   * @returns Their value.
   */
  bits(n: number): number {
    if (n === 0) return 0;
    this.need(n);
    const v = this.bitbuf & ((1 << n) - 1);
    this.bitbuf >>>= n;
    this.bitcnt -= n;
    return v;
  }

  /**
   * Decodes one symbol.
   *
   * @param h - The code.
   * @returns The symbol.
   * @throws InflateError on a code the table does not hold.
   */
  decode(h: Huffman): number {
    // Fast path when enough bits are at hand.
    while (this.bitcnt < FAST_BITS && this.pos < this.input.length) {
      this.bitbuf |= (this.input[this.pos++] ?? 0) << this.bitcnt;
      this.bitcnt += 8;
    }
    if (this.bitcnt >= FAST_BITS) {
      const entry = h.fast[this.bitbuf & ((1 << FAST_BITS) - 1)] ?? 0;
      if (entry !== 0) {
        const len = entry & 15;
        this.bitbuf >>>= len;
        this.bitcnt -= len;
        return entry >> 4;
      }
    }
    // Slow path, one bit at a time.
    let code = 0;
    let first = 0;
    let index = 0;
    for (let len = 1; len <= 15; len++) {
      code |= this.bits(1);
      const count = h.count[len] ?? 0;
      if (code - count < first) return h.symbol[index + (code - first)] ?? 0;
      index += count;
      first += count;
      first <<= 1;
      code <<= 1;
    }
    throw new InflateError("invalid Huffman code");
  }

  /**
   * Appends one byte of output.
   *
   * @param byte - The byte.
   */
  emit(byte: number): void {
    if (this.outLen === this.out.length || this.outLen >= this.limit) this.grow(1);
    this.out[this.outLen++] = byte;
  }

  /**
   * Makes room for n more output bytes.
   *
   * @param n - Bytes needed.
   */
  grow(n: number): void {
    if (this.outLen + n > this.limit) throw new InflateError("block output over the limit");
    if (this.outLen + n <= this.out.length) return;
    const next = new Uint8Array(Math.max(this.out.length * 2, this.outLen + n));
    next.set(this.out.subarray(0, this.outLen));
    this.out = next;
  }

  /**
   * Decodes a stored block's body.
   */
  stored(): void {
    // Skip to the byte boundary, returning whole bytes the fast path pre-read.
    this.pos -= this.bitcnt >> 3;
    this.bitbuf = 0;
    this.bitcnt = 0;
    if (this.pos + 4 > this.input.length) throw OUT_OF_INPUT;
    const i = this.input;
    const len = (i[this.pos] ?? 0) | ((i[this.pos + 1] ?? 0) << 8);
    const nlen = (i[this.pos + 2] ?? 0) | ((i[this.pos + 3] ?? 0) << 8);
    if (len !== (~nlen & 0xffff)) throw new InflateError("stored block length check failed");
    if (this.pos + 4 + len > i.length) throw OUT_OF_INPUT;
    this.grow(len);
    this.out.set(i.subarray(this.pos + 4, this.pos + 4 + len), this.outLen);
    this.outLen += len;
    this.pos += 4 + len;
  }

  /**
   * Decodes a compressed block's body.
   *
   * @param lencode - Literal/length code.
   * @param distcode - Distance code.
   * @param floor - Index in out before which no back-reference may reach (no history before the stream start).
   */
  codes(lencode: Huffman, distcode: Huffman, floor: number): void {
    for (;;) {
      const sym = this.decode(lencode);
      if (sym < 256) {
        this.emit(sym);
      } else if (sym === 256) {
        return;
      } else {
        const li = sym - 257;
        if (li >= 29) throw new InflateError("invalid length code");
        const len = (LBASE[li] ?? 0) + this.bits(LEXT[li] ?? 0);
        const di = this.decode(distcode);
        if (di >= 30) throw new InflateError("invalid distance code");
        const dist = (DBASE[di] ?? 0) + this.bits(DEXT[di] ?? 0);
        if (dist > this.outLen - floor) throw new InflateError("distance too far back");
        this.grow(len);
        const out = this.out;
        let from = this.outLen - dist;
        for (let k = 0; k < len; k++) out[this.outLen++] = out[from++] ?? 0;
      }
    }
  }

  /**
   * Reads a dynamic block's code tables.
   *
   * @returns The literal/length and distance codes.
   */
  dynamicTables(): [Huffman, Huffman] {
    const nlen = this.bits(5) + 257;
    const ndist = this.bits(5) + 1;
    const ncode = this.bits(4) + 4;
    if (nlen > 286 || ndist > 30) throw new InflateError("bad dynamic block counts");
    const cl = new Array<number>(19).fill(0);
    for (let k = 0; k < ncode; k++) cl[CLORDER[k] ?? 0] = this.bits(3);
    const lencode = buildHuffman(cl, "lengths");
    const lengths: number[] = [];
    while (lengths.length < nlen + ndist) {
      const sym = this.decode(lencode);
      if (sym < 16) {
        lengths.push(sym);
      } else {
        let len = 0;
        let rep: number;
        if (sym === 16) {
          if (lengths.length === 0) throw new InflateError("repeat with no previous length");
          len = lengths[lengths.length - 1] ?? 0;
          rep = 3 + this.bits(2);
        } else if (sym === 17) {
          rep = 3 + this.bits(3);
        } else {
          rep = 11 + this.bits(7);
        }
        if (lengths.length + rep > nlen + ndist) throw new InflateError("too many code lengths");
        for (let k = 0; k < rep; k++) lengths.push(len);
      }
    }
    if ((lengths[256] ?? 0) === 0) throw new InflateError("no end-of-block code");
    return [
      buildHuffman(lengths.slice(0, nlen), "symbols"),
      buildHuffman(lengths.slice(nlen), "symbols"),
    ];
  }
}

/**
 * Parses a gzip member header (RFC 1952).
 *
 * @param bytes - The file's first bytes (at least the whole header).
 * @returns Byte offset where the DEFLATE data starts, or undefined when more bytes are needed.
 * @throws InflateError when the bytes are not a gzip header.
 */
export function gzipHeader(bytes: Uint8Array): number | undefined {
  if (bytes.length < 10) return undefined;
  if (bytes[0] !== 0x1f || bytes[1] !== 0x8b || bytes[2] !== 8)
    throw new InflateError("not a gzip file");
  const flags = bytes[3] ?? 0;
  if (flags & 0xe0) throw new InflateError("reserved gzip flags set");
  let pos = 10;
  if (flags & 4) {
    if (bytes.length < pos + 2) return undefined;
    pos += 2 + ((bytes[pos] ?? 0) | ((bytes[pos + 1] ?? 0) << 8));
    if (pos > bytes.length) return undefined; // the extra field is not all here yet
  }
  for (const flag of [8, 16]) {
    if (flags & flag) {
      while (pos < bytes.length && bytes[pos] !== 0) pos++;
      if (pos >= bytes.length) return undefined;
      pos++;
    }
  }
  if (flags & 2) {
    if (bytes.length < pos + 2) return undefined;
    const expected = (bytes[pos] ?? 0) | ((bytes[pos + 1] ?? 0) << 8);
    if ((crc32(0, bytes.subarray(0, pos)) & 0xffff) !== expected)
      throw new InflateError("gzip header CRC mismatch");
    pos += 2;
  }
  return pos;
}

/**
 * Checks a gzip trailer against the decoded output. Only one gzip member is
 * decoded: callers treat any bytes after the trailer as an error rather than
 * a second member (the Open Library dumps are single members).
 *
 * @param trailer - The 8 bytes after the final block.
 * @param checkpoint - The checkpoint with done set.
 * @throws InflateError when the CRC or size does not match.
 */
export function checkGzipTrailer(trailer: Uint8Array, checkpoint: Checkpoint): void {
  if (trailer.length < 8) throw new InflateError("gzip trailer truncated");
  const view = new DataView(trailer.buffer, trailer.byteOffset, 8);
  if (view.getUint32(0, true) !== checkpoint.crc) throw new InflateError("gzip CRC mismatch");
  if (view.getUint32(4, true) !== checkpoint.size % 2 ** 32)
    throw new InflateError("gzip size mismatch");
}

/**
 * The checkpoint a stream starts from.
 *
 * @param bit - Absolute bit offset of the first DEFLATE block (gzipHeader × 8).
 * @returns The checkpoint.
 */
export function startCheckpoint(bit: number): Checkpoint {
  return { bit, window: new Uint8Array(0), crc: 0, size: 0, done: false };
}

/**
 * Decodes whole DEFLATE blocks from a byte range.
 *
 * @param input - Bytes of the file starting at byte Math.floor(checkpoint.bit / 8).
 * @param checkpoint - Where to start.
 * @param maxOutput - Stop after the block that brings this call's output
 *   to at least this many bytes. A block that would take the call past
 *   maxOutput + BLOCK_OUTPUT_LIMIT is refused.
 * @returns The output and the next checkpoint. When the range ends inside
 *   a block, output stops at the last whole block and the checkpoint points
 *   at the cut block, so the caller fetches from there and calls again; no
 *   progress means the range holds less than one block.
 * @throws InflateError on invalid data.
 */
export function inflateRange(
  input: Uint8Array,
  checkpoint: Checkpoint,
  maxOutput: number,
): InflateStep {
  if (checkpoint.done) return { output: new Uint8Array(0), checkpoint };
  const base = Math.floor(checkpoint.bit / 8);
  const d = new Decoder(input, base, checkpoint.window);
  d.limit =
    checkpoint.window.length +
    Math.min(maxOutput, Number.MAX_SAFE_INTEGER / 2) +
    BLOCK_OUTPUT_LIMIT;
  // Only the window carried over is history; a fresh stream has none.
  const floor = 0;
  const skip = checkpoint.bit % 8;
  let last = { bit: checkpoint.bit, outLen: d.outLen, done: false };
  try {
    if (skip > 0) d.bits(skip);
    while (d.outLen - checkpoint.window.length < maxOutput) {
      const final = d.bits(1) === 1;
      const type = d.bits(2);
      switch (type) {
        case 0:
          d.stored();
          break;
        case 1:
          d.codes(FIXED_LEN, FIXED_DIST, floor);
          break;
        case 2: {
          const [lencode, distcode] = d.dynamicTables();
          d.codes(lencode, distcode, floor);
          break;
        }
        default:
          throw new InflateError("invalid block type");
      }
      if (final) {
        // The gzip trailer starts at the next byte boundary.
        const bit = Math.ceil(d.bit / 8) * 8;
        last = { bit, outLen: d.outLen, done: true };
        break;
      }
      last = { bit: d.bit, outLen: d.outLen, done: false };
    }
  } catch (error) {
    if (error !== OUT_OF_INPUT) throw error;
  }
  const output = d.out.slice(checkpoint.window.length, last.outLen);
  const window = d.out.slice(Math.max(0, last.outLen - WINDOW), last.outLen);
  return {
    output,
    checkpoint: {
      bit: last.bit,
      window,
      crc: crc32(checkpoint.crc, output),
      size: checkpoint.size + output.length,
      done: last.done,
    },
  };
}
