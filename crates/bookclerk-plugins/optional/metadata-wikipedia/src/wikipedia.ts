/**
 * Pure planning and mapping for the Wikipedia passage provider: which
 * Wikidata and Wikipedia requests one `passages` call makes, and how their
 * JSON answers become passages. No I/O happens here, so the unit tests and
 * the fuzz test drive exactly what the isolate runs.
 *
 * The route from a work to its plot summary never uses a title:
 *
 * 1. Wikidata items whose Open Library id (P648) is one of the work's Open
 *    Library work or edition ids, or, failing that, whose ISBN-13 (P212)
 *    or ISBN-10 (P957) is one of its ISBNs.
 * 2. When an item is an edition, the work it is an edition of (P629).
 * 3. The work item's Wikipedia sitelinks in the wanted languages.
 * 4. Each article's plot section, as plain text.
 */

import type {
  Identifier,
  MetadataPassage,
  MetadataPassagesParams,
} from "@bookclerk/plugin-sdk/workerd";

/** The Wikidata API every item request goes to. */
export const WIKIDATA_API = "https://www.wikidata.org/w/api.php";

/**
 * The Wikidata Query Service, asked once for items by ISBN: the API's
 * search caps a query at 300 characters, too short for every hyphenation
 * of even one ISBN, while a SPARQL `VALUES` list holds all of them.
 */
export const WIKIDATA_SPARQL = "https://query.wikidata.org/sparql";

/** Open Library ids searched for at most per call (one search). */
export const MAX_OL_IDS = 8;

/** ISBNs searched for at most per call (one query), only when no Open Library id matched. */
export const MAX_ISBNS = 3;

/** Items read at most per `wbgetentities` request (the API allows 50). */
export const MAX_ITEMS = 10;

/** Articles read at most per call: one per wanted language. */
export const MAX_ARTICLES = 3;

/** Longest passage text, in UTF-8 bytes (the ABI's `maxPassageBytes`). */
export const MAX_PASSAGE_BYTES = 65_536;

/** Longest source URL, title or revision, in UTF-8 bytes (the ABI's `maxPassageFieldBytes`). */
export const MAX_FIELD_BYTES = 2_048;

/** Shortest plot section kept, in characters: a stub says nothing a model can use. */
export const MIN_PLOT_CHARS = 200;

/** Licence of Wikipedia's text. */
export const LICENCE = "CC-BY-SA-4.0";

/**
 * Section headings that hold a plot summary, by language. Compared after
 * lower-casing and trimming.
 */
export const PLOT_HEADINGS: Readonly<Record<string, readonly string[]>> = {
  en: ["plot", "plot summary", "synopsis", "summary", "plot overview", "story", "storyline"],
  de: ["handlung", "inhalt", "inhaltsangabe", "zusammenfassung"],
  fr: ["résumé", "intrigue", "synopsis", "histoire", "argument"],
  es: ["argumento", "sinopsis", "trama", "resumen"],
  it: ["trama", "sinossi"],
  nl: ["verhaal", "inhoud", "plot", "samenvatting"],
  pt: ["enredo", "sinopse", "trama", "resumo"],
  sv: ["handling", "handlingen", "sammanfattning"],
  da: ["handling", "handlingen", "resumé"],
  nb: ["handling", "handlingen", "sammendrag"],
  fi: ["juoni", "tiivistelmä"],
  pl: ["fabuła", "treść", "streszczenie"],
  cs: ["děj", "obsah"],
  ru: ["сюжет", "содержание"],
  uk: ["сюжет", "зміст"],
  ja: ["あらすじ", "ストーリー"],
  zh: ["情节", "劇情", "剧情", "故事"],
};

/** A failure the entrypoint turns into a `PluginError` with the same code. */
export class ProviderFailure extends Error {
  /** `PluginErrorCode` wire string (`invalid_params`, `unavailable`, ...). */
  readonly code: "invalid_params" | "unavailable" | "rate_limited";

  /** How long Wikimedia asked to be left alone, for `rate_limited`. */
  readonly retryAfterMs: number | undefined;

  /**
   * Creates a failure.
   *
   * @param code - `PluginErrorCode` wire string the host receives.
   * @param message - Operator-facing explanation; never holds a secret.
   * @param retryAfterMs - For `rate_limited`, the wait Wikimedia asked for.
   */
  constructor(
    code: "invalid_params" | "unavailable" | "rate_limited",
    message: string,
    retryAfterMs?: number,
  ) {
    super(message);
    this.name = "ProviderFailure";
    this.code = code;
    this.retryAfterMs = retryAfterMs;
  }
}

