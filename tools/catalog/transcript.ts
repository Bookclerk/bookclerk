// Reads episodes' transcripts for what they say of an episode
// (docs/adr/global-catalog.md#transcripts).
//
// A feed names a transcript's address and its type, and both the file and the
// type are whatever its maker wrote. So the text is recognized by its content,
// freed of times and markup, and refused when it is no transcript. What is
// left is cut into passages, which are all embedded. No text is kept. Sans-IO.

import type { FeedTranscript } from "./podcast-tags.ts";
import { textLines } from "./podcast-feed.ts";
import { guessLanguages, languageByte } from "./search-languages.ts";
import { addUnit } from "./show-about.ts";
import { unescapeXml } from "./xml.ts";

/** Most bytes read of a transcript; a longer file is left out. */
export const MAX_TRANSCRIPT_BYTES = 4 * 1024 * 1024;

/** Most characters of a transcript's text that are used, about eight hours of speech. */
const MAX_TEXT = 500_000;

/** Fewest characters that make a transcript. */
const MIN_TEXT = 400;

/** Characters of a passage. */
const PASSAGE = 1000;

/** The character of a passage after which it may end at a space. */
const PASSAGE_LEAST = 700;

/** The media types read, the ones with the least around their text first. */
const TYPES: readonly string[] = [
  "text/vtt",
  "application/x-subrip",
  "application/srt",
  "text/srt",
  "text/plain",
  "application/json",
  "text/html",
];

/**
 * The transcript to read of those an episode has.
 *
 * @param transcripts - Those its feed names.
 * @param language - Its show's language tag, if it has one.
 * @returns One in the show's language if there is any, in the simplest format;
 *   undefined when none has a type that can be read.
 */
export function chooseTranscript(
  transcripts: readonly FeedTranscript[],
  language: string | undefined,
): FeedTranscript | undefined {
  const own = languageByte(language ?? "");
  const rank = ({ type, language: other }: FeedTranscript): number =>
    TYPES.indexOf(type) + (other === undefined || languageByte(other) === own ? 0 : TYPES.length);
  return transcripts
    .filter(({ type }) => TYPES.includes(type))
    .sort((a, b) => rank(a) - rank(b))[0];
}

/** The line that gives a caption's times. */
const TIMING = /\d{1,2}:\d{2}[.,]\d{1,20}(?:\.\d{1,20})?[ \t]*-->[ \t]*\d/;

/** A time, alone or in brackets. */
const TIME = /[[(]?(?<![\d:])\d{1,2}(?::\d{2}){1,2}(?:[.,]\d{1,3})?(?![\d:])[\])]?/g;

/** A whole web page, whose menus and scripts are not told from its text. */
const PAGE = /<(?:script|nav|form)[\s>]/i;

/** Where what a page shows begins. */
const BODY = /<body[\s>]|<\/head>/i;

/** Who speaks and when, in transcripts written as HTML. */
const SPEAKER = /<(cite|time)(?:\s[^<>]{0,200})?>[^<]{0,200}<\/\1>/gi;

/** A block of WebVTT that is no caption. */
const VTT_BLOCK = /^(?:WEBVTT|NOTE|STYLE|REGION)(?:\s|$)/;

/**
 * Decodes a file.
 *
 * @param bytes - The file.
 * @param type - Its `Content-Type`, untrusted.
 * @returns Its text; undefined for a PDF and for a ZIP, which a Word file is too.
 */
