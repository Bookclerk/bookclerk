/** The library search grammar for explicit public book queries. Never used for private lookups. */
import { stemmer } from "stemmer";
import { PUBLIC_FIELDS, filterTerms, parseFields, type PublicField } from "./field-search.ts";
import { normalizeIsbn } from "./identifiers.ts";
import { foldedWords, omittedWord } from "./search-terms.ts";
import { checkSearch } from "./search-request.ts";

/** One word with spellings indexed at its position, as in bookclerk-search's Folder. */
export interface Piece {
  /** Word the reader sees. */
  word: string;
  /** Elisions and closed compounds. */
  also: string[];
}

/** Scripts for which spaces are not reliable word breaks. */
const RUN =
  /((?:[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Thai}\p{Script=Lao}\p{Script=Khmer}\p{Script=Myanmar}ー々]\p{M}*)+)/gu;

/** Separate values stay separate, so a phrase never spans two names. */
export function pieces(text: string): Piece[] {
  const words: Piece[] = [];
  let initials = false;
  for (const [i, section] of text.normalize("NFKC").split(RUN).entries()) {
    if (i % 2) {
      const letters = Array.from(section);
      for (let j = 0; j < Math.max(1, letters.length - 1); j++) {
        words.push({ word: letters.slice(j, j + 2).join(""), also: [] });
      }
      initials = false;
      continue;
    }
    for (const chunk of section.split(/\s+/u)) {
      const start = words.length;
      const parts = chunk.replace(/[‘’ʼ`]/gu, "'").match(/[\p{M}\p{L}\p{N}']+/gu) ?? [];
      if (!parts.length && chunk) initials = false;
      let joined = "";
      for (const part of parts) {
        const word = foldedWords(part)[0];
        if (!word) {
          initials = false;
          continue;
        }
        joined += word;
        const single = /^\p{L}$/u.test(word);
        const last = words.at(-1);
        if (initials && single && last && last.word.length < 40) {
          last.word += word;
          continue;
        }
        initials = single;
        const extra = /^[\p{L}\p{N}]{1,2}'(.+)$/u.exec(part)?.[1];
        words.push({ word, also: extra ? foldedWords(extra).filter((w) => w.length >= 3) : [] });
      }
      if (words.length > start + 1 && joined.length <= 40) words[start]!.also.push(joined);
    }
  }
  return words;
}

/** Only these public names can satisfy unqualified phrases and exclusions. */
export const NAME_WEIGHTS = {
  title: 1,
  author: 1,
  series: 0.95,
  narrator: 0.85,
  subtitle: 0.8,
  editionTitle: 0.8,
  publisher: 0.75,
  translator: 0.75,
  genre: 0.7,
  subject: 0.7,
  award: 0.7,
  position: 0.7,
  language: 0.7,
  media: 0.7,
} as const;

/** Whether a field participates in the name matcher. */
export function nameField(field: PublicField): field is keyof typeof NAME_WEIGHTS {
  return Object.hasOwn(NAME_WEIGHTS, field);
}

/** Shared candidate keys for exact words, English stems and approximate name lookup. */
export function nameKeys(word: string) {
  const keys = ["~" + stemmer(word)];
  const chars = Array.from(word);
  if (chars.length >= 4)
    keys.push("^" + chars.slice(0, 4).join(""), "$" + chars.slice(-4).join(""));
  if (chars.length >= 2) keys.push("^" + chars.slice(0, 2).join(""));
  if (chars.length >= 4) keys.push("$" + chars.slice(-2).join(""));
  return keys;
}

/** A condition in a particular field, or a phrase anywhere in the names. */
export interface Condition {
  /** Undefined for a name phrase or unqualified exclusion. */
  field: PublicField | undefined;
  /** Folded, or an exact value for metadata and identifier fields. */
  words: string[];
  /** Require adjacent words in one value. */
  together: boolean;
}

/** One OR arm. Positive free text is soft but conditions are mandatory. */
export interface Arm {
  /** Unqualified words the names may hold. */
  words: string[];
  /** Words and phrases that every hit must satisfy. */
  required: Condition[];
  /** Words and phrases which disqualify a hit. */
  excluded: Condition[];
}

/** Keep colon-bearing titles literal unless a supported field immediately precedes a value. */
function named(name: string) {
  const lower = name.toLowerCase();
  switch (lower) {
    case "titles":
    case "other_titles":
      return "title";
    case "narrators":
      return "narrator";
    case "authors":
      return "author";
    case "productid":
    case "product_id":
    case "identifiers":
      return "identifier";
    default:
      return PUBLIC_FIELDS.find((f) => f.toLowerCase() === lower);
  }
}

/** Public text fields with word positions. Other fields use the existing filter normalization. */
export function positional(field: PublicField | undefined) {
  return (
    field === undefined ||
    (nameField(field) && field !== "position" && field !== "language" && field !== "media") ||
    field === "description" ||
    field === "plot" ||
    field === "chapter"
  );
}

/** Conditions use the same units on the query side as on the indexing side. */
export function conditionWords(field: PublicField | undefined, value: string) {
  if (field === undefined || positional(field))
    return omittedWord(value.replace(/[‘’ʼ`]/gu, "'")) ? [] : pieces(value).map((p) => p.word);
  return filterTerms(field, value).map((k) => k.slice(field.length + 1));
}

/** A stand-alone ISBN, product code or catalog id should not go to the embedding model. */
export function identifierOf(text: string) {
  const value = text.trim();
  if (normalizeIsbn(value)) return { field: "isbn" as const, value };
  if (/^(?:[we][0-7][0-9a-hjkmnp-tv-z]{25}|(?=[a-z0-9]*\d)[a-z0-9]{10}|ol\d+[wm])$/i.test(value))
    return { field: "identifier" as const, value };
  return undefined;
}

/** Cap words and alternatives exactly as in crates/bookclerk-search/src/query.rs. */
export function bookQuery(text: string) {
  const arms: Arm[] = [];
  let arm: Arm = { words: [], required: [], excluded: [] };
  let remaining = 32;
  let incomplete = false,
    rejected = false;
  let free: string[] = [];
  const end = () => {
    // Preserve a code within either side of an OR as one scheme-specific condition.
    const code = identifierOf(free.join(" "));
    if (code && !remaining) incomplete = true;
    if (code && remaining) {
      arm.required.push({
        field: code.field,
        words: conditionWords(code.field, code.value),
        together: false,
      });
      remaining--;
      free = [];
    }
    const words = pieces(free.join(" "))
      .slice(0, remaining)
      .map((p) => p.word);
    remaining -= words.length;
    arm.words = words;
    if (!incomplete && arms.length < 8 && (arm.words.length || arm.required.length)) arms.push(arm);
    rejected ||= incomplete || (!arm.words.length && !arm.required.length && !!arm.excluded.length);
    incomplete = false;
    free = [];
    arm = { words: [], required: [], excluded: [] };
  };
  const says: string[] = [];
  let or = false,
    not = false;
  const trim = text.trim();
  const pasted = trim.split(/\s+/u).length > 32;
  // Keep the original prose around explicit clauses, including review
  // quotes, punctuation and capitals such as OR.
  const prose: string[] = [];
  let start = 0;
  let pendingNot: number | undefined;
  let rest = trim;
  while (rest.length) {
    const before = trim.length - rest.length;
    rest = rest.replace(/^[\s(]+/u, "");
    if (!rest) break;
    const minus = /^-[\p{L}\p{N}"]/u.test(rest);
    if (minus) rest = rest.slice(1);
    const prefix = /^([a-z_]+):(?=[\p{L}\p{N}"])/iu.exec(rest);
    const field = prefix ? named(prefix[1]!) : undefined;
    if (field && prefix) rest = rest.slice(prefix[0].length);
    const quoted = rest.startsWith('"');
    if (quoted) rest = rest.slice(1);
    const at = quoted ? rest.indexOf('"') : rest.search(/\s/u);
    const value = at === -1 ? rest : rest.slice(0, at);
    rest = at === -1 ? "" : rest.slice(at + Number(quoted));
    if (pasted) {
      const marker = pendingNot;
      pendingNot = undefined;
      if (!field && !minus && !quoted) {
        if (value === "NOT" && marker === undefined) {
          pendingNot = before;
          continue;
        }
        if (["AND", "OR", "NOT", "&&", "||"].includes(value)) continue;
      }
      not = marker !== undefined;
      // A dash by itself or a word surrounded by dashes is punctuation.
      if (
        !field &&
        ((!minus && !not) ||
          (minus && !quoted && value.endsWith("-")) ||
          !/[\p{L}\p{N}]/u.test(value))
      )
        continue;
      const part = trim.slice(start, marker ?? before).trim();
      if (part) prose.push(part);
      start = trim.length - rest.length;
    } else if (!quoted && !field && !minus) {
      if (value === "OR" || value === "||") {
        or = true;
        not = false;
        end();
        continue;
      }
      if (value === "AND" || value === "&&") continue;
      if (value === "NOT") {
        not = true;
        continue;
      }
    }
    const excluded = minus || not;
    not = false;
    if (excluded && !field && remaining) {
      const code = identifierOf(value);
      if (code) {
        arm.excluded.push({
          field: code.field,
          words: conditionWords(code.field, code.value),
          together: false,
        });
        remaining--;
        continue;
      }
    }
    if (!excluded && !field) says.push(value);
    if (!excluded && !field && !quoted) {
      free.push(
        /^[0-9x-]+$/i.test(value) && value.replace(/\D/g, "").length >= 7
          ? value.replaceAll("-", "")
          : value,
      );
      continue;
    }
    const words = conditionWords(field, value);
    // An overlong or truncated predicate must never disappear while the free text survives.
    if (words.length > remaining || (!words.length && (pasted || /[\p{L}\p{N}]/u.test(value)))) {
      incomplete = true;
      continue;
    }
    remaining -= words.length;
    if (words.length)
      (excluded ? arm.excluded : arm.required).push({
        field,
        words,
        together: quoted && words.length > 1,
      });
  }
  if (pasted) {
    prose.push(trim.slice(start).trim());
    const description = prose.join(" ").trim();
    free.push(description);
    says.push(description);
  }
  end();
  // A field-only OR branch has no free words. Include its positive names
  // in the single lexical pass, then check every branch independently.
  const lexical = or
    ? arms
        .flatMap((a) => [
          ...a.words,
          ...a.required.flatMap((t) => (positional(t.field) ? t.words : [])),
        ])
        .join(" ")
    : says.join(" ");
  const code = identifierOf(trim);
  const namesOnly =
    arms.length > 0 &&
    arms.every((arm) => !arm.words.length && arm.required.every((term) => term.field));
  const meaning =
    !rejected && !namesOnly && !or && !code && /\p{L}/u.test(lexical) ? lexical : undefined;
  return { arms, lexical, meaning, code, or };
}

/** Checked REST extensions for books only. No podcast route accepts filters it would ignore. */
export function parseBookRequest(body: string) {
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" } as const;
  }
  if (!value || typeof value !== "object" || Array.isArray(value))
    return { ok: false, reason: "shape" } as const;
  const { text, limit, fields, ...other } = value as Record<string, unknown>;
  if (Object.keys(other).length) return { ok: false, reason: "shape" } as const;
  const checked = checkSearch(text, limit);
  if (!checked.ok) return checked;
  const filters =
    fields === undefined ? [] : parseFields(JSON.stringify({ collection: "work", fields }))?.terms;
  if (!filters) return { ok: false, reason: "invalid_filters" } as const;
  return { ok: true, request: checked.request, filters } as const;
}
