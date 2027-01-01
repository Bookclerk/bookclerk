/** Rank bounded candidates with the library's name weights, whole-title bonus and hard predicates. */
import { stemmer } from "stemmer";
import { parseId } from "./ids.ts";
import { fieldTerms, type PublicField } from "./field-search.ts";
import { type Evidence, type Values } from "./book-evidence.ts";
import {
  type Arm,
  type Condition,
  NAME_WEIGHTS,
  nameField,
  positional,
  pieces,
} from "./book-query.ts";
import type { FoundBook } from "./search.ts";

/** Common words may be absent, except when the query consists entirely of them. */
export const COMMON = new Set("a an and at by for from in is of on or the to with".split(" "));

/** One edit for words of four letters, two for eight. Count adjacent transpositions as one. */
export function misspelt(asked: string, word: string) {
  const a = Array.from(asked),
    b = Array.from(word);
  const max = a.length >= 8 ? 2 : a.length >= 4 ? 1 : 0;
  if (!max || Math.abs(a.length - b.length) > max) return false;
  let before: number[] = [],
    last = Array.from({ length: b.length + 1 }, (_, i) => i);
  for (let i = 1; i <= a.length; i++) {
    const row = [i];
    let least = i;
    for (let j = 1; j <= b.length; j++) {
      let cost = Math.min(
        row[j - 1]! + 1,
        last[j]! + 1,
        last[j - 1]! + Number(a[i - 1] !== b[j - 1]),
      );
      if (i > 1 && j > 1 && a[i - 1] === b[j - 2] && a[i - 2] === b[j - 1])
        cost = Math.min(cost, before[j - 2]! + 1);
      row.push(cost);
      least = Math.min(least, cost);
    }
    if (least > max) return false;
    before = last;
    last = row;
  }
  return last[b.length]! <= max;
}

/** One field value split into positions. Positions may have multiple spellings. */
interface Place {
  /** The public field name. */
  field: PublicField;
  /** Consecutive positions within a single value. */
  forms: string[][];
}

/** Avoid repeated folding during comparisons against different query arms. */
function places(part: Values, requested: Set<PublicField>) {
  const names: Place[] = [];
  for (const field of Object.keys(part) as PublicField[]) {
    if (!nameField(field) && !requested.has(field)) continue;
    for (const value of part[field]!) {
      if (nameField(field) && parseId(value) && !requested.has(field)) continue;
      if (!positional(field)) {
        names.push({
          field,
          forms: fieldTerms(field, value).map((t) => [t.slice(field.length + 1)]),
        });
      } else {
        names.push({ field, forms: pieces(value).map((p) => [p.word, ...p.also]) });
      }
    }
  }
  return names;
}

/** Compare consecutive words, never crossing an author or a title boundary. */
function phrase(forms: string[][], words: string[]) {
  return forms.some((_, at) => words.every((word, i) => forms[at + i]?.includes(word)));
}

/** The title as one key, ignoring an English article only when another word follows. */
function titleKey(words: string[]) {
  return words.slice(words.length > 1 && ["a", "an", "the"].includes(words[0]!) ? 1 : 0).join(" ");
}

/** Exclusions are exact or stemmed, never prefixes or guessed spellings. */
function strength(word: string, place: Place, exclude: boolean, typos: boolean) {
  const exact = !positional(place.field);
  if (place.field === "language") {
    const code = fieldTerms("language", word)[0]?.slice("language\0".length);
    return place.forms.some(([value]) => value === code) ? 1 : 0;
  }
  const stem = stemmer(word);
  let best = 0;
  for (const forms of place.forms)
    for (const form of forms) {
      if (form === word) return 1;
      if (exact) continue;
      if (stemmer(form) === stem) best = 0.95;
      else if (
        !exclude &&
        best < 0.8 &&
        (word.length > 1 || /[^a-z0-9]/u.test(word)) &&
        form.startsWith(word)
      )
        best = 0.8;
      else if (typos && !exclude && best < 0.6 && misspelt(word, form)) best = 0.6;
    }
  return best;
}

