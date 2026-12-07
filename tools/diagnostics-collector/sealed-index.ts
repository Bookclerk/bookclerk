/**
 * The per-archive index that lets the MCP tools read a sealed CI report a
 * window at a time (docs/adr/diagnostics-mcp.md, "Sealed reports").
 *
 * When a CI job uploads a sealed report, sealed-reports.ts unpacks it once
 * here: the gzip layer is removed, the tar stream is scanned with
 * tar-reader.ts, and the unpacked tar bytes are encrypted again in
 * fixed-size chunks that decrypt on their own. The member list (path,
 * type, size, where the data starts, SHA-256) is encrypted after the
 * chunks, in the same derived object. A tool call then reads the index
 * with one ranged download and a window of one member with one more, never
 * the whole archive.
 *
 * Every archive the collector accepts is indexed or marked unreadable:
 * archives that unpack past {@link MAX_INDEXED_BYTES} or list more than
 * `MAX_TAR_MEMBERS` members are refused at upload, and the uploader
 * (scripts/sealed_report.py) checks the same limits before it sends.
 */

import { MAX_TAR_MEMBERS, TarError, TarLimitError, TarScanner } from "./tar-reader.ts";

/** Plaintext bytes in every chunk but the last. */
export const CHUNK_BYTES = 64 * 1024;

/** Most bytes an accepted archive may unpack to (tar stream, padding included). */
export const MAX_INDEXED_BYTES = 32 * 1024 * 1024;

/** Most UTF-16 code units of a path or link target kept in the index. */
export const MAX_INDEX_NAME_CHARS = 1024;

/** AES-GCM nonce length, in bytes. */
const IV_BYTES = 12;

/** AES-GCM tag length, in bytes. */
const TAG_BYTES = 16;

/** Bytes that start every derived object, naming the format. */
const MAGIC = new TextEncoder().encode("BCC1");

/** One member as the index records it. */
export type IndexEntry = {
  /** Position in the archive, from 0. */
  index: number;
  /** Path as stored, cut to {@link MAX_INDEX_NAME_CHARS}. */
  path: string;
  /** The raw tar type flag. */
  type: string;
  /** Data size in bytes. */
  size: number;
  /** Where the data starts in the unpacked tar stream. */
  offset: number;
  /** Link target, cut like the path; empty for other types. */
  link: string;
  /** Lowercase hex SHA-256 of the data, for members whose data follows the header; else null. */
  sha256: string | null;
  /** Whether the path or link target was cut. */
  cut: boolean;
};

/** What the encrypted index holds. */
export type SealedIndex = {
  /** Bytes in the unpacked tar stream. */
  unpacked: number;
  /** The members, in archive order. */
  entries: IndexEntry[];
};

/** A built index, ready to store. */
export type BuiltIndex = {
  /** The derived object: magic, chunks, then the encrypted index. */
  object: Uint8Array;
  /** Where the encrypted index starts in the object. */
  indexOffset: number;
  /** Its length. */
  indexLength: number;
  /** The index itself. */
  index: SealedIndex;
};

/**
 * Additional data that binds a chunk or the index to its report.
 *
 * @param id - Report ID.
 * @param part - Chunk number, or "index".
 * @returns The bytes.
 */
function aad(id: string, part: number | "index"): Uint8Array {
  return new TextEncoder().encode(
    part === "index"
      ? `bookclerk-sealed-index-v1:${id}`
      : `bookclerk-sealed-chunk-v1:${id}:${part}`,
  );
}

/**
 * Imports the sealing key for AES-GCM.
 *
 * @param raw - 32 key bytes.
 * @returns The key.
 */
function aesKey(raw: Uint8Array): Promise<CryptoKey> {
  return crypto.subtle.importKey("raw", raw, "AES-GCM", false, ["encrypt", "decrypt"]);
}

/**
 * Encrypts one part.
 *
 * @param key - AES key.
 * @param data - Plaintext.
 * @param additional - Additional data.
 * @returns `nonce || ciphertext and tag`.
 */
async function seal(key: CryptoKey, data: Uint8Array, additional: Uint8Array): Promise<Uint8Array> {
  const iv = crypto.getRandomValues(new Uint8Array(IV_BYTES));
  const ct = new Uint8Array(
    await crypto.subtle.encrypt({ name: "AES-GCM", iv, additionalData: additional }, key, data),
  );
  const out = new Uint8Array(IV_BYTES + ct.length);
  out.set(iv, 0);
  out.set(ct, IV_BYTES);
  return out;
}

