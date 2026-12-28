import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  fetchTitleMetaBatch,
  searchCatalog,
  userFacingApiError,
  type CatalogSearchHit,
  type TitleMeta,
  type TitleRequest,
} from "@/lib/api";
import {
  applyTitleMeta,
  catalogTitleFromHit,
  titleNeedsMeta,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import { useKeyChanged } from "@/lib/hooks";
import {
  joinHits,
  resolvedChoices,
  storeSearchRequest,
  type StoreSearchDefaults,
  type StoreSearchRequest,
} from "@/lib/storeSearch";
import type { StoreSearchAddress } from "@/lib/storeSearchAddress";
import { followTasteMatches } from "@/lib/tasteMatches";
import { wishlistUuidForHit } from "@/lib/wishMatch";

/** Results asked for at a time. */
const RESULTS_PAGE_SIZE = 24;

/** The results of a store search as they come in. */
export type StoreResults = {
  /** The titles of the last answer, in the stores' order. */
  titles: CatalogTitle[];
  /** Every title seen for this text, field and language, whatever the filters. */
  pool: CatalogTitle[];
  /** Whether an answer to the search as it now stands is awaited. */
  searching: boolean;
  /** Whether any answer has come in since the page opened. */
  answered: boolean;
  /** Why the search failed; null when it did not. */
  failure: string | null;
  /** The stores that did not answer, so the results may lack their books. */
  unanswered: readonly string[];
  /** Whether the stores have more. */
  more: boolean;
  /** Where reading the next page is. */
  next: "idle" | "loading" | "failed";
  /** Reads the next page. */
  loadMore: () => void;
  /** Asks the stores again. */
  retry: () => void;
};

/** The rows of a search, where the next ones start, and what they lack. */
type Rows = {
  hits: CatalogSearchHit[];
  cursor: string | null;
  /** The stores that did not answer for one of the pages. */
  unanswered: readonly string[];
};

/** The rows before any answer. */
const NO_ROWS: Rows = { hits: [], cursor: null, unanswered: [] };

/**
 * Searches the stores and follows the search as it changes. The last
 * results stay until the next ones are in, so the page does not empty
 * while someone types.
 *
 * @param search - The search.
 * @param defaults - The viewer's preferences; null until they are read,
 *   and nothing is asked before.
 * @param wishlist - The viewer's wishes, for the ones among the results.
 * @returns The results.
 */
export function useStoreResults(
  search: StoreSearchAddress,
  defaults: StoreSearchDefaults | null,
  wishlist: TitleRequest[],
): StoreResults {
  const request = defaults ? JSON.stringify(storeSearchRequest(search, defaults)) : null;
  const scope = defaults
    ? JSON.stringify([search.q, search.field, resolvedChoices(search, defaults).language])
    : null;
  const [attempt, setAttempt] = useState(0);
  const [rows, setRows] = useState<Rows>(NO_ROWS);
  const [seen, setSeen] = useState<CatalogSearchHit[]>([]);
  const [metas, setMetas] = useState<Record<string, TitleMeta>>({});
  const [matches, setMatches] = useState<Record<string, number>>({});
  const [searching, setSearching] = useState(true);
  const [answered, setAnswered] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [next, setNext] = useState<StoreResults["next"]>("idle");
  // An answer for a search that has changed since is dropped.
  const generation = useRef(0);
  // What was seen for other text says nothing about this one's choices.
  const seenFor = useRef<string | null>(null);

  const changed = useKeyChanged(`${request}#${attempt}`);
  if (changed) {
    setSearching(true);
    setFailure(null);
    setNext("idle");
  }

  const takeIn = useCallback(async (hits: CatalogSearchHit[]) => {
    const sparse = hits.map((hit) => catalogTitleFromHit(hit)).filter(titleNeedsMeta);
    if (sparse.length === 0) return;
    try {
      const found = await fetchTitleMetaBatch(
        sparse.map((title) => ({
          title: title.title,
          authors: title.authors,
          asin: title.asin,
          isbn: title.isbn,
          narrators: title.narrators,
          length_minutes: title.length_minutes,
          store_editions: title.store_editions,
        })),
      );
      setMetas((prev) => {
        const joined = { ...prev };
        sparse.forEach((title, i) => {
          const meta = found[i];
          if (meta) joined[title.work_key] = meta;
        });
        return joined;
      });
    } catch {
      // The results stand with what the stores' searches said.
    }
  }, []);

  const measure = useCallback(
    (hits: CatalogSearchHit[], at: number) =>
      followTasteMatches(
        hits,
        () => at === generation.current,
        (found) => setMatches((prev) => ({ ...prev, ...found })),
      ),
    [],
  );

  useEffect(() => {
    if (!request) return;
    const at = ++generation.current;
    const { q, options } = JSON.parse(request) as StoreSearchRequest;
    void searchCatalog(q, { ...options, page_size: RESULTS_PAGE_SIZE })
      .then((page) => {
        if (at !== generation.current) return;
        const hits = joinHits([], page.items);
        const sameScope = seenFor.current === scope;
        seenFor.current = scope;
        setSeen((prev) => (sameScope ? joinHits(prev, hits) : hits));
        setRows({
          hits,
          cursor: page.has_more ? (page.next_cursor ?? null) : null,
          unanswered: page.unanswered ?? [],
        });
        setAnswered(true);
        setSearching(false);
        void takeIn(hits);
        void measure(hits, at);
      })
      .catch((err: unknown) => {
        if (at !== generation.current) return;
        setRows(NO_ROWS);
        setFailure(
          userFacingApiError(err, "Couldn't search the stores. Try again, or narrow the filters."),
        );
        setSearching(false);
      });
    return () => {
      generation.current += 1;
    };
  }, [request, scope, attempt, takeIn, measure]);

  const loadMore = useCallback(() => {
    if (!request || searching || next === "loading" || !rows.cursor) return;
    const at = generation.current;
    const { q, options } = JSON.parse(request) as StoreSearchRequest;
    setNext("loading");
    void searchCatalog(q, { ...options, page_size: RESULTS_PAGE_SIZE, cursor: rows.cursor })
      .then((page) => {
        if (at !== generation.current) return;
        setSeen((prev) => joinHits(prev, page.items));
        setRows((prev) => ({
          hits: joinHits(prev.hits, page.items),
          cursor: page.has_more ? (page.next_cursor ?? null) : null,
          unanswered: [...new Set([...prev.unanswered, ...(page.unanswered ?? [])])],
        }));
        setNext("idle");
        void takeIn(page.items);
        void measure(page.items, at);
      })
      .catch(() => {
        if (at === generation.current) setNext("failed");
      });
  }, [request, searching, next, rows.cursor, takeIn, measure]);

  const titleOf = useCallback(
    (hit: CatalogSearchHit) => ({
      ...applyTitleMeta(
        catalogTitleFromHit(hit, wishlistUuidForHit(wishlist, hit)),
        metas[hit.work_key],
      ),
      taste_match: hit.taste_match ?? matches[hit.work_key] ?? null,
    }),
    [wishlist, metas, matches],
  );
  return {
    titles: useMemo(() => rows.hits.map(titleOf), [rows.hits, titleOf]),
    pool: useMemo(() => seen.map(titleOf), [seen, titleOf]),
    searching,
    answered,
    failure,
    unanswered: rows.unanswered,
    more: rows.cursor !== null,
    next,
    loadMore,
    retry: useCallback(() => setAttempt((n) => n + 1), []),
  };
}
