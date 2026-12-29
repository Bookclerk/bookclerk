// Name keys of the catalog index (docs/adr/global-catalog.md#name-index).
//
// A title, a person's name or a series name is normalized to one spelling
// (case, accents, punctuation and a leading article folded away), then
// hashed into the same index as the identifiers. A second, phonetic key
// catches common misspellings. Nodes look names up exactly as they look up
// identifiers: they hash the name themselves and send only a 20-bit key
// prefix, so the Worker never sees the name.
//
// Dump text and node input are untrusted, so this module is sans-IO:
// strings in, strings or keys out, every input capped.

import { KEY_BYTES } from "./identifiers.ts";

/** Longest normalized name, in UTF-16 code units; longer names are cut at a word. */
export const MAX_NAME = 500;

/** Longest text read before normalizing; the rest is ignored. */
const MAX_INPUT = 4 * MAX_NAME;

/** What a name names. The number is the exact key's stored scheme code. */
export const NAME_KINDS = {
  title: 16,
  person: 18,
  series: 20,
  /** A podcast's title, in the podcast files alone (podcast-files.ts). */
  podcast: 44,
} as const;

/** One kind of name. */
export type NameKind = keyof typeof NAME_KINDS;

/** A kind's exact scheme code, as name entries store it. */
export type KindCode = (typeof NAME_KINDS)[NameKind];

/** The kinds' exact scheme codes. */
const KIND_CODES: ReadonlySet<number> = new Set(Object.values(NAME_KINDS));

/**
 * Whether a code is a name kind's exact scheme code.
 *
 * @param code - The code.
 * @returns True for a NAME_KINDS code.
 */
export function isKindCode(code: number): code is KindCode {
  return KIND_CODES.has(code);
}

/** Which key of a name a row holds. */
export type NameMatch = "exact" | "phonetic";

/** One index key of a name. */
export interface NameKey {
  /** 16-byte index key. */
  readonly key: Uint8Array;
  /** Scheme code: the kind's code for exact keys, one more for phonetic keys. */
  readonly scheme: number;
  /** Which key it is. */
  readonly match: NameMatch;
}

/** Letters that NFKD leaves whole, spelled out. */
const FOLDS: Readonly<Record<string, string>> = {
  ß: "ss",
  æ: "ae",
  œ: "oe",
  ø: "o",
  đ: "d",
  ð: "d",
  ł: "l",
  þ: "th",
  ı: "i",
  ς: "σ",
};

/**
 * Leading articles dropped while more words follow. Dropping one by mistake
 * only adds candidates, which the caller checks against the full record.
 */
const ARTICLES: ReadonlySet<string> = new Set([
  "the",
  "a",
  "an",
  "le",
  "la",
  "les",
  "l",
  "el",
  "los",
  "las",
  "der",
  "die",
  "das",
]);

/**
 * Cuts text to at most `max` code units without splitting a surrogate pair.
 *
 * @param text - Any string.
 * @param max - Most code units.
 * @returns The cut string.
 */
function cap(text: string, max: number): string {
  if (text.length <= max) return text;
  const code = text.charCodeAt(max - 1);
  return text.slice(0, code >= 0xd800 && code <= 0xdbff ? max - 1 : max);
}

/**
 * Normalizes a name to the one spelling the index hashes.
 *
 * Decomposes and drops accents, lowercases, spells out letters such as ß,
 * reads `&` as "and", turns every run of other characters into one space
 * and drops leading articles. Letters of every script are kept. A normalized
 * name normalizes to itself.
 *
 * @param text - Untrusted text.
 * @param articles - Whether leading articles are dropped; "drop" unless
 *   the name is a person's.
 * @returns Lowercase words separated by single spaces, or undefined when
 *   nothing is left.
 */
