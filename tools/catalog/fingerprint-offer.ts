// Fingerprint offers: what a catalog plugin says it holds before it
// uploads anything (docs/adr/global-catalog.md#fingerprint-intake).
//
// A plugin posts, signed (contributor.ts),
//
//     {"v": 1, "offers": [{"ids": [["isbn", "9780261102217"]], "part": 0,
//       "parts": 1, "algorithm": "chromaprint-1", "digest": "<SHA-256>",
//       "hashes": 291000, "duration_ms": 36028000}]}
//
// one offer per audio file of an edition, and the catalog answers which
// prints to send. The body is untrusted input: parseOfferRequest turns it
// sans-IO into validated offers or a reason, and
// fingerprint-offer.fuzz.test.ts replays and mutates its seed corpus
// against an independent reading.

import { isSharedScheme, normalize, type Identifier } from "./identifiers.ts";
import { HASH_MICROS, MAX_PRINT_HASHES, PRINT_ALGORITHM } from "./prints.ts";
import { fixedBytes, isCount } from "./session.ts";

/** Longest body accepted, in characters; a full one is about 20,000. */
export const MAX_OFFER_BODY = 65_536;

/** Most offers in one request. */
export const MAX_OFFERS = 50;

/** Most identifiers on one offer. */
export const MAX_OFFER_IDS = 8;

/** Most audio files one edition's copy may have. */
export const MAX_PARTS = 2000;

/** Longest identifier value read before normalization, in characters. */
const MAX_ID_TEXT = 64;

/** Milliseconds a stated duration may differ from what the hash count spans. */
const DURATION_SLACK_MS = 10_000;

/** Bytes of a SHA-256 digest. */
const DIGEST_BYTES = 32;

/** One validated offer: a print of one audio file of an edition. */
export interface Offer {
  /** The edition's identifiers, normalized, without duplicates, sorted. */
  readonly ids: readonly Identifier[];
  /** Which of the copy's audio files this is, from 0. */
  readonly part: number;
  /** How many audio files the copy has. */
  readonly parts: number;
  /** The print's digest: 43 base64url characters. */
  readonly digest: string;
  /** Hashes in the print. */
  readonly hashes: number;
  /** Length of the audio in milliseconds. */
  readonly durationMs: number;
}

/** Why a body was refused as a whole. */
export type OfferRefusal = "too_long" | "json" | "shape" | "version" | "count";

/** Why one offer of a well-formed body was refused. */
export type OfferFault = "shape" | "ids" | "part" | "algorithm" | "digest" | "length";

/** An offer the catalog cannot take, with the reason. */
export interface RefusedOffer {
  /** What is wrong with it. */
  readonly fault: OfferFault;
}

/** The outcome of parsing a body. */
export type OfferParse =
  | { readonly ok: true; readonly offers: readonly (Offer | RefusedOffer)[] }
  | { readonly ok: false; readonly reason: OfferRefusal };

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
 * Reads an offer's identifiers.
 *
 * @param value - Untrusted JSON value: a list of [scheme, value] pairs.
 * @returns The identifiers, normalized, deduplicated and sorted, or
 *   undefined when the list is empty, too long, or holds anything that is
 *   not a shared scheme or `librivox` with a value valid for it.
 */
function readIds(value: unknown): Identifier[] | undefined {
  if (!Array.isArray(value) || value.length === 0 || value.length > MAX_OFFER_IDS) return undefined;
  const seen = new Map<string, Identifier>();
  for (const pair of value as unknown[]) {
    if (!Array.isArray(pair) || pair.length !== 2) return undefined;
    const [scheme, raw] = pair as unknown[];
    if (typeof scheme !== "string") return undefined;
    // Other sources' ids can name works, and a print belongs to an edition.
    if (!isSharedScheme(scheme) && scheme !== "librivox") return undefined;
    if (typeof raw !== "string" || raw.length > MAX_ID_TEXT) return undefined;
    const id = normalize(scheme, raw);
    if (id === undefined) return undefined;
    seen.set(`${id.scheme}:${id.value}`, id);
  }
  return [...seen.entries()].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([, id]) => id);
}

