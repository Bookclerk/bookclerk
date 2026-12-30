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
 * A text's words folded, in order, repeats kept.
 *
 * @param text - Any text.
 * @returns The words.
 */
export function foldedWords(text: string): string[] {
  const folded = text
    .normalize("NFKD")
    .toLowerCase()
    // An apostrophe joins: "don't" and "dont" are one word.
    .replace(/[\p{M}'’]/gu, "")
    .replace(/[ßæœøđðłþı]/g, (c) => FOLDS[c] ?? c);
  return (folded.match(/[\p{L}\p{N}]+/gu) ?? []).filter((word) => word.length <= MAX_WORD);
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
  const out: string[] = [];
  const spaced = text.normalize("NFKC").replace(UNSPACED, (run) => {
    const letters = [...run];
    if (letters.length === 1) out.push(run);
    for (let i = 0; i + 1 < letters.length; i++) out.push(`${letters[i]}${letters[i + 1]}`);
    return " ";
  });
  out.push(...searchTerms(spaced));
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
