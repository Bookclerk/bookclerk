/** One bounded retrieval plan for the public API, the MCP tool and CatalogBooks. */
import { bookQuery, nameField, nameKeys, positional, type Arm } from "./book-query.ts";
import { evidenceRef, parseEvidence, type Evidence } from "./book-evidence.ts";
import {
  COMMON,
  editionCheck,
  named,
  strengths,
  qualify,
  scoreBook,
  visible,
  textShare,
} from "./book-ranking.ts";
import { fieldRoot, FieldMaps, fieldTerms, parseFields, searchFields } from "./field-search.ts";
import { fieldLanguage, languageOfTag } from "./languages.ts";
import { copyKey } from "./search-files.ts";
import { changedRows, type FieldRelease } from "./field-updates.ts";
import {
  MAX_FOUND,
  roundScore,
  type Found,
  type FoundBook,
  type RangeReader,
  type SearchVector,
} from "./search.ts";

/** A search can run against either a single immutable set or a routed generation. */
export interface BookSources {
  /** Work projection selected for this release. */
  fields: string | FieldRelease | undefined;
  /** Only private immutable bytes are cached. */
  maps: FieldMaps;
  /** Read exactly one file slice. */
  read: RangeReader;
  /** Compute only the free text of one arm. */
  vector: (text: string) => Promise<SearchVector | undefined>;
  /** Existing hybrid retrieval, absent while the search generation is being built. */
  retrieve:
    | ((text: string, limit: number, vector: Promise<SearchVector | undefined>) => Promise<Found>)
    | undefined;
}

/** Per-search cap on private metadata transfer and operations, independent of OR count. */
function budget(reader: RangeReader): RangeReader {
  let left = 8 * 1024 * 1024,
    requests = 320;
  const loaded = new Map<string, Promise<Uint8Array>>();
  const waiting: (() => void)[] = [];
  let active = 0;
  return async (path, offset, length, size) => {
    const key = path + "@" + offset + "+" + length;
    const data = loaded.get(key);
    if (data) return data;
    if (--requests < 0 || (left -= length) < 0) throw new Error("metadata search budget");
    const fetch = async () => {
      if (active >= 6) await new Promise<void>((resolve) => waiting.push(resolve));
      else active++;
      try {
        return await reader(path, offset, length, size);
      } finally {
        const next = waiting.shift();
        if (next) next();
        else active--;
      }
    };
    const result = fetch();
    loaded.set(key, result);
    return result;
  };
}

/** Narrow an intersection with the most informative terms available on one side. */
function anchors(arm: Arm, filters: readonly string[], metadata = false) {
  const free = arm.words.filter((w) => !COMMON.has(w));
  const names = free.length ? free : arm.words;
  const anchor = (word: string) => {
    if (metadata) {
      if (word === "audio" || word === "ebook" || word === "print") return "media\0" + word;
      const code =
        fieldLanguage(word) ?? (/^[a-z]{2,3}$/.test(word) ? languageOfTag(word) : undefined);
      if (code) return "language\0" + code;
    }
    return nameKeys(word)[0]!;
  };
  const terms = arm.required.flatMap(({ field, words }) =>
    words.map((word) =>
      !field ? anchor(word) : field === "title" ? nameKeys(word)[0]! : field + "\0" + word,
    ),
  );
  return [...new Set([...terms, ...names.map(anchor), ...filters])].slice(0, 12);
}

/** A ranked candidate can originate in either index or in both. */
interface Match {
  /** Its projected display data and original hybrid score. */
  book: FoundBook;
  /** Word strengths for one side of the query that passed every predicate. */
  profile: ReturnType<typeof strengths>;
  /** Whether the lexical/semantic engine independently found this work. */
  retrieved: boolean;
}

