// Wikipedia plot summaries for the Wikidata facts
// (docs/adr/global-catalog.md#wikidata-import).
//
// The Wikidata import keeps each book's English Wikipedia article title.
// After the filter passes, scripts/fetch-plots.ts asks Wikipedia's action
// API for each article's plain text and keeps its plot section, which
// pack-wikidata.ts writes into the book's facts with the article's title
// and revision, so a reader can link the exact text and credit it under
// CC BY-SA 4.0. Sans-IO: the request URL out, the reply's text in, the
// plot out. The rules for a plot section are the `wikipedia` metadata
// plugin's (crates/bookclerk-plugins/optional/metadata-wikipedia), except
// that a plot too long for a facts record is dropped, never cut.

/** Licence of Wikipedia's text, as an SPDX id. */
export const PLOT_LICENCE = "CC-BY-SA-4.0";

/** Shortest plot section kept, in characters: a stub says nothing useful. */
export const MIN_PLOT_CHARS = 200;

/**
 * Longest plot section kept, in UTF-8 bytes. A longer one is dropped,
 * never cut, so the facts JSON stays inside its 32 KB record with room
 * for the rest of the book's facts.
 */
export const MAX_PLOT_BYTES = 24_000;

/** Longest article title kept, in characters (Wikipedia's own limit is 255 bytes). */
export const MAX_TITLE_CHARS = 255;

/** Section headings that hold a plot summary, compared lower-cased and trimmed. */
export const PLOT_HEADINGS: readonly string[] = [
  "plot",
  "plot summary",
  "synopsis",
  "summary",
  "plot overview",
  "story",
  "storyline",
];

/** A book's plot summary as the facts carry it. */
export interface PlotFact {
  /** The plot section's text: paragraphs separated by blank lines. */
  readonly text: string;
  /** The article's title after redirects. */
  readonly article: string;
  /** The revision the text was read from, a decimal id. */
  readonly revision: string;
  /** Always PLOT_LICENCE. */
  readonly licence: typeof PLOT_LICENCE;
}

/** What one article reply says. */
export type ArticleReply =
  | {
      /** The article was read. */
      readonly kind: "article";
      /** Title after redirects. */
      readonly title: string;
      /** Revision id, decimal. */
      readonly revision: string;
      /** The whole article as plain text with `== Heading ==` lines. */
      readonly extract: string;
    }
  /** Wikipedia asked the client to wait (`maxlag` or `ratelimited`). */
  | { readonly kind: "retry" }
  /** Another API error, or a reply that is not the API's JSON. */
  | { readonly kind: "error" }
  /** No usable article in a well-formed reply: missing, invalid or malformed pages. */
  | { readonly kind: "none" };

/** A UTF-16 surrogate with no partner. */
const LONE_SURROGATE = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/;

/** Every UTF-16 surrogate with no partner. */
const LONE_SURROGATES = new RegExp(LONE_SURROGATE.source, "g");