/** Longest `Retry-After` honoured, in milliseconds (the ABI's cap, five minutes). */
export const MAX_RETRY_AFTER_MS = 300_000;

/** Wait assumed when Wikimedia answers 429 without `Retry-After`, as its policy asks. */
export const DEFAULT_RETRY_AFTER_MS = 5_000;

/**
 * Reads a `Retry-After` header: delay seconds or an HTTP date.
 *
 * @param value - The header value, when sent.
 * @param now - Current time in milliseconds since the epoch.
 * @returns The wait in milliseconds, capped at {@link MAX_RETRY_AFTER_MS};
 *   {@link DEFAULT_RETRY_AFTER_MS} when the header is absent or unreadable.
 */
export function retryAfterMs(value: string | null, now: number): number {
  if (value === null) return DEFAULT_RETRY_AFTER_MS;
  const trimmed = value.trim();
  let wait: number;
  if (/^\d{1,10}$/.test(trimmed)) {
    wait = Number(trimmed) * 1000;
  } else {
    const at = Date.parse(trimmed);
    if (!Number.isFinite(at)) return DEFAULT_RETRY_AFTER_MS;
    wait = Math.max(0, at - now);
  }
  return Math.min(wait, MAX_RETRY_AFTER_MS);
}

/**
 * Builds the `User-Agent` Wikimedia's API policy asks for: client name,
 * version and contact.
 *
 * @param version - Plugin version from `plugin.toml`.
 * @param contactEmail - Operator contact address from the `contact_email`
 *   setting, when set and plausible.
 * @returns The header value.
 */
export function userAgent(version: string, contactEmail: unknown): string {
  const email = typeof contactEmail === "string" ? contactEmail.trim() : "";
  // Printable ASCII only: a header value cannot carry other characters, and
  // a parenthesis or similar would break the header's comment.
  const ok = /^[!-~]+$/.test(email) && /^[^@()<>,;:"\\[\]]+@[^@()<>,;:"\\[\]]+$/.test(email);
  const contact = ok ? `${email}; ` : "";
  return `Bookclerk-Wikipedia/${version} (${contact}https://bookclerk.app)`;
}

/** What one call asks Wikidata for. */
export interface ItemPlan {
  /** Open Library ids (`OL…W`, `OL…M`), upper-cased, at most {@link MAX_OL_IDS}. */
  openLibrary: string[];
  /** ISBN-13s, digits only, at most {@link MAX_ISBNS}, in the host's order. */
  isbns: string[];
  /** Wanted Wikipedia languages (primary subtags, lower-case), most preferred first. */
  languages: string[];
}

/**
 * The digits of an ISBN as ISBN-13, or `undefined` when it is not a valid
 * ISBN-10 or ISBN-13 (checksum included).
 *
 * @param value - The identifier as the host sent it.
 * @returns Thirteen digits, or `undefined`.
 */
export function isbn13(value: string): string | undefined {
  const raw = value.replace(/[\s-]/g, "").toUpperCase();
  if (/^\d{13}$/.test(raw)) {
    let sum = 0;
    for (let i = 0; i < 12; i++) sum += Number(raw[i]) * (i % 2 === 0 ? 1 : 3);
    return (10 - (sum % 10)) % 10 === Number(raw[12]) ? raw : undefined;
  }
  if (/^\d{9}[\dX]$/.test(raw)) {
    let sum = 0;
    for (let i = 0; i < 10; i++) {
      const digit = raw[i] === "X" ? 10 : Number(raw[i]);
      sum += digit * (10 - i);
    }
    if (sum % 11 !== 0) return undefined;
    const body = `978${raw.slice(0, 9)}`;
    let total = 0;
    for (let i = 0; i < 12; i++) total += Number(body[i]) * (i % 2 === 0 ? 1 : 3);
    return `${body}${(10 - (total % 10)) % 10}`;
  }
  return undefined;
}

/**
 * The primary subtag of a language tag, lower-cased, when it is two or
 * three ASCII letters (the Wikipedia edition's code).
 *
 * @param tag - A language tag such as `en-GB`.
 * @returns `en`, or `undefined` for a tag that names no edition.
 */
