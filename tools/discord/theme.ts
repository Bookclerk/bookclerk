/** Recommendation quality and diversity after the catalog has returned candidates. */
import type { Theme } from "../catalog/recommendation.ts";
import type { BookDetails, FoundBook } from "./catalog.ts";

/** A short page leaves enough of the edition budget to try multiple formats per book. */
const SHORTLIST = 8;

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

/** Small preference for a result that can show a synopsis, cover and formats. */
function presentation(facts: BookDetails | undefined) {
  return (
    ((facts?.description.length ?? 0) >= 80 ? 0.08 : 0) +
    (facts?.cover ? 0.04 : 0) +
    (facts?.formats?.length ? 0.03 : 0)
  );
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
  match?: TitleMatch,
): FoundBook[] {
  const results: FoundBook[] = [];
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
      const score = 0.85 * book.score + presentation(facts);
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
    const score =
      0.45 * book.score +
      0.18 * hits +
      (following ? 0.04 : 0) +
      (paired ? 0.06 : 0) +
      (description.length >= 100 ? 0.06 : 0) +
      (facts.cover ? 0.04 : 0) +
      (facts.formats?.length ? 0.03 : 0);
    results.push({ ...book, score: Math.min(score, 1) });
  }
  if (!theme) return results;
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
