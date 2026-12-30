// Content vectors: what a library's speech model heard in a recording, as
// one embedding of the whole book
// (docs/adr/global-catalog.md#content-vectors).
//
// A plugin posts, signed (contributor.ts),
//
//     {"v": 1, "vectors": [{"files": ["<SHA-256>"], "model": "bookclerk-a8m-1",
//       "format": 1, "sampled": true, "covered_ms": 1920000,
//       "vector": "<base64>"}]}
//
// one entry per copy it transcribed, named by its files' fingerprints in
// playing order, and the catalog publishes a vector once two libraries'
// agree (content-fold.ts). The body is untrusted input:
// parseContentRequest turns it sans-IO into validated entries or a reason,
// and content-vector.fuzz.test.ts replays and mutates its seed corpus
// against an independent reading.

import { MAX_PARTS } from "./fingerprint-offer.ts";
import { fixedBytes, isCount } from "./session.ts";

/** Longest body accepted, in bytes: 2,000 files and 32 of the longest vectors take 270,000. */
export const MAX_CONTENT_BODY = 524_288;

/** Most vectors in one request. */
export const MAX_CONTENT_VECTORS = 32;

/** Most audio one vector may speak for, in milliseconds: about 69 days. */
export const MAX_COVERED_MS = 6_000_000_000;

/** Bytes of a SHA-256 digest. */
const DIGEST_BYTES = 32;

/** What vectors that compare with each other have in common. */
export interface ContentSpace {
  /** The embedding model's id, which names one vector space for good. */
  readonly model: string;
  /** How a transcript was cut into the texts embedded (the library's `VECTOR_FORMAT`). */
  readonly format: number;
  /** Numbers in a vector. */
  readonly dims: number;
}

/**
 * The spaces the catalog takes: those of the model every library runs.
 * Vectors of another would find no second library to agree with.
 */
export const CONTENT_SPACES: readonly ContentSpace[] = [
  { model: "bookclerk-a8m-1", format: 1, dims: 384 },
];

/**
 * A space's name in rows, file names and the manifest.
 *
 * @param space - The space.
 * @returns Such as `bookclerk-a8m-1.1`.
 */
export function spaceName({ model, format }: Pick<ContentSpace, "model" | "format">): string {
  return `${model}.${format}`;
}

/** One validated vector. */
export interface ContentVector {
  /** The copy's files: their fingerprints' digests, in playing order. */
  readonly files: readonly string[];
  /** The space it is in. */
  readonly space: string;
  /** One signed byte a dimension, never all zero; only its direction means anything. */
  readonly vector: Int8Array<ArrayBuffer>;
  /** Whether only parts of the book were listened to. */
  readonly sampled: boolean;
  /** How much audio was listened to, in milliseconds. */
  readonly coveredMs: number;
}

/** Why a body was refused as a whole. */
export type ContentRefusal = "too_long" | "json" | "shape" | "version" | "count";

/** Why one vector of a well-formed body was refused. */
export type ContentFault = "shape" | "files" | "space" | "covered" | "vector";

/** A vector the catalog cannot take, with the reason. */
export interface RefusedVector {
  /** What is wrong with it. */
  readonly fault: ContentFault;
}

/** The outcome of parsing a body. */
export type ContentParse =
  | { readonly ok: true; readonly vectors: readonly (ContentVector | RefusedVector)[] }
  | { readonly ok: false; readonly reason: ContentRefusal };

/**
 * Whether a value is an object with exactly the named fields.
 *
 * @param value - Untrusted JSON value.
 * @param names - The field names.
 * @returns The object's fields, or undefined.
 */
function fieldsOf(value: unknown, names: readonly string[]): Record<string, unknown> | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const fields = value as Record<string, unknown>;
  return Object.keys(fields).length === names.length && names.every((n) => Object.hasOwn(fields, n))
    ? fields
    : undefined;
}

/**
 * Reads a vector's bytes.
 *
 * @param value - Untrusted JSON value: base64 with its padding.
 * @param dims - How many bytes it must be.
 * @returns The numbers, or undefined when the text is not exactly that many
 *   bytes, holds -128, which quantizing never gives, or is all zero, which
 *   points nowhere.
 */
