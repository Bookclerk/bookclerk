/**
 * A fake host drain for storefront tests: runs a `fetchTitle` reply through
 * the same checks and registry as the runtime, then reads every body in list
 * order the way the host does, optionally cutting one mid-stream so a test
 * can exercise `params.resume`.
 *
 * Matches the Rust SDK's `testkit::drain_fetch` and the Python SDK's
 * `testkit.drain_fetch`.
 *
 * @example
 * ```ts
 * import { drainTestFetch } from "@bookclerk/plugin-sdk/testkit";
 *
 * const first = await drainTestFetch(await store.fetchTitle(params), {
 *   cut: { key: "part-0002", afterBytes: 1000 },
 * });
 * const resume = first.resume; // pass back as params.resume
 * ```
 *
 * @module
 */

import { PluginError } from "./errors.js";
import {
  adoptFetchReply,
  openFetchStream,
  prepareFetchReply,
  releaseFetchStreams,
  type StreamedFetch,
} from "./fetch-stream.js";
import type { FetchResume, FetchedFileRole, PlainFetch } from "./generated.js";

/** One drained file. */
export interface DrainedFile {
  /** The file's key. */
  key: string;
  /** Its role. */
  role: FetchedFileRole;
  /** Where its body began. */
  startOffset: number;
  /** Its declared total length, when given. */
  size?: number;
  /** Its validator, when given. */
  validator?: string;
  /** The bytes read (from `startOffset`). */
  bytes: Uint8Array;
}

/** Options for {@link drainTestFetch}. */
export interface DrainTestFetchOptions {
  /** Stop reading `key` after `afterBytes` bytes and stop the drain there. */
  cut?: { key: string; afterBytes: number };
}

/** What {@link drainTestFetch} read. */
export interface DrainedFetch {
  /** Files read, in order (a cut file holds only the bytes before the cut). */
  files: DrainedFile[];
  /** The key the drain was cut at, if any. */
  cutAt?: string;
  /**
   * The resume list a host would send on the next attempt: every file read,
   * with the bytes held (start offset plus bytes read) and its validator.
   */
  resume: FetchResume[];
}

/**
 * Drains a `fetchTitle` reply like the host.
 *
 * @param fetched - What the storefront's `fetchTitle` returned.
 * @param options - Optional cut.
 * @returns Every file read, and the resume list for a retry.
 * @throws {PluginError} whatever the runtime would refuse (bad keys, a
 *   failing store answer, a body at the wrong offset).
 */
export async function drainTestFetch(
  fetched: StreamedFetch,
  options: DrainTestFetchOptions = {},
): Promise<DrainedFetch> {
  const marked = prepareFetchReply(fetched);
  let wire: PlainFetch;
  try {
    wire = adoptFetchReply(marked, openFetchStream);
  } catch (err) {
    // Refused for room: the storefront half goes too, not left behind.
    releaseFetchStreams(marked.files.map((file) => file.body.fetchStream));
    throw err;
  }
  // Both sides' ids, so whatever the drain does not open is released after.
  const registered = [
    ...marked.files.map((file) => file.body.fetchStream),
    ...wire.files.map((file) => (file.body as unknown as { id: string }).id),
  ];
  try {
    return await drainWire(wire, options);
  } finally {
    releaseFetchStreams(registered);
  }
}

/**
 * Reads a wire reply's bodies in order, as the host does.
 *
 * @param wire - The adopted reply.
 * @param options - Optional cut.
 * @returns What was read.
 * @throws {PluginError} as {@link drainTestFetch}.
 */
async function drainWire(wire: PlainFetch, options: DrainTestFetchOptions): Promise<DrainedFetch> {
  const files: DrainedFile[] = [];
  const resume: FetchResume[] = [];
  let cutAt: string | undefined;
  for (const file of wire.files) {
    const ref = file.body as unknown as { id: string };
    if (file.size !== undefined && file.startOffset > file.size) {
      // Like the host: a body cannot start past the size it declares.
      throw PluginError.fromWire(
        "invalid_params",
        `fetched file ${file.key} starts at byte ${file.startOffset}, past its declared size ${file.size}`,
      );
    }
    const stream = await openFetchStream(ref.id);
    const reader = stream.getReader();
    const chunks: Uint8Array[] = [];
    let read = 0;
    const limit = options.cut?.key === file.key ? options.cut.afterBytes : Infinity;
    if (limit <= 0) {
      // A cut at zero bytes ends the drain before the body yields anything.
      // Cancelling is started, not awaited, as below.
      reader.cancel().catch(() => undefined);
      cutAt = file.key;
    }
    while (cutAt === undefined) {
      const { done, value } = await reader.read();
      if (done) break;
      if (file.size !== undefined && file.startOffset + read + value.length > file.size) {
        // Like the host: a body past its declared size is the guest's
        // error, refused as soon as it shows, without reading further.
        // Cancelling is started, not awaited: a stream whose cancel rejects
        // or never settles must not hide the error or hold the cleanup.
        reader.cancel().catch(() => undefined);
        throw PluginError.fromWire(
          "invalid_params",
          `fetched file ${file.key} is longer than its declared size ${file.size}`,
        );
      }
      // Copied: a storefront may reuse the buffer it enqueued, and a Node
      // `Buffer`'s `slice` is a view, not a copy.
      const take = Uint8Array.from(
        value.subarray(0, Math.max(0, Math.min(value.length, limit - read))),
      );
      chunks.push(take);
      read += take.length;
      if (read >= limit) {
        // A deliberate cut has what it asked for: cancelling is started, not
        // awaited, so a stream whose cancel never settles cannot hold the
        // result or the cleanup.
        reader.cancel().catch(() => undefined);
        cutAt = file.key;
      }
    }
    const held = file.startOffset + read;
    if (cutAt === undefined && file.size !== undefined && held !== file.size) {
      throw PluginError.fromWire(
        "unavailable",
        `fetched file ${file.key} ended at byte ${held}, not its declared size ${file.size}`,
      );
    }
    const bytes = new Uint8Array(read);
    let at = 0;
    for (const chunk of chunks) {
      bytes.set(chunk, at);
      at += chunk.length;
    }
    files.push({
      key: file.key,
      role: file.role,
      startOffset: file.startOffset,
      size: file.size,
      validator: file.validator,
      bytes,
    });
    resume.push({ key: file.key, offset: file.startOffset + read, validator: file.validator });
    if (cutAt !== undefined) break;
  }
  return { files, cutAt, resume };
}