/** Characters a page title cannot hold. */
const TITLE_FORBIDDEN = /[#<>[\]{}|\u0000-\u001f\u007f]/;

/**
 * Whether a value is a usable article title.
 *
 * @param title - The value.
 * @returns True for 1 to MAX_TITLE_CHARS characters free of control
 *   characters and the characters a page title cannot hold, with no lone
 *   surrogates.
 */
export function titleOk(title: unknown): title is string {
  return (
    typeof title === "string" &&
    title.trim().length > 0 &&
    title.length <= MAX_TITLE_CHARS &&
    !TITLE_FORBIDDEN.test(title) &&
    !LONE_SURROGATE.test(title)
  );
}

/**
 * The URL reading one English article's plain text and revision.
 *
 * @param title - The article title from the book's or person's sitelink.
 * @param intro - Whether to ask only for the text before the first
 *   heading (a person's bio) instead of the whole article.
 * @returns The action API URL on English Wikipedia.
 */
export function plotUrl(title: string, intro = false): string {
  const query = new URLSearchParams({
    ...(intro ? { exintro: "1" } : {}),
    action: "query",
    format: "json",
    formatversion: "2",
    prop: "extracts|revisions",
    explaintext: "1",
    exsectionformat: "wiki",
    rvprop: "ids",
    redirects: "1",
    titles: title,
    maxlag: "5",
  });
  return `https://en.wikipedia.org/w/api.php?${query.toString()}`;
}

/**
 * Whether a value is a plain JSON object.
 *
 * @param v - The value.
 * @returns True for an object that is not an array.
 */
function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/** API error codes that mean "wait and ask again". */
const RETRY_CODES = new Set(["maxlag", "ratelimited"]);

/**
 * Reads an article reply.
 *
 * @param text - The reply body (untrusted).
 * @returns The article, a request to wait, an error, or none.
 */
export function parseArticleReply(text: string): ArticleReply {
  let body: unknown;
  try {
    body = JSON.parse(text);
  } catch {
    return { kind: "error" };
  }
  if (!isObject(body)) return { kind: "error" };
  const error = body["error"];
  if (error !== undefined) {
    const code = isObject(error) ? error["code"] : undefined;
    return typeof code === "string" && RETRY_CODES.has(code)
      ? { kind: "retry" }
      : { kind: "error" };
  }
  const query = body["query"];
  const pages = isObject(query) ? query["pages"] : undefined;
  if (!Array.isArray(pages)) return { kind: "none" };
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
    )
      continue;
    return { kind: "article", title, revision: String(revid), extract };
  }
  return { kind: "none" };
}

/** A `== Heading ==` line of a plain-text extract: its level and text. */
const HEADING = /^(={2,6})\s*(.*?)\s*\1\s*$/;

/** Characters other than line breaks that a plot must not carry. */
const CONTROL = /[\u0000-\u0009\u000b\u000c\u000e-\u001f\u007f-\u009f]/g;

/**
 * The plot section of an article's plain text: the body under the first
 * level-2 heading PLOT_HEADINGS names, with its subsections, up to the
 * next level-2 heading. Headings are dropped and paragraphs kept.
 *
 * @param extract - The article's plain text (untrusted).
 * @returns The section, paragraphs separated by one blank line, or
 *   undefined when there is none, it is shorter than MIN_PLOT_CHARS
 *   characters, or it is longer than MAX_PLOT_BYTES bytes of UTF-8.
 */
export function plotSection(extract: string): string | undefined {
  const lines = extract.replace(LONE_SURROGATES, "\uFFFD").split(/\r\n?|\n/);
  let inside = false;
  let found = false;
  const body: string[] = [];
  for (const line of lines) {
    const heading = HEADING.exec(line);
    if (heading !== null) {
      const level = heading[1]?.length ?? 2;
      if (level === 2) {
        if (inside) break;
        if (!found) inside = found = PLOT_HEADINGS.includes((heading[2] ?? "").toLowerCase());
      }
      continue;
    }
    if (inside) body.push(line.replace(CONTROL, " "));
  }
  const text = paragraphs(body).join("\n\n");
  if (text.length < MIN_PLOT_CHARS) return undefined;
  if (new TextEncoder().encode(text).length > MAX_PLOT_BYTES) return undefined;
  return text;
}

/**
 * The paragraphs of a section's lines: blank lines part them, and each
 * line is trimmed and empty ones dropped.
 *
 * @param lines - The section's lines, control characters already spaces.
 * @returns The paragraphs, none of them empty.
 */
function paragraphs(lines: readonly string[]): string[] {
  return lines
    .join("\n")
    .split(/\n\s*\n/)
    .map((p) =>
      p
        .split("\n")
        .map((l) => l.trim())
        .filter((l) => l.length > 0)
        .join("\n"),
    )
    .filter((p) => p.length > 0);
}

/** Shortest article introduction kept as a bio, in characters. */
export const MIN_BIO_CHARS = 200;

/** Most UTF-8 bytes of a bio: the introduction's leading paragraphs that fit. */
export const MAX_BIO_BYTES = 8000;

