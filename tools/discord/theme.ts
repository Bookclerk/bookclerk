/** Recommendation quality and diversity after the catalog has returned candidates. */
import type { Theme } from "../catalog/recommendation.ts";
import type { BookDetails, FoundBook } from "./catalog.ts";

/** A short page leaves enough of the edition budget to try multiple formats per book. */
const SHORTLIST = 8;

/** Explicit stationery descriptions, including the subtitle printed on some blank journals. */
const PAPER =
  /\b(?:graph paper|(?:lined|blank|ruled|dotted|grid) (?:notebooks?|journals?|planners?)|journal to keep (?:a )?record of|gag gift for)\b/i;

/** Library catalog descriptions sometimes consist of physical dimensions alone. */
const DIMENSIONS = /^\d+ (?:pages|p\.?)\s*[:;]?\s*\d+\s*cm\.?$/i;

/** Shared title key for shortlisting and final diversity, including width and punctuation variants. */
export function titleKey(raw: string) {
  const words =
    raw
      .normalize("NFKC")
      .toLowerCase()
      .match(/[\p{L}\p{M}\p{N}]+/gu) ?? [];
  return { words, title: words.join(" ") || raw };
}

/** A title or series supported by the first public result and its credit. */
interface TitleMatch {
  /** Public id of the strongest match. */
  readonly work: string;
  /** Normalized words of the requested title, omitting the leading article. */
  readonly name: string;
  /** Normalized author credit from that same record. */
  readonly author: string;
  /** One bounded free-text query for other works by this author. */
  readonly query: string;
}

/**
 * A single title can bring back a page of unrelated books that happen to
 * share its words. Only follow an exact, top-scoring title or a corroborated
 * series prefix. A single resolved identifier supplies its own verified title.
 * Keep fields, quoted searches and exclusions intact.
 */