/**
 * Decrypts one part.
 *
 * @param key - AES key.
 * @param data - `nonce || ciphertext and tag`.
 * @param additional - Additional data.
 * @returns The plaintext, or null when it does not authenticate.
 */
async function open(
  key: CryptoKey,
  data: Uint8Array,
  additional: Uint8Array,
): Promise<Uint8Array | null> {
  if (data.length < IV_BYTES + TAG_BYTES) return null;
  try {
    return new Uint8Array(
      await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: data.subarray(0, IV_BYTES), additionalData: additional },
        key,
        data.subarray(IV_BYTES),
      ),
    );
  } catch {
    return null;
  }
}

/**
 * Lowercase hex of some bytes.
 *
 * @param bytes - Bytes.
 * @returns Hex text.
 */
function hex(bytes: ArrayBuffer): string {
  return [...new Uint8Array(bytes)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * Cuts a name for the index.
 *
 * @param name - Path or link target.
 * @returns The kept text and whether it was cut (never inside a surrogate pair).
 */
function cutName(name: string): { text: string; cut: boolean } {
  if (name.length <= MAX_INDEX_NAME_CHARS) return { text: name, cut: false };
  let end = MAX_INDEX_NAME_CHARS;
  const last = name.charCodeAt(end - 1);
  if (last >= 0xd800 && last <= 0xdbff) end--;
  return { text: name.slice(0, end), cut: true };
}

/**
 * Builds the index and the chunked copy of one archive.
 *
 * @param raw - Sealing key bytes.
 * @param id - Report ID.
 * @param gz - The uploaded `.tar.gz`.
 * @returns The built index; "too_large" past {@link MAX_INDEXED_BYTES} or
 *   `MAX_TAR_MEMBERS` members; "unreadable" when the gzip or tar layer is
 *   refused (the report is then kept for download only).
 */
export async function buildIndex(
  raw: Uint8Array,
  id: string,
  gz: Uint8Array,
): Promise<BuiltIndex | "too_large" | "unreadable"> {
  const key = await aesKey(raw);
  const parts: Uint8Array[] = [MAGIC];
  const pending: Promise<void>[] = [];
  const buffer = new Uint8Array(CHUNK_BYTES);
  let filled = 0;
  let chunks = 0;
  const flush = async (): Promise<void> => {
    parts.push(await seal(key, buffer.subarray(0, filled), aad(id, chunks++)));
    filled = 0;
  };
  const digests = new Map<number, { writer: WritableStreamDefaultWriter; stream: DigestStream }>();
  const sink = (index: number, bytes: Uint8Array): void => {
    let d = digests.get(index);
    if (!d) {
      const stream = new crypto.DigestStream("SHA-256");
      d = { writer: stream.getWriter(), stream };
      digests.set(index, d);
    }
    pending.push(d.writer.write(bytes.slice()));
  };
  const scanner = new TarScanner(null, sink);
  // A corrupt stream rejects the next read, caught below. (The runtime also
  // logs it as an unhandled rejection of its own; nothing here can catch
  // that one, and it changes nothing.)
  const gunzip = new DecompressionStream("gzip");
  const input = gunzip.writable.getWriter();
  input.write(gz).catch(() => undefined);
  input.close().catch(() => undefined);
  const reader = gunzip.readable.getReader();
  let unpacked = 0;
  try {
    for (;;) {
      let next;
      try {
        next = await reader.read();
      } catch {
        return "unreadable"; // Not gzip, or corrupt.
      }
      const { done, value } = next;
      if (done) break;
      unpacked += value.byteLength;
      if (unpacked > MAX_INDEXED_BYTES) {
        await reader.cancel().catch(() => undefined);
        return "too_large";
      }
      if (!scanner.done) scanner.push(value);
      for (let at = 0; at < value.length; ) {
        const take = Math.min(CHUNK_BYTES - filled, value.length - at);
        buffer.set(value.subarray(at, at + take), filled);
        filled += take;
        at += take;
        if (filled === CHUNK_BYTES) await flush();
      }
    }
    if (filled > 0) await flush();
    scanner.finish();
  } catch (err) {
    await reader.cancel().catch(() => undefined);
    if (err instanceof TarLimitError) return "too_large";
    if (err instanceof TarError) return "unreadable";
    throw err;
  }
  await Promise.all(pending);
  const entries: IndexEntry[] = [];
  const empty = hex(await crypto.subtle.digest("SHA-256", new Uint8Array(0)));
  for (const m of scanner.members) {
    let sha256: string | null = null;
    const d = digests.get(m.index);
    if (d) {
      await d.writer.close();
      sha256 = hex(await d.stream.digest);
    } else if (!["1", "2", "3", "4", "5", "6"].includes(m.type)) {
      sha256 = empty;
    }
    const path = cutName(m.name);
    const link = cutName(m.linkname);
    entries.push({
      index: m.index,
      path: path.text,
      type: m.type,
      size: m.size,
      offset: m.offset,
      link: link.text,
      sha256,
      cut: path.cut || link.cut,
    });
  }
  const index: SealedIndex = { unpacked, entries };
  const sealedIndex = await seal(
    key,
    new TextEncoder().encode(JSON.stringify(index)),
    aad(id, "index"),
  );
  const indexOffset = parts.reduce((n, p) => n + p.length, 0);
  parts.push(sealedIndex);
  const object = new Uint8Array(indexOffset + sealedIndex.length);
  let at = 0;
  for (const p of parts) {
    object.set(p, at);
    at += p.length;
  }
  return { object, indexOffset, indexLength: sealedIndex.length, index };
}

/**
 * Reads the index back.
 *
 * @param raw - Sealing key bytes.
 * @param id - Report ID.
 * @param bytes - The object's bytes at the recorded index offset and length.
 * @returns The index, or null when it does not authenticate or parse.
 */
export async function openIndex(
  raw: Uint8Array,
  id: string,
  bytes: Uint8Array,
): Promise<SealedIndex | null> {
  const plain = await open(await aesKey(raw), bytes, aad(id, "index"));
  if (plain === null) return null;
  try {
    const v: unknown = JSON.parse(new TextDecoder().decode(plain));
    if (typeof v !== "object" || v === null) return null;
    const { unpacked, entries } = v as Record<string, unknown>;
    if (typeof unpacked !== "number" || !Array.isArray(entries)) return null;
    if (entries.length > MAX_TAR_MEMBERS) return null;
    return { unpacked, entries: entries as IndexEntry[] };
  } catch {
    return null;
  }
}

/**
 * Where a run of chunks sits in the derived object.
 *
 * @param unpacked - Bytes in the unpacked tar stream.
 * @param first - First chunk number.
 * @param last - Last chunk number (inclusive).
 * @returns Byte offset and length in the object.
 */
export function chunkSpan(
  unpacked: number,
  first: number,
  last: number,
): { start: number; length: number } {
  const stride = IV_BYTES + CHUNK_BYTES + TAG_BYTES;
  const start = MAGIC.length + first * stride;
  const lastPlain = Math.min(CHUNK_BYTES, unpacked - last * CHUNK_BYTES);
  const end = MAGIC.length + last * stride + IV_BYTES + lastPlain + TAG_BYTES;
  return { start, length: end - start };
}

/**
 * Reads bytes of the unpacked tar stream.
 *
 * @param raw - Sealing key bytes.
 * @param id - Report ID.
 * @param unpacked - Bytes in the unpacked tar stream.
 * @param start - First byte wanted.
 * @param length - Bytes wanted (at least 1, within the stream).
 * @param read - Reads a byte range of the derived object.
 * @returns The bytes, or null when a chunk does not authenticate.
 */
export async function readUnpacked(
  raw: Uint8Array,
  id: string,
  unpacked: number,
  start: number,
  length: number,
  read: (start: number, length: number) => Promise<Uint8Array>,
): Promise<Uint8Array | null> {
  const first = Math.floor(start / CHUNK_BYTES);
  const last = Math.floor((start + length - 1) / CHUNK_BYTES);
  const span = chunkSpan(unpacked, first, last);
  const bytes = await read(span.start, span.length);
  if (bytes.length !== span.length) return null;
  const key = await aesKey(raw);
  const plain = new Uint8Array((last - first + 1) * CHUNK_BYTES);
  let at = 0;
  let filled = 0;
  for (let n = first; n <= last; n++) {
    const size = IV_BYTES + Math.min(CHUNK_BYTES, unpacked - n * CHUNK_BYTES) + TAG_BYTES;
    const part = await open(key, bytes.subarray(at, at + size), aad(id, n));
    if (part === null) return null;
    plain.set(part, filled);
    filled += part.length;
    at += size;
  }
  const skip = start - first * CHUNK_BYTES;
  return plain.slice(skip, skip + length);
}
