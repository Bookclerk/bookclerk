/**
 * What a book page knows of one book, put together from the title it was
 * opened with, the library's own record, the stores' card and the public
 * catalogs.
 *
 * @module
 */
import {
  coverSrc,
  editionCoverUrl,
  type CoverSize,
  workAcquireStatus,
  type GlobalQueueEntry,
  type PurchaseHint,
  type QueueEntryRef,
  type StoreEdition,
  type TitleMeta,
  type TitleRequest,
  type WorkDetail,
  type WorkFormat,
} from "@/lib/api";
import {
  attachWishlistCommerce,
  pickBetterDescription,
  withAudibleEditionFromAsin,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import { pricesVisible } from "@/lib/pricesVisible";
import { queueEntryRef } from "@/lib/recording";
import {
  listingStore,
  titleDetailFromCatalog,
  titleDetailFromWork,
  type TitleDetail,
} from "@/lib/titleDetail";
import { formatOfTitle, hasEdition, workIn } from "@/lib/versions";

/**
 * Merges the library's own record of a title into `detail`. The library
 * leads where it keeps its own normalized data (genres, language, cover,
 * the patron's state and acquire state), so a book shows the same however
 * it was opened; the store record fills the rest, and the library fills
 * what the store record lacks.
 *
 * @param detail - The book so far.
 * @param work - The library's record of it.
 * @returns The two together.
 */
export function mergeLibraryWork(detail: TitleDetail, work: TitleDetail): TitleDetail {
  return {
    ...detail,
    subtitle: detail.subtitle ?? work.subtitle,
    authors: detail.authors ?? work.authors,
    narrators: detail.narrators ?? work.narrators,
    publisher: detail.publisher ?? work.publisher,
    content_kind: detail.content_kind ?? work.content_kind,
    series: detail.series ?? work.series,
    series_index: detail.series_index ?? work.series_index,
    description: pickBetterDescription(detail.description, work.description),
    length_minutes: detail.length_minutes ?? work.length_minutes,
    published_at: detail.published_at ?? work.published_at,
    tags: work.tags ?? detail.tags,
    genre_concepts: work.genre_concepts?.length ? work.genre_concepts : detail.genre_concepts,
    store_genres: work.store_genres?.length ? work.store_genres : detail.store_genres,
    language: work.language ?? detail.language,
    languages: work.languages?.length ? work.languages : detail.languages,
    is_abridged: detail.is_abridged ?? work.is_abridged,
    rating_overall: work.rating_overall ?? detail.rating_overall,
    rating_performance: work.rating_performance ?? detail.rating_performance,
    rating_story: work.rating_story ?? detail.rating_story,
    // The library's stored cover first; the store's only when it has none.
    cover_path: work.cover_path ?? detail.cover_path,
    cover_url: work.cover_path ? null : detail.cover_url,
    library_edition_id: detail.library_edition_id ?? work.library_edition_id,
    work_id: detail.work_id ?? work.work_id,
    user_state: work.user_state ?? detail.user_state,
    can_edit_state: work.can_edit_state ?? detail.can_edit_state,
    acquire_status: work.acquire_status ?? detail.acquire_status,
    acquirable_editions: work.acquirable_editions ?? detail.acquirable_editions,
    no_longer_included: work.no_longer_included ?? detail.no_longer_included,
    asin: detail.asin ?? work.asin,
    isbn: detail.isbn ?? work.isbn,
  };
}

/**
 * The works search for a title: by ASIN or ISBN when known (they match
 * whole), else the title as one phrase.
 *
 * @param d - The title.
 * @returns The query, and whether it names the book by an identifier; null
 *   when there is nothing to search by.
 */
export function librarySearchFor(
  d: Pick<TitleDetail, "title" | "asin" | "isbn">,
): { q: string; byId: boolean } | null {
  const asin = d.asin?.trim();
  if (asin) return { q: `asin:${asin.replace(/[^0-9A-Za-z]/g, "")}`, byId: true };
  const isbn = d.isbn?.replace(/[^0-9Xx]/g, "");
  if (isbn) return { q: `isbn:${isbn}`, byId: true };
  const title = d.title.replace(/["\\]/g, " ").trim();
  return title ? { q: `"${title}"`, byId: false } : null;
}

/**
 * `v` unless it is blank.
 *
 * @param v - The text.
 * @returns The text as given, or null.
 */
function nonempty(v: string | null | undefined): string | null {
  const t = v?.trim();
  return t ? v! : null;
}

/**
 * The reasons worth saying: the wishlist line already says who wished.
 *
 * @param reasons - Why the book is recommended.
 * @returns The other reasons.
 */
export function displayReasons(reasons: string[] | null | undefined): string[] {
  return (reasons ?? []).filter((r) => {
    const t = r.trim().toLowerCase();
    return t !== "on the wishlist" && !/^wishlisted by \d+/.test(t);
  });
}

/**
 * Whether the book already names a cover (a store's, or the library's).
 *
 * @param detail - The book.
 * @returns True when it does.
 */
function hasOwnCover(detail: TitleDetail): boolean {
  return Boolean(nonempty(detail.cover_url) ?? nonempty(detail.cover_path));
}

/**
 * Fills what `detail` lacks from the public catalogs' answer.
 *
 * @param detail - The book so far.
 * @param meta - What the catalogs say.
 * @returns The book, filled.
 */
export function mergePublicMeta(detail: TitleDetail, meta: TitleMeta): TitleDetail {
  const asin = nonempty(detail.asin) ?? meta.asin;
  const isbn = nonempty(detail.isbn) ?? meta.isbn;
  return withAudibleEditionFromAsin({
    ...detail,
    subtitle: nonempty(detail.subtitle) ?? meta.subtitle,
    authors: nonempty(detail.authors) ?? meta.authors,
    narrators: nonempty(detail.narrators) ?? meta.narrators,
    series: nonempty(detail.series) ?? meta.series,
    series_index: nonempty(detail.series_index) ?? meta.series_index,
    description: pickBetterDescription(detail.description, meta.description),
    publisher: nonempty(detail.publisher) ?? meta.publisher,
    length_minutes: detail.length_minutes ?? meta.length_minutes,
    published_at: nonempty(detail.published_at) ?? meta.published_at,
    categories: nonempty(detail.categories) ?? meta.categories,
    genre_concepts: detail.genre_concepts?.length ? detail.genre_concepts : meta.genre_concepts,
    // The server writes the language as a code (`en`, not `english`), so it
    // leads a store record; a library record (one with a work) keeps its own.
    language: detail.work_id
      ? (nonempty(detail.language) ?? meta.language)
      : (nonempty(meta.language) ?? detail.language),
    is_abridged: detail.is_abridged ?? meta.is_abridged ?? null,
    // A cover the title already has (the library's stored one) comes first.
    cover_url: hasOwnCover(detail) ? detail.cover_url : meta.cover_url,
    cover_path: hasOwnCover(detail) ? detail.cover_path : meta.cover_path,
    asin,
    isbn,
    rating_overall: detail.rating_overall ?? meta.rating_overall ?? null,
    rating_performance: detail.rating_performance ?? meta.rating_performance ?? null,
    rating_story: detail.rating_story ?? meta.rating_story ?? null,
    rating_count: detail.rating_count ?? meta.rating_count ?? null,
    review_count: detail.review_count ?? meta.review_count ?? null,
    reviews:
      detail.reviews && detail.reviews.length > 0
        ? detail.reviews
        : meta.reviews && meta.reviews.length > 0
          ? meta.reviews
          : detail.reviews,
  });
}

/**
 * A key that says which title this is, for the sample player.
 *
 * @param d - The book.
 * @returns The key.
 */
export function detailIdentityKey(d: TitleDetail): string {
  return [d.work_key ?? "", d.work_id ?? "", d.asin ?? "", d.isbn ?? "", d.title].join("|");
}

/**
 * Whether the page offers acquire: a library work while it has held
 * editions left to acquire, anything else while it is not acquired.
 *
 * @param detail - The book.
 * @returns True when it does.
 */
export function canAcquireMore(detail: TitleDetail): boolean {
  if (typeof detail.acquirable_editions === "number") return detail.acquirable_editions > 0;
  return Boolean(detail.acquire_status) && detail.acquire_status !== "acquired";
}

/** The cover shown when a book has none. */
export const FALLBACK_COVER = "/bookclerk-mark.svg";

/**
 * The covers to try for a book, best first: the one stored beside its
 * audio, the processed store cover, then the mark.
 *
 * @param detail - The book.
 * @param size - The size of the store cover to load.
 * @returns Same-origin image addresses.
 */
export function coversFor(detail: TitleDetail, size: CoverSize): string[] {
  const out: string[] = [];
  if (detail.library_edition_id) out.push(editionCoverUrl(detail.library_edition_id));
  // The storefront's cover only through the daemon, never from its own site.
  const remote = coverSrc(detail.cover_path, size);
  if (remote) out.push(remote);
  out.push(FALLBACK_COVER);
  return out;
}

/**
 * Whether anyone holds the work: the library also knows works it only
 * lists (a wish, a store's card), which have no holdings.
 *
 * @param work - The library's record.
 * @returns True when a listing of it is held.
 */
export function isHeld(work: WorkDetail): boolean {
  return work.editions.some((e) => e.listings.some((l) => l.holdings.length > 0));
}

/**
 * A held book as a title, for a page opened with none: the patron's wishes
 * are matched to a title.
 *
 * @param work - The library's record.
 * @returns The title, naming the held work.
 */
export function titleOfWork(work: WorkDetail): CatalogTitle {
  const one = workIn(work, formatOfTitle(work, null));
  const held = titleDetailFromWork(one, workAcquireStatus(one));
  const store_editions = held.store_editions ?? [];
  return {
    work_key: "",
    title: held.title,
    authors: held.authors ?? null,
    narrators: null,
    series: held.series ?? null,
    series_index: held.series_index ?? null,
    asin: held.asin ?? null,
    isbn: held.isbn ?? null,
    cover_url: null,
    cover_path: held.cover_path ?? null,
    store_editions,
    sources: [...new Set(store_editions.map((e) => e.source))],
    library_work_id: work.id,
  };
}

/**
 * The title a page was opened with, brought up to date by the stores'
 * card: the card leads, and the title fills what the card lacks. Why the
 * book was recommended stays as the shelf said it.
 *
 * @param seed - The title the page was opened with, when there is one.
 * @param card - The card as the server now gives it.
 * @returns One title.
 */
export function freshen(seed: CatalogTitle | null, card: CatalogTitle): CatalogTitle {
  if (!seed) return card;
  const out: CatalogTitle = { ...seed };
  const fields = out as Record<string, unknown>;
  for (const [key, value] of Object.entries(card)) {
    const empty =
      value === null ||
      value === undefined ||
      value === "" ||
      (Array.isArray(value) && value.length === 0);
    if (!empty) fields[key] = value;
  }
  // The card's own request id may be of a wish already gone; the page reads
  // the wishes itself.
  out.wishlist_uuid = seed.wishlist_uuid;
  if (seed.reasons?.length) out.reasons = seed.reasons;
  // The page was opened from that entry: a wish made here joins it.
  if (seed.queue_entry) out.queue_entry = seed.queue_entry;
  return out;
}

/**
 * The request-queue entry a wish made on a book's page joins: the one the
 * page was opened from, else the only one for the work, when the title names
 * no edition of its own to wish for.
 *
 * @param title - The stores' title the page shows, before anything filled it.
 * @param queue - Everyone's open wishes.
 * @param work - The work the page's address names, when it names one.
 * @returns The entry, or null when the wish is for the title itself.
 */
export function joinedQueueEntry(
  title: CatalogTitle | null,
  queue: readonly GlobalQueueEntry[],
  work: string | null,
): QueueEntryRef | null {
  if (title?.queue_entry) return title.queue_entry;
  if (!work || title?.asin || title?.isbn || title?.store_editions.length) return null;
  const entries = queue.filter((entry) => entry.work_id === work);
  return entries.length === 1 ? queueEntryRef(entries[0]) : null;
}

/**
 * Whether two titles name the same edition: one ASIN, one ISBN, or one
 * product of one store.
 *
 * @param wish - The wish.
 * @param title - The title.
 * @returns True when they share one.
 */
function sameEdition(wish: TitleRequest, title: CatalogTitle): boolean {
  const same = (a: string | null | undefined, b: string | null | undefined) => {
    const plain = (v: string | null | undefined) => v?.replace(/[^0-9A-Za-z]/g, "").toUpperCase();
    return Boolean(plain(a)) && plain(a) === plain(b);
  };
  if (same(wish.asin, title.asin) || same(wish.isbn, title.isbn)) return true;
  return (wish.store_editions ?? []).some((w) =>
    title.store_editions.some(
      (t) =>
        t.source.toLowerCase() === w.source.toLowerCase() &&
        t.product_id.trim() === w.product_id.trim(),
    ),
  );
}

/**
 * The patron's open wish for the book a page shows. A wish that names a
 * kind of recording counts only for its own edition, unless the page is
 * about the work as a whole.
 *
 * @param mine - The patron's wishes.
 * @param title - The book.
 * @param wholeWork - Whether the page's address names the work rather than
 *   one recording of it.
 * @returns The wish, or `undefined` when there is none.
 */
export function wishOn(
  mine: readonly TitleRequest[],
  title: CatalogTitle,
  wholeWork: boolean,
): TitleRequest | undefined {
  const open = mine.filter((r) => r.status === "open");
  const works = [title.library_work_id, title.wish_work_id, title.catalog_work_id].filter(Boolean);
  return (
    open.find((r) => r.uuid === title.wishlist_uuid) ??
    open.find((r) => sameEdition(r, title)) ??
    open.find((r) => (wholeWork || !r.recording) && works.includes(r.work_id)) ??
    open.find((r) => !r.recording && r.work_key !== "" && r.work_key === title.work_key)
  );
}

/**
 * A title with what the patron's wish for it adds: the stores it was wished
 * from and its notes, or without a wish that is gone.
 *
 * @param title - The book.
 * @param wish - The wish, from {@link wishOn}.
 * @returns The title.
 */
export function withWish(title: CatalogTitle, wish: TitleRequest | undefined): CatalogTitle {
  if (!wish) return { ...title, wishlist_uuid: null, wish_work_id: null };
  return attachWishlistCommerce(
    { ...title, wishlist_uuid: wish.uuid, wish_work_id: wish.work_id || null },
    [wish],
  );
}

/**
 * The page of a product at a store whose addresses are known.
 *
 * @param source - The store's id.
 * @param productId - The product's id there.
 * @returns The address, or null for another store or no id.
 */
function storePage(source: string, productId: string): string | null {
  const id = encodeURIComponent(productId.trim());
  if (!id) return null;
  switch (source.toLowerCase()) {
    case "audible":
      return `https://www.audible.com/pd/${id}`;
    case "libro":
      return `https://libro.fm/audiobooks/${id}`;
    case "chirp":
      return `https://www.chirpbooks.com/audiobooks/${id}`;
    case "graphicaudio":
      return `https://www.graphicaudio.net/catalog/product/view/id/${id}`;
    default:
      return null;
  }
}

/**
 * Where the book is sold: the stores' live answers, then the stores its
 * editions name that have not answered (yet), once per store. A patron who
 * may not see store links gets no addresses.
 *
 * @param detail - The book.
 * @param hints - The stores' answers.
 * @returns One entry per store.
 */
export function storeOffers(
  detail: Pick<TitleDetail, "title" | "asin" | "store_editions">,
  hints: readonly PurchaseHint[],
): PurchaseHint[] {
  const out = [...hints];
  const have = new Set(out.map((h) => h.source.toLowerCase()));
  // The library already drops the links from its own answers.
  const linksVisible = pricesVisible();
  const editions: StoreEdition[] = [...(detail.store_editions ?? [])];
  if (detail.asin?.trim()) editions.push({ source: "audible", product_id: detail.asin });
  for (const { source, product_id } of editions) {
    const key = source.toLowerCase();
    const url = storePage(key, product_id);
    if (have.has(key) || !url) continue;
    have.add(key);
    out.push({
      source: key,
      product_id: product_id.trim(),
      title: detail.title,
      url: linksVisible ? url : null,
    });
  }
  return out;
}

/** A store's page of a held book. */
export interface StoreLink {
  /** The store's id. */
  source: string;
  /** Its page of the book. */
  url: string;
}

/**
 * The stores a held book came from, each with its page of the book.
 *
 * @param work - The library's record.
 * @returns One link per store that has a page, none when the patron may
 *   not see store links.
 */
export function storeLinksOf(work: WorkDetail): StoreLink[] {
  if (!pricesVisible()) return [];
  const out = new Map<string, string>();
  for (const listing of work.editions.flatMap((e) => e.listings)) {
    const source = listingStore(listing).toLowerCase();
    const url = listing.url ?? storePage(source, listing.product_id);
    if (url && !out.has(source)) out.set(source, url);
  }
  return [...out].map(([source, url]) => ({ source, url }));
}

/**
 * Fills the empty fields of one record of a book from another.
 *
 * @param first - The record that leads.
 * @param second - The record that fills what `first` lacks.
 * @returns Both together.
 */
function filled(first: TitleDetail, second: TitleDetail): TitleDetail {
  const out: TitleDetail = { ...second };
  const fields = out as Record<string, unknown>;
  for (const [key, value] of Object.entries(first)) {
    const empty =
      value === null ||
      value === undefined ||
      value === "" ||
      (Array.isArray(value) && value.length === 0);
    if (!empty) fields[key] = value;
  }
  return out;
}

/**
 * What a store's title says of the work whatever its format: without what
 * holds only for the edition it sells. The cover stays, for a format that
 * has none.
 *
 * @param title - The title.
 * @returns The title of the work.
 */
function titleOfAnyFormat(title: CatalogTitle): CatalogTitle {
  return {
    ...title,
    subtitle: null,
    narrators: null,
    asin: null,
    isbn: null,
    publisher: null,
    length_minutes: null,
    published_at: null,
    language: null,
    is_abridged: null,
    store_editions: [],
    sources: [],
    purchase_hints: [],
  };
}

/** What a book page has read of its book so far. */
export interface BookRecords {
  /** The title it was opened with, or the stores' card. */
  title: CatalogTitle | null;
  /** The library's record, when it holds the book. */
  work: WorkDetail | null;
  /** What the library knows of a book it does not hold. */
  known?: WorkDetail | null;
  /** The format the page shows; `null` while no record says which there are. */
  format?: WorkFormat | null;
  /** The public catalogs' answer. */
  meta: TitleMeta | null;
  /** Whether the address names one recording at a store, whose own data then leads. */
  recording: boolean;
  /** Whether the stores' prices show for a held book too. */
  commerce: boolean;
}

/**
 * The book a page shows, from everything read of it so far.
 *
 * @param records - What was read.
 * @returns The book, or null while nothing is known of it.
 */
export function bookDetail(records: BookRecords): TitleDetail | null {
  const { title, work, meta, recording, commerce } = records;
  const format = records.format ?? null;
  const record = work ?? records.known ?? null;
  // The stores' title is of one edition, and says little of another format.
  if (record && format !== null && format !== formatOfTitle(record, title)) {
    const one = workIn(record, format);
    const detail = titleDetailFromWork(one, workAcquireStatus(one));
    if (!one.editions.some(hasEdition)) {
      // Nothing to acquire, and so no state of acquiring it.
      detail.acquire_status = undefined;
      detail.acquirable_editions = null;
    }
    if (!work) detail.work_id = null;
    detail.rating_overall = null;
    detail.rating_performance = null;
    detail.rating_story = null;
    const both = title ? filled(detail, titleDetailFromCatalog(titleOfAnyFormat(title))) : detail;
    return {
      ...both,
      format,
      description: pickBetterDescription(both.description, meta?.description),
      showCommerce: false,
    };
  }
  const listed = title ? titleDetailFromCatalog(title) : null;
  const one = work ? workIn(work, format) : null;
  const held = one ? titleDetailFromWork(one, workAcquireStatus(one)) : null;
  // The library's ratings are the patron's own, which the page shows apart.
  if (held) {
    held.rating_overall = null;
    held.rating_performance = null;
    held.rating_story = null;
  }
  let detail: TitleDetail | null;
  if (held && listed) {
    detail = recording ? mergeLibraryWork(listed, held) : filled(held, listed);
  } else {
    detail = held ?? listed;
  }
  if (!detail) return null;
  if (meta) detail = mergePublicMeta(detail, meta);
  return { ...detail, format, showCommerce: !held || commerce || recording };
}