/** Fielded title queries also read subtitles and the other titles of the work. */
function applies(asked: PublicField | undefined, field: PublicField) {
  if (!asked) return nameField(field) || field === "identifier";
  return (
    asked === field || (asked === "title" && (field === "editionTitle" || field === "subtitle"))
  );
}

/** A complete condition is mandatory. A phrase needs one matching value. */
function holds(term: Condition, all: Place[], exclude: boolean) {
  const where = all.filter((p) => applies(term.field, p.field));
  if (term.together) return where.some((p) => phrase(p.forms, term.words));
  return term.words.every((word) => where.some((p) => strength(word, p, exclude, false) > 0));
}

/** Structured fields have the same normalization and intersection semantics as /fields. */
function filterKeys(part: Values, needed: Set<PublicField>) {
  const keys = new Set<string>();
  for (const field of needed)
    for (const value of part[field] ?? [])
      for (const term of fieldTerms(field, value)) keys.add(term);
  return keys;
}

/** Bind a conjunction to published work facts plus at most one confirmed edition. */
export function editionCheck(base: Values, filters: readonly string[]) {
  const needed = new Set(filters.map((key) => key.split("\0")[0] as PublicField));
  const common = filterKeys(base, needed);
  const rest = filters.filter((key) => !common.has(key));
  return (edition?: Values) => {
    if (!rest.length) return true;
    if (!edition) return false;
    const keys = filterKeys(edition, needed);
    return rest.every((key) => keys.has(key));
  };
}

/** Conditions apply to meaning-only candidates too. Edition facts cannot mix across editions. */
export function qualify(evidence: Evidence, arm: Arm, filters: readonly string[]) {
  if (
    arm.excluded.some(
      (term) => !term.field && term.words.length === 1 && term.words[0] === "abridged",
    ) &&
    evidence.parts.some((part) => part.abridged?.includes("true"))
  )
    return undefined;
  const required = new Set<PublicField>();
  for (const term of [...arm.required, ...arm.excluded]) if (term.field) required.add(term.field);
  const base = evidence.parts[0]!;
  const names = places(base, required);
  const editions = evidence.parts.slice(1).map((part) => ({ names: places(part, required), part }));
  const all = names.concat(editions.flatMap((p) => p.names));
  if (
    (arm.excluded.length && evidence.truncated) ||
    arm.excluded.some((term) => holds(term, all, true))
  )
    return undefined;
  if (filters.length || arm.required.length) {
    const fits = editionCheck(base, filters);
    const match = editions.some(
      (edition) =>
        fits(edition.part) &&
        arm.required.every((term) => holds(term, names.concat(edition.names), false)),
    );
    if (!match && !(fits() && arm.required.every((term) => holds(term, names, false))))
      return undefined;
  }
  return all.filter((p) => nameField(p.field));
}

/** The display form is intentionally smaller than the private evidence used for verification. */
export function visible(id: string, evidence: Evidence) {
  const display = evidence.parts[0]!;
  const names = (part: Values) => {
    const seen = new Set<string>();
    const authors = [];
    for (const value of part.author ?? []) {
      if (!value || parseId(value) || /^Q\d+$/.test(value)) continue;
      // Keep the first published spelling of initials shared by several editions.
      const key =
        pieces(value)
          .map(({ word }) => word)
          .join(" ") || value;
      if (seen.has(key)) continue;
      seen.add(key);
      authors.push(value);
      if (authors.length === 6) break;
    }
    return authors;
  };
  let authors = names(display);
  let title = display.title?.find((name) => !parseId(name));
  // Records known only from their editions may lack a work title or resolved author.
  for (const part of evidence.parts) {
    title ??= part.editionTitle?.find((name) => !parseId(name));
    if (!authors.length) authors = names(part);
    if (authors.length && title) break;
  }
  return {
    id,
    title: title?.slice(0, 512) ?? "",
    authors: authors.map((value) => value.slice(0, 128)),
  };
}

