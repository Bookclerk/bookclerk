// Edition claims: what a library's stores say about an edition
// (docs/adr/global-catalog.md#edition-claims).
//
// A plugin posts, signed (contributor.ts),
//
//     {"v": 1, "claims": [{"kind": "edition",
//       "source": "bookclerk/bookclerk-plugin-source-audible",
//       "ids": [["asin", "B0036I54I6"]],
//       "data": {"title": "The Hobbit", "minutes": 683}}]}
//
// one claim per edition and store, and the catalog publishes a fact once two
// libraries have stated it (claim-fold.ts). The body is untrusted input:
// parseClaimRequest turns it sans-IO into validated claims or a reason, and
// edition-claim.fuzz.test.ts replays and mutates its seed corpus against an
// independent reading.

import { isSharedScheme, normalize, type Identifier } from "./identifiers.ts";
import type { MediaKind } from "./ol-dump.ts";

/** Longest body accepted, in bytes. */
export const MAX_CLAIM_BODY = 1_048_576;

/** Most claims in one request. */
export const MAX_CLAIMS = 100;

/** Most identifiers on one claim. */
export const MAX_CLAIM_IDS = 8;

/** Longest title or subtitle, in characters. */
export const MAX_CLAIM_TITLE = 500;

/** Longest name of a person, publisher or series, in characters. */
export const MAX_CLAIM_NAME = 200;

/** Most authors one claim credits. */
export const MAX_CLAIM_AUTHORS = 16;

/** Most narrators one claim credits. */
export const MAX_CLAIM_NARRATORS = 64;

/** Most series one claim names. */
export const MAX_CLAIM_SERIES = 8;

/** Longest place in a series, in characters. */
export const MAX_CLAIM_POSITION = 16;

/** Longest runtime, in minutes: about 69 days. */
export const MAX_CLAIM_MINUTES = 100_000;

/** Longest JSON of one claim's facts, in characters; a long cast takes 2,000. */
export const MAX_FACTS_JSON = 8192;

/** Longest identifier value read before normalization, in characters. */
const MAX_ID_TEXT = 128;

/**
 * The public name of the package a store's facts were read through:
 * `bookclerk/<package>` for the plugins Bookclerk ships, else the registry
 * and the package's name there.
 */
const SOURCE_PATTERN =
  /^(?:(?:bookclerk|cargo|pypi)\/[A-Za-z0-9][A-Za-z0-9._-]{0,127}|npm\/(?:@[a-z0-9~-][a-z0-9._~-]{0,99}\/)?[a-z0-9~-][a-z0-9._~-]{0,99})$/;

/**
 * The packages whose word is taken on a label whose recordings the catalog
 * imports by itself: facts filed under such an id join the import's own
 * record, so another package that gives its ids that label by mistake must
 * not reach it. Every other label is open.
 */
export const LABEL_SOURCES: ReadonlyMap<string, readonly string[]> = new Map([
  ["librivox", ["bookclerk/bookclerk-plugin-source-librivox"]],
]);

/** A language tag: a two or three letter code and what narrows it, lowercase. */
const LANGUAGE_PATTERN = /^[a-z]{2,3}(?:-[a-z0-9]{2,8}){0,3}$/;

/** A publication date: a year, a month or a day. */
const DATE_PATTERN = /^\d{4}(?:-(?:0[1-9]|1[0-2])(?:-(?:0[1-9]|[12]\d|3[01]))?)?$/;

/** A series an edition is listed in. */
export interface ClaimSeries {
  /** Its name. */
  readonly name: string;
  /** The edition's place in it as the store writes it, such as `2.5`. */
  readonly position?: string;
}

/**
 * The facts of an edition a claim may state. A field the store does not
 * give is absent, never empty.
 */
