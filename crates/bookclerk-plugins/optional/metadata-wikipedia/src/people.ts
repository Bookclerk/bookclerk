/**
 * Pure planning and mapping for people: which Wikidata, Wikipedia and
 * Wikimedia Commons requests one `person` call makes, and how their JSON
 * answers become a biography and a picture. No I/O happens here, so the unit
 * tests and the fuzz test drive exactly what the isolate runs.
 *
 * A person is found, most certain way first:
 *
 * 1. By their own ids: the Amazon author id (P4862), which is Audible's
 *    author ASIN, or the Open Library author id (P648).
 * 2. Through their works: a work or edition with one of the asked ids whose
 *    author (P50) or narrator (P2438) has the asked name.
 * 3. For narrators, who rarely have ids, by name: the only human with that
 *    exact name whose occupation is narrating, or, when no namesake
 *    narrates, the only human of that name at all if they act.
 *
 * Each way must leave exactly one person; two candidates are nobody.
 */

import type {
  MetadataPersonParams,
  PersonBiography,
  PersonPicture,
} from "@bookclerk/plugin-sdk/workerd";

import {
  LICENCE,
  LONE_SURROGATE,
  WIKIDATA_SPARQL,
  checkApiError,
  isItemId,
  isObject,
  isbnForms,
  permalink,
  plainParagraphs,
  planItems,
  titleOk,
  type Article,
  type ItemPlan,
} from "./wikipedia.ts";

/** Wikimedia Commons' API, asked once for a picture's address and credit. */
export const COMMONS_API = "https://commons.wikimedia.org/w/api.php";

/** Host that serves Wikimedia Commons' images. */
export const COMMONS_IMAGES = "upload.wikimedia.org";

/** Longest name looked up, in UTF-16 code units. */
export const MAX_NAME_CHARS = 200;

/** Rows a person query answers at most; a full answer may hide a namesake. */
export const MAX_ROWS = 500;

/** Longest biography, in UTF-8 bytes (the ABI's `maxBiographyBytes`). */
export const MAX_BIOGRAPHY_BYTES = 32_768;

/** Longest address or credit, in UTF-8 bytes (the ABI's `maxPersonFieldBytes`). */
export const MAX_PERSON_FIELD_BYTES = 2_048;

/** Longest picture licence, in UTF-8 bytes (the ABI's `maxPersonLabelBytes`). */
export const MAX_LABEL_BYTES = 128;

/** Width asked of Commons' image scaler, in pixels: one of its standard sizes. */
export const PICTURE_WIDTH = 960;

/**
 * Occupations that say a person reads books aloud, most telling first:
 * audiobook narrator, narrator, voice actor.
 */
const NARRATING = ["Q20856740", "Q755070", "Q2405480"] as const;

/** Occupations of actors: actor, film, television, stage and character actor. */
const ACTING: readonly string[] = ["Q33999", "Q10800557", "Q10798782", "Q2259451", "Q948329"];

/** What one `person` call asks Wikidata for. */
export interface PersonPlan {
  /** The name, single-spaced and trimmed; empty when it cannot be looked up. */
  name: string;
  /** Whether the person narrates, which opens the way by name. */
  narrates: boolean;
  /** Amazon author ids (Audible author ASINs), upper-cased. */
  amazon: string[];
  /** Open Library author ids (`OL…A`), upper-cased. */
  openLibrary: string[];
  /** The works credited to the person, and the languages wanted. */
  works: ItemPlan;
}

/** Ids of one kind asked for at most. */
const MAX_PERSON_IDS = 4;

/**
 * Plans one call.
 *
 * @param params - The host's request.
 * @returns The plan.
 */
export function planPerson(params: MetadataPersonParams): PersonPlan {
  const name = params.name
    .replace(/[\p{Cc}\s]+/gu, " ")
    .trim()
    .normalize("NFC");
  const ids = (source: string, shape: RegExp): string[] => [
    ...new Set(
      params.ids
        .filter((id) => id.source === source)
        .map((id) => id.value.trim())
        .filter((value) => shape.test(value))
        .map((value) => value.toUpperCase())
        .slice(0, MAX_PERSON_IDS),
    ),
  ];
  return {
    name: name.length <= MAX_NAME_CHARS && name.search(LONE_SURROGATE) < 0 ? name : "",
    narrates: params.roles.includes("narrator"),
    amazon: ids("audible", /^[A-Za-z0-9]{10}$/),
    openLibrary: ids("openlibrary", /^[Oo][Ll]\d{1,12}[Aa]$/),
    works: planItems({ identifiers: params.workIdentifiers, languages: params.languages }),
  };
}

/**
 * The ways a name's initials may be written: as given, spaced
 * (`P. J. Ochlan`) and closed up (`P.J. Ochlan`).
 *
 * @param name - The planned name.
 * @returns The distinct spellings, as given first.
 */
