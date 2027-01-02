/** One bounded retrieval plan for the public API, the MCP tool and CatalogBooks. */
import { bookQuery, nameField, nameKeys, positional, type Arm } from "./book-query.ts";
import { recommendationText, type BookSearchOptions } from "./recommendation.ts";
import { MAX_EVIDENCE, evidenceRef, parseEvidence, type Evidence } from "./book-evidence.ts";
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
import {
  type PostingPages,
  absentFilter,
  fieldRoot,
  FieldMaps,
  fieldTerms,
  parseFields,
  searchFields,
} from "./field-search.ts";
import { fieldLanguage, languageOfTag } from "./languages.ts";
import { combinePlots } from "./plot-search.ts";
import { inTime } from "./book-reads.ts";
import { changedRows, type FieldRelease } from "./field-updates.ts";
import {
  MAX_FOUND,
  bookKey,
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
  /** Optional synopsis vectors from exactly this immutable release. */
  plot?: (query: SearchVector, read: RangeReader) => Promise<FoundBook[]>;
  /** Existing hybrid retrieval, absent while the search generation is being built. */
  retrieve:
    | ((
        text: string,
        limit: number,
        vector: Promise<SearchVector | undefined>,
        read: RangeReader,
      ) => Promise<Found>)
    | undefined;
}

/** Share six storage slots across the ranked and metadata branches of a single request. */
function together(reader: RangeReader, slots = 6): RangeReader {
  const waiting: (() => void)[] = [];
  let active = 0;
  return async (...args) => {
    if (active >= slots) await new Promise<void>((resolve) => waiting.push(resolve));
    else active++;
    try {
      return await reader(...args);
    } finally {
      const next = waiting.shift();
      if (next) next();
      else active--;
    }
  };
}

/** Leave half the request's slots for regular search, even if plot reads stall. */
async function optionalPlots(
  plot: NonNullable<BookSources["plot"]>,
  vector: SearchVector,
  shared: RangeReader,
) {
  // A single stalled range must not discard other partitions. Stop
  // waiting for bytes just before the outer limit, leaving time to merge.
  const until = Date.now() + 2500;
  let done = false;
  const load = together(async (...args) => {
    if (done || Date.now() >= until) throw Error("Plot search ended");
    return shared(...args);
  }, 3);
  const read: RangeReader = async (...args) => {
    const left = until - Date.now();
    const bytes = left > 0 ? await inTime(load(...args), left) : undefined;
    if (!bytes) throw Error("Plot range timed out");
    return bytes;
  };
  try {
    return await inTime(plot(vector, read), 2600);
  } catch {
    return undefined;
  } finally {
    done = true;
  }
}