export interface EditionFacts {
  /** Title. */
  readonly title: string;
  /** Subtitle. */
  readonly subtitle?: string;
  /** Authors' names, in the store's order. */
  readonly authors?: readonly string[];
  /** Narrators' names, in the store's order. */
  readonly narrators?: readonly string[];
  /** Publisher or imprint. */
  readonly publisher?: string;
  /** Publication date: a year, a month or a day. */
  readonly published?: string;
  /** Runtime in whole minutes. */
  readonly minutes?: number;
  /** Language tag, lowercase. */
  readonly language?: string;
  /** Whether the text is shortened. */
  readonly abridged?: boolean;
  /** Print, ebook or audio. */
  readonly media?: MediaKind;
  /** Series it is listed in. */
  readonly series?: readonly ClaimSeries[];
}

/** The name of one fact. */
export type FactName = keyof EditionFacts;

/** One validated claim about an edition. */
export interface EditionClaim {
  /** The public name of the package that read the store. */
  readonly source: string;
  /** The edition's identifiers, normalized, without duplicates, the subject first. */
  readonly ids: readonly Identifier[];
  /** What the store says. */
  readonly facts: EditionFacts;
}

/** Why a body was refused as a whole. */
export type ClaimRefusal = "too_long" | "json" | "shape" | "version" | "count";

/** Why one claim of a well-formed body was refused. */
export type ClaimFault = "shape" | "kind" | "source" | "ids" | "data";

/** A claim the catalog cannot take, with the reason. */
export interface RefusedClaim {
  /** What is wrong with it. */
  readonly fault: ClaimFault;
}

/** The outcome of parsing a body. */
export type ClaimParse =
  | { readonly ok: true; readonly claims: readonly (EditionClaim | RefusedClaim)[] }
  | { readonly ok: false; readonly reason: ClaimRefusal };

/**
 * A value as an object's fields, when it has every required field and none
 * but the named ones.
 *
 * @param value - Untrusted JSON value.
 * @param required - Fields it must have.
 * @param optional - Fields it may have.
 * @returns The fields, or undefined.
 */
function fieldsOf(
  value: unknown,
  required: readonly string[],
  optional: readonly string[] = [],
): Record<string, unknown> | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const fields = value as Record<string, unknown>;
  return required.every((name) => Object.hasOwn(fields, name)) &&
    Object.keys(fields).every((name) => required.includes(name) || optional.includes(name))
    ? fields
    : undefined;
}

/**
 * Reads one line of text into its one spelling, so that two libraries whose
 * stores differ by a no-break space state the same fact: composed (NFC),
 * every run of white space one space, no control or invisible formatting
 * characters but the two joiners some scripts need.
 *
 * @param value - Untrusted JSON value.
 * @param max - Most characters.
 * @returns The text, or undefined when it is no string, holds half a
 *   surrogate pair, is empty, or is longer than max.
 */
export function claimText(value: unknown, max: number): string | undefined {
  // Much longer text is not worth composing: what is removed is rare.
  if (typeof value !== "string" || value.length > 4 * max || /\p{Cs}/u.test(value))
    return undefined;
  const text = value
    .replace(/\s+/g, " ")
    .replace(/(?![\u200c\u200d])[\p{Cc}\p{Cf}]/gu, "")
    .normalize("NFC")
    .replace(/ {2,}/g, " ")
    .trim();
  return text === "" || text.length > max ? undefined : text;
}

/**
 * Reads a list, each item by a reader.
 *
 * @param value - Untrusted JSON value.
 * @param max - Most items.
 * @param read - Reads one item; undefined refuses the list.
 * @returns The items, or undefined when the value is no list, is empty, is
 *   too long or holds an item that cannot be read.
 */
function readList<T>(
  value: unknown,
  max: number,
  read: (item: unknown) => T | undefined,
): T[] | undefined {
  if (!Array.isArray(value) || value.length === 0 || value.length > max) return undefined;
  const out: T[] = [];
  for (const item of value as unknown[]) {
    const one = read(item);
    if (one === undefined) return undefined;
    out.push(one);
  }
  return out;
}