export function spellings(name: string): string[] {
  const spaced = name.replace(/(\p{Lu}\.)(?=\p{L})/gu, "$1 ");
  const closed = name.replace(/(\p{Lu}\.) (?=\p{Lu}\.)/gu, "$1");
  return [...new Set([name, spaced, closed])];
}

/**
 * A SPARQL string literal. JSON's escapes are all SPARQL escapes too, so no
 * name can end the literal.
 *
 * @param value - Any well-formed text.
 * @returns The quoted literal.
 */
function literal(value: string): string {
  return JSON.stringify(value);
}

/**
 * The Wikidata Query Service URL that finds the person every way the plan
 * allows, in one request. Each row says how it was found (`id`, `work` or
 * `name`), the person and, for names, one occupation.
 *
 * @param plan - The call's plan.
 * @returns The URL, or `undefined` when the plan has no way to find anyone.
 */
export function personQueryUrl(plan: PersonPlan): string | undefined {
  const values = (list: readonly string[]): string => list.map(literal).join(" ");
  const ways: string[] = [];
  const ids: [string, string[]][] = [
    ["P4862", plan.amazon],
    ["P648", plan.openLibrary],
  ];
  for (const [property, list] of ids) {
    if (list.length === 0) continue;
    ways.push(`{ VALUES ?v { ${values(list)} } ?p wdt:${property} ?v . BIND("id" AS ?how) }`);
  }
  if (plan.name !== "") {
    const { p212, p957 } = isbnForms(plan.works);
    const works = (
      [
        ["P648", plan.works.openLibrary],
        ["P212", p212],
        ["P957", p957],
      ] as [string, string[]][]
    )
      .filter(([, list]) => list.length > 0)
      .map(([property, list]) => `{ VALUES ?v { ${values(list)} } ?w wdt:${property} ?v . }`);
    if (works.length > 0) {
      // Initials may be spaced or not, so dots and spaces do not count.
      const bare = (text: string): string => `REPLACE(LCASE(${text}), "[. ]", "")`;
      ways.push(
        `{ ${works.join(" UNION ")} ?w wdt:P629?/(wdt:P50|wdt:P2438) ?p . ?p rdfs:label ?l . ` +
          `FILTER(${bare("STR(?l)")} = ${bare(literal(plan.name))}) BIND("work" AS ?how) }`,
      );
    }
    if (plan.narrates) {
      // `mul` labels hold for every language and replace most others.
      const tags = [...new Set(["mul", "en", ...plan.works.languages])];
      const labels = spellings(plan.name).flatMap((s) => tags.map((tag) => `${literal(s)}@${tag}`));
      ways.push(
        `{ VALUES ?l { ${labels.join(" ")} } ?p rdfs:label ?l ; wdt:P31 wd:Q5 . ` +
          `OPTIONAL { ?p wdt:P106 ?occ } BIND("name" AS ?how) }`,
      );
    }
  }
  if (ways.length === 0) return undefined;
  const sparql = `SELECT DISTINCT ?how ?p ?occ WHERE { ${ways.join(" UNION ")} } LIMIT ${MAX_ROWS}`;
  const query = new URLSearchParams({ query: sparql, format: "json" });
  return `${WIKIDATA_SPARQL}?${query.toString()}`;
}

/** The prefix of an item's URI in a Query Service answer. */
const ENTITY_URI = "http://www.wikidata.org/entity/";

/**
 * The item id a Query Service cell names.
 *
 * @param cell - One binding of a row (untrusted).
 * @returns The id, or `undefined`.
 */
function itemOf(cell: unknown): string | undefined {
  const uri = isObject(cell) ? cell["value"] : undefined;
  if (typeof uri !== "string" || !uri.startsWith(ENTITY_URI)) return undefined;
  const id = uri.slice(ENTITY_URI.length);
  return isItemId(id) ? id : undefined;
}

/**
 * The one person a query answer leaves, by the most certain way that found
 * anyone (see the module docs).
 *
 * @param body - The parsed SPARQL JSON answer (untrusted).
 * @returns The person's item id, or `undefined` when nobody, or more than
 *   one person, is left.
 */
