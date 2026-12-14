/**
 * `[[metrics.datasets]]` bindings: Workers Analytics Engine's
 * `writeDataPoint({ blobs, doubles, indexes })`, which the host aggregates
 * into OTLP metrics named `<dataset>.<double name>` with the blobs as
 * attributes.
 *
 * `writeDataPoint` checks a point against the limits at once and throws for
 * a bad one, then buffers it; the buffer is sent once the current task
 * yields, and the dispatch waits for it before it answers (and
 * `ctx.waitUntil` keeps the isolate alive), so a handler never awaits a
 * write. One invocation writes at most
 * `maxDataPointsPerInvocation` points across its dataset bindings.
 *
 * @module
 */

import {
  MAX_DATA_POINTS_PER_INVOCATION,
  MAX_DATA_POINT_BLOBS,
  MAX_DATA_POINT_BLOB_BYTES,
  MAX_DATA_POINT_DOUBLES,
  MAX_DATA_POINT_INDEXES,
  MAX_DATA_POINT_INDEX_BYTES,
} from "./abi.js";
import { PluginError } from "./errors.js";

/** A blob or index value: a string, bytes, or `null`. */
export type DataPointValue = string | ArrayBuffer | ArrayBufferView | null;

/** One data point, as Workers Analytics Engine's `writeDataPoint` takes it. */
export interface DataPointInput {
  /** Dimensions, `blob1` onwards: at most 20, together at most 16 KiB. */
  blobs?: DataPointValue[];
  /** Numeric values, `double1` onwards: at most 20, each finite. */
  doubles?: number[];
  /** The sampling key: at most one, at most 96 bytes. */
  indexes?: DataPointValue[];
}

/** A blob or index as the host's `/metrics/write` route reads it. */
export type WireDataPointValue = string | null | { b64: string };

/** One data point as the host's `/metrics/write` route reads it. */
export interface WireDataPoint {
  /** Blobs in position order. */
  blobs: WireDataPointValue[];
  /** Doubles in position order. */
  doubles: number[];
  /** The index, at most one. */
  indexes: WireDataPointValue[];
}

/** Body size the adapter aims for when it splits a write, in bytes. */
export const METRICS_WRITE_CHUNK_BYTES = 1024 * 1024;

/** Methods of a dataset binding that cross the RPC hop. */
export const METRICS_DATASET_METHODS = ["writeDataPoints"] as const;

/** Encodes UTF-8 lengths. */
const UTF8 = new TextEncoder();

/**
 * The bytes of a value, for its size and its base64 form.
 *
 * @param value - Bytes as an `ArrayBuffer` or a view.
 * @returns A view of the same bytes.
 */
function bytesOf(value: ArrayBuffer | ArrayBufferView): Uint8Array {
  return value instanceof ArrayBuffer
    ? new Uint8Array(value)
    : new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
}

/**
 * Standard base64 of `bytes`.
 *
 * @param bytes - Raw bytes.
 * @returns Padded base64 text.
 */
function base64(bytes: Uint8Array): string {
  let text = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(text);
}

/**
 * One value in wire form, with its size in bytes.
 *
 * @param value - A blob or index.
 * @param what - `blob` or `index`, for the error.
 * @param at - Position from 1, for the error.
 * @returns The wire value and its size.
 * @throws PluginError `invalid_params` for a value of another type.
 */
function wireValue(
  value: DataPointValue | undefined,
  what: string,
  at: number,
): [WireDataPointValue, number] {
  if (value === null || value === undefined) return [null, 0];
  if (typeof value === "string") return [value, UTF8.encode(value).length];
  if (value instanceof ArrayBuffer || ArrayBuffer.isView(value)) {
    const bytes = bytesOf(value);
    return [{ b64: base64(bytes) }, bytes.length];
  }
  throw PluginError.fromWire(
    "invalid_params",
    `${what}${at} must be a string, an ArrayBuffer or null`,
  );
}

/**
 * Checks one point against the per-point limits and puts it in wire form.
 *
 * @param point - The point the plugin wrote.
 * @returns The wire point.
 * @throws PluginError `invalid_params` naming the first limit broken.
 */