/** Collect only private references while projecting display results. */
function proofs(fields: string | FieldRelease, read: RangeReader) {
  const refs = new Map<string, NonNullable<ReturnType<typeof evidenceRef>>>();
  const root = fieldRoot("work", typeof fields === "string" ? fields : fields.base);
  const work = async (id: string): Promise<Evidence | undefined> => {
    const ref = refs.get(id);
    if (!ref) return undefined;
    const bytes = await read(
      root + ref.path,
      ref.offset,
      ref.length,
      ref.offset ? undefined : ref.length,
    );
    const checked = parseEvidence(id, bytes);
    if (!checked || bytes.length !== ref.length) throw new Error("invalid work evidence");
    return checked;
  };
  return {
    work,
    capture(id: string, row: Uint8Array) {
      const ref = evidenceRef(row);
      if (!ref) throw new Error("missing work evidence");
      refs.set(id, ref);
    },
  };
}

/** Multi-term work filters must be backed by the same edition as in ranked search. */
export async function verifiedFields(
  query: NonNullable<ReturnType<typeof parseFields>>,
  release: string | FieldRelease,
  reader: RangeReader,
  maps: FieldMaps,
) {
  if (query.collection !== "work" || query.terms.length < 2)
    return searchFields(query, release, reader, maps);
  const read = budget(reader);
  const proof = proofs(release, read);
  const page = await searchFields(query, release, read, maps, proof.capture);
  if (!page) return undefined;
  const hits = await Promise.all(
    page.results.map(async ({ id }) => {
      const evidence = await proof.work(id);
      if (!evidence) throw new Error("missing work proof");
      const fits = editionCheck(evidence.parts[0]!, query.terms);
      return fits() || evidence.parts.slice(1).some(fits);
    }),
  );
  return { ...page, results: page.results.filter((_, i) => hits[i]) };
}