export function wikiLanguage(tag: string): string | undefined {
  const primary = tag.split(/[-_]/)[0]?.toLowerCase() ?? "";
  return /^[a-z]{2,3}$/.test(primary) ? primary : undefined;
}

/**
 * Plans one call: which ids to look for and in which languages.
 *
 * @param params - The host's request.
 * @returns The plan; with no usable identifier its id lists are empty.
 */
export function planItems(params: MetadataPassagesParams): ItemPlan {
  const openLibrary: string[] = [];
  const isbns: string[] = [];
  const add = (list: string[], value: string, max: number): void => {
    if (list.length < max && !list.includes(value)) list.push(value);
  };
  for (const id of params.identifiers as readonly Identifier[]) {
    const value = String(id.value ?? "").trim();
    if (id.scheme === "openLibraryWork" && /^OL\d{1,12}W$/i.test(value)) {
      add(openLibrary, value.toUpperCase(), MAX_OL_IDS);
    } else if (id.scheme === "openLibraryEdition" && /^OL\d{1,12}M$/i.test(value)) {
      add(openLibrary, value.toUpperCase(), MAX_OL_IDS);
    } else if (id.scheme === "isbn") {
      const isbn = isbn13(value);
      if (isbn !== undefined) add(isbns, isbn, MAX_ISBNS);
    }
  }
  const languages: string[] = [];
  for (const tag of params.languages) {
    const lang = wikiLanguage(tag);
    if (lang !== undefined && languages.length < MAX_ARTICLES && !languages.includes(lang)) {
      languages.push(lang);
    }
  }
  if (params.languages.length === 0) languages.push("en");
  return { openLibrary, isbns, languages };
}

/**
 * Every way to hyphenate an ISBN-13 that Wikidata may store: prefix, group
 * of 1 to 5 digits, publisher and title of at least one digit each, check
 * digit. Wikidata keeps ISBNs hyphenated, and its search matches a
 * statement's value exactly, so all 25 forms are asked in one search
 * instead of shipping the ISBN range table.
 *
 * @param isbn - Thirteen digits.
 * @returns The hyphenated forms.
 */
export function hyphenations(isbn: string): string[] {
  return splits(isbn.slice(3, 12)).map(
    (middle) => `${isbn.slice(0, 3)}-${middle}-${isbn.slice(12)}`,
  );
}

/**
 * Every split of nine digits into group (1 to 5 digits), publisher and
 * title (at least one digit each), joined by hyphens.
 *
 * @param middle - The nine digits between prefix and check digit.
 * @returns The 25 splits.
 */
function splits(middle: string): string[] {
  const out: string[] = [];
  for (let group = 1; group <= 5; group++) {
    for (let publisher = 1; group + publisher < middle.length; publisher++) {
      const a = middle.slice(0, group);
      const b = middle.slice(group, group + publisher);
      const c = middle.slice(group + publisher);
      out.push(`${a}-${b}-${c}`);
    }
  }
  return out;
}

/**
 * The ISBN-10 of a `978` ISBN-13, which Wikidata may hold instead (P957).
 *
 * @param isbn - Thirteen digits.
 * @returns Ten characters (the last may be `X`), or `undefined` for a
 *   `979` ISBN, which has no ISBN-10.
 */
export function isbn10(isbn: string): string | undefined {
  if (!isbn.startsWith("978")) return undefined;
  const body = isbn.slice(3, 12);
  let sum = 0;
  for (let i = 0; i < 9; i++) sum += Number(body[i]) * (10 - i);
  const check = (11 - (sum % 11)) % 11;
  return `${body}${check === 10 ? "X" : String(check)}`;
}

/**
 * Every hyphenation of an ISBN-10 that Wikidata may store, as
 * {@link hyphenations} does for ISBN-13.
 *
 * @param isbn - Ten characters.
 * @returns The 25 hyphenated forms.
 */
export function hyphenations10(isbn: string): string[] {
  return splits(isbn.slice(0, 9)).map((middle) => `${middle}-${isbn.slice(9)}`);
}

/**
 * The Wikidata search URL for items holding any of `statements`
 * (`P648=OL…W` and the like), with the API's etiquette parameters.
 *
 * @param statements - `Pnnn=value` pairs, none holding `|` or a space.
 * @returns The URL.
 */
