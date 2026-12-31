// Language names to the codes Open Library uses (MARC's, three letters).
//
// LibriVox and Wikidata name languages in English; Open Library's records
// carry codes. Variants of one language share its code, so British and
// American English are never taken for two languages.

/** The code of each language name known. */
const CODES: ReadonlyMap<string, string> = new Map([
  ["Afrikaans", "afr"],
  ["Ancient Greek", "grc"],
  ["Arabic", "ara"],
  ["Bulgarian", "bul"],
  ["Cantonese Chinese", "chi"],
  ["Catalan", "cat"],
  ["Bisaya/Cebuano", "ceb"],
  ["Chinese", "chi"],
  ["Church Slavonic", "chu"],
  ["Croatian", "hrv"],
  ["Czech", "cze"],
  ["Danish", "dan"],
  ["Dholuo/Luo", "luo"],
  ["Dutch", "dut"],
  ["English", "eng"],
  ["Esperanto", "epo"],
  ["Estonian", "est"],
  ["Finnish", "fin"],
  ["French", "fre"],
  ["German", "ger"],
  ["Greek", "gre"],
  ["Hebrew", "heb"],
  ["Hindi", "hin"],
  ["Hungarian", "hun"],
  ["Indonesian", "ind"],
  ["Irish", "gle"],
  ["Italian", "ita"],
  ["Japanese", "jpn"],
  ["Javanese", "jav"],
  ["Korean", "kor"],
  ["Latin", "lat"],
  ["Latvian", "lav"],
  ["Lithuanian", "lit"],
  ["Luxembourgish", "ltz"],
  ["Macedonian", "mac"],
  ["Maori", "mao"],
  ["Middle English", "enm"],
  ["Multilingual", "mul"],
  ["Norwegian", "nor"],
  ["Old English", "ang"],
  ["Persian", "per"],
  ["Persian/Farsi", "per"],
  ["Polish", "pol"],
  ["Portuguese", "por"],
  ["Romanian", "rum"],
  ["Russian", "rus"],
  ["Sanskrit", "san"],
  ["Spanish", "spa"],
  ["Swedish", "swe"],
  ["Tagalog", "tgl"],
  ["Tamil", "tam"],
  ["Telugu", "tel"],
  ["Turkish", "tur"],
  ["Ukrainian", "ukr"],
  ["Urdu", "urd"],
  ["Welsh", "wel"],
  ["Yiddish", "yid"],
  // Names only Wikidata uses.
  ["American English", "eng"],
  ["British English", "eng"],
  ["Bokmål", "nor"],
  ["Nynorsk", "nor"],
  ["Norwegian Bokmål", "nor"],
  ["Norwegian Nynorsk", "nor"],
  ["Slovenian", "slv"],
  ["Brazilian Portuguese", "por"],
  ["Modern Greek", "gre"],
  ["Slovak", "slo"],
  ["Slovene", "slv"],
  ["Serbian", "srp"],
  ["Icelandic", "ice"],
  ["Basque", "baq"],
  ["Galician", "glg"],
  ["Malayalam", "mal"],
  ["Bengali", "ben"],
  ["Vietnamese", "vie"],
  ["Thai", "tha"],
  ["Georgian", "geo"],
  ["Armenian", "arm"],
  ["Albanian", "alb"],
  ["Belarusian", "bel"],
  ["Standard Taiwanese Mandarin", "chi"],
  ["Traditional Chinese", "chi"],
  ["Simplified Chinese", "chi"],
  ["Standard Chinese", "chi"],
  ["Putonghua", "chi"],
  ["Mandarin", "chi"],
  ["Canadian French", "fre"],
  ["French of France", "fre"],
  ["Quebec French", "fre"],
  ["Canadian English", "eng"],
  ["Australian English", "eng"],
  ["Swiss Standard German", "ger"],
  ["Peninsular Spanish", "spa"],
  ["medieval Latin", "lat"],
  ["Bangla", "ben"],
  ["Punjabi", "pan"],
  ["Malay", "may"],
  ["Swahili", "swa"],
  ["Uzbek", "uzb"],
  ["Somali", "som"],
  ["Nepali", "nep"],
  ["Occitan", "oci"],
  ["Assamese", "asm"],
  ["Azerbaijani", "aze"],
  ["Tajik", "tgk"],
  ["Scots", "sco"],
  ["Tatar", "tat"],
  ["Northern Sami", "sme"],
  ["Southern Sami", "sma"],
  ["Lule Sami", "smj"],
  ["Hausa", "hau"],
  ["Romani", "rom"],
  ["Māori", "mao"],
  ["Filipino", "fil"],
  ["Odia", "ori"],
  ["Marathi", "mar"],
  ["Yoruba", "yor"],
  ["Bosnian", "bos"],
  ["Breton", "bre"],
  ["Gujarati", "guj"],
  ["Greenlandic", "kal"],
  ["Sicilian", "scn"],
  ["Wolof", "wol"],
  ["Old French", "fro"],
  ["Middle French", "frm"],
  ["Ottoman Turkish", "ota"],
]);

/**
 * The code of a language.
 *
 * @param name - Its English name.
 * @returns The code, or undefined for a name not listed, which callers
 *   treat as unknown rather than guess.
 */
export function languageCode(name: string): string | undefined {
  return CODES.get(name);
}

/** Known names indexed independently of input capitalization for explicit field searches. */
const FOLDED_CODES = new Map(
  [...CODES].map(([name, code]) => [name.normalize("NFKC").toLowerCase(), code]),
);

/** Match a possibly mixed-case English name without guessing word boundaries. */
export function fieldLanguage(name: string): string | undefined {
  return FOLDED_CODES.get(name.normalize("NFKC").trim().toLowerCase());
}

/** English names of languages by their tag. */
const NAMES = new Intl.DisplayNames("en", { type: "language", fallback: "none" });

/**
 * The code of a language given as a tag, such as `en` or `pt-br`.
 *
 * @param tag - A well-formed language tag; what narrows the language is
 *   ignored.
 * @returns The three-letter code records use, or undefined for a language
 *   this module does not name.
 */
export function languageOfTag(tag: string): string | undefined {
  const base = tag.split("-")[0] ?? "";
  const name = NAMES.of(base);
  return name === undefined ? undefined : CODES.get(name);
}

/** Codes that say no single language is known: undetermined, several, none, uncoded. */
const NO_LANGUAGE: ReadonlySet<string> = new Set(["und", "mul", "zxx", "mis"]);

/** Codes records use for a language CODES gives another code. */
const ALIASES: ReadonlyMap<string, string> = new Map([
  ["cmn", "chi"],
  ["nob", "nor"],
  ["nno", "nor"],
]);

/**
 * The one code languages are compared by.
 *
 * @param code - A record's language code.
 * @returns The code languageCode gives that language, or undefined for a
 *   code that names no language.
 */
export function comparedLanguage(code: string): string | undefined {
  return NO_LANGUAGE.has(code) ? undefined : (ALIASES.get(code) ?? code);
}
