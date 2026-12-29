import { useEffect, useMemo, useRef, useState } from "react";
import {
  ApiError,
  acquirableEditions,
  createWishlistItem,
  fetchPurchaseHints,
  fetchRequestQueue,
  fetchTitleMeta,
  fetchWishlist,
  fetchWork,
  fetchWorkEntities,
  fetchWorks,
  removeWishlistItem,
  takeFreeTitle,
  triggerAcquire,
  userFacingApiError,
  type GlobalQueueEntry,
  type PortalSource,
  type PurchaseHint,
  type PurchaseHintsQuery,
  type StoreEdition,
  type TitleMeta,
  type TitleRequest,
  type WorkDetail,
  type WorkEntities,
  type WorkFormat,
  type WorkState,
} from "@/lib/api";
import {
  bookDetail,
  freshen,
  isHeld,
  joinedQueueEntry,
  librarySearchFor,
  titleOfWork,
  wishOn,
  withWish,
} from "@/lib/bookDetail";
import { announceBookChange } from "@/lib/bookNav";
import { fetchStoreBook, fetchWorkCard } from "@/lib/bookPage";
import { formatFromSearch, searchWithFormat, type BookRoute, type BookSeed } from "@/lib/bookRoute";
import {
  attachWishersFromQueue,
  catalogTitleFromRec,
  descriptionLooksComplete,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import { loadEnabledSources } from "@/lib/enabledSources";
import { isAudioFormat } from "@/lib/formats";
import { useNewestRead, useLoad, useLoadOn, useLatest } from "@/lib/hooks";
import { useLiveRefresh } from "@/lib/live";
import { openEdition, unfinishedOpenEdition } from "@/lib/openStores";
import { PRICE_RETRY_DELAYS_MS } from "@/lib/priceRetries";
import { mergePrices, type PriceAnswer } from "@/lib/storeSearch";
import type { TitleDetail } from "@/lib/titleDetail";
import { formatOfTitle, hasEdition, openingFormat, workIn } from "@/lib/versions";

/** How far a book page's first read got. */
type BookState = "loading" | "ready" | "missing" | "failed";

/** What a book page reads and can do; see {@link useBookPage}. */
export interface BookPageData {
  /** `missing` for a book nobody knows, `failed` when the library did not answer. */
  state: BookState;
  /** The book as known so far; null until anything is. */
  detail: TitleDetail | null;
  /** The title the page was opened with or read itself, without the patron's wish. */
  title: CatalogTitle | null;
  /** The library's record, when it holds the book, in every format. */
  work: WorkDetail | null;
  /** What is known of the book, held or not, in every format. */
  record: WorkDetail | null;
  /** The format the page shows; null while no record says which there are. */
  format: WorkFormat | null;
  /** Shows another format, which the page's address then names. */
  setFormat: (format: WorkFormat) => void;
  /**
   * Whether the library holds the kind of recording the page is about. False
   * with a `work` for a dramatised edition of a book held as a narration.
   */
  recordingHeld: boolean;
  /** Whether the library holds that recording in the format shown, too. */
  formatHeld: boolean;
  /** The work's id, held or not, when one is known. */
  workId: string | null;
  /** The work's series and people with their page ids, once read. */
  names: WorkEntities | null;
  /** Whether those names are still being read. */
  namesBusy: boolean;
  /** The stores' answers on price. */
  hints: PurchaseHint[];
  /** Whether the stores are still being asked. */
  hintsBusy: boolean;
  /**
   * The book as the stores were asked about it, once they answered; `null`
   * until then, and for one whose prices are not shown.
   */
  pricedQuery: PurchaseHintsQuery | null;
  /** Whether a wish or an acquire is being saved. */
  busy: boolean;
  /** What went wrong with the patron's last action. */
  problem: string | null;
  /** Shows a problem, or clears it with null. */
  setProblem: (problem: string | null) => void;
  /** Reads the book again. */
  reload: () => Promise<void>;
  /** Wishes for the book. */
  wish: () => Promise<void>;
  /**
   * As `wish`, for a caller that says itself what went wrong: throws when
   * the wish was not stored.
   */
  sendWish: () => Promise<void>;
  /** Takes the patron's wish for it back. */
  unwish: () => Promise<void>;
  /**
   * The edition a store gives away with no sign-in, when the library has no
   * copy of the book.
   */
  freeEdition: StoreEdition | null;
  /** Adds {@link BookPageData.freeEdition} to the library and downloads it. */
  addFree: () => Promise<void>;
  /**
   * Queues held editions that are not acquired yet: those given, else every
   * one in the format shown.
   */
  acquire: (editions?: string[]) => Promise<void>;
  /** Takes over the patron's own state after a save. */
  setOwnState: (state: WorkState) => void;
}

/** What a page's first read found. */
interface Found {
  /** The stores' card, or what the page was opened with. */
  title: CatalogTitle | null;
  /** The library's record of a held book. */
  work: WorkDetail | null;
  /** What the library knows of a book it does not hold. */
  known?: WorkDetail | null;
  /** Whether the address names a kind of recording the held book lacks. */
  otherRecording?: boolean;
}

/** Whether a read failed because there is no such book. */
function isMissing(err: unknown): boolean {
  return err instanceof ApiError && err.status === 404;
}

/**
 * Reads the book of a `/books/<work>` address: the library's record of a
 * held book, else the stores' card of the work.
 *
 * @param workId - The work.
 * @param seed - The title the page was opened with.
 * @returns What was found.
 * @throws ApiError 404 when neither knows the work.
 */
async function readWork(workId: string, seed: CatalogTitle | null): Promise<Found> {
  let known: WorkDetail | null = null;
  try {
    known = await fetchWork(workId);
    if (isHeld(known)) return { title: seed ?? titleOfWork(known), work: known };
  } catch (err) {
    if (!isMissing(err)) throw err;
  }
  try {
    const { card } = await fetchWorkCard(workId);
    return { title: freshen(seed, catalogTitleFromRec(card, null)), work: null, known };
  } catch (err) {
    if (!isMissing(err)) throw err;
    if (seed) return { title: seed, work: null, known };
    if (!known) throw err;
    // A work nobody holds and no store lists: what the library knows of it.
    const authors = known.authors.join(", ");
    return {
      title: {
        work_key: "",
        title: known.title,
        authors: authors || null,
        narrators: null,
        series: known.series,
        series_index: known.series_position,
        asin: null,
        isbn: null,
        cover_url: null,
        cover_path: known.editions.find((e) => e.cover_path)?.cover_path ?? null,
        store_editions: [],
        sources: [],
        description: known.description,
        catalog_work_id: known.id,
      },
      work: null,
      known,
    };
  }
}

/**
 * Reads the book of a `/books/<store>/<product>` address: the store's card,
 * with the library's record when it holds the work.
 *
 * @param store - The storefront's id.
 * @param product - The product's id there.
 * @param seed - The title the page was opened with.
 * @returns What was found.
 * @throws ApiError 404 when nothing knows the product.
 */
async function readProduct(
  store: string,
  product: string,
  seed: CatalogTitle | null,
): Promise<Found> {
  let title = seed;
  let heldWork = "";
  let otherRecording = false;
  try {
    const { held, recording_held, card } = await fetchStoreBook(store, product);
    title = freshen(seed, catalogTitleFromRec(card, null));
    if (held) heldWork = card.work_id ?? "";
    otherRecording = held && !recording_held;
  } catch (err) {
    if (!isMissing(err) || !seed) throw err;
    // A shelf's card outlives its store's answer, and a linked library's
    // names a store that may not be here: the work it names still reads.
    // A search result beside another edition here names the held work.
    heldWork = seed.library_work_id?.trim() ?? "";
    const named = seed.catalog_work_id?.trim() || seed.wish_work_id?.trim();
    if (!heldWork && named) return readWork(named, seed);
  }
  const work = heldWork
    ? await fetchWork(heldWork).catch((err: unknown) => {
        // Gone since; any other failure must not pass for "not held".
        if (isMissing(err)) return null;
        throw err;
      })
    : title
      ? await heldCopy(title)
      : null;
  const listed = work ? null : title?.catalog_work_id?.trim();
  // An extra: the formats and versions of a book the library does not hold.
  const known = listed ? await fetchWork(listed).catch(() => null) : null;
  return { title, work, known, otherRecording };
}

/**
 * The library's record of a title no card ties to a work: by ASIN or ISBN,
 * else by title and first author.
 *
 * @param title - The title.
 * @returns The record of the held book, or null.
 */
async function heldCopy(title: CatalogTitle): Promise<WorkDetail | null> {
  const search = librarySearchFor(title);
  if (!search) return null;
  try {
    const { works } = await fetchWorks({ q: search.q, limit: 8 });
    const plain = (text: string | null | undefined) => (text ?? "").trim().toLowerCase();
    const author = plain((title.authors ?? "").split(",")[0]);
    // Two works can share a title; by title, the author must match too.
    const match = search.byId
      ? works[0]
      : works.find(
          (w) =>
            plain(w.title) === plain(title.title) &&
            (author === "" || (w.authors ?? "").split(",").some((name) => plain(name) === author)),
        );
    return match ? await fetchWork(match.id) : null;
  } catch {
    // An extra: also before the works search is built.
    return null;
  }
}

/**
 * The price lookup a price key stands for: the edition of a store the book
 * comes from first, else the first one named.
 *
 * @param key - The key {@link useBookPage} builds.
 * @returns The lookup.
 */
function priceQueryOf(key: string): PurchaseHintsQuery {
  const { sources, ...query } = JSON.parse(key) as PurchaseHintsQuery & {
    store_editions: StoreEdition[];
    sources: string[];
  };
  const primary =
    query.store_editions.find((e) =>
      sources.some((s) => s.toLowerCase() === e.source.toLowerCase()),
    ) ?? query.store_editions[0];
  return {
    ...query,
    candidate_source: primary?.source,
    candidate_product_id: primary?.product_id,
  };
}

/**
 * Everything a book page shows and does, for one address. Give the page a
 * `key` of the address, so another book starts afresh.
 *
 * What the page was opened with shows at once; the library's record or the
 * stores' card replaces it, then the public catalogs, the stores' prices
 * and the patron's wishes fill in as they answer.
 *
 * @param route - The book.
 * @param seed - What the page it was opened from knew of it.
 * @returns The book and what can be done with it.
 */
export function useBookPage(route: BookRoute, seed: BookSeed | null): BookPageData {
  const [state, setState] = useState<BookState>(seed ? "ready" : "loading");
  const [found, setFound] = useState<Found>({ title: seed?.title ?? null, work: null });
  const [meta, setMeta] = useState<TitleMeta | null>(null);
  const [wishes, setWishes] = useState<TitleRequest[] | null>(null);
  const [queue, setQueue] = useState<GlobalQueueEntry[]>([]);
  // Null names of a work are ones that could not be read.
  const [names, setNames] = useState<{ work: string; names: WorkEntities | null } | null>(null);
  const [hints, setHints] = useState<PurchaseHint[] | null>(null);
  // The keys of the last answered reads, so one still running shows as such.
  const [pricedKey, setPricedKey] = useState("");
  const [settled, setSettled] = useState(false);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  const recording = "store" in route;
  const seedTitle = useRef(seed?.title ?? null);
  const newest = useNewestRead();
  // Whether a read is under way, whose answer a save would make stale.
  const reading = useRef(false);
  const reload = async () => {
    const current = newest();
    reading.current = true;
    try {
      const next = await ("work" in route
        ? readWork(route.work, seedTitle.current)
        : readProduct(route.store, route.product, seedTitle.current));
      if (!current()) return;
      setFound(next);
      setState("ready");
    } catch (err) {
      if (!current()) return;
      // A title already on screen stays; only its fresher record is missing.
      setState((was) => (was === "ready" ? was : isMissing(err) ? "missing" : "failed"));
    } finally {
      if (current()) {
        reading.current = false;
        setSettled(true);
      }
    }
  };
  const latestReload = useLatest(reload);
  const [firstLoad] = useState(() => () => latestReload.current());
  useLoad(firstLoad);
  // An acquire that finishes, or a scan that adds an edition, shows here.
  useLiveRefresh(["library"], () => latestReload.current(), { pollMs: 0 });

  const [stores, setStores] = useState<PortalSource[]>([]);
  useLoadOn(null, async () => setStores(await loadEnabledSources()));

  const newestWishes = useNewestRead();
  const readWishes = async () => {
    const current = newestWishes();
    const [mine, everyone] = await Promise.allSettled([fetchWishlist(), fetchRequestQueue()]);
    if (!current()) return;
    if (mine.status === "fulfilled") setWishes(mine.value);
    if (everyone.status === "fulfilled") setQueue(everyone.value);
  };
  const latestWishes = useLatest(readWishes);
  const [firstWishes] = useState(() => () => latestWishes.current());
  useLoad(firstWishes);

  // The stores' title with the patron's wish and everyone who wished.
  const title = useMemo(() => {
    const listed = found.title;
    if (!listed || wishes === null) return listed;
    const mine = wishOn(wishes, listed, !recording);
    const wished = withWish(listed, mine);
    return attachWishersFromQueue(wished, queue, mine);
  }, [found.title, wishes, queue, recording]);

  const work = found.work;
  const known = found.known ?? null;
  const record = work ?? known;
  const [asked, setAsked] = useState(() => formatFromSearch(window.location.search));
  const format = useMemo(
    () =>
      record
        ? openingFormat(
            record,
            asked,
            "store" in route ? { source: route.store, product_id: route.product } : null,
          )
        : null,
    [record, asked, route],
  );
  // Whether the page is about another format than the stores' title.
  const otherFormat = record !== null && format !== formatOfTitle(record, found.title);
  const setFormat = (next: WorkFormat) => {
    setAsked(next);
    const { pathname, search, hash } = window.location;
    // A reload, and Back from the next page, open the same format.
    window.history.replaceState(
      window.history.state,
      "",
      `${pathname}${searchWithFormat(search, next)}${hash}`,
    );
  };
  const commerce = seed?.commerce ?? false;
  const plain = useMemo(
    () => bookDetail({ title, work, known, format, meta, recording, commerce }),
    [title, work, known, format, meta, recording, commerce],
  );
  const workId =
    record?.id ??
    (plain?.held_work_id?.trim() ||
      plain?.catalog_work_id?.trim() ||
      plain?.wish_work_id?.trim() ||
      ("work" in route ? route.work : null));

  // The work's series and people, so their names open their pages.
  useEffect(() => {
    if (!workId) return;
    let cancelled = false;
    void fetchWorkEntities(workId)
      .then((answer) => {
        if (!cancelled) setNames({ work: workId, names: answer });
      })
      .catch(() => {
        // The names keep their search links.
        if (!cancelled) setNames({ work: workId, names: null });
      });
    return () => {
      cancelled = true;
    };
  }, [workId]);
  const people = names !== null && names.work === workId ? names.names : null;
  // A store's book has a work, and so names, only once its record is read.
  const namesBusy = workId ? names?.work !== workId : !settled;

  // A record that says of no edition who reads it: the work's people do.
  const detail = useMemo(() => {
    if (format && !isAudioFormat(format)) return plain;
    if (!plain || plain.narrators || !people?.narrators.length) return plain;
    return { ...plain, narrators: people.narrators.map((n) => n.name).join(", ") };
  }, [plain, people, format]);

  // The public catalogs, asked once the book's own record is in and only
  // for what it lacks.
  const base = useMemo(
    () =>
      // The catalogs are of the stores' own format.
      settled && !otherFormat
        ? bookDetail({ title: found.title, work, known, format, meta: null, recording, commerce })
        : null,
    [settled, otherFormat, found.title, work, known, format, recording, commerce],
  );
  const complete = Boolean(
    base &&
    descriptionLooksComplete(base.description) &&
    base.length_minutes != null &&
    base.publisher?.trim() &&
    base.narrators?.trim() &&
    base.categories?.trim() &&
    base.asin?.trim(),
  );
  const metaQuery =
    base && !complete
      ? JSON.stringify({
          title: base.title,
          authors: base.authors,
          asin: base.asin,
          isbn: base.isbn,
          narrators: base.narrators,
          length_minutes: base.length_minutes,
          store_editions: base.store_editions ?? [],
        })
      : null;
  useEffect(() => {
    if (metaQuery === null) return;
    let cancelled = false;
    void fetchTitleMeta(JSON.parse(metaQuery) as Parameters<typeof fetchTitleMeta>[0])
      .then((answer) => {
        if (!cancelled && answer) setMeta(answer);
      })
      .catch(() => {
        // What the book's own record says stands.
      });
    return () => {
      cancelled = true;
    };
  }, [metaQuery]);

  // The stores' prices. The catalogs can add an ASIN or ISBN, which asks again.
  const priceKey =
    detail?.showCommerce === true
      ? JSON.stringify({
          title: detail.title,
          authors: detail.authors,
          asin: detail.asin?.trim() || undefined,
          isbn: detail.isbn?.trim() || undefined,
          store_editions: detail.store_editions ?? [],
          sources: detail.sources ?? [],
        })
      : "";
  // A store that was late is asked again, and its offer joins the others.
  const shownHints = useLatest(hints ?? detail?.purchase_hints ?? []);
  useEffect(() => {
    if (!priceKey) return;
    let cancelled = false;
    let retry: ReturnType<typeof setTimeout> | undefined;
    let known: PriceAnswer = { hints: [...shownHints.current], best: null };
    const query = priceQueryOf(priceKey);
    /** Asks the stores, and again later for the ones that were late. */
    const ask = async (attempt: number) => {
      try {
        const answer = await fetchPurchaseHints(query);
        if (cancelled) return;
        known = mergePrices(known, answer);
        setHints(known.hints);
        const wait = answer.incomplete ? PRICE_RETRY_DELAYS_MS[attempt] : undefined;
        if (wait !== undefined) {
          retry = setTimeout(() => void ask(attempt + 1), wait);
          return;
        }
      } catch {
        // The prices the page shows stand.
      }
      if (!cancelled) setPricedKey(priceKey);
    };
    void ask(0);
    return () => {
      cancelled = true;
      clearTimeout(retry);
    };
  }, [priceKey, shownHints]);

  const recordingHeld = work !== null && (otherFormat || !found.otherRecording);
  const formatHeld =
    recordingHeld && (!otherFormat || workIn(work, format).editions.some(hasEdition));
  // Beside a held copy of another kind, only the store's own numbers.
  const freeEdition = recordingHeld
    ? unfinishedOpenEdition(workIn(work, format), stores)
    : openEdition((found.otherRecording ? title : detail)?.store_editions ?? [], stores);

  /** Runs one change, with what to say when it fails. */
  async function change(run: () => Promise<void>, failed: string) {
    setBusy(true);
    setProblem(null);
    try {
      await run();
    } catch (err) {
      setProblem(userFacingApiError(err, failed));
    } finally {
      setBusy(false);
    }
  }

  /** Stores the patron's wish for the book. */
  async function sendWish() {
    if (!detail || detail.wishlist_uuid) return;
    // Beside a held copy of another kind, only the store's own numbers:
    // the page fills gaps from the copy, which would be wished instead. A
    // wish is for what the stores sell, whichever format the page shows.
    const ids = (found.otherRecording || otherFormat) && title ? title : detail;
    await createWishlistItem({
      title: detail.title,
      authors: detail.authors ?? undefined,
      asin: ids.asin ?? undefined,
      isbn: ids.isbn ?? undefined,
      store_editions: ids.store_editions ?? undefined,
      purchase_hints: detail.purchase_hints ?? undefined,
      cover_url: detail.cover_url ?? undefined,
      description: detail.description ?? undefined,
      subtitle: detail.subtitle ?? undefined,
      narrators: detail.narrators ?? undefined,
      series: detail.series ?? undefined,
      series_index: detail.series_index ?? undefined,
      publisher: detail.publisher ?? undefined,
      length_minutes: detail.length_minutes ?? undefined,
      published_at: detail.published_at ?? undefined,
      genres: detail.categories ?? undefined,
      language: detail.language ?? undefined,
      queue_entry:
        joinedQueueEntry(found.title, queue, "work" in route ? route.work : null) ?? undefined,
      notes: "Wishlisted from the book's page",
    });
    await readWishes();
    announceBookChange("wish");
  }

  return {
    state,
    detail,
    title: found.title,
    work,
    record,
    format,
    setFormat,
    recordingHeld,
    formatHeld,
    freeEdition,
    workId,
    names: people,
    namesBusy,
    hints: hints ?? detail?.purchase_hints ?? [],
    hintsBusy: priceKey !== "" && pricedKey !== priceKey,
    pricedQuery: priceKey !== "" && pricedKey === priceKey ? priceQueryOf(priceKey) : null,
    busy,
    problem,
    setProblem,
    reload,
    wish: () => change(sendWish, "Couldn't add this book to your wishlist."),
    sendWish,
    unwish: () =>
      change(async () => {
        if (!detail?.wishlist_uuid) return;
        await removeWishlistItem(detail.wishlist_uuid);
        await readWishes();
        announceBookChange("wish");
      }, "Couldn't remove this book from your wishlist."),
    addFree: () =>
      change(async () => {
        if (!freeEdition) return;
        await takeFreeTitle(freeEdition);
        await reload();
        announceBookChange("library");
      }, "Couldn't add this book to the library."),
    acquire: (chosen) =>
      change(async () => {
        const editions = chosen ?? (work ? acquirableEditions(workIn(work, format)) : []);
        if (editions.length === 0) return;
        await triggerAcquire({ editions });
        await reload();
        announceBookChange("library");
      }, "Couldn't acquire this book."),
    setOwnState: (own) => {
      // A read begun before the save may answer without it: ask again.
      if (reading.current) void reload();
      setFound((was) => (was.work ? { ...was, work: { ...was.work, state: own } } : was));
      announceBookChange("library");
    },
  };
}