/**
 * Reads a name.
 *
 * @param value - Untrusted JSON value.
 * @returns The name, or undefined.
 */
const readName = (value: unknown): string | undefined => claimText(value, MAX_CLAIM_NAME);

/**
 * Reads a series.
 *
 * @param value - Untrusted JSON value.
 * @returns The series, or undefined.
 */
function readSeries(value: unknown): ClaimSeries | undefined {
  const fields = fieldsOf(value, ["name"], ["position"]);
  const name = readName(fields?.["name"]);
  if (fields === undefined || name === undefined) return undefined;
  if (!Object.hasOwn(fields, "position")) return { name };
  const position = claimText(fields["position"], MAX_CLAIM_POSITION);
  return position === undefined ? undefined : { name, position };
}

/** Reads a string a pattern accepts. */
const matching =
  (pattern: RegExp) =>
  (value: unknown): string | undefined =>
    typeof value === "string" && pattern.test(value) ? value : undefined;

/** How each fact is read; undefined refuses the claim. */
const READERS: {
  readonly [K in FactName]-?: (value: unknown) => EditionFacts[K] | undefined;
} = {
  title: (value) => claimText(value, MAX_CLAIM_TITLE),
  subtitle: (value) => claimText(value, MAX_CLAIM_TITLE),
  authors: (value) => readList(value, MAX_CLAIM_AUTHORS, readName),
  narrators: (value) => readList(value, MAX_CLAIM_NARRATORS, readName),
  publisher: readName,
  published: matching(DATE_PATTERN),
  minutes: (value) =>
    typeof value === "number" && Number.isInteger(value) && value >= 1 && value <= MAX_CLAIM_MINUTES
      ? value
      : undefined,
  language: matching(LANGUAGE_PATTERN),
  abridged: (value) => (typeof value === "boolean" ? value : undefined),
  media: (value) =>
    value === "audio" || value === "ebook" || value === "print" ? value : undefined,
  series: (value) => readList(value, MAX_CLAIM_SERIES, readSeries),
};

/** The facts in the one order they are written in. */
export const FACT_NAMES = Object.keys(READERS) as readonly FactName[];

/**
 * Reads a claim's facts.
 *
 * @param value - Untrusted JSON value.
 * @returns The facts in FACT_NAMES' order, or undefined when the title is
 *   missing, a field is not known, any value is not valid or they are
 *   longer than MAX_FACTS_JSON together.
 */
export function readFacts(value: unknown): EditionFacts | undefined {
  const fields = fieldsOf(value, ["title"], FACT_NAMES);
  if (fields === undefined) return undefined;
  const out: Record<string, unknown> = {};
  for (const name of FACT_NAMES) {
    if (!Object.hasOwn(fields, name)) continue;
    const fact = READERS[name](fields[name]);
    if (fact === undefined) return undefined;
    out[name] = fact;
  }
  return JSON.stringify(out).length > MAX_FACTS_JSON ? undefined : (out as unknown as EditionFacts);
}

/** Schemes in the order a claim's subject is chosen; every other comes after. */
const SUBJECT_ORDER = ["asin", "isbn"];

/**
 * An identifier's place in the order a claim's subject is chosen.
 *
 * @param id - The identifier.
 * @returns A sort key.
 */
function subjectRank(id: Identifier): string {
  const at = SUBJECT_ORDER.indexOf(id.scheme);
  return `${at < 0 ? SUBJECT_ORDER.length : at}:${id.scheme}:${id.value}`;
}

/**
 * Reads a claim's identifiers.
 *
 * @param value - Untrusted JSON value: a list of [scheme, value] pairs.
 * @returns The identifiers, normalized and deduplicated, the one the claim
 *   is filed under first; or undefined when the list is empty, too long, or
 *   holds a pair that is not an ASIN, an ISBN or an edition's id at a
 *   source. Library catalogs' numbers and Open Library's ids are refused:
 *   no store gives them, so a library can only have looked them up.
 */