export function normalizeName(text: string, articles: Articles = "drop"): string | undefined {
  let s = cap(text, MAX_INPUT)
    .normalize("NFKD")
    .replace(/\p{M}+/gu, "")
    .toLowerCase();
  s = s.replace(/[ßæœøđðłþıς]/g, (c) => FOLDS[c] ?? c);
  // Folding can leave combining marks or new decompositions behind.
  s = s
    .normalize("NFKD")
    .replace(/\p{M}+/gu, "")
    .replace(/&/g, " and ")
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .trim();
  if (s.length > MAX_NAME) {
    s = cap(s, MAX_NAME);
    const space = s.lastIndexOf(" ");
    if (space > 0) s = s.slice(0, space);
  }
  if (s === "") return undefined;
  const words = s.split(" ");
  if (articles === "drop") while (words.length > 1 && ARTICLES.has(words[0] ?? "")) words.shift();
  return words.join(" ");
}

/**
 * Whether normalizeName drops leading articles: titles and series drop
 * them; people keep them, since a person's leading "A" or "L" is usually an
 * initial ("A. A. Milne", "L. M. Montgomery").
 */
export type Articles = "drop" | "keep";

/** Letters treated as vowels by the phonetic key. */
const VOWELS = new Set(["a", "e", "i", "o", "u", "y"]);

/**
 * Phonetic code of one lowercase ASCII word.
 *
 * Common spellings of one sound are merged (ph and f, c and k or s, z and
 * s, silent initial letters), then vowels after the first letter are
 * dropped and doubled letters collapsed, so "Sorceror" and "Sorcerer", or
 * "Tolkein" and "Tolkien", share a code.
 *
 * @param word - Letters a to z only.
 * @returns Its code; never empty for a non-empty word.
 */
function wordCode(word: string): string {
  let w = word;
  w = w.replace(/^(kn|gn|pn|wr|ps)/, (m) => m.slice(1));
  w = w.replace(/^x/, "s");
  w = w
    .replace(/ph/g, "f")
    .replace(/ck/g, "k")
    .replace(/sch/g, "sk")
    .replace(/(sh|ch)/g, "X")
    .replace(/th/g, "0")
    .replace(/dg/g, "j")
    .replace(/gh(?![aeiouy])/g, "")
    .replace(/q/g, "k")
    .replace(/c(?=[eiy])/g, "s")
    .replace(/c/g, "k")
    .replace(/z/g, "s")
    .replace(/x/g, "ks")
    .replace(/v/g, "f");
  if (w === "") return word.charAt(0);
  const first = w.charAt(0);
  let out = VOWELS.has(first) ? "a" : first;
  for (const c of w.slice(1)) {
    if (VOWELS.has(c) || c === "h" || c === "w") continue;
    if (out.charAt(out.length - 1) !== c) out += c;
  }
  return out;
}

/**
 * Phonetic form of a normalized name: each ASCII word replaced by its
 * phonetic code. Words with digits or other scripts are kept as they are,
 * so for them the phonetic key matches only the exact spelling.
 *
 * @param normalized - A name from normalizeName.
 * @returns The phonetic form.
 */
export function phoneticName(normalized: string): string {
  return normalized
    .split(" ")
    .map((word) => (/^[a-z]+$/.test(word) ? wordCode(word) : word))
    .join(" ");
}

/** A person's life dates after the name, such as `, 1892-1973`. */
const LIFE_DATES = /,\s*(?:b\.\s*|d\.\s*|ca\.\s*)?\d{3,4}\??\s*-?\s*(?:\d{3,4}\??)?\.?\s*$/i;

/** Numbers written as words that a series statement may give as a place. */
const NUMBER_WORDS = [
  "one",
  "two",
  "three",
  "four",
  "five",
  "six",
  "seven",
  "eight",
  "nine",
  "ten",
  "eleven",
  "twelve",
  "thirteen",
  "fourteen",
  "fifteen",
  "sixteen",
  "seventeen",
  "eighteen",
  "nineteen",
  "twenty",
] as const;

/** Words that mark the number after a series name. */
const SERIES_MARKER = "(?:v|vol|volume|no|nr|number|bk|book|bd|band|t|tome|pt|part)\\.?\\s*";