export function statementSearchUrl(statements: readonly string[]): string {
  const query = new URLSearchParams({
    action: "query",
    format: "json",
    formatversion: "2",
    list: "search",
    srsearch: `haswbstatement:${statements.join("|")}`,
    srlimit: String(MAX_ITEMS),
    srprop: "",
    srnamespace: "0",
    maxlag: "5",
  });
  return `${WIKIDATA_API}?${query.toString()}`;
}

/**
 * The search URL for items whose Open Library id is in the plan.
 *
 * @param plan - The call's plan.
 * @returns The URL, or `undefined` when the plan has no Open Library id.
 */
export function openLibrarySearchUrl(plan: ItemPlan): string | undefined {
  if (plan.openLibrary.length === 0) return undefined;
  return statementSearchUrl(plan.openLibrary.map((id) => `P648=${id}`));
}

/**
 * Every stored form of the plan's ISBNs, mapped to the ISBN's place in
 * the plan: ISBN-13 forms (P212) and ISBN-10 forms (P957).
 *
 * @param plan - The call's plan.
 * @returns The forms of each statement, and each form's rank.
 */
export function isbnForms(plan: ItemPlan): {
  p212: string[];
  p957: string[];
  rank: Map<string, number>;
} {
  const p212: string[] = [];
  const p957: string[] = [];
  const rank = new Map<string, number>();
  plan.isbns.forEach((isbn, index) => {
    for (const form of hyphenations(isbn)) {
      p212.push(form);
      rank.set(form, index);
    }
    const ten = isbn10(isbn);
    for (const form of ten === undefined ? [] : hyphenations10(ten)) {
      p957.push(form);
      rank.set(form, index);
    }
  });
  return { p212, p957, rank };
}

/**
 * The Wikidata Query Service URL for items whose ISBN-13 or ISBN-10 is one
 * of the plan's, in any hyphenation. The forms hold only digits, `X` and
 * hyphens, so they are quoted as they are.
 *
 * @param plan - The call's plan.
 * @returns The URL, or `undefined` when the plan has no ISBN.
 */
export function isbnQueryUrl(plan: ItemPlan): string | undefined {
  if (plan.isbns.length === 0) return undefined;
  const { p212, p957 } = isbnForms(plan);
  const values = (forms: readonly string[]): string => forms.map((f) => `"${f}"`).join(" ");
  const branches = [`{ VALUES ?isbn { ${values(p212)} } ?item wdt:P212 ?isbn . }`];
  if (p957.length > 0) branches.push(`{ VALUES ?isbn { ${values(p957)} } ?item wdt:P957 ?isbn . }`);
  const sparql = `SELECT ?item ?isbn WHERE { ${branches.join(" UNION ")} } LIMIT ${MAX_ITEMS * 4}`;
  const query = new URLSearchParams({ query: sparql, format: "json" });
  return `${WIKIDATA_SPARQL}?${query.toString()}`;
}

/** The prefix of an item's URI in a Query Service answer. */
const ENTITY_URI = "http://www.wikidata.org/entity/";

/**
 * The item ids a Query Service answer found, ordered by the plan's ISBN
 * order (an item found by the first ISBN first).
 *
 * @param body - The parsed SPARQL JSON answer (untrusted).
 * @param plan - The call's plan.
 * @returns At most {@link MAX_ITEMS} distinct item ids.
 */
export function itemsFromIsbnQuery(body: unknown, plan: ItemPlan): string[] {
  if (!isObject(body) || !isObject(body["results"])) return [];
  const bindings = body["results"]["bindings"];
  if (!Array.isArray(bindings)) return [];
  const { rank } = isbnForms(plan);
  const hits: { id: string; rank: number; at: number }[] = [];
  bindings.forEach((binding: unknown, at) => {
    if (!isObject(binding) || !isObject(binding["item"]) || !isObject(binding["isbn"])) return;
    const uri = binding["item"]["value"];
    const form = binding["isbn"]["value"];
    if (typeof uri !== "string" || !uri.startsWith(ENTITY_URI) || typeof form !== "string") return;
    const id = uri.slice(ENTITY_URI.length);
    const place = rank.get(form);
    if (isItemId(id) && place !== undefined) hits.push({ id, rank: place, at });
  });
  hits.sort((a, b) => a.rank - b.rank || a.at - b.at);
  const out: string[] = [];
  for (const hit of hits) {
    if (!out.includes(hit.id)) out.push(hit.id);
    if (out.length >= MAX_ITEMS) break;
  }
  return out;
}