export function titleMatch(text: string, found: readonly FoundBook[]): TitleMatch | undefined {
  const lead = found[0];
  const identified = lead?.identified === true && found.length === 1;
  if (
    lead?.score !== 1 ||
    (!identified && (!/^[\p{L}\p{M}\p{N} '’]+$/u.test(text) || /\b(?:AND|OR|NOT)\b/.test(text))) ||
    !lead.authors ||
    lead.authors.includes(",")
  )
    return undefined;
  const key = titleKey(identified ? lead.title : text).words.join(" ");
  if (!key) return undefined;
  const name = key.replace(/^the /, "");
  const title = titleKey(lead.title).title.replace(/^the /, "");
  const { words, title: author } = titleKey(lead.authors);
  if (words.length < 2 || words.length > 6 || author.length > 80) return undefined;
  const series = found[1]?.score === 1 && found[1].authors === lead.authors;
  if (
    (!identified && !series && !key.includes(" ")) ||
    (title !== name && !(series && title.startsWith(name + " ")))
  )
    return undefined;
  // Rebuild the query solely from normalized words. No catalog-supplied
  // punctuation or operators can turn a credit into a field or exclusion.
  return { work: lead.work, name, author, query: "novels similar to " + key + " by " + author };
}

/**
 * Prefer distinct works to omnibus sets and alternate printings. Keep the
 * original match first and require an independent matching author credit on
 * every candidate, even if the second query returned a perfect score.
 */
export function relatedBooks(
  match: TitleMatch,
  hits: readonly FoundBook[],
  club: readonly string[],
): FoundBook[] {
  const seen = new Set<string>();
  const works = new Set<string>();
  const candidates = hits.filter((book) => {
    if (
      works.has(book.work) ||
      club.includes(book.work) ||
      titleKey(book.authors).title !== match.author
    )
      return false;
    const title = titleKey(book.title).title.replace(/^the /, "");
    if (seen.has(title)) return false;
    if (
      book.work !== match.work &&
      (title === match.name ||
        /\b(?:box(?:ed)? set|books? (?:set|bundle)|collection|edition|complete series|omnibus|colou?ring book|jigsaw book|calendar)\b/.test(
          title,
        ) ||
        (title.includes(match.name) &&
          /(?: \/ | & |, .*, |\d\/[\d?]|\bpart (?:one|two|\d+)\b)/i.test(book.title)))
    )
      return false;
    seen.add(title);
    works.add(book.work);
    return true;
  });
  return shortlist(candidates, club);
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
 * Prefer the requested work, then identified sequels in reading order. A
 * matching author is not enough to apply a position from an unrelated series.
 * Leave some room for club preferences within the same series.
 */
function relatedScore(match: TitleMatch, book: FoundBook, facts: BookDetails | undefined): number {
  if (match.work === book.work) return 1;
  const belongs = (name: string) =>
    titleKey(name)
      .title.replace(/^the /, "")
      .replace(/ (?:series|saga|trilogy|cycle)$/, "") === match.name;
  // A comma can be part of a name. Read the flattened label only for
  // older responses without structured memberships.
  const parts = [...(facts?.display?.seriesParts ?? []), ...(facts?.seriesParts ?? [])];
  if (!parts.length && facts?.series) {
    for (const label of facts.series.split(", ")) {
      const [name, place] = label.split(" #");
      if (name) parts.push({ name, ...(place ? { place } : {}) });
    }
  }
  let member = false;
  for (const { name, place } of parts) {
    if (!belongs(name)) continue;
    member = true;
    const position = Number(place);
    if (position > 0) return 0.8 + 0.16 / Math.max(1, position);
  }
  if (member) return 0.78;
  if (
    facts?.genres.some(
      (g) => /^(?:franchise|series):/i.test(g) && belongs(g.slice(g.indexOf(":") + 1)),
    )
  )
    return 0.76;
  return 0.35 + 0.2 * book.score + presentation(facts);
}

/** Room for plot details, beyond the one-line subtitle or physical dimensions. */
function synopsis(facts: BookDetails | undefined): boolean {
  return !!facts && facts.description.length >= 80 && !DIMENSIONS.test(facts.description);
}

/** Small preference for a result that can show a synopsis, cover and formats. */
function presentation(facts: BookDetails | undefined, synopsisWeight = 0.08) {
  return (
    (synopsis(facts) ? synopsisWeight : 0) +
    (facts?.cover ? 0.04 : 0) +
    (facts?.formats?.length ? 0.03 : 0)
  );
}

/**
 * Give readers an entry point when several stories fit the request. Only
 * catalog subjects can establish awards or bestseller lists. A blurb may
 * praise another work or the author instead. Use one vote per book, never
 * one per award, edition or week on a list.
 */
function readerSignals(facts: BookDetails, reception?: Theme["reception"]): number {
  const listed = facts.genres.some((label) =>
    /^(?:nyt:[^=]+=\d{4}-\d{2}-\d{2}|new york times bestseller)$/i.test(label),
  );
  const awarded = facts.genres.some((label) =>
    /^(?:award:[^=]+=(?:novel|\d{4})|(?:hugo|nebula) award winner)$/i.test(label),
  );
  const series = [...(facts.display?.seriesParts ?? []), ...(facts.seriesParts ?? [])];
  const position = series.find(({ place }) => place)?.place?.replace(/^#/, "");
  const volume = Number(position);
  const start = volume === 1 ? 0.055 : volume > 1 ? -0.09 : 0;
  // A prize is evidence of recognition, not sales. A list entry alone
  // should never elevate a record with no usable synopsis.
  const recognized = listed || (reception !== "sales" && awarded);
  if (reception) return start + (recognized && synopsis(facts) ? 0.14 : 0);
  return start + (recognized ? 0.065 : 0);
}

/** A shared comparison for reader recollections and imperfect catalog blurbs. */
function topicWords(text: string): string[] {
  return titleKey(
    text
      .normalize("NFKD")
      .replace(/\p{M}/gu, "")
      .replace(/['’]s\b/gi, ""),
  ).words.map((word) =>
    word
      // "Movie" already ends in -ie. Only the final s marks its plural.
      .replace(/^movies$/, "movie")
      .replace(/^([a-z]{3,})ies$/, "$1y")
      .replace(/^([a-z]{3,}[^s])s$/, "$1")
      .replace(/^([a-z]{4,})(?:ing|ed)$/, "$1"),
  );
}

/** Ignore framing words which would otherwise look like corroborating plot clues. */
const COMMON = new Set(
  topicWords(
    "the and are was were has had have having does did about with from into for his her him she " +
      "its they them their our you your can could would should this that these those but not out how " +
      "when where what who which while after before over through there will some then like look looking " +
      "read remember think find book novel story title author",
  ),
);

/**
 * Keep questions, contractions and punctuation. Never treat search syntax,
 * resolved identifiers, or a literal name among the results as a plot.
 */
function topics(request: string, books: readonly FoundBook[]): Set<string> | undefined {
  const plain = request.normalize("NFKC");
  if (/["()|&]|(?:^|\s)(?:-\S|[a-zA-Z_]+:\S)|\b(?:AND|OR|NOT)\b/.test(plain)) return;
  const terms = new Set(
    topicWords(plain).filter(
      (word) => word.length >= 3 && /\p{L}/u.test(word) && !COMMON.has(word),
    ),
  );
  if (terms.size < 2) return;
  const name = titleKey(plain).title.replace(/^the /, "");
  const exact = (label: string) => titleKey(label).title.replace(/^the /, "") === name;
  if (
    books.some(
      (book) =>
        book.identified ||
        exact(book.title) ||
        exact(book.authors) ||
        book.authorNames?.some(exact),
    )
  )
    return;
  return terms;
}

/** Number of consecutive words in a short passage, including stop words. */
const PASSAGE_WORDS = 48;

/**
 * Count distinct clues in a synopsis. A cluster in a single passage helps
 * distinguish a plot from scattered references in a long jacket description.
 * Multiple occurrences of a word never increase its weight.
 */
function evidence(terms: ReadonlySet<string>, words: readonly string[]): number {
  const seen = new Set<string>();
  const passage = new Map<string, number>();
  let together = 0;
  for (const [index, word] of words.entries()) {
    if (terms.has(word)) {
      seen.add(word);
      passage.set(word, index);
    }
    const leaving = words[index - PASSAGE_WORDS];
    if (leaving && passage.get(leaving) === index - PASSAGE_WORDS) passage.delete(leaving);
    together = Math.max(together, passage.size);
  }
  return (seen.size + together) / (2 * terms.size);
}

/**
 * Preserve the catalog's hybrid order for paraphrases. Reward clues in the
 * synopsis more than a title or catalog label. Sales, awards and publication
 * order cannot identify a forgotten book.
 */
function topicScore(terms: ReadonlySet<string>, book: FoundBook, facts?: BookDetails): number {
  const score = 0.55 * book.score;
  if (!facts) return score;
  // Study notes and guides often retell the exact plot. Retain them for
  // readers asking about the adaptation, or a fiction work with mixed tags.
  const guide =
    facts.genres.some((tag) =>
      /^(?:study guides?|history and criticism|motion pictures?|films?)$/i.test(tag),
    ) &&
    !facts.genres.some((tag) => /\bfiction\b/i.test(tag)) &&
    !["study", "guide", "criticism", "film", "movie", "cinema", "adaptation"].some((word) =>
      terms.has(word),
    );
  const plot = evidence(terms, topicWords(facts.description));
  const labels = evidence(terms, topicWords([book.title, facts.series, ...facts.genres].join(" ")));
  return score + (guide ? 0.07 : 0.2) * plot + 0.035 * labels + presentation(facts, 0.145);
}

/**
 * Rank story evidence ahead of presentation. Awards and series positions
 * break ties only for books matching both concepts. Keep scores within the
 * usual 0–1 scale so club preferences still work.
 */
export function themeScores(
  theme: Theme | undefined,
  books: readonly FoundBook[],
  details: ReadonlyMap<string, BookDetails>,
  match?: TitleMatch,
  request?: string,
): FoundBook[] {
  const results: FoundBook[] = [];
  const terms = !theme && !match && request && details.size ? topics(request, books) : undefined;
  for (const book of books) {
    const facts = details.get(book.work);
    const description = facts?.description ?? "";
    // Reject a known thin record. Missing metadata is inconclusive for
    // that work even when other entries in the same batch were available.
    const described =
      description || facts?.series || facts?.audio || (!match && facts?.genres.length);
    if (!book.authors || (facts && !described)) continue;
    if (
      !facts?.audio &&
      !facts?.series &&
      !facts?.genres.length &&
      (PAPER.test(book.title) ||
        PAPER.test(description.slice(0, 100)) ||
        (/^notebook$/i.test(book.title) && !description))
    )
      continue;
    if (match) {
      results.push({ ...book, score: relatedScore(match, book, facts) });
      continue;
    }
    if (!theme) {
      const score = terms
        ? topicScore(terms, book, facts)
        : 0.85 * book.score + presentation(facts);
      results.push({ ...book, score });
      continue;
    }
    const labels = [book.title, ...(facts?.genres ?? [])];
    // A reference guide is weak evidence for a novel. Conversely, a novel's
    // synopsis may legitimately mention a film adaptation, so ignore it here.
    if (labels.some((line) => theme.reference?.test(line))) {
      results.push({ ...book, score: 0.1 * book.score });
      continue;
    }
    const evidence = [...labels, description];
    const [subject, tone] = theme.concepts;
    const following = evidence.some((line) => theme.following?.test(line));
    const hits =
      Number(evidence.some((line) => subject.test(line))) +
      Number(following || evidence.some((line) => tone.test(line)));
    // A single matching word in the byline may describe a publisher's brand.
    if (!hits && theme.concepts.some((concept) => concept.test(book.authors))) continue;
    if (!facts) {
      // When enrichment times out, keep semantic order. A literal word in
      // the title alone is precisely what made the short request unreliable.
      results.push({ ...book, score: 0.6 * book.score });
      continue;
    }
    const paired = facts.genres.some((line) => subject.test(line) && tone.test(line));
    // Never trade a synopsis for a page count just because a title ranked highly.
    const thin = !description || DIMENSIONS.test(description);
    const score =
      (theme.reception ? 0.3 : 0.4) * book.score +
      0.18 * hits +
      (following ? 0.04 : 0) +
      (paired ? 0.04 : 0) +
      (thin ? 0 : presentation(facts)) +
      (hits === 2 && !thin ? readerSignals(facts, theme.reception) : 0);
    results.push({ ...book, score: Math.max(0, Math.min(score, 1)) });
  }
  if (!theme) return results;
  // Let another author lead a close tie without suppressing sequels or
  // overriding a club preference. The club applies its weights afterward.
  const seen = new Map<string, number>();
  return results
    .toSorted((a, b) => b.score - a.score)
    .map((book) => {
      const author = (book.authorNames?.[0] ?? book.authors).toLowerCase();
      const earlier = seen.get(author) ?? 0;
      seen.set(author, earlier + 1);
      if (!earlier) return book;
      const penalty = earlier === 1 ? 0.025 : 0.1;
      return { ...book, score: Math.max(0, book.score - penalty) };
    });
}