/** Never retrieve text or evaluate names for a predicate that cannot be proven. */
export async function unifiedSearch(
  text: string,
  limit: number,
  filters: readonly string[],
  sources: BookSources,
): Promise<Found | undefined> {
  const { fields, maps, retrieve } = sources;
  if (!fields && !retrieve) return undefined;
  const query = bookQuery(text);
  // A run longer than a dictionary word can still be compared by meaning.
  // It has no metadata anchors, but must consult the same change file.
  const semanticOnly = !query.arms.length;
  if (semanticOnly && (filters.length || !query.meaning || !retrieve))
    return { books: [], meaning: false };
  const hard = !!filters.length || query.arms.some((a) => a.excluded.length || a.required.length);
  if (
    !fields &&
    (filters.length ||
      query.arms.some(
        (a) =>
          a.excluded.length ||
          a.required.some((t) => t.field && t.field !== "author" && t.field !== "title"),
      ))
  )
    return undefined;
  const simple = !hard && !query.or && !query.code;
  const lexical =
    query.lexical ||
    query.arms
      .flatMap((a) => a.required.flatMap((t) => (positional(t.field) ? t.words : [])))
      .join(" ");
  const read = budget(sources.read);
  const release = fields && typeof fields !== "string" ? fields : undefined;
  // With no free words, use metadata directly. Only title and series clauses
  // also have ranked name postings worth consulting to break ties.
  const explicitOnly =
    fields &&
    query.arms.length > 0 &&
    query.arms.every(
      (arm) =>
        !arm.words.length && arm.required.length > 0 && arm.required.every((term) => term.field),
    );
  const rankedNames = query.arms.some((arm) =>
    arm.required.some(({ field }) => field === "title" || field === "series"),
  );
  // Every extra semantic candidate needs an independent identifier and evidence
  // read. Keep a page of high-ranked ids in addition to the metadata matches.
  const wanted = explicitOnly
    ? Math.min(limit, 5)
    : simple && !release
      ? limit
      : fields && hard
        ? Math.max(10, limit)
        : MAX_FOUND;
  const [hybrid, changes] = await Promise.all([
    retrieve && lexical && (!explicitOnly || rankedNames) && (!query.code || !fields)
      ? retrieve(
          lexical,
          wanted,
          query.meaning ? sources.vector(query.meaning) : Promise.resolve(undefined),
        )
      : undefined,
    release ? changedRows("work", release, read) : undefined,
  ]);
  const existing = new Map(
    hybrid?.books.filter((book) => !changes?.has(book.id)).map((book) => [book.id, book]),
  );
  const meaning = hybrid?.meaning ?? false;
  if (semanticOnly) return { books: [...existing.values()].slice(0, limit), meaning };
  // Preserve strong title order and complete semantic pages for descriptive searches.
  // A broad prefix expansion on individual words can both displace the best semantic
  // hit and cost dozens of requests. Always check updates and explicit conditions.
  const description =
    meaning &&
    hybrid?.books.length === limit &&
    query.arms[0]!.words.filter((word) => !COMMON.has(word)).length >= 4;
  if (simple && hybrid && (!fields || (!changes && (hybrid.books[0]?.score === 1 || description))))
    return hybrid;
  const proof = fields ? proofs(fields, read) : undefined;
  const lookup = async (terms: string[], take: number, primary = false) => {
    if (!fields || !terms.length) return [];
    // A sparse name plus a common language or format can exhaust a page
    // before the first matching edition. Bound the extra scan to one page
    // for a single short conjunction, never per fallback or semantic ID.
    const pages = primary && hard && !query.or && !query.code && terms.length <= 6 ? 2 : 1;
    let cursor: string | undefined;
    const matches: string[] = [];
    for (let i = 0; i < pages; i++) {
      const page = await searchFields(
        { collection: "work", terms, names: [], limit: take - matches.length, cursor },
        fields,
        read,
        maps,
        proof?.capture,
      );
      if (!page) break;
      matches.push(...page.results.map((r) => r.id));
      if (!page.next || matches.length >= take) break;
      cursor = page.next;
    }
    return matches;
  };
  const perArm = Math.max(
    4,
    Math.floor(
      Math.min(MAX_FOUND, explicitOnly ? limit + 4 : Math.max(16, limit * 2)) / query.arms.length,
    ),
  );
  const exact = query.code ? fieldTerms(query.code.field, query.code.value) : undefined;
  const only = query.arms.length === 1 ? query.arms[0] : undefined;
  const prose =
    only && filters.length && !exact && !only.required.length
      ? [...new Set(only.words.filter((word) => !COMMON.has(word)))]
      : [];
  // For a filtered description, broad language and format postings can
  // dominate every page and obscure the rare descriptive words. Retrieve
  // small independent name, plot and description lists. Every candidate
  // still has to prove all filters together before contributing a score.
  const pages = await Promise.all(
    query.arms.map(async (arm) => {
      if (prose.length < 4) {
        const keys = exact ?? anchors(arm, filters);
        const first = lookup(keys, perArm, true);
        // Older work projections already carry complete media and language
        // postings. Probe those alongside ordinary names, preserving the
        // other terms so "Dune audio" does not scan every audiobook.
        const alternate = exact ?? anchors(arm, filters, true);
        if (alternate.every((key, i) => key === keys[i])) return first;
        return (await Promise.all([first, lookup(alternate, perArm)])).flat();
      }
      const end = prose.at(-1)!;
      const [first, second] = prose.slice(0, -1).sort((a, b) => b.length - a.length);
      const lists = await Promise.all([
        lookup(anchors(arm, []), 8),
        lookup(["plot\0" + first], 10),
        lookup(["plot\0" + end], 10),
        lookup(["description\0" + second, "description\0" + end], 20),
      ]);
      return lists.flat();
    }),
  );
  const ids = new Set(pages.flat());
  // A broad edition predicate can split a rare name across many pages.
  // Probe the name alone too and require full proof below for every ID.
  if (fields && !exact && only?.words.length && only.words.length <= 3 && ids.size < limit) {
    const required = only.required.filter((t) => positional(t.field));
    if (filters.length || required.length < only.required.length) {
      const names = await lookup(
        anchors({ ...only, required }, []),
        Math.min(MAX_FOUND - ids.size, 20),
      );
      for (const id of names) ids.add(id);
    }
  }
  // Resolve high-ranked semantic candidates by id, even far beyond the first page of a broad filter.
  if (fields && hard)
    await Promise.all(
      [...existing.keys()]
        .filter((id) => !ids.has(id))
        .map((id) => lookup(fieldTerms("identifier", id), 1)),
    );
  if (fields && !exact && prose.length < 4) {
    const other = query.arms.flatMap((arm, index) => {
      const page = pages[index]!;
      if (page.length >= limit) return [];
      if (page.length && !arm.words.length) {
        // An exact posting can hide a longer matching name in any field.
        // Keep the other predicates for the complete evidence check below.
        return arm.required.flatMap(({ field, together, words }) =>
          field && nameField(field) && positional(field) && !together
            ? words.flatMap((word) => nameKeys(word).slice(0, 2))
            : [],
        );
      }
      // All-name and all-metadata intersections can miss "English audio"
      // when only one word is a title. Keep the bounded word probes for
      // short pages, even if the intersection supplied some candidates.
      if (page.length && !query.or && existing.size >= limit) return [];
      const words = [
        ...arm.words,
        ...arm.required.flatMap((t) => (positional(t.field) ? t.words : [])),
      ].filter((w) => !COMMON.has(w));
      return words
        .sort((a, b) => b.length - a.length)
        .slice(0, 2)
        .flatMap((word) => [
          ...nameKeys(word),
          ...(!arm.required.length ? ["description\0" + word, "plot\0" + word] : []),
        ]);
    });
    const lists = await Promise.all(
      [...new Set(other)].slice(0, 8).map((term) => lookup([term, ...filters].slice(0, 12), 8)),
    );
    for (const id of lists.flat()) ids.add(id);
  }
  for (const id of existing.keys()) ids.add(id);
  const matches: Match[] = [];
  const known = new Set<string>();
  const ordered = Array.from(ids);
  const docs = await Promise.all(ordered.map((id) => proof?.work(id)));
  for (const [i, id] of ordered.entries()) {
    const prior = existing.get(id);
    // A legacy display row is sufficient to prove a positive title or author match only.
    const evidence =
      docs[i] ??
      (prior && (!hard || !fields)
        ? { parts: [{ title: [prior.title], author: [...prior.authors] }], truncated: true }
        : undefined);
    if (!evidence) continue;
    const book = prior ?? { ...visible(id, evidence), score: 0 };
    if (!book.title) continue;

    for (const side of query.arms) {
      const places = qualify(evidence, side, exact ? [...exact, ...filters] : filters);
      if (!places) continue;
      const share = query.or ? 0 : textShare(evidence, side.words, known);
      const profile = strengths(places, side, known);
      matches.push({
        book: share && !prior ? { ...book, score: share } : book,
        profile,
        retrieved: !!prior || share > 0,
      });
    }
  }
  const ranked = matches.map((match) => ({ ...match, name: named(match.profile, known) }));
  const byName = ranked.some((m) => m.name.every);
  const unique = new Map<string, FoundBook>();
  const identified = new Set<string>();
  for (const { book, name, retrieved, profile } of ranked) {
    if (query.or && (!name.score || (byName && !name.every))) continue;
    if (!retrieved && !name.score && !exact) continue;
    if (exact || profile.identifier) identified.add(book.id);
    const score = identified.has(book.id) ? 1 : scoreBook(book, name, byName, meaning);
    if (!score) continue;
    if (score > (unique.get(book.id)?.score ?? 0)) unique.set(book.id, { ...book, score });
  }
  const priorOrder = new Map([...existing.keys()].map((id, i) => [id, i]));
  const books = Array.from(unique.values()).sort(
    (a, b) =>
      Number(identified.has(b.id)) - Number(identified.has(a.id)) ||
      b.score - a.score ||
      (priorOrder.get(a.id) ?? MAX_FOUND) - (priorOrder.get(b.id) ?? MAX_FOUND) ||
      a.id.localeCompare(b.id),
  );
  const copies = new Set<bigint>();
  const distinct = books.filter((book) => {
    const key = copyKey(book.title, book.authors[0] ?? "");
    if (copies.has(key)) return false;
    copies.add(key);
    return true;
  });
  return {
    books: distinct.slice(0, limit).map((book) => ({ ...book, score: roundScore(book.score) })),
    meaning,
  };
}
