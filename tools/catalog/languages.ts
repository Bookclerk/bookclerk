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
