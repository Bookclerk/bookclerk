// The body of a search (docs/adr/global-catalog.md#search):
//
//     {"text": "a lighthouse keeper's grief", "limit": 20}
//
// It carries what someone typed, so the Worker sees it; it is never logged.
// The body is untrusted input: parseSearchRequest turns it sans-IO into a
// checked search or a reason, and search-request.fuzz.test.ts replays and
// mutates its seed corpus against an independent check.

import { DEFAULT_FOUND, MAX_FOUND, MAX_SEARCH } from "./search.ts";

/** Longest body accepted, in bytes: MAX_SEARCH characters of any script, escaped. */
export const MAX_SEARCH_BODY = 16_384;

/**
 * What a search must hold. A long run of letters counts, though it is no
 * word to look up: text without spaces is compared by meaning.
 */
const LETTER_OR_DIGIT = /[\p{L}\p{N}]/u;

/** A checked search. */
export interface SearchRequest {
  /** The text, at most MAX_SEARCH characters. */
  readonly text: string;
  /** Most works answered. */
  readonly limit: number;
}

/** Why a search was refused. */
export type SearchRefusal = "json" | "shape" | "text" | "limit";

/** The outcome of checking a search. */
export type SearchParse =
  | { readonly ok: true; readonly request: SearchRequest }
  | { readonly ok: false; readonly reason: SearchRefusal };

/**
 * Checks a search's fields.
 *
 * @param text - What was typed: needs a letter or digit, and at most
 *   MAX_SEARCH characters.
 * @param limit - Works wanted, 1 to MAX_FOUND; DEFAULT_FOUND when undefined.
 * @returns The search, or why it was refused.
 */
export function checkSearch(text: unknown, limit: unknown): SearchParse {
  if (typeof text !== "string" || text.length > MAX_SEARCH || !LETTER_OR_DIGIT.test(text))
    return { ok: false, reason: "text" };
  if (limit === undefined) return { ok: true, request: { text, limit: DEFAULT_FOUND } };
  if (typeof limit !== "number" || !Number.isInteger(limit) || limit < 1 || limit > MAX_FOUND)
    return { ok: false, reason: "limit" };
  return { ok: true, request: { text, limit } };
}

/**
 * Parses a search body.
 *
 * @param body - The request body as text.
 * @returns The search, or why it was refused.
 */
export function parseSearchRequest(body: string): SearchParse {
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  if (typeof value !== "object" || value === null || Array.isArray(value))
    return { ok: false, reason: "shape" };
  const { text, limit, ...rest } = value as Record<string, unknown>;
  if (Object.keys(rest).length > 0) return { ok: false, reason: "shape" };
  return checkSearch(text, limit);
}
