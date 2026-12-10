// The body of a vector read (docs/adr/global-catalog.md#vectors).
//
// A node names one model and sends the first 20 bits of the work ids it
// wants, as in a lookup:
//
//     {"model": "bge-m3", "prefixes": ["1a2b3", "fffff"]}
//
// The body is untrusted input: parseVectorRequest turns it sans-IO into a
// validated VectorRequest or a reason, and vector-request.fuzz.test.ts
// replays and mutates its seed corpus against an independent check.

import { PREFIX_COUNT } from "./parquet-index.ts";
import { MODEL_PATTERN } from "./vector-files.ts";

/**
 * Most prefixes in one request: a model's vectors are a kilobyte each, so
 * fewer prefixes fit a response than in a lookup.
 */
export const MAX_VECTOR_PREFIXES = 8;

/** Longest body accepted, in characters. */
export const MAX_VECTOR_BODY = 512;

/** A prefix as sent: exactly five lowercase hex digits. */
const PREFIX_PATTERN = /^[0-9a-f]{5}$/;

/** A validated vector request. */
export interface VectorRequest {
  /** The model's name, as MODEL_PATTERN accepts it. */
  readonly model: string;
  /** Distinct prefixes, 0 to PREFIX_COUNT - 1, in the order first sent. */
  readonly prefixes: readonly number[];
}

/** Why a body was refused. */
export type VectorRefusal = "too_long" | "json" | "shape" | "model" | "count" | "prefix";

/** The outcome of parsing a body. */
export type VectorParse =
  | { readonly ok: true; readonly request: VectorRequest }
  | { readonly ok: false; readonly reason: VectorRefusal };

/**
 * Parses a vector body.
 *
 * @param body - The request body as text.
 * @returns The request, or why it was refused.
 */
export function parseVectorRequest(body: string): VectorParse {
  if (body.length > MAX_VECTOR_BODY) return { ok: false, reason: "too_long" };
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  if (typeof value !== "object" || value === null || Array.isArray(value))
    return { ok: false, reason: "shape" };
  const fields = value as Record<string, unknown>;
  const { model, prefixes: list } = fields;
  if (Object.keys(fields).length !== 2 || !Array.isArray(list))
    return { ok: false, reason: "shape" };
  if (typeof model !== "string" || !MODEL_PATTERN.test(model))
    return { ok: false, reason: "model" };
  if (list.length === 0 || list.length > MAX_VECTOR_PREFIXES) return { ok: false, reason: "count" };
  const prefixes: number[] = [];
  for (const item of list) {
    if (typeof item !== "string" || !PREFIX_PATTERN.test(item))
      return { ok: false, reason: "prefix" };
    const prefix = Number.parseInt(item, 16);
    if (prefix >= PREFIX_COUNT) return { ok: false, reason: "prefix" };
    if (!prefixes.includes(prefix)) prefixes.push(prefix);
  }
  return { ok: true, request: { model, prefixes } };
}