export function wireDataPoint(point: DataPointInput | undefined): WireDataPoint {
  const input = point ?? {};
  const blobs = input.blobs ?? [];
  const doubles = input.doubles ?? [];
  const indexes = input.indexes ?? [];
  if (!Array.isArray(blobs) || !Array.isArray(doubles) || !Array.isArray(indexes)) {
    throw PluginError.fromWire("invalid_params", "blobs, doubles and indexes must be arrays");
  }
  if (blobs.length > MAX_DATA_POINT_BLOBS) {
    throw PluginError.fromWire(
      "invalid_params",
      `a data point has ${blobs.length} blobs; max is ${MAX_DATA_POINT_BLOBS}`,
    );
  }
  if (doubles.length > MAX_DATA_POINT_DOUBLES) {
    throw PluginError.fromWire(
      "invalid_params",
      `a data point has ${doubles.length} doubles; max is ${MAX_DATA_POINT_DOUBLES}`,
    );
  }
  if (indexes.length > MAX_DATA_POINT_INDEXES) {
    throw PluginError.fromWire(
      "invalid_params",
      `a data point has ${indexes.length} indexes; max is ${MAX_DATA_POINT_INDEXES}`,
    );
  }
  doubles.forEach((value, at) => {
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw PluginError.fromWire("invalid_params", `double${at + 1} must be a finite number`);
    }
  });
  let blobBytes = 0;
  const wireBlobs = blobs.map((value, at) => {
    const [wire, size] = wireValue(value, "blob", at + 1);
    blobBytes += size;
    return wire;
  });
  if (blobBytes > MAX_DATA_POINT_BLOB_BYTES) {
    throw PluginError.fromWire(
      "invalid_params",
      `a data point's blobs are ${blobBytes} bytes; max is ${MAX_DATA_POINT_BLOB_BYTES}`,
    );
  }
  const wireIndexes = indexes.map((value, at) => {
    const [wire, size] = wireValue(value, "index", at + 1);
    if (size > MAX_DATA_POINT_INDEX_BYTES) {
      throw PluginError.fromWire(
        "invalid_params",
        `a data point's index is ${size} bytes; max is ${MAX_DATA_POINT_INDEX_BYTES}`,
      );
    }
    return wire;
  });
  return { blobs: wireBlobs, doubles: [...doubles], indexes: wireIndexes };
}

/**
 * Splits points into `/metrics/write` bodies of about
 * {@link METRICS_WRITE_CHUNK_BYTES} each.
 *
 * @param points - Wire points.
 * @returns JSON bodies, in order; empty for no points.
 */
export function metricsWriteBodies(points: readonly WireDataPoint[]): string[] {
  const bodies: string[] = [];
  let chunk: string[] = [];
  let size = 0;
  for (const point of points) {
    const text = JSON.stringify(point);
    if (chunk.length > 0 && size + text.length > METRICS_WRITE_CHUNK_BYTES) {
      bodies.push(`{"points":[${chunk.join(",")}]}`);
      chunk = [];
      size = 0;
    }
    chunk.push(text);
    size += text.length + 1;
  }
  if (chunk.length > 0) bodies.push(`{"points":[${chunk.join(",")}]}`);
  return bodies;
}

/** `env.<BINDING>` for one `[[metrics.datasets]]` row. */
export interface MetricsDatasetBinding {
  /**
   * Write one data point. Returns at once; the host receives the point
   * before the invocation ends.
   *
   * @param point - Blobs (attributes), doubles (values) and an optional
   *   index (sampling key).
   * @throws PluginError `invalid_params` for a point past a limit,
   *   `limit_exceeded` past `maxDataPointsPerInvocation` points in one
   *   invocation.
   */
  writeDataPoint(point?: DataPointInput): void;
}

/** Buffered writes on their way to the host; the dispatch awaits them before it answers. */
const pendingSends = new Set<Promise<void>>();

/**
 * Waits for every buffered data point write still on its way to the host.
 *
 * The adapter revokes an invocation's grants once the invocation answers,
 * so the dispatch awaits this before it settles; a write the handler made
 * just before returning still reaches the host.
 *
 * @returns Once no send is pending.
 */
export async function drainDataPointSends(): Promise<void> {
  while (pendingSends.size > 0) {
    await Promise.allSettled([...pendingSends]);
  }
}

/** What one invocation's dataset bindings share: the point count. */
export interface DataPointBudget {
  /** Points written so far in the invocation. */
  written: number;
}

/**
 * A dataset binding over the adapter's transport.
 *
 * @param send - Sends a batch of wire points (the adapter call).
 * @param budget - The invocation's shared point count.
 * @param waitUntil - Keeps the invocation alive until a send settles.
 * @returns The binding.
 */
export function metricsDatasetBinding(
  send: (points: WireDataPoint[]) => Promise<unknown>,
  budget: DataPointBudget,
  waitUntil: ((promise: Promise<unknown>) => void) | undefined,
): MetricsDatasetBinding {
  let buffer: WireDataPoint[] = [];
  let scheduled = false;
  const flush = async (): Promise<void> => {
    scheduled = false;
    const points = buffer;
    buffer = [];
    if (points.length === 0) return;
    try {
      await send(points);
    } catch (err) {
      // Like Workers Analytics Engine, a write never fails the handler.
      console.warn(`metrics dataset write failed: ${String(err)}`);
    }
  };
  return Object.freeze({
    writeDataPoint(point?: DataPointInput): void {
      const wire = wireDataPoint(point);
      if (budget.written >= MAX_DATA_POINTS_PER_INVOCATION) {
        throw PluginError.fromWire(
          "limit_exceeded",
          `maxDataPointsPerInvocation: ${MAX_DATA_POINTS_PER_INVOCATION} data points per invocation`,
        );
      }
      budget.written += 1;
      buffer.push(wire);
      if (!scheduled) {
        scheduled = true;
        const sent = Promise.resolve().then(flush);
        pendingSends.add(sent);
        void sent.finally(() => pendingSends.delete(sent));
        waitUntil?.(sent);
      }
    },
  });
}
