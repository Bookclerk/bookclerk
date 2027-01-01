/** Intent provided by an internal caller independently of the reader's query. */
export interface BookSearchOptions {
  /** Allow a whole unqualified genre request to describe fiction to the semantic model. */
  readonly recommend?: boolean;
  /** Allow a complete, short series posting to supply siblings in any order. */
  readonly siblings?: boolean;
}

/**
 * Read the optional service-binding argument separately from all search text.
 * Only an explicit request can change the query. A stale or malformed caller
 * still gets an ordinary search, as does a request with unfamiliar wording.
 */
export function recommendationText(text: string, options: unknown): string {
  if (
    !options ||
    typeof options !== "object" ||
    Array.isArray(options) ||
    !("recommend" in options) ||
    options.recommend !== true ||
    !Object.hasOwn(options, "recommend") ||
    Object.keys(options).length !== 1
  )
    return text;
  return describeTheme(text)?.query ?? text;
}

/** A whole theme that can be expressed as a short plot for the semantic index. */
export interface Theme {
  /** Free text for a single search. Only the reader's original theme is displayed. */
  readonly query: string;
  /** Evidence for each half of the combination in book metadata, excluding credits. */
  readonly concepts: readonly [RegExp, RegExp];
  /** Direct evidence of a reader following, stronger than a broad genre match. */
  readonly following?: RegExp;
  /** Nonfiction reference works that can share all the words in a fiction request. */
  readonly reference?: RegExp;
}

/** Evidence of science fiction even when a catalog record lists only a subgenre. */
const SCIENCE_FICTION =
  /\b(?:science[- ]fiction|sci[- ]?fi|cyberpunk|space opera|dystopi(?:a|an)|time travel|interstellar)\b/i;

/** A following refers to a work's reception, distinct from a cult in its plot. */
const FOLLOWING = /\bcult[- ](?:classics?|following|status|favou?rite|novel)\b/i;

/** Broader signs of an established work. Names and bylines are excluded when scoring. */
const CLASSIC = /\b(?:classics?|(?:hugo|nebula) awards?|masterpiece|seminal|groundbreaking)\b/i;

/** Film guides frequently outrank novels for the same short science fiction description. */
const FILM_GUIDE =
  /\b(?:filmbooks?|(?:film|movie|cinema) (?:books?|guides?|companions?)|(?:films|movies) of|(?:sci[- ]?fi|science fiction) (?:films?|movies?|cinema)|(?:guides?|companion) to .{0,50}(?:films?|movies?|cinema))\b/i;

/** The narrower tone in a request for space satire. */
const SATIRE = /^(?:snarky|sarcastic|satire|satirical|wry|sardonic)$/;

/** Humorous fiction and satire, distinct from a book whose medium is comics. */
const HUMOR =
  /\b(?:humou?r(?:ous)?|satir(?:e|ical)|comed(?:y|ic)|sarcastic|snarky|hilarious|funny|comic (?:novel|science fiction)|witty)\b/i;

/**
 * Expand only complete, familiar combinations. Short themes can otherwise
 * match a word in an author's name or a product title before the semantic
 * engine has a chance to identify a story. A qualifier, field, exclusion,
 * quote or unfamiliar phrase leaves the entire request intact.
 */
export function describeTheme(theme: string): Theme | undefined {
  const key = theme.trim().toLowerCase().replace(/\s+/g, " ").replace(/[‐‑]/g, "-");
  const genre = key.replace(/\b(?:sci[- ]?fi|science[- ]fiction)\b/g, "scifi");
  const cult =
    /^(?:cult(?:[- ]classics?)? scifi|scifi cult[- ]classics?|cult scifi classics?)$/.test(genre);
  if (cult || /^(?:classics? scifi|scifi classics?)$/.test(genre))
    return {
      query: `a ${cult ? "cult " : ""}classic science fiction novel exploring alien worlds and dystopian technology`,
      concepts: [SCIENCE_FICTION, CLASSIC],
      ...(cult ? { following: FOLLOWING } : {}),
      reference: FILM_GUIDE,
    };
  const words = genre
    .replace(/\b(?:scifi|space (?:travel|opera|adventures?))\b/g, "space")
    .split(" ");
  if (
    key === "romantasy" ||
    (words.length === 2 && words.includes("fantasy") && words.includes("romance"))
  )
    return {
      query: "a fantasy romance novel involving magic, falling in love and forbidden love",
      concepts: [/\b(?:fantasy|magic|magical)\b/i, /\b(?:romance|romantic|love)\b/i],
    };
  if (words.length !== 2) return undefined;
  if (
    words.some((word) => /^co[sz]y$/.test(word)) &&
    words.some((word) => /^myster(?:y|ies)$/.test(word))
  )
    return {
      query: "a cozy mystery novel about an amateur sleuth solving a murder in a small town",
      concepts: [
        /\b(?:cosy|cozy|amateur sleuth|small town)\b/i,
        /\b(?:myster(?:y|ies)|murder|detectives?)\b/i,
      ],
    };
  if (!words.includes("space")) return undefined;
  const satire = words.some((word) => SATIRE.test(word));
  if (
    !satire &&
    !words.some((word) =>
      /^(?:funny|humou?r(?:ous)?|comedy|comic|comedic|witty|hilarious|absurd)$/.test(word),
    )
  )
    return undefined;
  return {
    query: `a humorous science fiction comedy about a ${satire ? "sarcastic and absurd" : "comic"} space voyage across the galaxy`,
    concepts: [
      /\b(?:science fiction|sci-fi|outer space|space (?:opera|flight|travel)|interstellar|interplanetary|galaxy|spaceships?)\b/i,
      HUMOR,
    ],
  };
}
