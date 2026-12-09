// The body of a batched lookup (docs/adr/global-catalog.md#access-one-batching-worker).
//
// A node sends the first 20 bits of each index key it wants, as five hex
// digits, never the key or the identifier:
//
//     {"prefixes": ["1a2b3", "fffff"]}
//
// The body is untrusted input: parseLookupRequest turns it sans-IO into a
// validated LookupRequest or a reason, and lookup-request.fuzz.test.ts
// replays and mutates its seed corpus against an independent check.

import { PREFIX_COUNT } from "./parquet-index.ts";

/** Most lookups in one request. */
export const MAX_LOOKUPS = 50;

/** Longest body accepted, in characters (50 quoted prefixes fit in about 450). */
export const MAX_BODY = 4096;

/** A prefix as sent: exactly five lowercase hex digits. */
const PREFIX_PATTERN = /^[0-9a-f]{5}$/;

/** A validated lookup request. */
export interface LookupRequest {
  /** Distinct prefixes, 0 to PREFIX_COUNT - 1, in the order first sent. */
  readonly prefixes: readonly number[];
}

/** Why a body was refused. */
export type LookupRefusal = "too_long" | "json" | "shape" | "count" | "prefix";

/** The outcome of parsing a body. */
export type LookupParse =
  | { readonly ok: true; readonly request: LookupRequest }
  | { readonly ok: false; readonly reason: LookupRefusal };

/**
 * Parses a lookup body.
 *
 * @param body - The request body as text.
 * @returns The request, or why it was refused.
 */
export function parseLookupRequest(body: string): LookupParse {
  if (body.length > MAX_BODY) return { ok: false, reason: "too_long" };
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  if (typeof value !== "object" || value === null || Array.isArray(value))
    return { ok: false, reason: "shape" };
  const fields = value as Record<string, unknown>;
  const list = fields["prefixes"];
  if (Object.keys(fields).length !== 1 || !Array.isArray(list))
    return { ok: false, reason: "shape" };
  if (list.length === 0 || list.length > MAX_LOOKUPS) return { ok: false, reason: "count" };
  const prefixes: number[] = [];
  for (const item of list) {
    if (typeof item !== "string" || !PREFIX_PATTERN.test(item))
      return { ok: false, reason: "prefix" };
    const prefix = Number.parseInt(item, 16);
    if (prefix >= PREFIX_COUNT) return { ok: false, reason: "prefix" };
    if (!prefixes.includes(prefix)) prefixes.push(prefix);
  }
  return { ok: true, request: { prefixes } };
}

/**
 * Formats a prefix as sent.
 *
 * @param prefix - 0 to PREFIX_COUNT - 1.
 * @returns Five lowercase hex digits.
 */
export function formatPrefix(prefix: number): string {
  return prefix.toString(16).padStart(5, "0");
}
