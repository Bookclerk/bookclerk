/**
 * A streaming, sans-IO reader for the tar archives inside sealed CI reports
 * (docs/adr/diagnostics-mcp.md, "Sealed reports").
 *
 * Sealed reports are `.tar.gz` files that CI jobs build from fuzz crashes,
 * logs and advisory verdicts; those files hold contributor and third-party
 * input, so the archive is an untrusted-input boundary. The MCP tools list
 * an archive's members and read a window of one member without unpacking
 * anything to storage: the caller decompresses the gzip layer with the
 * platform's `DecompressionStream` and feeds the tar bytes here in chunks of
 * any size. Only the requested window is kept in memory.
 *
 * The reader follows Python's `tarfile` (the fuzz test's oracle) where an
 * archive is well formed, and refuses, rather than guesses at, anything
 * else: base-256 numbers, sparse members, global and Solaris extended
 * headers, `GNU.sparse.*` keys, names that are not UTF-8, truncated members
 * and headers that fail their checksum. Whenever both accept an archive they
 * list the same members.
 */

/** Bytes in one tar block. */
const BLOCK = 512;

/** Largest GNU long name, long link or pax extended header accepted, in bytes. */
export const MAX_EXTENSION_BYTES = 64 * 1024;

/** Most extension headers allowed in front of one member. */
const MAX_EXTENSIONS = 8;

/** Most members listed from one archive. */
export const MAX_TAR_MEMBERS = 1000;

/** Type flags whose data follows the header (Python's `REGULAR_TYPES`). */
const REGULAR = new Set(["0", "\0", "7"]);

/** Type flags Python reads without skipping data, beyond the regular ones. */
const NO_DATA = new Set(["1", "2", "3", "4", "5", "6"]);

/** One member of an archive. */
export type TarMember = {
  /** Position in the archive, from 0, counting members only (not extension headers). */
  index: number;
  /** Path as stored, after long-name and pax processing. */
  name: string;
  /** The raw type flag, one character (`"0"` file, `"5"` directory, `"2"` symlink, …). */
  type: string;
  /** Size in bytes; for types without data this is the declared size, which may be nonzero. */
  size: number;
  /** Link target for hard links and symlinks; empty otherwise. */
  linkname: string;
  /**
   * Where the member's data starts in the tar stream, in bytes (Python's
   * `offset_data`): just past its own header block.
   */
  offset: number;
};

/** Receives every byte of member data while scanning. */
export type TarSink = (index: number, bytes: Uint8Array) => void;

/** A slice of one member's data to keep while scanning. */
export type TarWindow = {
  /** Member index, from {@link TarMember.index}. */
  index: number;
  /** First byte to keep. */
  offset: number;
  /** Most bytes to keep. */
  length: number;
};

/** Why an archive was refused. */
export class TarError extends Error {
  /**
   * Creates the error.
   *
   * @param message - Fixed text; never contains archive bytes.
   */
  constructor(message: string) {
    super(message);
    this.name = "TarError";
  }
}

/** An archive refused for holding more than {@link MAX_TAR_MEMBERS} members. */
export class TarLimitError extends TarError {
  /** Creates the error. */
  constructor() {
    super("the archive has too many members");
    this.name = "TarLimitError";
  }
}

/** An extension header waiting for the member it describes. */
type Extension =
  | { kind: "longname"; value: string }
  | { kind: "longlink"; value: string }
  | { kind: "pax"; path?: string; linkpath?: string; size?: number };

/** A parsed 512-byte header. */
type Header = {
  /** Name with the ustar prefix joined, as Python's `_frombuf` builds it. */
  name: string;
  /** Type flag. */
  type: string;
  /** Size field. */
  size: number;
  /** Link name field. */
  linkname: string;
};

/** UTF-8 decoder that refuses invalid input. */
const UTF8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

/**
 * A NUL-terminated field as text (Python's `nts`).
 *
 * @param bytes - Field bytes.
 * @returns Text up to the first NUL.
 * @throws {TarError} When it is not UTF-8.
 */
function nts(bytes: Uint8Array): string {
  const end = bytes.indexOf(0);
  try {
    return UTF8.decode(end === -1 ? bytes : bytes.subarray(0, end));
  } catch {
    throw new TarError("a name is not UTF-8");
  }
}

/**
 * An octal number field (a strict subset of Python's `nti`).
 *
 * @param bytes - Field bytes.
 * @returns The value.
 * @throws {TarError} For base-256 values, non-octal text, or values past 2^53.
 */
