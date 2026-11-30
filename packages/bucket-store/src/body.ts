/**
 * Body plumbing for the store: bounded reply reads, fixed-size parts read
 * from a write's body, a running length and digest checked against what
 * the caller declared, and a download body cut to exactly its length.
 *
 * The R2 and S3 guests carry byte-identical copies of this module; the S3
 * guest's tests check that they stay so.
 */

import { PluginError } from "@bookclerk/plugin-sdk/workerd";

import { Sha256Stream } from "./hash.ts";

/** How long a body may go without a chunk before it counts as stalled. */
export const BODY_IDLE_MS = 60_000;

/**
 * An `internal` error for a store call that failed.
 *
 * @param what - The operation.
 * @param detail - What went wrong.
 * @returns The error.
 */
export function remote(what: string, detail: unknown): PluginError {
  const text = detail instanceof Error ? detail.message : String(detail);
  return PluginError.fromWire("internal", `object store ${what}: ${text}`);
}

/**
 * Waits for a body's next chunk, at most {@link BODY_IDLE_MS}.
 *
 * @param reader - The body reader.
 * @param what - The operation, for errors.
 * @returns The chunk, or the end.
 */
export async function nextChunk(
  reader: ReadableStreamDefaultReader<Uint8Array>,
  what: string,
): Promise<ReadableStreamReadResult<Uint8Array>> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const stall = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      reject(remote(what, "the reply stalled"));
    }, BODY_IDLE_MS);
  });
  try {
    return await Promise.race([reader.read(), stall]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Reads a reply body, stopping one byte past `limit` so an oversized reply
 * never sits whole in memory (the readers refuse it).
 *
 * @param reply - The reply.
 * @param limit - The most bytes a reader accepts.
 * @returns The body.
 */
export async function readReply(reply: Response, limit: number): Promise<Uint8Array> {
  if (reply.body === null) return new Uint8Array(0);
  const reader = reply.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    for (;;) {
      const { done, value } = await nextChunk(reader, "reply");
      if (done) break;
      const room = limit + 1 - total;
      const take = value.length > room ? value.subarray(0, room) : value;
      chunks.push(take);
      total += take.length;
      if (total > limit) {
        await reader.cancel().catch(() => undefined);
        break;
      }
    }
  } finally {
    reader.releaseLock();
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.length;
  }
  return out;
}

/** A write's body, read part by part. */
export interface PartSource {
  /** The body reader. */
  reader: ReadableStreamDefaultReader<Uint8Array>;
  /** Bytes read but not yet placed in a part. */
  carry: Uint8Array;
}

/**
 * Reads up to `size` bytes into one buffer; fewer only at the end. Bytes
 * past `size` stay in `carry` for the next part.
 *
 * @param source - The body and what is left of its last chunk.
 * @param size - The part size.
 * @returns The part.
 */
export async function readPart(source: PartSource, size: number): Promise<Uint8Array<ArrayBuffer>> {
  const part = new Uint8Array(size);
  let filled = 0;
  while (filled < size) {
    if (source.carry.length === 0) {
      const { done, value } = await source.reader.read();
      if (done) break;
      source.carry = value;
      continue;
    }
    const take = Math.min(size - filled, source.carry.length);
    part.set(source.carry.subarray(0, take), filled);
    source.carry = source.carry.subarray(take);
    filled += take;
  }
  return filled === size ? part : part.slice(0, filled);
}

/** Running length and digest of a write's body, checked against what the caller declared. */
export class BodyTally {
  /** Bytes seen. */
  total = 0;
  /** SHA-256 of the bytes seen. */
  readonly #hasher = new Sha256Stream();
  /** Declared length, when there is one. */
  readonly #expected: number | undefined;
  /** The most bytes an upload may hold. */
  readonly #cap: number;

  /**
   * Starts a tally.
   *
   * @param expected - The declared length.
   * @param cap - The largest object the store can write.
   */
  constructor(expected: number | undefined, cap: number) {
    this.#expected = expected;
    this.#cap = cap;
  }

  /**
   * Adds the next bytes.
   *
   * @param bytes - The bytes.
   * @returns Resolves once hashed.
   * @throws {PluginError} When the body outgrows its declared length or the
   *   largest object.
   */
  async take(bytes: Uint8Array): Promise<void> {
    const next = this.total + bytes.length;
    if (this.#expected !== undefined && next > this.#expected) {
      throw PluginError.fromWire(
        "internal",
        `integrity: upload exceeded declared length ${this.#expected}`,
      );
    }
    if (next > this.#cap) {
      throw PluginError.fromWire("payload_too_large", `upload exceeded ${this.#cap} bytes`);
    }
    await this.#hasher.update(bytes);
    this.total = next;
  }

  /**
   * Checks the whole body against the declared length and digest.
   *
   * @param expectedSha - The declared SHA-256, as hex.
   * @returns The body's SHA-256, as hex.
   * @throws {PluginError} When the body differs from what was declared.
   */
  async finish(expectedSha: string | undefined): Promise<string> {
    const digest = await this.#hasher.finish();
    if (expectedSha !== undefined && expectedSha !== digest) {
      throw PluginError.fromWire("internal", "integrity: upload sha256 does not match the body");
    }
    if (this.#expected !== undefined && this.total !== this.#expected) {
      throw PluginError.fromWire(
        "internal",
        `integrity: upload body was ${this.total} bytes, declared ${this.#expected}`,
      );
    }
    return digest;
  }
}

/**
 * Wraps a download body so it holds exactly `expected` bytes, failing on a
 * short body or a stalled one and cutting off any excess.
 *
 * @param body - The reply body.
 * @param expected - The length its headers gave.
 * @returns The checked body.
 */
export function sizedBody(
  body: ReadableStream<Uint8Array> | null,
  expected: number,
): ReadableStream<Uint8Array> {
  if (expected === 0) {
    if (body !== null) void body.cancel().catch(() => undefined);
    return new Blob([]).stream();
  }
  const reader = body?.getReader();
  let read = 0;
  return new ReadableStream<Uint8Array>({
    async pull(controller) {
      if (reader === undefined) {
        controller.error(remote("download", "the reply has no body"));
        return;
      }
      const { done, value } = await nextChunk(reader, "download");
      if (done) {
        if (read < expected) {
          controller.error(remote("download", "the download ended before its Content-Length"));
        } else {
          controller.close();
        }
        return;
      }
      const room = expected - read;
      const take = value.length > room ? value.subarray(0, room) : value;
      read += take.length;
      if (take.length > 0) controller.enqueue(take);
      if (read >= expected) {
        await reader.cancel().catch(() => undefined);
        controller.close();
      }
    },
    async cancel(reason) {
      await reader?.cancel(reason).catch(() => undefined);
    },
  });
}

/**
 * Cancels a body nobody will read, best effort.
 *
 * @param body - The body.
 * @returns Resolves once cancelled.
 */
export async function discard(body: ReadableStream<Uint8Array> | null): Promise<void> {
  if (body !== null) await body.cancel().catch(() => undefined);
}