/**
 * What comes before a series' numbering: the start, punctuation or
 * spaces, or a dash with a space before it (` -- `), so a hyphen inside a
 * name ("Catch-22") is not a separator.
 */
const SERIES_SEPARATOR = "(?:^|[\\s;,:.#(]*\\s-+\\s*|[\\s;,:.#(]+)";

/**
 * Numbering after a series name, such as ` ; v. 3`, ` #12`, `, no. 468`,
 * ` -- Book one` or `, book 2.5`, or a list item that is only numbering,
 * such as `v. 3` or `1981`. It starts the text or follows a separator, so
 * a marker letter is never taken from the end of the name ("Fear Street
 * 3"). A number written as a word needs a marker ("Book one"), so a name
 * ending in a number word ("Catch Twenty") keeps it. The place is group 1
 * (digits) or group 2 (a word).
 */
const SERIES_NUMBER = new RegExp(
  `${SERIES_SEPARATOR}(?:${SERIES_MARKER})?(\\d{1,6}(?:\\.\\d{1,3})?[a-z]?)\\)?\\.?\\s*$` +
    `|${SERIES_SEPARATOR}${SERIES_MARKER}(${NUMBER_WORDS.join("|")})\\)?\\.?\\s*$`,
  "i",
);

/** A series statement split into the series' name and the book's place in it. */
export interface SeriesPart {
  /** The series' name as written, numbering and enclosing brackets dropped. */
  readonly name: string;
  /** The place as digits (`3`, `2.5`, `12a`), when the statement gives one. */
  readonly position?: string;
}

/**
 * Splits a series statement as library records write it, such as
 * `Discworld ; 12`, `(Sun eater -- Book one)` or `The Sun Eater #2`.
 *
 * @param text - Untrusted statement.
 * @returns The name and place, or undefined when no name is left (the
 *   statement was only numbering).
 */