function nti(bytes: Uint8Array): number {
  if (bytes[0] === 0o200 || bytes[0] === 0o377) throw new TarError("base-256 numbers are refused");
  const end = bytes.indexOf(0);
  let text = "";
  for (const b of end === -1 ? bytes : bytes.subarray(0, end)) text += String.fromCharCode(b);
  text = text.replace(/^ +| +$/g, "");
  if (!/^[0-7]*$/.test(text)) throw new TarError("a number field is not octal");
  if (text === "") return 0;
  const value = parseInt(text, 8);
  if (!Number.isSafeInteger(value)) throw new TarError("a number field is too large");
  return value;
}

/**
 * Whether a block is all zeros (the end-of-archive marker).
 *
 * @param block - 512 bytes.
 * @returns True when every byte is zero.
 */
function zeroBlock(block: Uint8Array): boolean {
  for (const b of block) if (b !== 0) return false;
  return true;
}

/**
 * Parses one header block (Python's `TarInfo._frombuf`).
 *
 * @param block - 512 bytes, not all zero.
 * @param dircheck - Whether a `"\0"` member whose name ends in `/` counts as
 *   a directory; false right after an extension header, as in Python.
 * @returns The header.
 * @throws {TarError} On a bad checksum or number field.
 */
export function parseHeader(block: Uint8Array, dircheck: boolean): Header {
  const chksum = nti(block.subarray(148, 156));
  let unsigned = 256;
  let signed = 256;
  for (let i = 0; i < BLOCK; i++) {
    if (i >= 148 && i < 156) continue;
    const b = block[i] ?? 0;
    unsigned += b;
    signed += b > 127 ? b - 256 : b;
  }
  if (chksum !== unsigned && chksum !== signed) throw new TarError("a header checksum is wrong");
  // Python validates every number field, so a header it would stop at is
  // refused here too.
  for (const [a, b] of [
    [100, 108],
    [108, 116],
    [116, 124],
    [136, 148],
    [329, 337],
    [337, 345],
  ] as const) {
    nti(block.subarray(a, b));
  }
  let name = nts(block.subarray(0, 100));
  let type = String.fromCharCode(block[156] ?? 0);
  const size = nti(block.subarray(124, 136));
  const linkname = nts(block.subarray(157, 257));
  nts(block.subarray(265, 297));
  nts(block.subarray(297, 329));
  const prefix = nts(block.subarray(345, 500));
  if (type === "S") throw new TarError("sparse members are refused");
  if (dircheck && type === "\0" && name.endsWith("/")) type = "5";
  if (type === "5") name = name.replace(/\/+$/, "");
  if (prefix !== "" && type !== "L" && type !== "K") name = `${prefix}/${name}`;
  return { name, type, size, linkname };
}

/**
 * Parses a pax extended header's records (Python's `_proc_pax`).
 *
 * @param data - The header's data, padded to whole blocks as Python reads it.
 * @returns The fields this reader applies.
 * @throws {TarError} On bad framing, non-UTF-8 text, sparse keys, or a bad size.
 */
export function parsePax(data: Uint8Array): Extension & { kind: "pax" } {
  const out: Extension & { kind: "pax" } = { kind: "pax" };
  let pos = 0;
  while (pos < data.length && data[pos] !== 0) {
    let digits = 0;
    while (digits < 20 && pos + digits < data.length && isDigit(data[pos + digits])) digits++;
    if (digits === 0 || data[pos + digits] !== 0x20)
      throw new TarError("a pax record is malformed");
    let length = 0;
    for (let i = 0; i < digits; i++) length = length * 10 + ((data[pos + i] ?? 0) - 0x30);
    if (length < 5 || pos + length > data.length) throw new TarError("a pax record is malformed");
    const last = pos + length - 1;
    if (data[last] !== 0x0a) throw new TarError("a pax record is malformed");
    const body = data.subarray(pos + digits + 1, last);
    const eq = body.indexOf(0x3d);
    if (eq <= 0) throw new TarError("a pax record is malformed");
    let keyword: string;
    let value: string;
    try {
      keyword = UTF8.decode(body.subarray(0, eq));
      value = UTF8.decode(body.subarray(eq + 1));
    } catch {
      throw new TarError("a pax record is not UTF-8");
    }
    if (keyword.startsWith("GNU.sparse.")) throw new TarError("sparse members are refused");
    if (keyword === "path") out.path = value.replace(/\/+$/, "");
    else if (keyword === "linkpath") out.linkpath = value;
    else if (keyword === "size") {
      if (!/^[0-9]{1,15}$/.test(value)) throw new TarError("a pax size is not a number");
      out.size = Number(value);
    }
    pos += length;
  }
  return out;
}

