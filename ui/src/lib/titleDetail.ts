import type {
  AcquireStatus,
  WorkDetail,
  WorkFormat,
  EditionIdentifier,
  WorkState,
  BranchAvailability,
  PurchaseHint,
  QueueEntryRef,
  QueueWisher,
  StoreEdition,
  StoreGenres,
  TitleReview,
  WorkGenre,
} from "@/lib/api";
import { acquirableEditions, noLongerIncluded } from "@/lib/api";
import { withAudibleEditionFromAsin, type CatalogTitle } from "@/lib/catalogTitle";
import { pluginKeyShortName } from "@/lib/pluginNames";

/**
 * Shared detail model for Discover, Wishlist, and Library dialogs.
 */
export type TitleDetail = {
  title: string;
  /** The format everything about an edition here is of, when it is known. */
  format?: WorkFormat | null;
  subtitle?: string | null;
  authors?: string | null;
  narrators?: string | null;
  series?: string | null;
  series_index?: string | null;
  asin?: string | null;
  isbn?: string | null;
  cover_url?: string | null;
  /** Same-origin path of the processed cover (see `coverSrc`). */
  cover_path?: string | null;
  /**
   * Held editions not yet acquired or on their way, for a library work.
   * When set, the dialog offers acquire while it is above zero, even if
   * another edition is already acquired; otherwise `acquire_status` decides.
   */
  acquirable_editions?: number | null;
  /** An acquired edition whose local cover is preferred when present. */
  library_edition_id?: string | null;
  /** The library work this detail shows, when it is one. */
  work_id?: string | null;
  /**
   * The library work a store record is a copy of, when the library holds
   * it: the dialog then loads that work and shows the library's record.
   */
  held_work_id?: string | null;
  /**
   * The catalog work a store card names, held or not: only used to link the
   * dialog's names to their series and person pages.
   */
  catalog_work_id?: string | null;
  /** The request-queue entry a wish for this title joins ({@link CatalogTitle.queue_entry}). */
  queue_entry?: QueueEntryRef | null;
  /** The caller's own state for the library work, when they recorded one. */
  user_state?: WorkState | null;
  /** Whether the caller can keep their own state for the library work. */
  can_edit_state?: boolean;
  description?: string | null;
  publisher?: string | null;
  length_minutes?: number | null;
  published_at?: string | null;
  categories?: string | null;
  /**
   * The library work's genres as vocabulary concepts. When present the
   * dialog shows these instead of the raw `categories` labels.
   */
  genre_concepts?: WorkGenre[];
  /** Each source's own genre labels, for the "What the stores say" list. */
  store_genres?: StoreGenres[];
  tags?: string | null;
  language?: string | null;
  /**
   * The languages the library's stored audio of the book reads in, the
   * main one first (library works only); one file can carry several.
   */
  languages?: string[];
  /** `true` abridged / `false` unabridged when known. */
  is_abridged?: boolean | null;
  rating_overall?: number | null;
  rating_performance?: number | null;
  rating_story?: number | null;
  /** Star-rating sample size (Audible). */
  rating_count?: number | null;
  /** Written review count (Audible). */
  review_count?: number | null;
  /** Sample of helpful Audible customer reviews. */
  reviews?: TitleReview[];
  work_key?: string | null;
  notes?: string | null;
  reasons?: string[];
  /** Branches of this library that currently list this title. */
  available_through?: BranchAvailability[];
  wishlist_uuid?: string | null;
  /** The library work the viewer's open wish for this title names ({@link CatalogTitle.wish_work_id}). */
  wish_work_id?: string | null;
  store_editions?: StoreEdition[];
  sources?: string[];
  /** Seeded hints; modal may refresh when showCommerce. */
  purchase_hints?: PurchaseHint[];
  /** People who have this title on an open wishlist. */
  wishers?: QueueWisher[];
  /** Distinct wisher count (may exceed `wishers.length`). */
  wish_count?: number;
  acquire_status?: AcquireStatus;
  /**
   * True when every holding of the work is one the store keeps in the
   * holder's library but no longer lets them download or play (a
   * membership title that left the catalog).
   */
  no_longer_included?: boolean;
  source?: string | null;
  marketplace?: string | null;
  account_id?: string | null;
  product_id?: string | null;
  content_kind?: string | null;
  storage_key?: string | null;
  error_message?: string | null;
  created_at?: string | null;
  updated_at?: string | null;
  /** Show store links + live pricing (Discover / Wishlist). */
  showCommerce?: boolean;
};

/**
 * Builds a {@link TitleDetail} from a {@link CatalogTitle}.
 *
 * @param title - Unified catalog title.
 * @param extras - Optional field overrides.
 * @returns Detail model with commerce enabled by default.
 */
export function titleDetailFromCatalog(
  title: CatalogTitle,
  extras?: Partial<TitleDetail>,
): TitleDetail {
  return withAudibleEditionFromAsin({
    title: title.title,
    subtitle: title.subtitle,
    authors: title.authors,
    narrators: title.narrators,
    series: title.series,
    series_index: title.series_index,
    asin: title.asin,
    isbn: title.isbn,
    cover_url: title.cover_url,
    cover_path: title.cover_path,
    work_key: title.work_key,
    notes: title.notes,
    reasons: title.reasons,
    available_through: title.available_through,
    wishlist_uuid: title.wishlist_uuid,
    wish_work_id: title.wish_work_id,
    held_work_id: title.library_work_id ?? null,
    catalog_work_id: title.catalog_work_id ?? null,
    queue_entry: title.queue_entry ?? null,
    store_editions: title.store_editions,
    sources: title.sources,
    purchase_hints: title.purchase_hints,
    wishers: title.wishers,
    wish_count: title.wish_count,
    description: title.description,
    publisher: title.publisher,
    length_minutes: title.length_minutes,
    published_at: title.published_at,
    categories: title.genres,
    language: title.language,
    is_abridged: title.is_abridged,
    showCommerce: true,
    ...extras,
  });
}