function readVector(value: unknown, dims: number): Int8Array<ArrayBuffer> | undefined {
  if (typeof value !== "string" || value.length !== Math.ceil(dims / 3) * 4) return undefined;
  if (!/^[A-Za-z0-9+/]+={0,2}$/.test(value)) return undefined;
  const text = atob(value);
  if (text.length !== dims || btoa(text) !== value) return undefined;
  const vector = Int8Array.from(text, (c) => c.charCodeAt(0));
  return vector.includes(-128) || vector.every((v) => v === 0) ? undefined : vector;
}

/**
 * Reads one vector.
 *
 * @param value - Untrusted JSON value.
 * @returns The vector, or why it was refused.
 */
function readEntry(value: unknown): ContentVector | ContentFault {
  const fields = fieldsOf(value, ["files", "model", "format", "sampled", "covered_ms", "vector"]);
  if (fields === undefined) return "shape";
  const { files, model, format, sampled } = fields;
  if (!Array.isArray(files) || files.length === 0 || files.length > MAX_PARTS) return "files";
  if (!files.every((digest) => fixedBytes(digest, DIGEST_BYTES) !== undefined)) return "files";
  const space = CONTENT_SPACES.find((s) => s.model === model && s.format === format);
  if (space === undefined) return "space";
  const coveredMs = fields["covered_ms"];
  if (typeof sampled !== "boolean") return "shape";
  if (!isCount(coveredMs) || coveredMs < 1 || coveredMs > MAX_COVERED_MS) return "covered";
  const vector = readVector(fields["vector"], space.dims);
  if (vector === undefined) return "vector";
  return { files: files as string[], space: spaceName(space), vector, sampled, coveredMs };
}

/**
 * Parses a body of vectors.
 *
 * @param body - The request body as text.
 * @returns One entry per vector in the body's order, each the vector or why
 *   it alone was refused; or why the body was refused as a whole.
 */
export function parseContentRequest(body: string): ContentParse {
  if (body.length > MAX_CONTENT_BODY) return { ok: false, reason: "too_long" };
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  const fields = fieldsOf(value, ["v", "vectors"]);
  if (fields === undefined) return { ok: false, reason: "shape" };
  if (fields["v"] !== 1) return { ok: false, reason: "version" };
  const list = fields["vectors"];
  if (!Array.isArray(list)) return { ok: false, reason: "shape" };
  if (list.length === 0 || list.length > MAX_CONTENT_VECTORS) return { ok: false, reason: "count" };
  const vectors = (list as unknown[]).map((item): ContentVector | RefusedVector => {
    const entry = readEntry(item);
    return typeof entry === "string" ? { fault: entry } : entry;
  });
  return { ok: true, vectors };
}

/**
 * Bytes as lowercase hex.
 *
 * @param bytes - The bytes.
 * @returns Two digits a byte.
 */
function hex(bytes: Uint8Array): string {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/**
 * The key a file is published under.
 *
 * @param digest - Its fingerprint's digest, 43 base64url characters.
 * @returns The first half of the digest, as 32 hex digits.
 */
export function fileKey(digest: string): string {
  return hex((fixedBytes(digest, DIGEST_BYTES) ?? new Uint8Array(DIGEST_BYTES)).subarray(0, 16));
}

/**
 * The name of a copy: the same files in the same order are the same copy,
 * whoever holds it.
 *
 * @param files - The files' digests, in playing order.
 * @returns The first half of a SHA-256, as 32 hex digits.
 */
export async function copyKey(files: readonly string[]): Promise<string> {
  const text = new TextEncoder().encode(`bookclerk-content-copy:v1:${files.join(" ")}`);
  return hex(new Uint8Array(await crypto.subtle.digest("SHA-256", text)).subarray(0, 16));
}

/**
 * How alike two vectors of one space are.
 *
 * @param a - One.
 * @param b - The other, as long.
 * @returns Their cosine, from -1 to 1.
 */
export function likeness(a: Int8Array, b: Int8Array): number {
  let dot = 0;
  let left = 0;
  let right = 0;
  a.forEach((x, i) => {
    const y = b[i] ?? 0;
    dot += x * y;
    left += x * x;
    right += y * y;
  });
  return dot / Math.sqrt(left * right);
}