/** Whether `value` is a Wikidata item id (`Q42`). */
export function isItemId(value: unknown): value is string {
  return typeof value === "string" && /^Q\d{1,12}$/.test(value);
}

/** Whether `value` is a plain JSON object. */
export function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Throws the failure an action API `error` member means, when there is one.
 *
 * @param body - A parsed action API answer.
 * @throws {ProviderFailure} `rate_limited` for `maxlag` or `ratelimited`,
 *   `unavailable` for any other error.
 */
export function checkApiError(body: unknown): void {
  if (!isObject(body) || !isObject(body["error"])) return;
  const code = String(body["error"]["code"] ?? "");
  if (code === "maxlag" || code === "ratelimited") {
    throw new ProviderFailure(
      "rate_limited",
      `Wikimedia asked for fewer requests (${code})`,
      DEFAULT_RETRY_AFTER_MS,
    );
  }
  throw new ProviderFailure("unavailable", `Wikimedia answered an error (${code.slice(0, 64)})`);
}

/**
 * The item ids a Wikidata search found, in its order.
 *
 * @param body - The parsed search answer (untrusted).
 * @returns At most {@link MAX_ITEMS} distinct item ids.
 * @throws {ProviderFailure} When the answer is an API error.
 */
export function itemsFromSearch(body: unknown): string[] {
  checkApiError(body);
  if (!isObject(body) || !isObject(body["query"])) return [];
  const hits = body["query"]["search"];
  if (!Array.isArray(hits)) return [];
  const out: string[] = [];
  for (const hit of hits) {
    const title = isObject(hit) ? hit["title"] : undefined;
    if (isItemId(title) && !out.includes(title)) out.push(title);
    if (out.length >= MAX_ITEMS) break;
  }
  return out;
}

/**
 * The `wbgetentities` URL reading the claims and Wikipedia sitelinks of
 * `ids`.
 *
 * @param ids - Item ids, at most {@link MAX_ITEMS}.
 * @param languages - Wanted Wikipedia languages.
 * @returns The URL.
 */
export function entitiesUrl(ids: readonly string[], languages: readonly string[]): string {
  const query = new URLSearchParams({
    action: "wbgetentities",
    format: "json",
    ids: ids.slice(0, MAX_ITEMS).join("|"),
    props: "claims|sitelinks",
    sitefilter: languages.map((lang) => `${lang}wiki`).join("|"),
    maxlag: "5",
  });
  return `${WIKIDATA_API}?${query.toString()}`;
}

/** What one Wikidata item says that the route needs. */
export interface ItemFacts {
  /** The item id. */
  id: string;
  /** Works this item is an edition or translation of (P629). */
  editionOf: string[];
  /** Wikipedia article titles by language. */
  articles: Map<string, string>;
}

/**
 * The item ids an item's statements of `property` point at.
 *
 * @param claims - The item's `claims` object (untrusted).
 * @param property - A property id such as `P629`.
 * @returns Distinct item ids, at most {@link MAX_ITEMS}.
 */
function itemValues(claims: Record<string, unknown>, property: string): string[] {
  const statements = claims[property];
  if (!Array.isArray(statements)) return [];
  const out: string[] = [];
  for (const statement of statements) {
    if (!isObject(statement) || !isObject(statement["mainsnak"])) continue;
    const value = statement["mainsnak"]["datavalue"];
    const inner = isObject(value) ? value["value"] : undefined;
    const id = isObject(inner) ? inner["id"] : undefined;
    if (isItemId(id) && !out.includes(id)) out.push(id);
    if (out.length >= MAX_ITEMS) break;
  }
  return out;
}

/**
 * Whether `title` can be an article title: 1 to 255 characters with no
 * control characters and none of MediaWiki's forbidden title characters.
 *
 * @param title - A sitelink title (untrusted).
 */