/** Most store editions a title-meta or title-sample query may name. */
const MAX_STORE_EDITIONS = 16;

/**
 * The store a listing is on, by the id its pages and its icon go by.
 *
 * @param listing - A listing, which names its store by `store` when that
 *   store runs here.
 * @returns That id, else the short name of the plugin that listed it; never
 *   a plugin key.
 */
export function listingStore(listing: { plugin_key: string; store?: string | null }): string {
  return (listing.store ?? pluginKeyShortName(listing.plugin_key)).trim();
}

/**
 * The stores that list a library work, by their own product ids, so the
 * details' title-meta and sample lookups can ask each store for its own
 * record (and its sample) rather than only the stores that answer by ISBN.
 *
 * @param listings - The listings of the work's editions, best edition first;
 *   each names its store as {@link listingStore} says.
 * @returns Distinct store editions, at most {@link MAX_STORE_EDITIONS}.
 */
export function storeEditionsOf(
  listings: readonly { plugin_key: string; store?: string | null; product_id: string }[],
): StoreEdition[] {
  const seen = new Set<string>();
  const out: StoreEdition[] = [];
  for (const l of listings) {
    // Stores are asked by their id; a path-installed plugin's key is not it.
    const source = listingStore(l);
    const product_id = l.product_id.trim();
    const key = `${source}\u0000${product_id}`;
    if (!source || !product_id || seen.has(key)) continue;
    seen.add(key);
    out.push({ source, product_id });
    if (out.length === MAX_STORE_EDITIONS) break;
  }
  return out;
}

/**
 * Builds a {@link TitleDetail} from a library work's detail.
 *
 * The work's own fields come first; edition fields (subtitle, readers,
 * runtime, cover, store ids) come from its first edition that has them,
 * audio editions first. Give it the work in one format (`workIn`) for a page
 * about that format.
 *
 * @param work - The work from `/api/library/works/{id}`.
 * @param status - The work's acquire state from its list row.
 * @returns Detail model with commerce disabled.
 */
export function titleDetailFromWork(work: WorkDetail, status: AcquireStatus): TitleDetail {
  const isSound = (e: (typeof work.editions)[number]) => e.media_kind === "audio";
  const editions = [...work.editions].sort((a, b) => Number(isSound(b)) - Number(isSound(a)));
  const first = <T>(pick: (e: (typeof editions)[number]) => T | null | undefined) => {
    for (const e of editions) {
      const v = pick(e);
      if (v !== null && v !== undefined && v !== "") return v;
    }
    return null;
  };
  const listings = editions.flatMap((e) => e.listings);
  // A product id says nothing of its scheme: an Audible ASIN can be ten
  // digits, like an ISBN-10. Only the stored identifiers name them.
  const identifier = (scheme: EditionIdentifier["scheme"]) =>
    first((e) => e.identifiers?.find((id) => id.scheme === scheme)?.value);
  const abridgement = first((e) => (e.abridgement === "unknown" ? null : e.abridgement));
  const listing = listings[0];
  return {
    title: work.title,
    subtitle: first((e) => e.subtitle),
    authors: work.authors.length > 0 ? work.authors.join(", ") : null,
    narrators: first((e) => e.narrators?.join(", ")),
    publisher: first((e) => e.publisher),
    series: work.series,
    series_index: work.series_position,
    asin: identifier("asin"),
    isbn: identifier("isbn"),
    cover_path: first((e) => e.cover_path),
    library_edition_id: first((e) => (e.acquire_status === "acquired" ? e.id : null)),
    work_id: work.id,
    user_state: work.state ?? null,
    can_edit_state: work.can_edit_state ?? false,
    description: work.description,
    genre_concepts: work.genres ?? [],
    store_genres: work.store_genres ?? [],
    length_minutes: first((e) => e.duration_minutes),
    published_at: first((e) => e.published_at),
    language: first((e) => e.language),
    languages: [...new Set(editions.flatMap((e) => (e.languages ?? []).map((l) => l.language)))],
    // A text is taken to be whole; only sound is sold both ways.
    is_abridged:
      abridgement === null || (abridgement === "unabridged" && !editions.some(isSound))
        ? null
        : abridgement === "abridged",
    tags: work.state?.tags ?? null,
    rating_overall: work.state?.rating_overall ?? null,
    rating_performance: work.state?.rating_performance ?? null,
    rating_story: work.state?.rating_story ?? null,
    acquire_status: status,
    acquirable_editions: acquirableEditions(work).length,
    no_longer_included: noLongerIncluded(work),
    source: listing ? listingStore(listing) : null,
    marketplace: listing?.marketplace ?? null,
    product_id: listing?.product_id ?? null,
    content_kind: work.kind,
    store_editions: storeEditionsOf(listings),
    showCommerce: false,
  };
}
