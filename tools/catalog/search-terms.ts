// The words a search compares (docs/adr/global-catalog.md#search).
//
// The build of the search files (search-build.ts) and a search (search.ts)
// must cut a text into the same words, so both use this module: case and
// accents folded, everything but letters and digits treated as a gap, and
// each word cut to its English stem. Stems of other languages are cut by
// the same rules, which is harmless because both sides do it. Sans-IO.

import { stemmer } from "stemmer";

/** Longest word kept, in characters; a longer run of letters is no word. */
const MAX_WORD = 40;

/** Letters that decomposition leaves whole, spelled out. */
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
};

/**
 * Fold before limiting word lengths so strict predicates can detect dropped words.
 *
 * @param text - Any text.
 * @returns The words.
 */
function foldedRuns(text: string): string[] {
  const folded = text
    .normalize("NFKD")
    .toLowerCase()
    // An apostrophe joins: "don't" and "dont" are one word.
    .replace(/[\p{M}'’]/gu, "")
    .replace(/[ßæœøđðłþı]/g, (c) => FOLDS[c] ?? c);
  return folded.match(/[\p{L}\p{N}]+/gu) ?? [];
}

/** Folded dictionary words in their original order, including repeats. */
export function foldedWords(text: string): string[] {
  return foldedRuns(text).filter((word) => word.length <= MAX_WORD);
}

/**
 * The stems of a text's words, in order, repeats kept.
 *
 * @param text - Any text.
 * @returns The stems.
 */
export function searchTerms(text: string): string[] {
  return foldedWords(text).map((word) => stemmer(word));
}

/** English articles; a title and a search for it may differ by the first word. */
const ARTICLES = new Set(["the", "a", "an"]);

/**
 * The term that stands for a whole title, so that a search for exactly the
 * title is found by one lookup. No word's stem is written like it. Its words
 * stay whole: "Politically" is no show about politics.
 *
 * @param title - A title, or a search that may be one.
 * @returns The title's words in order without a leading article, after an
 *   equals sign; undefined for a text without words.
 */
export function titleTerm(title: string): string | undefined {
  const words = foldedWords(title);
  if (words.length > 1 && ARTICLES.has(words[0] as string)) words.shift();
  return words.length === 0 ? undefined : `=${words.join(" ")}`;
}

/** A last word that says a name is a series' and is as often left out. */
const SERIES_WORD = / series$/;

/**
 * The term of a series' name, written as titleTerm writes a title, so that a
 * search for the series finds its books as one for a title does.
 *
 * @param name - The series' name, without a number.
 * @returns The term without a last word "series"; undefined for a name
 *   without words.
 */
export function seriesTitle(name: string): string | undefined {
  return titleTerm(name)?.replace(SERIES_WORD, "").slice(1);
}

/** What may part a book's title from its subtitle, or from a note on the edition. */
const SUBTITLE = /[:;([/]|\s[-–—]\s|,\s+or,?\s/u;

/** Most authors a title is looked for with. */
const TITLED_AUTHORS = 2;

/**
 * The ways people write an author's name after a title.
 *
 * @param author - The whole name.
 * @returns It, its last word, its last two, its first and last, and it with
 *   the initials it starts with as one word, all folded.
 */
function authorForms(author: string): string[] {
  const words = foldedWords(author);
  if (words.length === 0) return [];
  const last = words.slice(-1);
  const forms = [words, last, words.slice(-2), [...words.slice(0, 1), ...last]];
  const initials = words.findIndex((word) => word.length > 1);
  if (initials > 1) forms.push([words.slice(0, initials).join(""), ...words.slice(initials)]);
  return forms.map((form) => form.join(" "));
}

/**
 * The terms a book is found by when a search is its title: the whole title
 * and the part before a subtitle, each alone and with an author's name.
 *
 * @param title - The title.
 * @param authors - The authors' names.
 * @returns The terms, each once, written as titleTerm writes them.
 */
export function bookTitleTerms(title: string, authors: readonly string[]): string[] {
  const names = authors.slice(0, TITLED_AUTHORS).flatMap(authorForms);
  const out = new Set<string>();
  for (const part of [title, title.split(SUBTITLE)[0] ?? ""]) {
    const term = titleTerm(part);
    if (term === undefined) continue;
    out.add(term);
    for (const name of names) out.add(`${term} ${name}`);
  }
  return [...out];
}

/**
 * The terms a search has when it is a book's title, or a title and an author.
 *
 * @param text - The search.
 * @returns The whole search as a title, without a last word "series"
 *   (seriesTitle), and without its last "by", which parts a title from an
 *   author.
 */
export function askedTitleTerms(text: string): string[] {
  const whole = titleTerm(text);
  if (whole === undefined) return [];
  const out = [whole];
  if (SERIES_WORD.test(whole)) out.push(whole.replace(SERIES_WORD, ""));
  const by = whole.lastIndexOf(" by ");
  if (by >= 0) out.push(`${whole.slice(0, by)}${whole.slice(by + 3)}`);
  return out;
}

/**
 * How well known a book is, by its editions, as a weight that puts the best
 * known of the books of one title first.
 *
 * @param editions - How many editions have the title.
 * @returns From 1 for one edition or none to 255, for about 1,500.
 */
export function titleLevel(editions: number): number {
  return Math.min(255, 1 + Math.round(24 * Math.log2(Math.max(1, editions))));
}

/**
 * A run of letters of a script that puts no space between words: Chinese,
 * Japanese, Thai, Lao, Khmer or Burmese. Korean has spaces.
 */
const UNSPACED =
  /(?:[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Thai}\p{Script=Lao}\p{Script=Khmer}\p{Script=Myanmar}ー々]\p{M}*)+/gu;

/**
 * The terms of a podcast's or an episode's text, or of a search for one, in
 * order, repeats kept. Like searchTerms, but a run without spaces becomes
 * every two characters that follow each other, since nothing says where its
 * words end; searchTerms makes one word of the whole run.
 *
 * The live search for books compares searchTerms' words, so that stays as it is.
 *
 * @param text - Any text.
 * @returns The terms.
 */
export function podcastTerms(text: string): string[] {
  return scriptTerms(text, searchTerms);
}

/** A mandatory predicate must never silently lose an oversized word. Unspaced runs use pairs. */
export function omittedWord(text: string) {
  const spaced = text.normalize("NFKC").replace(UNSPACED, " ");
  return foldedRuns(spaced).some((word) => word.length > MAX_WORD);
}

/** Tokenize unspaced runs separately without changing how neighboring words are indexed. */
export function scriptTerms(text: string, spacedTerms: (part: string) => string[]): string[] {
  const out: string[] = [];
  const spaced = text.normalize("NFKC").replace(UNSPACED, (run) => {
    const letters = [...run];
    if (letters.length === 1) out.push(run);
    for (let i = 0; i + 1 < letters.length; i++) out.push(`${letters[i]}${letters[i + 1]}`);
    return " ";
  });
  out.push(...spacedTerms(spaced));
  return out;
}

/**
 * The terms that stand for two words next to each other, so that a name is
 * told from a text that has both words apart. The words stay whole, and no
 * stem or title is written like a pair. A single Latin letter between two
 * words is also passed over: people leave a middle initial out.
 *
 * @param line - A name, or a search.
 * @returns The pairs in order, repeats kept.
 */
export function wordPairs(line: string): string[] {
  const out: string[] = [];
  for (const part of line.normalize("NFKC").split(UNSPACED)) {
    const words = foldedWords(part);
    words.forEach((word, i) => {
      const [next, after] = [words[i + 1], words[i + 2]];
      if (next === undefined) return;
      out.push(`+${word} ${next}`);
      if (after !== undefined && /^[a-z]$/.test(next)) out.push(`+${word} ${after}`);
    });
  }
  return out;
}

/** Two or more words in a row that start with a capital, as names do. */
const NAMES = /(?<![\p{L}\p{M}'’])\p{Lu}[\p{L}\p{M}'’]*\.?(?:[ -]\p{Lu}[\p{L}\p{M}'’]*\.?)+/gu;

/**
 * The word pairs of the names in a text, by their capitals.
 *
 * @param text - Any text.
 * @returns The pairs in order, repeats kept.
 */
export function namePairs(text: string): string[] {
  return [...text.matchAll(NAMES)].flatMap(([run]) => wordPairs(run));
}

/** A stem's hash: two 32-bit halves. */
export type TermHash = readonly [number, number];

/**
 * The hash a stem is stored and looked up by. It spreads stems over pages
 * and tells them apart; 64 bits keep a few million stems from meeting.
 *
 * @param term - The stem.
 * @returns Its hash.
 */
export function termHash(term: string): TermHash {
  let a = 0xdeadbeef;
  let b = 0x41c6ce57;
  for (let i = 0; i < term.length; i++) {
    const c = term.charCodeAt(i);
    a = Math.imul(a ^ c, 2654435761);
    b = Math.imul(b ^ c, 1597334677);
  }
  a = Math.imul(a ^ (a >>> 16), 2246822507) ^ Math.imul(b ^ (b >>> 13), 3266489909);
  b = Math.imul(b ^ (b >>> 16), 2246822507) ^ Math.imul(a ^ (a >>> 13), 3266489909);
  return [a >>> 0, b >>> 0];
}