export function personFromQuery(body: unknown): string | undefined {
  if (!isObject(body) || !isObject(body["results"])) return undefined;
  const rows = body["results"]["bindings"];
  if (!Array.isArray(rows)) return undefined;
  const byId = new Set<string>();
  const byWork = new Set<string>();
  const byName = new Map<string, Set<string>>();
  for (const row of rows.slice(0, MAX_ROWS)) {
    if (!isObject(row)) continue;
    const person = itemOf(row["p"]);
    const how = isObject(row["how"]) ? row["how"]["value"] : undefined;
    if (person === undefined) continue;
    if (how === "id") byId.add(person);
    else if (how === "work") byWork.add(person);
    else if (how === "name") {
      const occupations = byName.get(person) ?? new Set<string>();
      const occupation = itemOf(row["occ"]);
      if (occupation !== undefined) occupations.add(occupation);
      byName.set(person, occupations);
    }
  }
  if (byId.size > 0) return only(byId);
  if (byWork.size > 0) return only(byWork);
  // A full answer may have cut off a namesake.
  if (rows.length >= MAX_ROWS) return undefined;
  for (const occupation of NARRATING) {
    const people = [...byName].filter(([, held]) => held.has(occupation)).map(([id]) => id);
    if (people.length > 0) return only(people);
  }
  const [sole, ...others] = [...byName];
  if (sole === undefined || others.length > 0) return undefined;
  return ACTING.some((occupation) => sole[1].has(occupation)) ? sole[0] : undefined;
}

/**
 * The only entry of a collection.
 *
 * @param entries - Any collection.
 * @returns Its entry when it holds exactly one.
 */
function only(entries: Iterable<string>): string | undefined {
  const [first, ...rest] = [...entries];
  return rest.length === 0 ? first : undefined;
}

/** What a person's Wikidata item says that a biography and picture need. */
export interface PersonFacts {
  /** Wikipedia article titles in the wanted languages, most preferred first. */
  articles: { lang: string; title: string }[];
  /** Name of their picture's file on Wikimedia Commons (P18). */
  picture: string | undefined;
}

/**
 * The person's articles and picture in a `wbgetentities` answer.
 *
 * @param body - The parsed answer (untrusted).
 * @param id - The person's item id.
 * @param languages - Wanted Wikipedia languages, most preferred first.
 * @returns The facts, or `undefined` when the answer lacks the item.
 * @throws {ProviderFailure} When the answer is an API error.
 */
export function personFacts(
  body: unknown,
  id: string,
  languages: readonly string[],
): PersonFacts | undefined {
  checkApiError(body);
  if (!isObject(body) || !isObject(body["entities"])) return undefined;
  const entity = body["entities"][id];
  if (!isObject(entity) || "missing" in entity) return undefined;
  const sitelinks = isObject(entity["sitelinks"]) ? entity["sitelinks"] : {};
  const articles: PersonFacts["articles"] = [];
  for (const lang of languages) {
    const link = sitelinks[`${lang}wiki`];
    const title = isObject(link) ? link["title"] : undefined;
    if (titleOk(title)) articles.push({ lang, title });
  }
  const claims = isObject(entity["claims"]) ? entity["claims"] : {};
  return { articles, picture: pictureFile(claims["P18"]) };
}

/**
 * The file an item's picture statements prefer: the first ranked
 * `preferred`, else the first not `deprecated`.
 *
 * @param statements - The item's P18 statements (untrusted).
 * @returns The file name, or `undefined`.
 */
function pictureFile(statements: unknown): string | undefined {
  if (!Array.isArray(statements)) return undefined;
  let found: string | undefined;
  for (const statement of statements) {
    if (!isObject(statement) || statement["rank"] === "deprecated") continue;
    const snak = isObject(statement["mainsnak"]) ? statement["mainsnak"] : {};
    const file = isObject(snak["datavalue"]) ? snak["datavalue"]["value"] : undefined;
    if (!titleOk(file)) continue;
    if (statement["rank"] === "preferred") return file;
    found ??= file;
  }
  return found;
}

/**
 * The URL reading one article's introduction, revision and page URL.
 *
 * @param lang - The article's language.
 * @param title - The article's title.
 * @returns The action API URL on that language's Wikipedia.
 */
export function introductionUrl(lang: string, title: string): string {
  const query = new URLSearchParams({
    action: "query",
    format: "json",
    formatversion: "2",
    prop: "extracts|revisions|info",
    exintro: "1",
    explaintext: "1",
    rvprop: "ids",
    inprop: "url",
    redirects: "1",
    titles: title,
    maxlag: "5",
  });
  return `https://${lang}.wikipedia.org/w/api.php?${query.toString()}`;
}

/** Size of `value` in UTF-8 bytes. */
function bytes(value: string): number {
  return new TextEncoder().encode(value).length;
}

/**
 * The biography an article's introduction gives, cut at a paragraph end to
 * {@link MAX_BIOGRAPHY_BYTES}.
 *
 * @param lang - The article's language.
 * @param article - The article, its text holding only the introduction.
 * @returns The biography, or `undefined` when the introduction is empty.
 */
export function biographyOf(lang: string, article: Article): PersonBiography | undefined {
  const text = plainParagraphs(article.extract.split(/\r?\n/), MAX_BIOGRAPHY_BYTES);
  const sourceUrl = permalink(lang, article);
  if (text === "" || bytes(sourceUrl) > MAX_PERSON_FIELD_BYTES) return undefined;
  return {
    language: lang,
    text,
    sourceName: "Wikipedia",
    sourceUrl,
    revision: article.revision,
    licence: LICENCE,
  };
}