function decode(bytes: Uint8Array, type: string | null): string | undefined {
  const start = new TextDecoder("latin1").decode(bytes.subarray(0, 4));
  if (start.startsWith("%PDF") || start.startsWith("PK\u0003\u0004")) return undefined;
  const wide = start.startsWith("ÿþ") ? "utf-16le" : start.startsWith("þÿ") ? "utf-16be" : "utf-8";
  try {
    // Before what the server says, which is wrong more often than UTF-8 is valid by chance.
    return new TextDecoder(wide, { fatal: true }).decode(bytes);
  } catch {
    const label = /charset\s*=\s*["']?([\w-]{1,32})/i.exec(type ?? "")?.[1] ?? "windows-1252";
    try {
      return new TextDecoder(label).decode(bytes);
    } catch {
      return new TextDecoder("windows-1252").decode(bytes);
    }
  }
}

/**
 * The lines spoken in a caption file, WebVTT or SubRip.
 *
 * @param text - The file.
 * @returns The lines without times, numbers and styles. One that repeats the
 *   line before it is left out: captions that roll up show each line twice.
 */
function captionLines(text: string): string[] {
  const lines = text.split(/\r\n?|\n/).map((line) => line.trim());
  const out: string[] = [];
  let skipping = false;
  lines.forEach((line, i) => {
    const before = lines[i - 1] ?? "";
    if (line === "") {
      skipping = false;
      return;
    }
    if (before === "" && VTT_BLOCK.test(line)) skipping = true;
    if (skipping || TIMING.test(line)) return;
    // A caption's number or name stands on the line before its times.
    if (TIMING.test(lines[i + 1] ?? "") && (before === "" || /^\d+$/.test(line))) return;
    const said = unescapeXml(line.replace(/<[^<>]{0,500}>/g, "")).trim();
    if (said !== "" && said !== out.at(-1)) out.push(said);
  });
  return out;
}

/**
 * The lines of a JSON transcript of the podcast namespace.
 *
 * @param text - The file.
 * @returns The segments' texts; undefined when it is another file.
 */
function segmentLines(text: string): string[] | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null) return undefined;
  const { segments } = value as { segments?: unknown };
  if (!Array.isArray(segments)) return undefined;
  return segments.flatMap((segment: unknown) => {
    const { body } = (segment ?? {}) as { body?: unknown };
    return typeof body === "string" ? [body] : [];
  });
}

/**
 * The commonest words of the languages most transcripts are in. Speech in one
 * of them has many; gibberish and lists have not.
 */
const COMMON: Readonly<Record<string, string>> = {
  en: "the of and to a in is that it you i for was on with as be this have are but not they we so what like just do my",
  es: "de la que el en y a los se del las un por con no una su para es al lo como más o pero sí me ya muy está",
  fr: "de la le et les des en un du une que est pour qui dans a par plus pas au sur ne se ce il on je c'est ça vous",
  de: "der die und in den von zu das mit sich des auf für ist im dem nicht ein eine als auch es an ich du wir so ja was hat",
  pt: "de a o que e do da em um para é com não uma os no se na por mais as dos como mas foi ao ele eu você isso",
  it: "di e il la che in a per un è del non si le una con i da ma sono come ho mi lo al anche questo più io gli",
  nl: "de en van het een in is dat op te zijn met voor niet aan er om ook als dan maar je ik ze we wat zo nog dit heb",
  da: "og i at det er en til af på for de den der med ikke som et har jeg så vi man du kan var også om men fra hvad",
  sv: "och i att det som en på är av för med till den har de inte om ett jag så vi man du men var kan från vad när här",
  no: "og i det er på til en at for av som med har de ikke den et jeg så vi man du om men var kan fra hva seg også",
  pl: "i w na z że się nie do to jest o jak za po co ale tak od tym czy przez już ja tego są mi jego go był dla",
};

/** The words of COMMON by language. */
const COMMON_SETS: readonly ReadonlySet<string>[] = Object.values(COMMON).map(
  (words) => new Set(words.split(" ")),
);

/** Bytes of COMMON's languages in a row. */
const COMMON_BYTES: ReadonlySet<number> = new Set(Object.keys(COMMON).map(languageByte));

/**
 * How many times a pattern is found in a text.
 *
 * @param text - The text.
 * @param pattern - The pattern, global.
 * @returns The count.
 */
function occurrences(text: string, pattern: RegExp): number {
  let count = 0;
  for (const _found of text.matchAll(pattern)) count++;
  return count;
}

/**
 * Whether a text is plainly no transcript: damaged, code or data, words of no
 * language, or the same few words again and again. The limits are from 1,293
 * transcripts, of which these and the closeness below refused 22.
 *
 * @param text - The text, white space made single.
 * @param language - The show's language tag, if it has one.
 * @returns True when it is to be refused.
 */