export function titleOk(title: unknown): title is string {
  return (
    typeof title === "string" &&
    title.trim().length > 0 &&
    title.length <= 255 &&
    !/[\p{Cc}#<>[\]{}|]/u.test(title)
  );
}

/**
 * The facts of every item in a `wbgetentities` answer.
 *
 * @param body - The parsed answer (untrusted).
 * @param languages - Wanted Wikipedia languages.
 * @returns Facts by item id; items the answer marks missing are left out.
 * @throws {ProviderFailure} When the answer is an API error.
 */
export function factsFromEntities(
  body: unknown,
  languages: readonly string[],
): Map<string, ItemFacts> {
  checkApiError(body);
  const out = new Map<string, ItemFacts>();
  if (!isObject(body) || !isObject(body["entities"])) return out;
  for (const [key, entity] of Object.entries(body["entities"])) {
    if (out.size >= MAX_ITEMS) break;
    if (!isItemId(key) || !isObject(entity) || "missing" in entity) continue;
    const claims = isObject(entity["claims"]) ? entity["claims"] : {};
    const sitelinks = isObject(entity["sitelinks"]) ? entity["sitelinks"] : {};
    const articles = new Map<string, string>();
    for (const lang of languages) {
      const link = sitelinks[`${lang}wiki`];
      const title = isObject(link) ? link["title"] : undefined;
      if (titleOk(title)) articles.set(lang, title);
    }
    out.set(key, { id: key, editionOf: itemValues(claims, "P629"), articles });
  }
  return out;
}

/**
 * The works whose articles to read, best first: the found items that are
 * works themselves and the works the found editions belong to, in the
 * order the search found them.
 *
 * @param found - Item ids the search found, in its order.
 * @param facts - Facts of the found items.
 * @returns Work item ids, and those not yet read.
 */
export function workItems(
  found: readonly string[],
  facts: ReadonlyMap<string, ItemFacts>,
): { works: string[]; unread: string[] } {
  const works: string[] = [];
  for (const id of found) {
    const item = facts.get(id);
    if (item === undefined) continue;
    const targets = item.editionOf.length > 0 ? item.editionOf : [id];
    for (const target of targets) {
      if (!works.includes(target) && works.length < MAX_ITEMS) works.push(target);
    }
  }
  return { works, unread: works.filter((id) => !facts.has(id)) };
}

/** One article to read. */
export interface ArticlePick {
  /** Wikipedia language. */
  lang: string;
  /** Article title. */
  title: string;
}

/**
 * The article to read in each wanted language: the first work that has
 * one in that language.
 *
 * @param works - Work item ids, best first.
 * @param facts - Facts of those items.
 * @param languages - Wanted languages, most preferred first.
 * @returns One article per language that has one, in language order.
 */
export function pickArticles(
  works: readonly string[],
  facts: ReadonlyMap<string, ItemFacts>,
  languages: readonly string[],
): ArticlePick[] {
  const out: ArticlePick[] = [];
  for (const lang of languages) {
    for (const id of works) {
      const title = facts.get(id)?.articles.get(lang);
      if (title !== undefined) {
        out.push({ lang, title });
        break;
      }
    }
  }
  return out.slice(0, MAX_ARTICLES);
}

/**
 * The URL reading one article's plain text, revision and page URL.
 *
 * @param pick - The article.
 * @returns The action API URL on that language's Wikipedia.
 */
export function articleUrl(pick: ArticlePick): string {
  const query = new URLSearchParams({
    action: "query",
    format: "json",
    formatversion: "2",
    prop: "extracts|revisions|info",
    explaintext: "1",
    exsectionformat: "wiki",
    rvprop: "ids",
    inprop: "url",
    redirects: "1",
    titles: pick.title,
    maxlag: "5",
  });
  return `https://${pick.lang}.wikipedia.org/w/api.php?${query.toString()}`;
}

/** What an article answer says. */
export interface Article {
  /** Page title after redirects. */
  title: string;
  /** Revision id the text is from. */
  revision: string;
  /** The whole article as plain text with `== Heading ==` lines. */
  extract: string;
}

/**
 * The article in a `prop=extracts|revisions|info` answer.
 *
 * @param body - The parsed answer (untrusted).
 * @returns The article, or `undefined` when the page is missing or the
 *   answer lacks its text or revision.
 * @throws {ProviderFailure} When the answer is an API error.
 */
export function articleFromQuery(body: unknown): Article | undefined {
  checkApiError(body);
  if (!isObject(body) || !isObject(body["query"])) return undefined;
  const pages = body["query"]["pages"];
  if (!Array.isArray(pages)) return undefined;
  for (const page of pages) {
    if (!isObject(page) || "missing" in page || "invalid" in page) continue;
    const title = page["title"];
    const extract = page["extract"];
    const revisions = page["revisions"];
    const first = Array.isArray(revisions) ? revisions[0] : undefined;
    const revid = isObject(first) ? first["revid"] : undefined;
    if (
      !titleOk(title) ||
      typeof extract !== "string" ||
      typeof revid !== "number" ||
      !Number.isSafeInteger(revid) ||
      revid <= 0
    ) {
      continue;
    }
    return { title, revision: String(revid), extract };
  }
  return undefined;
}

/** A `== Heading ==` line of a plain-text extract: its level and text. */
const HEADING = /^(={2,6})\s*(.*?)\s*\1\s*$/;

/** Characters other than line breaks and tabs that a passage must not carry. */
const CONTROL = /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/g;

/** A UTF-16 surrogate with no partner. */
export const LONE_SURROGATE =
  /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g;

/**
 * Lines of plain text as paragraphs separated by one blank line, with
 * control characters and lone surrogates replaced, cut at a paragraph end to
 * stay within `max` bytes.
 *
 * @param lines - The lines (untrusted).
 * @param max - Longest result, in UTF-8 bytes.
 * @returns The text; empty when no paragraph is left.
 */
export function plainParagraphs(lines: readonly string[], max: number): string {
  const paragraphs = lines
    .map((line) => line.replace(LONE_SURROGATE, "\uFFFD").replace(CONTROL, " "))
    .join("\n")
    .split(/\n{2,}/)
    .map((p) => p.trim())
    .filter((p) => p.length > 0);
  const encoder = new TextEncoder();
  const kept: string[] = [];
  let size = 0;
  for (const paragraph of paragraphs) {
    const more = encoder.encode(paragraph).length + (kept.length > 0 ? 2 : 0);
    if (size + more > max) break;
    kept.push(paragraph);
    size += more;
  }
  return kept.join("\n\n");
}

/**
 * The plot section of an article's plain text: the body under the first
 * level-2 heading named as a plot in `lang`, with its subsections, up to
 * the next level-2 heading. Headings are dropped, paragraphs kept, and the
 * text is cut at a paragraph end to stay within {@link MAX_PASSAGE_BYTES}.
 *
 * @param extract - The article's plain text (untrusted).
 * @param lang - The article's language.
 * @returns The section's text, or `undefined` when the article has no plot
 *   section of at least {@link MIN_PLOT_CHARS} characters.
 */
export function plotSection(extract: string, lang: string): string | undefined {
  const names = PLOT_HEADINGS[lang] ?? PLOT_HEADINGS["en"] ?? [];
  const lines = extract.split(/\r?\n/);
  let inside = false;
  const body: string[] = [];
  for (const line of lines) {
    const heading = HEADING.exec(line);
    if (heading !== null) {
      const level = heading[1]?.length ?? 2;
      const name = (heading[2] ?? "").toLowerCase();
      if (level === 2) {
        if (inside) break;
        inside = names.includes(name);
      }
      continue;
    }
    if (inside) body.push(line);
  }
  const text = plainParagraphs(body, MAX_PASSAGE_BYTES);
  return text.length >= MIN_PLOT_CHARS ? text : undefined;
}

/**
 * The permanent link to the revision a passage was read from.
 *
 * @param lang - The Wikipedia language.
 * @param article - The article.
 * @returns `https://<lang>.wikipedia.org/w/index.php?title=…&oldid=…`.
 */
export function permalink(lang: string, article: Article): string {
  const query = new URLSearchParams({ title: article.title, oldid: article.revision });
  return `https://${lang}.wikipedia.org/w/index.php?${query.toString()}`;
}

/**
 * The passage one article gives, when it has a plot section and every
 * field fits the ABI's bounds.
 *
 * @param lang - The Wikipedia language.
 * @param article - The article.
 * @returns The passage, or `undefined`.
 */
export function passageOf(lang: string, article: Article): MetadataPassage | undefined {
  const text = plotSection(article.extract, lang);
  if (text === undefined) return undefined;
  const sourceUrl = permalink(lang, article);
  const encoder = new TextEncoder();
  if (
    encoder.encode(sourceUrl).length > MAX_FIELD_BYTES ||
    encoder.encode(article.title).length > MAX_FIELD_BYTES
  ) {
    return undefined;
  }
  return {
    kind: "plot",
    language: lang,
    text,
    sourceUrl,
    revision: article.revision,
    licence: LICENCE,
    title: article.title,
  };
}
