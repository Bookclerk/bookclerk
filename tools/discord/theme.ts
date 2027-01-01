/** Recommendation-only search descriptions and the evidence that supports them. */
import type { BookDetails, FoundBook } from "./catalog.ts";

/** A whole theme that can be expressed as a short plot for the semantic index. */
interface Theme {
  /** Free text for a single search. Only the reader's original theme is displayed. */
  readonly query: string;
  /** Evidence for each half of the combination in book metadata, excluding credits. */
  readonly concepts: readonly [RegExp, RegExp];
}

/** A short page leaves enough of the edition budget to try multiple formats per book. */
const SHORTLIST = 8;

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
  const words = key
    .replace(/\b(?:sci[- ]?fi|science[- ]fiction|space (?:travel|opera|adventures?))\b/g, "space")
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

/** Explicit stationery descriptions, including the subtitle printed on some blank journals. */
const PAPER =
  /\b(?:graph paper|(?:lined|blank|ruled|dotted|grid) (?:notebooks?|journals?|planners?)|gag gift for)\b/i;

/** Shared title key for shortlisting and final diversity, including width and punctuation variants. */
export function titleKey(raw: string) {
  const words =
    raw
      .normalize("NFKC")
      .toLowerCase()
      .match(/[\p{L}\p{M}\p{N}]+/gu) ?? [];
  return { words, title: words.join(" ") || raw };
}

/**
 * Spend a single enrichment batch on distinct named candidates. Prefer
 * a credited work to a duplicate title without an author. Keep uncredited
 * books when there aren't enough alternatives.
 */
export function shortlist(found: readonly FoundBook[], club: readonly string[]): FoundBook[] {
  const names = new Set<string>();
  const chosen: FoundBook[] = [];
  const reserve: FoundBook[] = [];
  for (const book of found) {
    if (club.includes(book.work)) continue;
    const { title: name } = titleKey(book.title);
    if (!book.authors || names.has(name) || name === "notebook" || PAPER.test(name))
      reserve.push(book);
    else {
      names.add(name);
      chosen.push(book);
    }
  }
  return chosen.concat(reserve).slice(0, SHORTLIST);
}

/**
 * Rank story evidence ahead of presentation. A genre and a tone
 * each count more than all the display extras combined. Keep scores within
 * the usual 0–1 scale so club preferences still work.
 */
export function themeScores(
  theme: Theme | undefined,
  books: readonly FoundBook[],
  details: ReadonlyMap<string, BookDetails>,
): FoundBook[] {
  if (!theme) return [...books];
  const results: FoundBook[] = [];
  for (const book of books) {
    const facts = details.get(book.work);
    const description = facts?.description ?? "";
    if (
      !facts?.audio &&
      !facts?.series &&
      !facts?.genres.length &&
      (PAPER.test(book.title) ||
        PAPER.test(description.slice(0, 100)) ||
        (/^notebook$/i.test(book.title) && !description))
    )
      continue;
    const evidence = [book.title, ...(facts?.genres ?? []), description];
    const [subject, tone] = theme.concepts;
    const hits = theme.concepts.filter((concept) =>
      evidence.some((line) => concept.test(line)),
    ).length;
    // A single matching word in the byline may describe a publisher's brand.
    if (!hits && theme.concepts.some((concept) => concept.test(book.authors))) continue;
    if (!facts) {
      // When enrichment times out, keep semantic order. A literal word in
      // the title alone is precisely what made the short request unreliable.
      results.push({ ...book, score: 0.6 * book.score });
      continue;
    }
    const paired = facts.genres.some((line) => subject.test(line) && tone.test(line));
    const score =
      0.45 * book.score +
      0.18 * hits +
      (paired ? 0.06 : 0) +
      (description.length >= 100 ? 0.06 : 0) +
      (facts.cover ? 0.04 : 0) +
      (facts.formats?.length ? 0.03 : 0);
    results.push({ ...book, score: Math.min(score, 1) });
  }
  // Let another author lead a close tie without suppressing sequels or
  // overriding a club preference. The club applies its weights afterward.
  const seen = new Set<string>();
  return results
    .toSorted((a, b) => b.score - a.score)
    .map((book) => {
      const author = book.authors.toLowerCase();
      if (author && seen.has(author)) return { ...book, score: Math.max(0, book.score - 0.025) };
      seen.add(author);
      return book;
    });
}