/**
 * Whether a byte is an ASCII digit.
 *
 * @param b - Byte, or undefined past the end.
 * @returns True for `0`–`9`.
 */
function isDigit(b: number | undefined): boolean {
  return b !== undefined && b >= 0x30 && b <= 0x39;
}

/**
 * Rounds a size up to whole blocks.
 *
 * @param size - Bytes.
 * @returns Bytes in the blocks that hold them.
 */
function blocks(size: number): number {
  return Math.ceil(size / BLOCK) * BLOCK;
}

/**
 * The streaming reader. Feed it with {@link TarScanner.push} and end with
 * {@link TarScanner.finish}.
 */
export class TarScanner {
  /** Members seen so far. */
  readonly members: TarMember[] = [];
  /** The kept window's bytes, once its member has been read. */
  private kept: Uint8Array[] = [];
  /** The window to keep, if any. */
  private readonly window: TarWindow | null;
  /** Partial block or extension data being collected. */
  private buffer: Uint8Array = new Uint8Array(BLOCK);
  /** Bytes of {@link buffer} filled. */
  private filled = 0;
  /** What the buffered bytes are for. */
  private mode: "header" | "extension" | "data" | "done" = "header";
  /** Extension headers waiting for their member. */
  private pending: Extension[] = [];
  /** Type flag of the extension being collected. */
  private extType = "";
  /** Bytes still to skip or keep for the current member's data. */
  private remaining = 0;
  /** Position within the current member's data. */
  private dataPos = 0;
  /** Index of the member whose data is being read. */
  private dataIndex = -1;
  /** Total bytes fed. */
  private total = 0;
  /** Bytes consumed so far by the state machine (the stream position). */
  private position = 0;
  /** Receiver of every member's data, if any. */
  private readonly sink: TarSink | null;

  /**
   * Creates a reader.
   *
   * @param window - A slice of one member to keep, or null to list only.
   * @param sink - Called with each run of member data, in order and
   *   without the block padding, or null.
   */
  constructor(window: TarWindow | null = null, sink: TarSink | null = null) {
    this.window = window;
    this.sink = sink;
  }

  /** Whether the end marker was reached or the kept window is complete. */
  get done(): boolean {
    return this.mode === "done" || this.windowComplete();
  }

  /**
   * Whether the requested window has been fully read.
   *
   * @returns True once the window's member has been passed.
   */
  private windowComplete(): boolean {
    const w = this.window;
    if (!w) return false;
    if (this.members.length <= w.index) return false;
    return !(this.dataIndex === w.index && this.mode === "data");
  }

  /**
   * Feeds the next bytes.
   *
   * @param chunk - Any number of bytes.
   * @throws {TarError} When the archive is refused.
   */
  push(chunk: Uint8Array): void {
    this.total += chunk.length;
    let pos = 0;
    while (pos < chunk.length && this.mode !== "done") {
      if (this.mode === "data") {
        const take = Math.min(this.remaining, chunk.length - pos);
        this.keep(chunk.subarray(pos, pos + take));
        this.remaining -= take;
        pos += take;
        this.position += take;
        if (this.remaining === 0) this.mode = "header";
        continue;
      }
      const take = Math.min(this.buffer.length - this.filled, chunk.length - pos);
      this.buffer.set(chunk.subarray(pos, pos + take), this.filled);
      this.filled += take;
      pos += take;
      this.position += take;
      if (this.filled === this.buffer.length) this.complete();
    }
  }

  /**
   * Keeps the part of a data run that falls inside the window.
   *
   * @param bytes - Data bytes at {@link dataPos} of member {@link dataIndex}.
   */
  private keep(bytes: Uint8Array): void {
    const w = this.window;
    const member = this.members[this.dataIndex];
    if (this.sink && member && this.dataPos < member.size) {
      this.sink(
        this.dataIndex,
        bytes.subarray(0, Math.min(bytes.length, member.size - this.dataPos)),
      );
    }
    if (w && member && w.index === this.dataIndex) {
      const start = Math.max(w.offset, this.dataPos);
      const end = Math.min(w.offset + w.length, this.dataPos + bytes.length, member.size);
      if (end > start) this.kept.push(bytes.slice(start - this.dataPos, end - this.dataPos));
    }
    this.dataPos += bytes.length;
  }