/** Keep numeric word scores, never all tokenized editions across all candidates and OR arms. */
export function strengths(places: Place[], arm: Arm, known: Set<string>) {
  const only = !arm.words.length && arm.required.length === 1 ? arm.required[0] : undefined;
  // qualify already proved this alternative, including its edition constraints.
  // Additional words and conditions must preserve an exact identifier's priority.
  const identifier = arm.required.some(
    ({ field }) =>
      field !== undefined &&
      ["asin", "isbn", "identifier", "olid", "oclc", "librivox"].includes(field),
  );
  const words = only && (!only.field || only.field === "title") ? only.words : arm.words;
  const key = titleKey(words);
  // A full free-text credit is stronger than title fragments or the same
  // words scattered across different contributors. Never join credits.
  const credited =
    arm.words.length > 1 &&
    places.some(
      ({ field, forms }) =>
        field === "author" && forms.length === arm.words.length && phrase(forms, arm.words),
    );
  let exact = false,
    together = false;
  if (words.length)
    for (const place of places) {
      if (place.field !== "title" && place.field !== "editionTitle") continue;
      if (titleKey(place.forms.map((forms) => forms[0]!)) === key) exact = true;
      if (words.length > 1 && phrase(place.forms, words)) together = true;
    }
  const scores = words.map((word) => {
    let found = 0,
      guess = 0;
    for (const place of places) {
      if (!nameField(place.field)) continue;
      const fuzzy = !found && !known.has(word) && word.length >= 4;
      const match = strength(word, place, false, fuzzy);
      const score = NAME_WEIGHTS[place.field] * match;
      if (match === 0.6) guess = Math.max(guess, score);
      else found = Math.max(found, score);
      if (found === 1) break;
    }
    if (found) known.add(word);
    return { word, found, guess };
  });
  return { scores, exact, together, identifier, credited };
}

/** Only guess a spelling if neither a name nor a description supplied the word. */
export function named(
  { scores, exact, together, credited }: ReturnType<typeof strengths>,
  known: ReadonlySet<string>,
) {
  if (!scores.length) return { exact: false, every: true, score: 0.9, credited: false };
  const common = scores.every(({ word }) => COMMON.has(word));
  let sum = 0,
    every = true;
  for (const { word, found, guess } of scores) {
    // A candidate always gets credit for its own matches, even when
    // its spelling evidence is private to a speculative pair lookup.
    const best = found || (known.has(word) ? 0 : guess);
    sum += best;
    if (!best && (common || !COMMON.has(word))) every = false;
  }
  return {
    exact,
    credited,
    every,
    score: Math.min(1, (0.9 * sum) / scores.length + (exact ? 0.1 : together ? 0.03 : 0)),
  };
}

/** Combine the name share with the existing hybrid score, preserving its ordering for ties. */
export function scoreBook(
  book: Pick<FoundBook, "score">,
  name: ReturnType<typeof named>,
  byName: boolean,
  meaning: boolean,
) {
  if (name.exact) return 1;
  // An incidental name scores at most 0.6 × 0.93 + 0.4 = 0.958.
  // Keep hybrid ordering within the band below whole titles.
  if (name.credited) return 0.96 + 0.039 * book.score;
  if (byName) return Math.min(0.999, 0.6 * (name.every ? name.score : 0) + 0.4 * book.score);
  return Math.min(
    0.999,
    (meaning ? 0.1 : 0.5) * name.score ** 2 + (meaning ? 1 : 0.5) * book.score,
  );
}

/** Fallback for works with a published description but no search vector or hybrid posting. */
export function textShare(evidence: Evidence, words: string[], known: Set<string>) {
  const wanted = new Map(
    words.filter((word) => !COMMON.has(word)).map((word) => [stemmer(word), word]),
  );
  const total = wanted.size;
  if (!total) return 0;
  for (const part of evidence.parts) {
    for (const field of ["description", "plot"] as const)
      for (const line of part[field] ?? []) {
        for (const piece of pieces(line)) {
          const stem = stemmer(piece.word);
          const seen = wanted.get(stem);
          if (seen) {
            known.add(seen);
            wanted.delete(stem);
          }
        }
        if (!wanted.size) return 1;
      }
  }
  return 1 - wanted.size / total;
}
