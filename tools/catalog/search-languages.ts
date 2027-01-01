// Which language a podcast is in and which one a search for it is written in
// (docs/adr/global-catalog.md#podcast-search).
//
// A row of the podcasts' search files holds its language as one byte, and a
// search puts those in its own language a little ahead. A search is a few
// words, so its language is guessed from its script or its commonest words;
// when neither tells, the texts its words are found in do. Sans-IO.

import { foldedWords, wordPairs } from "./search-terms.ts";

/**
 * The languages a row can name, by ISO 639-1 code; a row holds the place in
 * this list plus one, and 0 for any other. Rows are written with it, so
 * codes are only ever added at the end.
 */
const LANGUAGES: readonly string[] = [
  "en es fr de pt it nl sv da no fi is pl cs sk hu ro hr sr bs",
  "sl mk bg ru uk be el tr az kk he ar fa ur hi bn pa gu mr ta",
  "te kn ml si ne th lo km my vi id ms tl jv zh ja ko mn ka hy",
  "sq et lv lt ca eu gl ga cy af sw am so ha yo ig zu eo la yi",
].flatMap((codes) => codes.split(" "));

/** Codes feeds write for a language that has another. */
const ALIASES: Readonly<Record<string, string>> = {
  nb: "no",
  nn: "no",
  iw: "he",
  in: "id",
  ji: "yi",
  jp: "ja",
  cn: "zh",
  fil: "tl",
  cmn: "zh",
  yue: "zh",
};

/**
 * What a row holds for a feed's language.
 *
 * @param tag - A language tag as a feed writes it, such as `en-US`.
 * @returns 1 to 255, or 0 for a language no search is told by.
 */
export function languageByte(tag: string): number {
  const base = /^\s*([a-z]{2,3})(?![a-z])/i.exec(tag)?.[1]?.toLowerCase() ?? "";
  return LANGUAGES.indexOf(ALIASES[base] ?? base) + 1;
}

/** Characters written only in simplified or only in traditional Chinese, and not in today's Japanese. */
const CHINESE_ONLY =
  /[们这说车书电爱亲儿职创业养关动实试习圣经艺术发时让还为问间门开见长东乐們這說國學兒實會經藝聽灣臺對來廣讀戰氣發體關醫歷]/u;

/** Letters of one script and the languages they may be. */
const SCRIPTS: readonly (readonly [RegExp, readonly string[]])[] = [
  [/[\p{Script=Hiragana}\p{Script=Katakana}]/u, ["ja"]],
  [CHINESE_ONLY, ["zh"]],
  [/\p{Script=Han}/u, ["zh", "ja"]],
  [/\p{Script=Hangul}/u, ["ko"]],
  [/\p{Script=Thai}/u, ["th"]],
  [/\p{Script=Hebrew}/u, ["he"]],
  [/[پچژگ]/u, ["fa", "ur"]],
  [/\p{Script=Arabic}/u, ["ar"]],
  [/[іїєґ]/iu, ["uk"]],
  [/\p{Script=Cyrillic}/u, ["ru", "uk", "bg", "sr"]],
];

/** The commonest short words of the languages whose letters do not tell them apart. */
const COMMON_WORDS: readonly (readonly [string, ReadonlySet<string>])[] = (
  [
    ["en", "the of and for to in with how what is are my your about from on why who when"],
    ["es", "el los las del y para por con una como cómo qué que sobre mejor en"],
    ["fr", "le les des du et pour avec une dans sur est l d comment quoi pourquoi au aux en"],
    ["de", "der die das und für von mit ist des dem den ein eine im zum zur wie was über auf"],
    ["pt", "o os da do dos das e para com uma em como sobre no na não ao"],
    ["it", "il gli della delle di e per con una come che nel sul del"],
    ["nl", "de het een en van voor met op hoe wat"],
    ["sv", "och att för med på om en ett hur"],
    ["da", "og at for med på om en et hvordan"],
  ] as const
).map(([language, words]) => [language, new Set(words.split(" "))]);

/** COMMON_WORDS as search-terms.ts folds words, by language byte. */
const FOLDED_COMMON = new Map(
  COMMON_WORDS.map(([language, words]) => [
    languageByte(language),
    new Set([...words].flatMap(foldedWords)),
  ]),
);

/**
 * The pairs of a search's words that tell something: "their life" does not.
 *
 * @param text - The search.
 * @returns wordPairs without those that hold a common word of the search's
 *   languages; all of them when the search is one pair, as "The Daily".
 */
export function tellingPairs(text: string): string[] {
  const pairs = wordPairs(text);
  if (pairs.length < 2) return pairs;
  const common = guessLanguages(text).map((language) => FOLDED_COMMON.get(language));
  return pairs.filter(
    (pair) =>
      !pair
        .slice(1)
        .split(" ")
        .some((word) => common.some((words) => words?.has(word))),
  );
}

/** Letters that speak for a language, and how many common words they are worth. */
const LETTERS: readonly (readonly [string, RegExp, number])[] = [
  ["pt", /[ãõ]/, 2],
  ["es", /[ñ¿¡]/, 2],
  ["de", /[äöüß]/, 1],
  ["fr", /[èêœ]|[aeiouy]ç/, 1],
];

/**
 * Guesses the language of a search.
 *
 * @param text - The search.
 * @returns The bytes (languageByte) of the languages it may be in; none when
 *   nothing tells, or two languages fit alike.
 */
export function guessLanguages(text: string): number[] {
  const own = text.normalize("NFC").toLowerCase();
  const script = SCRIPTS.find(([letters]) => letters.test(own));
  if (script !== undefined) return script[1].map(languageByte);
  const words = own.match(/[\p{L}\p{M}]+/gu) ?? [];
  const points = COMMON_WORDS.map(([language, common]) => ({
    language,
    points:
      words.filter((word) => common.has(word)).length +
      LETTERS.filter(([of, letters]) => of === language && letters.test(own)).reduce(
        (sum, [, , worth]) => sum + worth,
        0,
      ),
  })).sort((a, b) => b.points - a.points);
  const [first, second] = points;
  return first !== undefined && first.points > (second?.points ?? 0)
    ? [languageByte(first.language)]
    : [];
}

/** Share of what a search's words find that must be in one language for it to be the search's. */
const VOTE_SHARE = 0.8;

/**
 * The language of a search by that of the texts its words are found in.
 *
 * @param votes - Each text's language byte and how well the words fit it.
 * @returns The language as a list of one; none when they are of several.
 */
export function votedLanguage(
  votes: Iterable<{ readonly language: number; readonly fit: number }>,
): number[] {
  const byLanguage = new Map<number, number>();
  let total = 0;
  for (const { language, fit } of votes) {
    total += fit;
    byLanguage.set(language, (byLanguage.get(language) ?? 0) + fit);
  }
  return [...byLanguage]
    .filter(([language, fit]) => language > 0 && fit >= VOTE_SHARE * total)
    .map(([language]) => language);
}
