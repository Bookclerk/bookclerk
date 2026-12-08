/**
 * How an isolate database adapter's `executeStreamed` answer leaves the
 * isolate.
 *
 * Frames that fit one scalar travel inline in the invoke reply. Larger
 * frames, and a {@link StreamedFrames} function, are registered as a stream
 * body in the adapter's isolate, the way a storefront's fetched files are
 * (see `fetch-stream.ts`): the reply carries a `ByteSource` the launcher
 * reads from `GET /fetch/stream` on the host's first pull, so the function
 * runs in that request and its frames go out as the host drains them. A
 * body the host drops unread is released (`DELETE /fetch/stream`).
 *
 * @module
 */

import { MAX_SCALAR_BYTES } from "./abi.js";
import { framesStream, type StreamedFrames, type StreamedFramesSource } from "./db-adapter.js";
import { PluginError } from "./errors.js";
import {
  FetchStreamRef,
  registerFetchReply,
  registerFetchStream,
  type FetchBodyValue,
} from "./fetch-stream.js";

/**
 * A streamed answer kept in the adapter's isolate: its registry id there.
 *
 * @internal
 */
export interface StreamedFramesMarker {
  /** Registry id in the adapter's isolate. */
  fetchStream: string;
  /**
   * The frames answer a batch that already committed: registered past the
   * registry's room and never dropped for it, on both sides, so the host is
   * never told a committed write failed.
   */
  pinned?: boolean;
}

/**
 * Adapter side: what `executeStreamed` returned, as it crosses to the
 * bridge. Frames within one scalar stay bytes; larger frames and a
 * {@link StreamedFrames} function are registered here and replaced by a
 * marker.
 *
 * @param value - The session's answer.
 * @returns The bytes, or a marker naming the registered body.
 * @throws {PluginError} `internal` when the answer is neither bytes nor a
 *   function; `unavailable` when the registry is full.
 * @internal
 */
export function prepareStreamedFrames(value: unknown): Uint8Array | StreamedFramesMarker {
  if (value instanceof Uint8Array) {
    if (value.byteLength <= MAX_SCALAR_BYTES) return value;
    // Bytes past one scalar are a write's frames (reads arrive as a
    // function): the batch committed, so the reply must not be refused.
    const bytes = value;
    const [ref] = registerFetchReply(
      [{ open: () => bytes, startOffset: 0 }],
      undefined,
      undefined,
      true,
    );
    if (!ref) throw PluginError.fromWire("internal", "no streamed frames registered");
    return { fetchStream: ref.id, pinned: true };
  }
  if (typeof value === "function") {
    const make = value as StreamedFrames;
    return { fetchStream: registerFetchStream(async () => bodyOf(await make()), 0).id };
  }
  throw PluginError.fromWire(
    "internal",
    "executeStreamed must return a Uint8Array of frames or a function that makes them",
  );
}

/**
 * Bridge side: the session's crossed answer as the value the invoke reply
 * encodes. Bytes stay bytes; a marker becomes a {@link FetchStreamRef} whose
 * body opens the adapter's through `open` on the host's first read.
 *
 * @param crossed - What {@link prepareStreamedFrames} answered.
 * @param open - Opens the adapter-side body by its id.
 * @param release - Releases adapter-side bodies the host let go of unread.
 * @returns The bytes, or the handle for the reply capability table.
 * @throws {PluginError} `internal` for an answer that is neither.
 * @internal
 */
export function adoptStreamedFrames(
  crossed: unknown,
  open: (id: string) => Promise<ReadableStream<Uint8Array>>,
  release?: (ids: string[]) => Promise<void>,
): Uint8Array | FetchStreamRef {
  if (crossed instanceof Uint8Array) return crossed;
  const marker = crossed as Partial<StreamedFramesMarker> | null;
  const id = marker?.fetchStream;
  if (typeof id !== "string" || !id) {
    throw PluginError.fromWire(
      "internal",
      "executeStreamed must return a Uint8Array of frames or a function that makes them",
    );
  }
  let refs: FetchStreamRef[];
  try {
    refs = registerFetchReply(
      [{ open: () => open(id), startOffset: 0, remoteId: id }],
      release,
      new Set([id]),
      marker?.pinned === true,
    );
  } catch (err) {
    // The host never learns of the adapter-side body: let it go now rather
    // than hold a read open until it expires.
    if (release) void release([id]).catch(() => undefined);
    throw err;
  }
  const [ref] = refs;
  if (!ref) throw PluginError.fromWire("internal", "no streamed frames registered");
  return ref;
}

/**
 * A {@link StreamedFramesSource} as a body the registry opens.
 *
 * @param source - The frames.
 * @returns Bytes or a byte stream.
 * @throws {PluginError} `internal` for any other value.
 */
function bodyOf(source: StreamedFramesSource): FetchBodyValue {
  if (source instanceof Uint8Array || source instanceof ReadableStream) return source;
  if (source && typeof (source as AsyncIterable<Uint8Array>)[Symbol.asyncIterator] === "function") {
    return framesStream((source as AsyncIterable<Uint8Array>)[Symbol.asyncIterator]());
  }
  throw PluginError.fromWire(
    "internal",
    "streamed frames must be a ReadableStream, an async iterable or a Uint8Array",
  );
}