  /** Handles a full header block or extension buffer. */
  private complete(): void {
    if (this.mode === "extension") {
      const data = this.buffer;
      this.buffer = new Uint8Array(BLOCK);
      this.filled = 0;
      this.mode = "header";
      this.extension(data);
      return;
    }
    const block = this.buffer;
    this.filled = 0;
    if (zeroBlock(block)) {
      if (this.pending.length > 0) throw new TarError("an extension header has no member");
      this.mode = "done";
      return;
    }
    const header = parseHeader(block, this.pending.length === 0);
    if (header.type === "L" || header.type === "K" || header.type === "x") {
      if (this.pending.length >= MAX_EXTENSIONS) throw new TarError("too many extension headers");
      if (header.size > MAX_EXTENSION_BYTES) throw new TarError("an extension header is too large");
      this.extType = header.type;
      const length = blocks(header.size);
      if (length === 0) {
        this.extension(new Uint8Array(0));
        return;
      }
      this.buffer = new Uint8Array(length);
      this.mode = "extension";
      return;
    }
    if (header.type === "g" || header.type === "X") {
      throw new TarError("global and Solaris extended headers are refused");
    }
    this.member(header);
  }

  /**
   * Records an extension header for the next member.
   *
   * @param data - Its data, padded to whole blocks.
   */
  private extension(data: Uint8Array): void {
    if (this.extType === "x") {
      this.pending.push(parsePax(data));
      return;
    }
    const value = nts(data);
    this.pending.push(
      this.extType === "L" ? { kind: "longname", value } : { kind: "longlink", value },
    );
  }

  /**
   * Records a member and sets up its data.
   *
   * @param header - Its own header.
   */
  private member(header: Header): void {
    if (this.members.length >= MAX_TAR_MEMBERS) throw new TarLimitError();
    let { name, linkname, size } = header;
    const type = header.type;
    const dir = type === "5";
    if (dir) name = name.replace(/\/+$/, "");
    // Python applies the innermost extension first, so the first one in
    // the archive wins for each field it sets.
    let skip = REGULAR.has(type) || !NO_DATA.has(type) ? size : 0;
    for (const ext of [...this.pending].reverse()) {
      if (ext.kind === "longname") {
        name = dir && ext.value.endsWith("/") ? ext.value.slice(0, -1) : ext.value;
      } else if (ext.kind === "longlink") {
        linkname = ext.value;
      } else {
        if (ext.path !== undefined) name = ext.path;
        if (ext.linkpath !== undefined) linkname = ext.linkpath;
        if (ext.size !== undefined) {
          size = ext.size;
          if (REGULAR.has(type) || !NO_DATA.has(type)) skip = ext.size;
        }
      }
    }
    if (!Number.isSafeInteger(size) || !Number.isSafeInteger(skip)) {
      throw new TarError("a size is too large");
    }
    this.pending = [];
    const index = this.members.length;
    this.members.push({ index, name, type, size, linkname, offset: this.position });
    this.remaining = blocks(skip);
    this.dataPos = 0;
    this.dataIndex = index;
    this.mode = this.remaining > 0 ? "data" : "header";
  }

  /**
   * Ends the stream.
   *
   * @returns The members, and the kept window's bytes when one was asked
   *   for (null when the archive has no such member).
   * @throws {TarError} When the archive is empty, ends inside a header or a
   *   member's data, or ends with an unused extension header.
   */
  finish(): { members: TarMember[]; data: Uint8Array | null } {
    if (!this.done) {
      if (this.total === 0) throw new TarError("the archive is empty");
      if (this.filled !== 0 || this.mode !== "header")
        throw new TarError("the archive is truncated");
      if (this.pending.length > 0) throw new TarError("an extension header has no member");
    }
    return { members: this.members, data: this.windowData() };
  }

  /**
   * The kept window, joined.
   *
   * @returns Its bytes, or null without a window or its member.
   */
  private windowData(): Uint8Array | null {
    const w = this.window;
    if (!w || this.members.length <= w.index) return null;
    const total = this.kept.reduce((n, part) => n + part.length, 0);
    const out = new Uint8Array(total);
    let at = 0;
    for (const part of this.kept) {
      out.set(part, at);
      at += part.length;
    }
    return out;
  }
}

/**
 * Reads a whole archive held in memory (the fuzz test's entry point).
 *
 * @param bytes - The tar bytes.
 * @param window - A slice of one member to keep, or null.
 * @param chunk - Feed size, so tests exercise chunk boundaries.
 * @returns What {@link TarScanner.finish} returns.
 * @throws {TarError} When the archive is refused.
 */
export function readTar(
  bytes: Uint8Array,
  window: TarWindow | null = null,
  chunk = 65536,
): { members: TarMember[]; data: Uint8Array | null } {
  const scanner = new TarScanner(window);
  for (let at = 0; at < bytes.length && !scanner.done; at += chunk) {
    scanner.push(bytes.subarray(at, Math.min(bytes.length, at + chunk)));
  }
  return scanner.finish();
}