/**
 * The URL reading a Commons file's scaled address, author and licence.
 *
 * @param file - The file's name.
 * @returns The action API URL on Wikimedia Commons.
 */
export function pictureUrl(file: string): string {
  const query = new URLSearchParams({
    action: "query",
    format: "json",
    formatversion: "2",
    prop: "imageinfo",
    iiprop: "url|extmetadata",
    iiurlwidth: String(PICTURE_WIDTH),
    iiextmetadatafilter: "Artist|LicenseShortName",
    iiextmetadatalanguage: "en",
    redirects: "1",
    titles: `File:${file}`,
    maxlag: "5",
  });
  return `${COMMONS_API}?${query.toString()}`;
}

/** Longest credit read, in UTF-16 code units of HTML; real ones are far shorter. */
export const MAX_HTML_CHARS = 16_384;

/** Entities Commons' credit lines use, by name. */
const ENTITIES: Readonly<Record<string, string>> = {
  amp: "&",
  lt: "<",
  gt: ">",
  quot: '"',
  apos: "'",
  nbsp: " ",
};

/**
 * The words of an HTML fragment as one line of plain text. The host shows it
 * as text, never as markup, so this only makes it readable.
 *
 * @param html - The fragment (untrusted).
 * @param max - Longest result, in UTF-8 bytes.
 * @returns The line, or `undefined` when nothing is left or it is too long.
 */
export function lineOf(html: unknown, max: number): string | undefined {
  if (typeof html !== "string" || html.length > MAX_HTML_CHARS) return undefined;
  const line = html
    .replace(/<(style|script)\b[^>]*>[^]*?<\/\1\s*>/gi, " ")
    .replace(/<\/?[a-zA-Z][^>]*>/g, " ")
    .replace(/&(?:#(\d{1,7})|#[xX]([0-9a-fA-F]{1,6})|([a-z]{2,6}));/g, (whole, dec, hex, name) => {
      if (name !== undefined) return ENTITIES[String(name)] ?? String(whole);
      const code = dec !== undefined ? Number(dec) : Number.parseInt(String(hex), 16);
      return code <= 0x10ffff ? String.fromCodePoint(code) : "";
    })
    .replace(/[\p{Cc}\s]+/gu, " ")
    .replace(LONE_SURROGATE, "\uFFFD")
    .trim();
  return line !== "" && bytes(line) <= max ? line : undefined;
}

/**
 * An address on `host` the ABI accepts.
 *
 * @param value - Untrusted JSON value.
 * @param host - The only host allowed.
 * @returns The address, normalised, or `undefined`.
 */
function addressOn(value: unknown, host: string): string | undefined {
  if (typeof value !== "string" || !URL.canParse(value)) return undefined;
  const url = new URL(value);
  if (url.protocol !== "https:" || url.host !== host || url.username !== "") return undefined;
  return bytes(url.href) <= MAX_PERSON_FIELD_BYTES ? url.href : undefined;
}

/**
 * The picture in a Commons `imageinfo` answer.
 *
 * @param body - The parsed answer (untrusted).
 * @returns The picture with its credit, or `undefined` when the file is
 *   missing or has no address on Commons' image host.
 * @throws {ProviderFailure} When the answer is an API error.
 */
export function pictureFromQuery(body: unknown): PersonPicture | undefined {
  checkApiError(body);
  if (!isObject(body) || !isObject(body["query"])) return undefined;
  const pages = body["query"]["pages"];
  if (!Array.isArray(pages)) return undefined;
  for (const page of pages) {
    const infos = isObject(page) ? page["imageinfo"] : undefined;
    const info: unknown = Array.isArray(infos) ? infos[0] : undefined;
    if (!isObject(info)) continue;
    const imageUrl = addressOn(info["thumburl"] ?? info["url"], COMMONS_IMAGES);
    if (imageUrl === undefined) continue;
    const picture: PersonPicture = { imageUrl, sourceName: "Wikimedia Commons" };
    const sourceUrl = addressOn(info["descriptionurl"], "commons.wikimedia.org");
    if (sourceUrl !== undefined) picture.sourceUrl = sourceUrl;
    const metadata = isObject(info["extmetadata"]) ? info["extmetadata"] : {};
    const entry = (key: string, max: number): string | undefined => {
      const value = metadata[key];
      return lineOf(isObject(value) ? value["value"] : undefined, max);
    };
    const credit = entry("Artist", MAX_PERSON_FIELD_BYTES);
    if (credit !== undefined) picture.credit = credit;
    const licence = entry("LicenseShortName", MAX_LABEL_BYTES);
    if (licence !== undefined) picture.licence = licence;
    return picture;
  }
  return undefined;
}