/**
 * The introduction of an article: the text before its first heading,
 * which for a person's article says who they are.
 *
 * @param extract - The article's plain-text extract.
 * @returns The introduction's leading paragraphs, as many whole ones as
 *   fit in MAX_BIO_BYTES bytes of UTF-8, separated by blank lines;
 *   undefined when that is shorter than MIN_BIO_CHARS characters (a stub,
 *   or a first paragraph too long to keep whole).
 */
export function introSection(extract: string): string | undefined {
  const body: string[] = [];
  for (const line of extract.replace(LONE_SURROGATES, "\uFFFD").split(/\r\n?|\n/)) {
    if (HEADING.test(line)) break;
    body.push(line.replace(CONTROL, " "));
  }
  const encoder = new TextEncoder();
  let text = "";
  for (const paragraph of paragraphs(body)) {
    const next = text === "" ? paragraph : `${text}\n\n${paragraph}`;
    if (encoder.encode(next).length > MAX_BIO_BYTES) break;
    text = next;
  }
  return text.length < MIN_BIO_CHARS ? undefined : text;
}

/**
 * The bio of an article reply, shaped like a plot fact.
 *
 * @param reply - A parsed reply.
 * @returns The introduction with the article's title, revision and
 *   licence, or undefined when the reply holds no article or the
 *   introduction is not kept.
 */
export function bioFact(reply: ArticleReply): PlotFact | undefined {
  if (reply.kind !== "article") return undefined;
  const text = introSection(reply.extract);
  if (text === undefined) return undefined;
  return { text, article: reply.title, revision: reply.revision, licence: PLOT_LICENCE };
}

/**
 * Validates a bio read back from storage or from a fetch's output.
 *
 * @param value - Untrusted value.
 * @returns The fact, or undefined when any field breaks the rules: text
 *   that introSection would keep unchanged, a usable title, a positive
 *   decimal revision and the licence.
 */
export function parseBioFact(value: unknown): PlotFact | undefined {
  if (!isObject(value)) return undefined;
  const { text, article, revision, licence } = value;
  if (licence !== PLOT_LICENCE || !titleOk(article)) return undefined;
  if (typeof revision !== "string" || !/^[1-9]\d{0,15}$/.test(revision)) return undefined;
  if (typeof text !== "string" || introSection(text) !== text) return undefined;
  return { text, article, revision, licence };
}

/**
 * The plot fact one reply gives.
 *
 * @param reply - A parsed article reply.
 * @returns The fact, or undefined when the reply holds no article or the
 *   article has no plot section that fits.
 */
export function plotFact(reply: ArticleReply): PlotFact | undefined {
  if (reply.kind !== "article") return undefined;
  const text = plotSection(reply.extract);
  if (text === undefined) return undefined;
  return { text, article: reply.title, revision: reply.revision, licence: PLOT_LICENCE };
}

/**
 * The permanent link to the revision a plot was read from, for attribution.
 *
 * @param plot - The plot.
 * @returns `https://en.wikipedia.org/w/index.php?title=…&oldid=…`.
 */
export function plotPermalink(plot: PlotFact): string {
  const query = new URLSearchParams({ title: plot.article, oldid: plot.revision });
  return `https://en.wikipedia.org/w/index.php?${query.toString()}`;
}

/**
 * Validates a plot fact read back from a file the job wrote.
 *
 * @param value - Untrusted value.
 * @returns The fact, or undefined when any field breaks the rules above:
 *   text that plotSection would keep unchanged, a usable title, a positive
 *   decimal revision and the licence.
 */
export function parsePlotFact(value: unknown): PlotFact | undefined {
  if (!isObject(value)) return undefined;
  const { text, article, revision, licence } = value;
  if (licence !== PLOT_LICENCE || !titleOk(article)) return undefined;
  if (typeof revision !== "string" || !/^[1-9]\d{0,15}$/.test(revision)) return undefined;
  if (typeof text !== "string" || plotSection(`== Plot ==\n${text}`) !== text) return undefined;
  return { text, article, revision, licence };
}