/** Per-search cap on private metadata transfer and operations, independent of OR count. */
function budget(reader: RangeReader) {
  let left = 8 * 1024 * 1024,
    requests = 320;
  const loaded = new Map<string, Promise<Uint8Array>>();
  const read: RangeReader = async (path, offset, length, size) => {
    const key = path + "@" + offset + "+" + length;
    const data = loaded.get(key);
    if (data) return data;
    if (--requests < 0 || (left -= length) < 0) throw new Error("metadata search budget");
    const result = reader(path, offset, length, size);
    loaded.set(key, result);
    return result;
  };
  return { read, remaining: () => left };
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
function proofs(fields: string | FieldRelease, allowance: ReturnType<typeof budget>) {
  type Ref = NonNullable<ReturnType<typeof evidenceRef>>;
  const refs = new Map<string, Ref>();
  const root = fieldRoot("work", typeof fields === "string" ? fields : fields.base);
  // This is the last phase of the query. Only spare bytes can bridge gaps,
  // and even a full page of adjacent ids cannot grow a read above 256 KiB.
  const load = async (ids: readonly string[]): Promise<(Evidence | undefined)[]> => {
    const wanted = ids.flatMap((id, at) => {
      const ref = refs.get(id);
      return ref ? [{ ...ref, id, at }] : [];
    });
    const result = Array<Evidence | undefined>(ids.length).fill(undefined);
    let spare = Math.min(
      65536,
      Math.max(0, allowance.remaining() - wanted.reduce((sum, ref) => sum + ref.length, 0)),
    );
    const groups: { path: string; offset: number; end: number; items: typeof wanted }[] = [];
    for (const item of wanted.sort((a, b) =>
      a.path < b.path ? -1 : a.path > b.path ? 1 : a.offset - b.offset,
    )) {
      const last = groups.at(-1);
      const end = item.offset + item.length;
      if (
        last &&
        item.path === last.path &&
        item.offset >= last.end &&
        item.offset - last.end <= Math.min(4096, spare) &&
        end - last.offset <= MAX_EVIDENCE
      ) {
        spare -= item.offset - last.end;
        last.end = end;
        last.items.push(item);
      } else groups.push({ path: item.path, offset: item.offset, end, items: [item] });
    }
    await Promise.all(
      groups.map(async ({ path, offset, end, items }) => {
        const length = end - offset;
        const bytes = await allowance.read(
          root + path,
          offset,
          length,
          offset ? undefined : length,
        );
        if (bytes.length !== length) throw new Error("invalid work evidence");
        for (const { id, at, offset: start, length } of items) {
          const checked = parseEvidence(
            id,
            bytes.subarray(start - offset, start - offset + length),
          );
          if (!checked) throw new Error("invalid work evidence");
          result[at] = checked;
        }
      }),
    );
    return result;
  };
  return {
    load,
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
  const allowance = budget(together(reader));
  const proof = proofs(release, allowance);
  const page = await searchFields(query, release, allowance.read, maps, proof.capture);
  if (!page) return undefined;
  const docs = await proof.load(page.results.map((item) => item.id));
  const hits = docs.map((evidence) => {
    if (!evidence) throw new Error("missing work proof");
    const fits = editionCheck(evidence.parts[0]!, query.terms);
    return fits() || evidence.parts.slice(1).some(fits);
  });
  return { ...page, results: page.results.filter((_, i) => hits[i]) };
}

/** Never retrieve text or evaluate names for a predicate that cannot be proven. */
export async function unifiedSearch(
  text: string,
  limit: number,
  filters: readonly string[],
  sources: BookSources,
  options?: BookSearchOptions,
): Promise<Found | undefined> {
  const { fields, maps, retrieve } = sources;
  if (!fields && !retrieve) return undefined;
  // Keep ordinary searches, structured conditions and field-only deployments literal.
  // A recommendation still takes just one trip through the same retrieval plan.
  const phrase = !filters.length && retrieve ? recommendationText(text, options) : text;
  const query = bookQuery(phrase);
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
  const shared = together(sources.read);
  const allowance = budget(shared);
  const { read } = allowance;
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
  const proof = fields ? proofs(fields, allowance) : undefined;
  // Later pages and independent fallback arms reuse immutable posting slices.
  const postings: PostingPages = new Map();
  let completeSeries = false;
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
        postings,
      );
      if (!page) break;
      matches.push(...page.results.map((r) => r.id));
      if (primary && page.next === null && matches.length > 0 && matches.length <= limit)
        completeSeries = true;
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
  const runRanking =
    retrieve && lexical && (!explicitOnly || rankedNames) && (!query.code || !fields)
      ? retrieve
      : undefined;
  // Only probe a mandatory key that the primary plan reads anyway. The
  // request memoizes that exact range. Prose, identifier and update paths
  // can skip that directory or supply a replacement absent from the base.
  const selective = filters.find((key) =>
    /^(?:title|series|author|identifier|asin|isbn)\0.{7,}$/u.test(key),
  );
  if (
    typeof fields === "string" &&
    runRanking &&
    !exact &&
    prose.length < 4 &&
    selective &&
    query.arms.some((arm) => anchors(arm, filters).includes(selective)) &&
    (await absentFilter(selective, fields, read, maps))
  )
    return { books: [], meaning: false };
  // For a filtered description, broad language and format postings can
  // dominate every page and obscure the rare descriptive words. Retrieve
  // small independent name, plot and description lists. Every candidate
  // still has to prove all filters together before contributing a score.
  // A constrained search always needs metadata, even for a perfect title.
  // Start it with ranked retrieval. Simple searches retain their fast path.
  const primaryPages = () =>
    Promise.all(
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
  // Siblings are sorted by volume number by the caller. For a single
  // literal series with every ID in hand, the hybrid branch can only
  // break ties. Retain it for incomplete pages and ordinary searches.
  const siblings =
    options?.siblings === true &&
    !options.recommend &&
    explicitOnly &&
    only?.required.length === 1 &&
    only.required[0]?.field === "series" &&
    !only.excluded.length &&
    !filters.length &&
    !exact;
  const primary = !simple && fields && !semanticOnly ? primaryPages() : undefined;
  let vector: Promise<SearchVector | undefined> | undefined;
  const embedding = () =>
    (vector ??= query.meaning ? sources.vector(query.meaning) : Promise.resolve(undefined));
  const rankedBooks = async () => {
    if (!runRanking) return undefined;
    if (siblings) {
      await primary;
      if (completeSeries) return undefined;
    }
    return runRanking(lexical, wanted, embedding(), shared);
  };
  const [started, rankedPage, changes, plots] = await Promise.all([
    primary,
    rankedBooks(),
    release ? changedRows("work", release, read) : undefined,
    sources.plot &&
    options?.related !== true &&
    simple &&
    !release &&
    runRanking &&
    phrase === text &&
    (only?.words.length ?? 0) >= 6
      ? embedding().then((v) => (v ? optionalPlots(sources.plot!, v, shared) : undefined))
      : undefined,
  ]);
  const hybrid =
    rankedPage && plots?.length
      ? { ...rankedPage, books: combinePlots(rankedPage.books, plots, limit) }
      : rankedPage;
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
  const pages = started ?? (await primaryPages());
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
  // After checking the whole name, a full semantic page can still miss
  // a three-word title with a typo. Intersect the other two stems for
  // each possible miss instead of expanding eight single-word postings.
  // A language or format hint still needs the broad mixed-field path.
  const stems =
    fields && simple && only && !ids.size && !release && meaning && existing.size >= limit
      ? anchors(only, [], true)
      : [];
  const repairName = stems.length === 3 && stems.every((term) => term.startsWith("~"));
  if (repairName) {
    const pairs = await Promise.all(
      stems.map((skip) =>
        lookup(
          stems.filter((term) => term !== skip),
          4,
        ),
      ),
    );
    for (const id of pairs.flat()) ids.add(id);
  } else if (fields && !exact && prose.length < 4) {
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
  const docs = await proof?.load(ordered);
  for (const [i, id] of ordered.entries()) {
    const prior = existing.get(id);
    // A legacy display row is sufficient to prove a positive title or author match only.
    const evidence =
      docs?.[i] ??
      (prior && (!hard || !fields)
        ? { parts: [{ title: [prior.title], author: [...prior.authors] }], truncated: true }
        : undefined);
    if (!evidence) continue;
    const book = prior ?? { ...visible(id, evidence), score: 0 };
    if (!book.title) continue;

    for (const side of query.arms) {
      const places = qualify(evidence, side, exact ? [...exact, ...filters] : filters);
      if (!places) continue;
      // The extra pairs only repair names. A matching passage on a partial
      // title must not displace an already complete semantic result.
      const share = query.or || repairName ? 0 : textShare(evidence, side.words, known);
      // A pair-only candidate can still be rejected for missing the
      // third word. Its spelling must never veto another name's repair.
      // The ordinary results still supply the shared spellings.
      const profile = strengths(places, side, repairName && !prior ? new Set() : known);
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
    if (repairName && !retrieved && !name.every) continue;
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
    const key = bookKey(existing.get(book.id) ?? book);
    if (copies.has(key)) return false;
    copies.add(key);
    return true;
  });
  return {
    books: distinct.slice(0, limit).map((book) => ({ ...book, score: roundScore(book.score) })),
    meaning,
  };
}