function readIds(value: unknown): Identifier[] | undefined {
  const ids = readList(value, MAX_CLAIM_IDS, (pair) => {
    if (!Array.isArray(pair) || pair.length !== 2) return undefined;
    const [scheme, raw] = pair as unknown[];
    if (typeof scheme !== "string" || typeof raw !== "string" || raw.length > MAX_ID_TEXT)
      return undefined;
    if (isSharedScheme(scheme) && !SUBJECT_ORDER.includes(scheme)) return undefined;
    // LibraryThing numbers works, and a claim is about an edition.
    return scheme === "librarything" ? undefined : normalize(scheme, raw);
  });
  if (ids === undefined) return undefined;
  const distinct = new Map(ids.map((id) => [subjectRank(id), id]));
  return [...distinct.entries()].sort(([a], [b]) => (a < b ? -1 : 1)).map(([, id]) => id);
}

/**
 * Reads one claim.
 *
 * @param value - Untrusted JSON value.
 * @returns The claim, or why it was refused.
 */
function readClaim(value: unknown): EditionClaim | ClaimFault {
  const fields = fieldsOf(value, ["kind", "source", "ids", "data"]);
  if (fields === undefined) return "shape";
  if (fields["kind"] !== "edition") return "kind";
  const { source } = fields;
  if (typeof source !== "string" || !SOURCE_PATTERN.test(source)) return "source";
  const ids = readIds(fields["ids"]);
  if (ids?.every(({ scheme }) => LABEL_SOURCES.get(scheme)?.includes(source) ?? true) !== true)
    return "ids";
  const facts = readFacts(fields["data"]);
  return facts === undefined ? "data" : { source, ids, facts };
}

/**
 * Parses a claims body.
 *
 * @param body - The request body as text.
 * @returns One entry per claim in the body's order, each the claim or why
 *   it alone was refused, so one odd title does not cost a plugin the rest
 *   of its batch; or why the body was refused as a whole.
 */
export function parseClaimRequest(body: string): ClaimParse {
  if (body.length > MAX_CLAIM_BODY) return { ok: false, reason: "too_long" };
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  const fields = fieldsOf(value, ["v", "claims"]);
  if (fields === undefined) return { ok: false, reason: "shape" };
  if (fields["v"] !== 1) return { ok: false, reason: "version" };
  const list = fields["claims"];
  if (!Array.isArray(list)) return { ok: false, reason: "shape" };
  if (list.length === 0 || list.length > MAX_CLAIMS) return { ok: false, reason: "count" };
  const claims = (list as unknown[]).map((item): EditionClaim | RefusedClaim => {
    const claim = readClaim(item);
    return typeof claim === "string" ? { fault: claim } : claim;
  });
  return { ok: true, claims };
}

/**
 * What a claim is filed under: its one leading identifier, never several,
 * because an abridged and an unabridged edition can share an ISBN and their
 * facts must not mix.
 *
 * @param claim - The claim.
 * @returns Such as `asin:B0036I54I6`.
 */
export function claimSubject(claim: Pick<EditionClaim, "ids">): string {
  const [id] = claim.ids;
  return id === undefined ? "" : `${id.scheme}:${id.value}`;
}

/** A claim as its row keeps it. */
export interface Statement {
  /** The edition's identifiers as [scheme, value], the subject's first. */
  readonly ids: readonly (readonly [string, string])[];
  /** What the store says. */
  readonly facts: EditionFacts;
}

/**
 * A claim as one text: the same claim always gives the same one.
 *
 * @param claim - The claim.
 * @returns A Statement's JSON.
 */
export function statementJson(claim: Pick<EditionClaim, "ids" | "facts">): string {
  return JSON.stringify({
    ids: claim.ids.map((id) => [id.scheme, id.value] as const),
    facts: claim.facts,
  } satisfies Statement);
}