/**
 * Reads one offer.
 *
 * @param value - Untrusted JSON value.
 * @returns The offer, or why it was refused.
 */
function readOffer(value: unknown): Offer | OfferFault {
  const fields = fieldsOf(value, [
    "ids",
    "part",
    "parts",
    "algorithm",
    "digest",
    "hashes",
    "duration_ms",
  ]);
  if (fields === undefined) return "shape";
  const ids = readIds(fields["ids"]);
  if (ids === undefined) return "ids";
  const { part, parts, hashes } = fields;
  if (!isCount(part) || !isCount(parts) || parts < 1 || parts > MAX_PARTS || part >= parts)
    return "part";
  if (fields["algorithm"] !== PRINT_ALGORITHM) return "algorithm";
  const digest = fields["digest"];
  if (typeof digest !== "string" || fixedBytes(digest, DIGEST_BYTES) === undefined) return "digest";
  if (!isCount(hashes) || hashes < 1 || hashes > MAX_PRINT_HASHES) return "length";
  const durationMs = fields["duration_ms"];
  // The hashes span the audio less the analysis window at its end.
  const spanned = (hashes * HASH_MICROS) / 1000;
  if (!isCount(durationMs) || Math.abs(durationMs - spanned) > DURATION_SLACK_MS) return "length";
  return { ids, part, parts, digest, hashes, durationMs };
}

/**
 * Parses an offer body.
 *
 * @param body - The request body as text.
 * @returns One entry per offer in the body's order, each the offer or why
 *   it alone was refused, so one bad identifier does not cost a plugin the
 *   rest of its batch; or why the body was refused as a whole.
 */
export function parseOfferRequest(body: string): OfferParse {
  if (body.length > MAX_OFFER_BODY) return { ok: false, reason: "too_long" };
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  const fields = fieldsOf(value, ["v", "offers"]);
  if (fields === undefined) return { ok: false, reason: "shape" };
  if (fields["v"] !== 1) return { ok: false, reason: "version" };
  const list = fields["offers"];
  if (!Array.isArray(list)) return { ok: false, reason: "shape" };
  if (list.length === 0 || list.length > MAX_OFFERS) return { ok: false, reason: "count" };
  const offers = (list as unknown[]).map((item): Offer | RefusedOffer => {
    const offer = readOffer(item);
    return typeof offer === "string" ? { fault: offer } : offer;
  });
  return { ok: true, offers };
}

/**
 * The names an offer's print is witnessed under: one per identifier, with
 * the file's place in the copy, so a single-file copy and a copy split into
 * chapters are never compared file against file.
 *
 * @param offer - The offer.
 * @returns Subjects such as `isbn:9780261102217#0/1`, in the ids' order.
 */
export function offerSubjects(offer: Pick<Offer, "ids" | "part" | "parts">): string[] {
  return offer.ids.map((id) => `${id.scheme}:${id.value}#${offer.part}/${offer.parts}`);
}

/** One file of an edition, as a subject names it. */
export interface SubjectFile {
  /** The identifier's scheme. */
  readonly scheme: string;
  /** The identifier's normalized value. */
  readonly value: string;
  /** The file's position in its copy, from 0. */
  readonly part: number;
  /** Files in the copy. */
  readonly parts: number;
}

/**
 * Reads a subject back into what it names.
 *
 * @param subject - `<scheme>:<value>#<part>/<parts>`, as offerSubjects wrote it.
 * @returns The identifier and the file's place, or undefined when the text
 *   is not a subject.
 */
export function subjectFile(subject: string): SubjectFile | undefined {
  const found = /^([a-z0-9_-]+):(.+)#(\d{1,4})\/(\d{1,4})$/.exec(subject);
  if (found === null) return undefined;
  const [, scheme = "", value = "", part = "", parts = ""] = found;
  return { scheme, value, part: Number(part), parts: Number(parts) };
}