function isUnusable(text: string, language: string | undefined): boolean {
  if (text.length < MIN_TEXT) return true;
  // UTF-8 read as Windows-1252 and saved that way.
  if (occurrences(text, /Ã[^\p{Lu}\s]|â€|Â[^\p{L}\s]/gu) * 2 > 0.002 * text.length) return true;
  if (occurrences(text, /[\p{L}\p{M}]/gu) < 0.7 * occurrences(text, /[^\s]/gu)) return true;
  const words = text.toLowerCase().match(/[\p{L}\p{M}'’]+/gu) ?? [];
  if (COMMON_BYTES.has(languageByte(language ?? "")) && /^[\P{L}\p{Script=Latin}]*$/u.test(text)) {
    const most = Math.max(
      ...COMMON_SETS.map((common) => words.filter((word) => common.has(word)).length),
    );
    if (most < 0.15 * words.length) return true;
  }
  const runs = words.slice(4).map((_, i) => words.slice(i, i + 5).join(" "));
  return new Set(runs).size < 0.4 * runs.length;
}

/**
 * Reads a transcript.
 *
 * @param bytes - The file, untrusted.
 * @param type - Its `Content-Type`, untrusted.
 * @param language - The show's language tag, if it has one.
 * @returns What is said, on one line; undefined when it is no transcript.
 */
export function readTranscript(
  bytes: Uint8Array,
  type: string | null,
  language: string | undefined,
): string | undefined {
  const file = decode(bytes, type);
  if (file === undefined) return undefined;
  if (occurrences(file, /[\ufffd\p{Cs}]|(?![\t\n\r])\p{Cc}/gu) > 0.01 * file.length)
    return undefined;
  let lines: string[];
  if (TIMING.test(file)) lines = captionLines(file);
  else if (/^\s*[{[]/.test(file) && segmentLines(file) !== undefined)
    lines = segmentLines(file) ?? [];
  else if (PAGE.test(file)) return undefined;
  else {
    const shown = file.slice(Math.max(file.search(BODY), 0));
    if (/<style[\s>]/i.test(shown)) return undefined;
    lines = textLines(shown.replace(SPEAKER, " "));
    // Captions written as HTML.
    if (lines.some((line) => TIMING.test(line))) lines = captionLines(lines.join("\n"));
  }
  const text = lines
    .join(" ")
    .replace(TIME, " ")
    .replace(/[\p{Cc}\p{Cs}\s]+/gu, " ")
    .slice(0, MAX_TEXT)
    .replace(/[\ud800-\udbff]$/, "")
    .trim();
  return isUnusable(text, language) ? undefined : text;
}

/**
 * Cuts a transcript into the passages that are embedded, all of it.
 *
 * @param text - What is said (readTranscript).
 * @returns Passages of at most PASSAGE characters, one after another.
 */
export function passagesOf(text: string): string[] {
  const passages: string[] = [];
  for (let at = 0; at < text.length;) {
    let end = Math.min(at + PASSAGE, text.length);
    if (end < text.length) {
      const space = text.lastIndexOf(" ", end);
      if (space > at + PASSAGE_LEAST) end = space;
      // Never half a character.
      else if (/[\ud800-\udbff]/.test(text.charAt(end - 1))) end--;
    }
    const passage = text.slice(at, end).trim();
    if (passage !== "") passages.push(passage);
    at = end;
  }
  return passages;
}

/** Least cosine to its episode of a transcript in another language than the show's. */
const FOREIGN_FIT = 0.35;

/** Characters of a transcript its language is guessed from. */
const GUESSED_FROM = 5000;

/**
 * An episode's vector together with its transcript's: half is what its title
 * and notes say, half the middle of the passages.
 *
 * @param own - The episode's vector.
 * @param passages - The passages' vectors, of the same size.
 * @param text - The transcript's text.
 * @param language - The show's language tag, if it has one.
 * @returns The vector; undefined for a transcript in another language than the
 *   show's that is not about the episode either, such as speech recognized as
 *   the wrong language. Neither alone is a reason: some shows are about a
 *   language, and a story is seldom like its description.
 */
export function heardVector(
  own: Int8Array,
  passages: readonly Int8Array[],
  text: string,
  language: string | undefined,
): number[] | undefined {
  const said = new Float32Array(own.length);
  for (const passage of passages) addUnit(said, passage);
  const [title, middle] = [new Float32Array(own.length), new Float32Array(own.length)];
  addUnit(title, own);
  addUnit(middle, said);
  const shows = languageByte(language ?? "");
  const guessed = guessLanguages(text.slice(0, GUESSED_FROM));
  if (shows > 0 && guessed.length > 0 && !guessed.includes(shows)) {
    const cosine = title.reduce((sum, value, i) => sum + value * (middle[i] as number), 0);
    if (cosine < FOREIGN_FIT) return undefined;
  }
  return Array.from(title, (value, i) => (value + (middle[i] as number)) / 2);
}