export function seriesPart(text: string): SeriesPart | undefined {
  let raw = cap(text, MAX_INPUT).trim();
  if (raw.startsWith("(") && raw.endsWith(")")) raw = raw.slice(1, -1).trim();
  const m = SERIES_NUMBER.exec(raw);
  let position: string | undefined;
  if (m !== null) {
    raw = raw.slice(0, m.index);
    const word = m[2]?.toLowerCase();
    position =
      m[1] !== undefined
        ? m[1].toLowerCase()
        : String(NUMBER_WORDS.indexOf(word as (typeof NUMBER_WORDS)[number]) + 1);
  }
  const name = raw.replace(/[\s;,:.#(-]+$/, "");
  if (normalizeName(name) === undefined) return undefined;
  return position === undefined ? { name } : { name, position };
}

/**
 * A name in the one spelling its kind is keyed under: normalizeName, plus
 * folds that only make sense for that kind.
 *
 * - People: life dates are dropped, `Last, First` becomes `First Last`, and
 *   runs of single-letter words join, so `Tolkien, J. R. R., 1892-1973`,
 *   `J.R.R. Tolkien` and `JRR Tolkien` share one key.
 * - Series: numbering after the name is dropped, and so is a last word
 *   `series`, so `Discworld ; 12` and `Discworld series` key as `discworld`;
 *   an item that is only numbering keys as nothing.
 *
 * @param kind - What the name names.
 * @param text - Untrusted text.
 * @returns The keyed spelling, or undefined when nothing is left.
 */
export function kindName(kind: NameKind, text: string): string | undefined {
  switch (kind) {
    case "title":
    case "podcast":
      return normalizeName(text);
    case "person": {
      let raw = cap(text, MAX_INPUT).replace(LIFE_DATES, "");
      const parts = raw.split(",");
      if (parts.length === 2) raw = `${parts[1] ?? ""} ${parts[0] ?? ""}`;
      const normalized = normalizeName(raw, "keep");
      return normalized === undefined ? undefined : joinInitials(normalized);
    }
    case "series": {
      const part = seriesPart(text);
      const normalized = part === undefined ? undefined : normalizeName(part.name);
      if (normalized === undefined) return undefined;
      return normalized.endsWith(" series") ? normalized.slice(0, -" series".length) : normalized;
    }
  }
}

/**
 * Joins runs of single-letter ASCII words into one word, as people's
 * initials are keyed: "j r r tolkien" becomes "jrr tolkien".
 *
 * @param normalized - A normalized name.
 * @returns The name with its initials joined.
 */
export function joinInitials(normalized: string): string {
  return normalized.replace(/(?<=^| )([a-z]) (?=[a-z](?: |$))/g, "$1");
}

/**
 * The phonetic key prefix of a partly typed name: every name whose
 * phonetic form starts with it may be what is being typed.
 *
 * The phonetic code of a word depends on letters after it (c before e,
 * th, sch, dg, a silent initial k before n), so the last word, which may be
 * unfinished, is coded without the letters at its end that a later letter
 * could change (c, s, t, p, d, g, h), and dropped when fewer than two letters
 * would be left; the words before it are complete and coded whole. A last word in another script or with digits is kept as typed,
 * as phoneticName keeps such words.
 *
 * A last ASCII word may also grow into a word with digits or another
 * script ("apol" into "apollo13"), which phoneticName keeps as written, so
 * the prefix with the last word as typed is a key prefix too.
 *
 * @param normalized - The normalized prefix.
 * @returns The key prefixes, phonetic first; empty when nothing settled is
 *   left (one short word typed so far).
 */
export function soundPrefixes(normalized: string): string[] {
  const words = normalized.split(" ");
  const last = words.pop() ?? "";
  const done = words.map((word) => (/^[a-z]+$/.test(word) ? wordCode(word) : word));
  const literal = [...done, last].join(" ");
  if (!/^[a-z]+$/.test(last)) return [literal];
  const stem = last.replace(/[cstpdgh]+$/, "");
  if (stem.length >= 2) {
    const coded = [...done, wordCode(stem)].join(" ");
    return coded === literal ? [coded] : [coded, literal];
  }
  // The unfinished word is too short to code; any word may follow.
  return done.length === 0 ? [] : [`${done.join(" ")} `];
}

/**
 * 16-byte SHA-256 prefix of a label, as identifiers.ts indexKey makes.
 *
 * @param label - The text hashed.
 * @returns The key.
 */
async function hashKey(label: string): Promise<Uint8Array> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(label));
  return new Uint8Array(digest, 0, KEY_BYTES);
}

/**
 * Index keys of a name: its exact key and its phonetic key.
 *
 * Exact keys hash `name:<kind>:<normalized>` and phonetic keys
 * `name:<kind>~:<phonetic>`; identifier keys hash `<scheme>:<value>`, so
 * no name key can equal an identifier's.
 *
 * @param kind - What the name names.
 * @param text - Untrusted text.
 * @returns The keys, exact first; empty when the name normalizes to nothing.
 */
export async function nameKeys(kind: NameKind, text: string): Promise<NameKey[]> {
  const forms = nameForms(kind, text);
  if (forms === undefined) return [];
  const code = NAME_KINDS[kind];
  return [
    { key: await hashKey(`name:${kind}:${forms.normalized}`), scheme: code, match: "exact" },
    {
      key: await hashKey(`name:${kind}~:${forms.phonetic}`),
      scheme: code + 1,
      match: "phonetic",
    },
  ];
}

/** The two spellings a name is keyed and sorted under. */
export interface NameForms {
  /** The kind's spelling (kindName). */
  readonly normalized: string;
  /** Its phonetic form (phoneticName). */
  readonly phonetic: string;
}

/**
 * A name's keyed spelling and its phonetic form, as nameKeys hashes them
 * and the autocomplete files sort them.
 *
 * @param kind - What the name names.
 * @param text - Untrusted text.
 * @returns The forms, or undefined when the name normalizes to nothing.
 */
export function nameForms(kind: NameKind, text: string): NameForms | undefined {
  const normalized = kindName(kind, text);
  if (normalized === undefined) return undefined;
  return { normalized, phonetic: phoneticName(normalized) };
}
