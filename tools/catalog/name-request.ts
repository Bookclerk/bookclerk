// The body of an autocomplete request (docs/adr/global-catalog.md#name-index).
//
// A node sends the text typed so far and, optionally, the kind of name and
// whether to match by spelling or by sound:
//
//     {"prefix": "tolki", "kind": "person", "match": "sound", "limit": 20}
//
// Unlike hashed lookups this carries the typed text, so the Worker sees it;
// it is never logged. The body is untrusted input: parseNameRequest turns
// it sans-IO into a validated request or a reason, and
// name-request.fuzz.test.ts replays and mutates its seed corpus against an
// independent check.

import {
  joinInitials,
  kindName,
  NAME_KINDS,
  normalizeName,
  soundPrefixes,
  type KindCode,
  type NameKind,
} from "./names.ts";
import type { NameSet } from "./name-runs.ts";

/** Longest body accepted, in characters. */
export const MAX_NAME_BODY = 2048;

/** Longest prefix accepted, in characters. */
export const MAX_PREFIX = 200;

/** Most entries one request returns. */
export const MAX_NAME_RESULTS = 50;

/** Entries returned when the request does not say. */
export const DEFAULT_NAME_RESULTS = 20;

/** A validated autocomplete request. */
export interface NameRequest {
  /** The set to read: by spelling or by sound. */
  readonly set: NameSet;
  /**
   * Key prefixes to look for in that set (normalized, or phonetic codes),
   * one per way the typed text can be read; at least one, without
   * duplicates.
   */
  readonly keys: readonly string[];
  /**
   * Only entries of this kind code, when given. Podcasts are answered only
   * when asked for: their titles are in files of their own.
   */
  readonly kind?: KindCode;
  /** Most entries returned. */
  readonly limit: number;
}

/** Why a body was refused. */
export type NameRefusal = "too_long" | "json" | "shape" | "prefix" | "kind" | "match" | "limit";

/** The outcome of parsing a body. */
export type NameParse =
  | { readonly ok: true; readonly request: NameRequest }
  | { readonly ok: false; readonly reason: NameRefusal };

/** Fields a body may carry. */
const FIELDS: ReadonlySet<string> = new Set(["prefix", "kind", "match", "limit"]);

/**
 * Parses an autocomplete body.
 *
 * @param body - The request body as text.
 * @returns The request, or why it was refused.
 */
export function parseNameRequest(body: string): NameParse {
  if (body.length > MAX_NAME_BODY) return { ok: false, reason: "too_long" };
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  if (typeof value !== "object" || value === null || Array.isArray(value))
    return { ok: false, reason: "shape" };
  const fields = value as Record<string, unknown>;
  if (!Object.keys(fields).every((k) => FIELDS.has(k))) return { ok: false, reason: "shape" };
  const { prefix, kind, match, limit } = fields;
  if (typeof prefix !== "string" || prefix.length > MAX_PREFIX)
    return { ok: false, reason: "prefix" };
  let nameKind: NameKind | undefined;
  if (kind !== undefined) {
    if (kind !== "title" && kind !== "person" && kind !== "series" && kind !== "podcast")
      return { ok: false, reason: "kind" };
    nameKind = kind;
  }
  if (match !== undefined && match !== "spelling" && match !== "sound")
    return { ok: false, reason: "match" };
  let count = DEFAULT_NAME_RESULTS;
  if (limit !== undefined) {
    if (typeof limit !== "number" || !Number.isInteger(limit) || limit < 1)
      return { ok: false, reason: "limit" };
    count = Math.min(limit, MAX_NAME_RESULTS);
  }
  const plain = normalizeName(prefix);
  if (plain === undefined) return { ok: false, reason: "prefix" };
  const spellings = prefixSpellings(nameKind, prefix, plain);
  let set: NameSet = "names";
  let keys = spellings;
  if (match === "sound") {
    const sounds = spellings.flatMap(soundPrefixes);
    // Too little typed to say how it sounds: match the spelling instead.
    if (sounds.length > 0) {
      set = "sounds";
      keys = sounds;
    }
  }
  return {
    ok: true,
    request: {
      set,
      keys: [...new Set(keys)],
      ...(nameKind === undefined ? {} : { kind: NAME_KINDS[nameKind] }),
      limit: count,
    },
  };
}

/**
 * The spellings a typed prefix can stand for in the files.
 *
 * Titles are matched as typed, normalized. Series keys drop numbering and
 * a trailing "series", so a prefix that may be a series' is also read with
 * that fold ("Discworld series" reads "discworld"); the plain reading stays
 * first, so "39" still finds "39 clues". People's keys join their initials, so a prefix that may be a
 * person's is also read with its initials joined ("J. R. R. Tolk" reads
 * "jrr tolk") and, when it ends in a single letter after another word,
 * with that letter left as the start of the next word ("J.R.R. T" reads
 * "jrr t") or as one more initial ("J. R" reads "jr").
 *
 * @param kind - The requested kind, if any.
 * @param prefix - The typed text.
 * @param plain - The normalized prefix.
 * @returns The spellings, plain first, without duplicates.
 */
function prefixSpellings(kind: NameKind | undefined, prefix: string, plain: string): string[] {
  const out = kind === "person" ? [] : [plain];
  if (kind === undefined || kind === "series") {
    const series = kindName("series", prefix);
    if (series !== undefined) out.push(series);
  }
  // People keep a leading "A" or "L": it is usually an initial.
  const person =
    kind === undefined || kind === "person" ? normalizeName(prefix, "keep") : undefined;
  if (person !== undefined) {
    out.push(person, joinInitials(person));
    const last = / ([a-z])$/.exec(person);
    if (last !== null) out.push(`${joinInitials(person.slice(0, -2))} ${last[1] ?? ""}`);
  }
  return [...new Set(out)];
}
