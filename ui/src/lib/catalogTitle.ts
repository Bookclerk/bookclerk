import type {
  BranchAvailability,
  CatalogSearchFilters,
  CatalogSearchHit,
  CatalogSearchSort,
  GlobalQueueEntry,
  LibraryCopy,
  PurchaseHint,
  QueueEntryRef,
  QueueWisher,
  Recommendation,
  StoreEdition,
  TitleMeta,
  TitleRequest,
} from "@/lib/api";
import { myWishFor } from "@/lib/myWish";
import { pluginKeyShortName } from "@/lib/pluginNames";
import { queueEntryKey, queueEntryRef } from "@/lib/recording";

/**
 * Unified title shape for Discover / Wishlist detail dialogs and result rows.
 */
export type CatalogTitle = {
  work_key: string;
  /**
   * The request-queue entry this title shows (its work and recording), when
   * it came from one; stable across metadata enrichment. Compare, never parse.
   */
  entry_key?: string;
  title: string;
  authors: string | null;
  narrators: string | null;
  series: string | null;
  series_index?: string | null;
  asin: string | null;
  isbn: string | null;
  cover_url: string | null;
  /** Same-origin path of the processed cover (see `coverSrc`). */
  cover_path: string | null;
  store_editions: StoreEdition[];
  sources: string[];
  reasons?: string[];
  purchase_hints?: PurchaseHint[];
  subtitle?: string | null;
  description?: string | null;
  publisher?: string | null;
  length_minutes?: number | null;
  published_at?: string | null;
  genres?: string | null;
  language?: string | null;
  /** `true` abridged / `false` unabridged when known. */
  is_abridged?: boolean | null;
  /** Audible community overall rating (0–5), when known. */
  rating_overall?: number | null;
  /** Present when the title is already on the current user’s wishlist. */
  wishlist_uuid?: string | null;
  /**
   * The library work the viewer's open wish for this title names, when
   * there is one: the work the taste radar measures it as, so a wish is
   * never compared with itself.
   */
  wish_work_id?: string | null;
  notes?: string | null;
  /** People who have this title on an open wishlist. */
  wishers?: QueueWisher[];
  /** Distinct wisher count (may exceed `wishers.length`). */
  wish_count?: number;
  /** Branches of this library that currently list this title. */
  available_through?: BranchAvailability[];
  /** Whether the library already holds this edition or another edition (search hits only). */
  in_library?: LibraryCopy | null;
  /** The library work a held search hit is a copy of (search hits only). */
  library_work_id?: string | null;
  /** The languages the library holds that work in (search hits only). */
  library_languages?: string[];
  /** The catalog work a Discover card names, held or not (name links only). */
  catalog_work_id?: string | null;
  /** How well it matches the viewer's taste, 0 to 100; absent when not known. */
  taste_match?: number | null;
  /**
   * The request-queue entry the title was read from: a wish for the title
   * joins it, and so names its kind of recording.
   */
  queue_entry?: QueueEntryRef | null;
};

/**
 * Client-side catalog filter categories (legacy / local lists).
 */
export type CatalogFilterKind = "all" | "authors" | "series" | "narrators" | "genres" | "sources";
/**
 * Alias of {@link CatalogSearchSort} for Discover UI state.
 */
export type CatalogSortKey = CatalogSearchSort;

/**
 * UI labels for {@link CatalogFilterKind}.
 */
export const CATALOG_FILTER_KINDS: { value: CatalogFilterKind; label: string }[] = [
  { value: "all", label: "All" },
  { value: "authors", label: "Authors" },
  { value: "series", label: "Series" },
  { value: "narrators", label: "Narrators" },
  { value: "genres", label: "Genres" },
  { value: "sources", label: "Sources" },
];

/**
 * Storefront search facet passed as `?field=` on `/api/discover/search`.
 */
export type CatalogSearchField = "author" | "narrator" | "series" | "genre";

/**
 * Narrator name excluded when “Hide Virtual Voice” is enabled.
 */
export const VIRTUAL_VOICE_EXCLUDE = "Virtual Voice";

/**
 * Composes a Discover catalog search + facet filter from a title-detail meta link.
 *
 * @param kind - Metadata link kind (authors / narrators / series / genres).
 * @param value - Linked label text.
 * @returns Search query, field, sort, and matching include filters.
 */
export function discoverSearchFromMeta(
  kind: "authors" | "narrators" | "series" | "genres",
  value: string,
): {
  q: string;
  field: CatalogSearchField;
  sort: CatalogSortKey;
  authors?: string[];
  narrators?: string[];
  series?: string[];
  genres?: string[];
  hideVirtualVoice: boolean;
} {
  const q = value.trim();
  const base = { q, sort: "relevance" as const, hideVirtualVoice: true };
  switch (kind) {
    case "series":
      return { ...base, field: "series", series: [q] };
    case "authors":
      return { ...base, field: "author", authors: [q] };
    case "narrators":
      return { ...base, field: "narrator", narrators: [q] };
    case "genres":
      return { ...base, field: "genre", genres: [q] };
  }
}

/**
 * UI labels for Discover catalog sort keys.
 */
export const CATALOG_SORT_OPTIONS: { value: CatalogSortKey; label: string }[] = [
  { value: "relevance", label: "Relevance" },
  { value: "popularity", label: "Popularity" },
  { value: "rating", label: "Rating" },
  { value: "title", label: "Title" },
  { value: "author", label: "Author" },
  { value: "price", label: "Price" },
  { value: "length", label: "Runtime" },
];

/**
 * Known storefront ids for prefs / empty facet fallbacks.
 */
export const CATALOG_SOURCE_IDS = ["audible", "chirp", "libro", "graphicaudio"] as const;

/**
 * Discover runtime length buckets for server filters.
 */
export type RuntimeBucket = "any" | "under6" | "6to12" | "12to20" | "over20";

/**
 * UI options and minute bounds for {@link RuntimeBucket}.
 */
export const RUNTIME_BUCKET_OPTIONS: {
  value: RuntimeBucket;
  label: string;
  min?: number;
  max?: number;
}[] = [
  { value: "any", label: "Any length" },
  { value: "under6", label: "Under 6 hours", max: 359 },
  { value: "6to12", label: "6–12 hours", min: 360, max: 720 },
  { value: "12to20", label: "12–20 hours", min: 721, max: 1200 },
  { value: "over20", label: "20 hours & up", min: 1201 },
];

/**
 * Maps a runtime bucket to server min/max length filters.
 *
 * @param bucket - Selected runtime bucket.
 * @returns Optional `min_length_minutes` / `max_length_minutes`.
 */
export function runtimeBucketBounds(bucket: RuntimeBucket): {
  min_length_minutes?: number;
  max_length_minutes?: number;
} {
  const opt = RUNTIME_BUCKET_OPTIONS.find((o) => o.value === bucket);
  if (!opt || bucket === "any") return {};
  return {
    min_length_minutes: opt.min,
    max_length_minutes: opt.max,
  };
}

/**
 * Default sort direction for a catalog sort key.
 *
 * @param sort - Catalog sort key.
 * @returns `asc` for title/author/length; otherwise `desc`.
 */
export function defaultSortDirFor(sort: CatalogSortKey): "asc" | "desc" {
  if (sort === "title" || sort === "author" || sort === "length") return "asc";
  return "desc";
}

/**
 * Wire value for “no hard language filter” in the Discover language control.
 */
export const CATALOG_LANGUAGE_ALL = "__all__";

/**
 * Language select options for Discover (includes {@link CATALOG_LANGUAGE_ALL}).
 */
export const CATALOG_LANGUAGE_OPTIONS: { value: string; label: string }[] = [
  { value: "en", label: "English" },
  { value: "es", label: "Spanish" },
  { value: "fr", label: "French" },
  { value: "de", label: "German" },
  { value: "it", label: "Italian" },
  { value: "pt", label: "Portuguese" },
  { value: "ja", label: "Japanese" },
  { value: "zh", label: "Chinese" },
  { value: "ko", label: "Korean" },
  { value: "nl", label: "Dutch" },
  { value: "sv", label: "Swedish" },
  { value: "da", label: "Danish" },
  { value: "no", label: "Norwegian" },
  { value: "fi", label: "Finnish" },
  { value: "pl", label: "Polish" },
  { value: "ru", label: "Russian" },
  { value: "ar", label: "Arabic" },
  { value: "hi", label: "Hindi" },
  { value: "tr", label: "Turkish" },
  { value: CATALOG_LANGUAGE_ALL, label: "All languages" },
];

/**
 * Maps Discover language control → hard filter / all-languages flag.
 *
 * @param filterLanguage - Selected language code or {@link CATALOG_LANGUAGE_ALL}.
 * @returns Server search language options.
 */
export function catalogLanguageSearchOpts(filterLanguage: string): {
  languages?: string[];
  allLanguages?: boolean;
} {
  if (filterLanguage === CATALOG_LANGUAGE_ALL) {
    return { allLanguages: true };
  }
  const code = filterLanguage.trim().toLowerCase();
  if (!code) return { allLanguages: true };
  return { languages: [code] };
}

/**
 * Options for the language `<select>`, ensuring the browser default appears.
 *
 * @param preferred - Preferred BCP-47 primary tag (default: browser language).
 * @returns Value/label pairs for the control.
 */
export function catalogLanguageSelectOptions(
  preferred = preferredCatalogLanguage(),
): { value: string; label: string }[] {
  if (
    !preferred ||
    preferred === CATALOG_LANGUAGE_ALL ||
    CATALOG_LANGUAGE_OPTIONS.some((o) => o.value === preferred)
  ) {
    return CATALOG_LANGUAGE_OPTIONS;
  }
  const label = preferred.toUpperCase();
  const opts = [...CATALOG_LANGUAGE_OPTIONS];
  opts.splice(opts.length - 1, 0, { value: preferred, label });
  return opts;
}

/**
 * Builds the server filter payload from UI multi-select state.
 *
 * @param opts - Include lists, exclusions, rating, and runtime bucket.
 * @returns `CatalogSearchFilters` for `searchCatalog`.
 */
export function buildCatalogSearchFilters(opts: {
  authors: string[];
  narrators: string[];
  series: string[];
  genres: string[];
  /** @deprecated prefer excludeSources */
  sources?: string[];
  excludeSources?: string[];
  languages?: string[];
  hideVirtualVoice: boolean;
  minRating?: number | null;
  runtimeBucket?: RuntimeBucket;
}): CatalogSearchFilters {
  const runtime = runtimeBucketBounds(opts.runtimeBucket ?? "any");
  return {
    authors: opts.authors,
    narrators: opts.narrators,
    series: opts.series,
    genres: opts.genres,
    sources: opts.sources?.length ? opts.sources : undefined,
    exclude_sources: opts.excludeSources?.length ? opts.excludeSources : undefined,
    languages: opts.languages?.length ? opts.languages : undefined,
    exclude_narrators: opts.hideVirtualVoice ? [VIRTUAL_VOICE_EXCLUDE] : [],
    min_rating: opts.minRating && opts.minRating > 0 ? opts.minRating : undefined,
    ...runtime,
  };
}

/**
 * Human-readable label for a storefront plugin id in Discover filters.
 *
 * Falls back to the id when the store is unknown so future plugins still render.
 *
 * @param source - Store id (`audible`, `libro`, …).
 * @returns Display name for UI chrome.
 */
export function storeLabel(source: string): string {
  // A store may be named by its plugin's key, which is never shown.
  const store = pluginKeyShortName(source);
  switch (store.toLowerCase()) {
    case "audible":
      return "Audible";
    case "libro":
      return "Libro.fm";
    case "chirp":
      return "Chirp";
    case "graphicaudio":
      return "GraphicAudio";
    case "librivox":
      return "LibriVox";
    default:
      return store;
  }
}

/** Catalog source names that differ from the storefront plugin's id. */
const STORE_ID_ALIASES: Record<string, string> = {
  "libro.fm": "libro",
};

/**
 * Same-origin icon for a storefront or integration id (`audible`, `libro`, …).
 *
 * Bookclerk downloads the icon the plugin names and serves a 128 px copy; the
 * route fails when no deployed plugin has that id, so callers fall back to a
 * monogram on error.
 *
 * @param source - Store id.
 * @returns Icon path, or `undefined` for an id that cannot name a plugin.
 */
export function storeIconSrc(source: string): string | undefined {
  const raw = source.trim().toLowerCase();
  const id = STORE_ID_ALIASES[raw] ?? raw;
  if (!/^[a-z0-9][a-z0-9._-]*$/.test(id)) return undefined;
  return `/api/stores/${encodeURIComponent(id)}/icon`;
}

/**
 * Primary BCP-47 language tag from the browser (default `en`).
 *
 * @returns Two/three-letter language code.
 */
export function preferredCatalogLanguage(): string {
  try {
    const raw =
      (typeof navigator !== "undefined" && (navigator.languages?.[0] || navigator.language)) ||
      "en";
    const primary = String(raw).trim().toLowerCase().split(/[-_]/)[0];
    if (primary && /^[a-z]{2,3}$/.test(primary)) return primary;
  } catch {
    /* ignore */
  }
  return "en";
}

const LANGUAGE_NAME_TO_CODE: Record<string, string> = {
  english: "en",
  eng: "en",
  spanish: "es",
  español: "es",
  espanol: "es",
  spa: "es",
  french: "fr",
  français: "fr",
  francais: "fr",
  fra: "fr",
  german: "de",
  deutsch: "de",
  deu: "de",
  ger: "de",
  italian: "it",
  italiano: "it",
  ita: "it",
  portuguese: "pt",
  português: "pt",
  portugues: "pt",
  por: "pt",
  japanese: "ja",
  jpn: "ja",
  chinese: "zh",
  chi: "zh",
  zho: "zh",
  korean: "ko",
  kor: "ko",
};

function normalizeCatalogLanguage(raw: string | null | undefined): string | null {
  const s = (raw ?? "").trim().toLowerCase();
  if (!s) return null;
  const primary = s.split(/[-_]/)[0]?.trim() ?? "";
  if (!primary) return null;
  if (LANGUAGE_NAME_TO_CODE[primary]) return LANGUAGE_NAME_TO_CODE[primary];
  if (/^[a-z]{2,3}$/.test(primary)) return primary;
  return null;
}

/**
 * Soft language rank for ordering search hits.
 *
 * @param hitLanguage - Language on the hit.
 * @param preferred - Preferred language (default: browser).
 * @returns `0` preferred, `1` unknown, `2` other.
 */
export function catalogLanguageRank(
  hitLanguage: string | null | undefined,
  preferred = preferredCatalogLanguage(),
): number {
  const hit = normalizeCatalogLanguage(hitLanguage);
  if (!hit) return 1;
  return hit === preferred ? 0 : 2;
}

/**
 * Stable soft-sort: preferred language first, then unknown, then other.
 *
 * @param items - Rows with optional `language`.
 * @param preferred - Preferred language code.
 * @returns New array sorted by {@link catalogLanguageRank}.
 */
export function preferCatalogLanguageOrder<T extends { language?: string | null }>(
  items: T[],
  preferred = preferredCatalogLanguage(),
): T[] {
  return [...items].sort(
    (a, b) =>
      catalogLanguageRank(a.language, preferred) - catalogLanguageRank(b.language, preferred),
  );
}

function splitList(raw: string | null | undefined): string[] {
  if (!raw?.trim()) return [];
  return raw
    .split(/[,;|]/)
    .map((s) => s.trim())
    .filter(Boolean);
}

function uniqueSorted(values: Iterable<string>): string[] {
  return [...new Set(values)].sort((a, b) =>
    a.localeCompare(b, undefined, { sensitivity: "base" }),
  );
}

/**
 * The key series names are grouped by.
 *
 * Stores spell one series differently (`King & Maxwell`, `King and Maxwell`);
 * the key reads `&` as `and` and ignores case, accents, apostrophes,
 * parenthesised text and extra spaces, as the server's series filter does.
 *
 * @param name - A series name.
 * @returns The key; empty for a blank name.
 */
export function seriesKey(name: string): string {
  return name
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .replace(/\([^)]*\)/g, " ")
    .replace(/&/g, " and ")
    .replace(/['\u2019]/g, "")
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .join(" ");
}

/**
 * One label per series among names that may spell it differently.
 *
 * Names are grouped by {@link seriesKey}; each group shows the spelling most
 * of its names use (the first seen on a tie).
 *
 * @param names - Series names, blanks allowed.
 * @returns The labels, sorted.
 */
export function seriesChoices(names: Iterable<string>): string[] {
  const groups = new Map<string, Map<string, number>>();
  for (const raw of names) {
    const name = raw.trim();
    const key = seriesKey(name);
    if (!key) continue;
    const spellings = groups.get(key) ?? new Map<string, number>();
    spellings.set(name, (spellings.get(name) ?? 0) + 1);
    groups.set(key, spellings);
  }
  const labels = [...groups.values()].map((spellings) => {
    let best = "";
    let bestCount = 0;
    for (const [name, count] of spellings) {
      if (count > bestCount) {
        best = name;
        bestCount = count;
      }
    }
    return best;
  });
  return uniqueSorted(labels);
}

/**
 * Formats series name + book number for list/card rows (`Sun Eater #3`).
 *
 * @param series - Series name.
 * @param seriesIndex - Optional book number.
 * @returns Label, or `null` when series is empty.
 */
export function formatSeriesLabel(
  series: string | null | undefined,
  seriesIndex?: string | null,
): string | null {
  const name = series?.trim();
  if (!name) return null;
  const index = seriesIndex?.trim();
  return index ? `${name} #${index}` : name;
}

/**
 * Splits a list of names on commas, semicolons and bars.
 *
 * @param raw - Combined list string.
 * @returns Trimmed non-empty parts.
 */
export function splitMetaList(raw: string | null | undefined): string[] {
  if (!raw?.trim()) return [];
  return raw
    .split(/[,;|]/)
    .map((s) => s.trim())
    .filter(Boolean);
}

/**
 * Splits a genre / category line into its labels, as the server's
 * `genre_labels` does: a line holding `;`, `|` or `>` splits on those alone,
 * so a label with a comma ("Mystery, Thriller & Suspense") stays whole; any
 * other line splits on commas. `&` and `/` never split.
 *
 * @param raw - Genre line as a store wrote it.
 * @returns Trimmed non-empty labels in written order.
 */
export function splitGenres(raw: string | null | undefined): string[] {
  if (!raw?.trim()) return [];
  const separator = /[;|>]/.test(raw) ? /[;|>]/ : /,/;
  return raw
    .split(separator)
    .map((s) => s.trim())
    .filter(Boolean);
}

/**
 * Compact purchase price line; prefers dual member/list when both exist.
 *
 * @param hint - Price label fields from a purchase hint.
 * @returns Display string, or `null` when no prices.
 */
export function formatPurchasePrices(hint: {
  price_label?: string | null;
  member_price_label?: string | null;
  list_price_label?: string | null;
}): string | null {
  const member = hint.member_price_label?.trim() || null;
  const list = hint.list_price_label?.trim() || null;
  if (member && list && member !== list) {
    return `${member} member · ${list}`;
  }
  return hint.price_label?.trim() || member || list || null;
}

/** What an offer says besides its price: a sale and credits. */
export type OfferTerms = {
  /** The usual price a sale lowered, such as `$19.99`; `null` without a sale. */
  usual: string | null;
  /** Lines such as `Sale ends Jan 3` and `or 1 credit`. */
  notes: string[];
};

/**
 * What a store says about a sale and about its credits.
 *
 * @param hint - The store's offer.
 * @param now - The current time; a sale that ended before it is over.
 * @returns The usual price to strike through, and what to say below.
 */
export function offerTerms(
  hint: Pick<
    PurchaseHint,
    "regular_price_label" | "sale_ends_at" | "credit_price" | "credits_accepted"
  >,
  now: Date = new Date(),
): OfferTerms {
  const ends = hint.sale_ends_at ? new Date(hint.sale_ends_at) : null;
  const over = ends !== null && ends <= now;
  const usual = over ? null : hint.regular_price_label?.trim() || null;
  const notes: string[] = [];
  if (hint.credit_price != null) {
    notes.push(hint.credit_price === 1 ? "or 1 credit" : `or ${hint.credit_price} credits`);
  } else if (hint.credits_accepted === true) {
    notes.push("or a credit");
  } else if (hint.credits_accepted === false) {
    notes.push("Not sold for credits");
  }
  if (usual && ends) {
    const day = ends.toLocaleDateString("en-US", { month: "short", day: "numeric" });
    notes.push(`Sale ends ${day}`);
  }
  return { usual, notes };
}

/**
 * Single best price for shelf cards (member / primary only — no dual list).
 *
 * @param hint - Price label fields from a purchase hint.
 * @returns Display string, or `null` when no prices.
 */
export function formatShelfBestPrice(hint: {
  price_label?: string | null;
  member_price_label?: string | null;
  list_price_label?: string | null;
}): string | null {
  return (
    hint.member_price_label?.trim() ||
    hint.price_label?.trim() ||
    hint.list_price_label?.trim() ||
    null
  );
}

/**
 * Maps a catalog search hit into a {@link CatalogTitle}.
 *
 * @param hit - Search hit.
 * @param wishlistUuid - Optional wishlist uuid when already wished.
 * @returns Unified catalog title.
 */
export function catalogTitleFromHit(
  hit: CatalogSearchHit,
  wishlistUuid?: string | null,
): CatalogTitle {
  return withAudibleEditionFromAsin({
    work_key: hit.work_key,
    title: hit.title,
    authors: hit.authors,
    narrators: hit.narrators,
    series: hit.series,
    series_index: hit.series_index ?? null,
    asin: hit.asin,
    isbn: hit.isbn,
    cover_url: hit.cover_url ?? null,
    cover_path: hit.cover_path ?? null,
    store_editions: hit.store_editions ?? [],
    sources: hit.sources ?? [],
    purchase_hints: hit.purchase_hints,
    subtitle: hit.subtitle,
    description: hit.description,
    publisher: hit.publisher,
    length_minutes: hit.length_minutes,
    published_at: hit.published_at,
    genres: hit.genres,
    language: hit.language,
    is_abridged: hit.is_abridged ?? null,
    rating_overall: hit.rating_overall ?? null,
    wishlist_uuid: wishlistUuid ?? null,
    available_through: hit.available_through,
    in_library: hit.in_library ?? null,
    library_work_id: hit.library_work_id ?? null,
    library_languages: hit.library_languages ?? [],
    taste_match: hit.taste_match ?? null,
  });
}

/**
 * Maps a Discover recommendation into a {@link CatalogTitle}.
 *
 * @param rec - Recommendation row.
 * @param wishlistUuid - The viewer's wish for it, when the caller knows: a uuid,
 *   or `null` for none (which overrides a stale `request_uuid` on the card).
 *   Left out, the card's own `request_uuid` is used.
 * @returns Unified catalog title.
 */
export function catalogTitleFromRec(
  rec: Recommendation,
  wishlistUuid?: string | null,
): CatalogTitle {
  const editions = rec.store_editions ?? [];
  const sources =
    editions.length > 0
      ? [...new Set(editions.map((e) => e.source))]
      : rec.candidate_source
        ? [rec.candidate_source]
        : [];
  const work_key =
    rec.work_key?.trim() ||
    (rec.asin ? `asin:${rec.asin.toUpperCase()}` : "") ||
    (rec.isbn ? `isbn:${rec.isbn.replace(/[^0-9Xx]/g, "").toUpperCase()}` : "") ||
    `soft:${rec.title.trim().toLowerCase()}`;
  return withAudibleEditionFromAsin({
    work_key,
    title: rec.title,
    authors: rec.authors,
    narrators: rec.narrators,
    series: rec.series,
    series_index: rec.series_index,
    asin: rec.asin,
    isbn: rec.isbn,
    cover_url: rec.cover_url ?? null,
    cover_path: rec.cover_path ?? null,
    store_editions: editions,
    sources,
    reasons: rec.reasons,
    purchase_hints: rec.purchase_hints,
    subtitle: rec.subtitle,
    description: rec.description,
    publisher: rec.publisher,
    length_minutes: rec.length_minutes,
    published_at: rec.published_at,
    genres: rec.genres,
    language: rec.language,
    wishlist_uuid: wishlistUuid === undefined ? rec.request_uuid : wishlistUuid,
    wishers: rec.wishers,
    wish_count: rec.wish_count,
    available_through: rec.available_through,
    catalog_work_id: rec.work_id ?? null,
    taste_match: rec.taste_match ?? null,
    queue_entry: rec.from_request ? queueEntryRef(rec) : null,
  });
}

/**
 * Maps a wishlist title-request into a {@link CatalogTitle}.
 *
 * @param req - Wishlist row.
 * @returns Unified catalog title (with `wishlist_uuid` set).
 */
export function catalogTitleFromRequest(req: TitleRequest): CatalogTitle {
  const editions = req.store_editions ?? [];
  const sources = editions.length > 0 ? [...new Set(editions.map((e) => e.source))] : [];
  return withAudibleEditionFromAsin({
    work_key: req.work_key || `soft:${req.title.trim().toLowerCase()}`,
    title: req.title,
    authors: req.authors,
    narrators: req.narrators ?? null,
    series: req.series ?? null,
    series_index: req.series_index ?? null,
    asin: req.asin,
    isbn: req.isbn,
    cover_url: req.cover_url ?? null,
    cover_path: req.cover_path ?? null,
    store_editions: editions,
    sources,
    purchase_hints: req.purchase_hints,
    description: req.description ?? null,
    subtitle: req.subtitle ?? null,
    publisher: req.publisher ?? null,
    length_minutes: req.length_minutes ?? null,
    published_at: req.published_at ?? null,
    genres: req.genres ?? null,
    language: req.language ?? null,
    wishlist_uuid: req.uuid,
    wish_work_id: req.status === "open" && req.work_id ? req.work_id : null,
    notes: req.notes,
  });
}

/**
 * Copies household queue identity onto a personal wishlist title.
 *
 * Personal `TitleRequest` rows do not include household wishers or the merged
 * store editions from the global queue. Discover shelves use that merged row,
 * so Wishlist must union the same editions or Where-to-buy diverges.
 *
 * @param title - Catalog title, typically from {@link catalogTitleFromRequest}.
 * @param queue - Global request-queue entries.
 * @param wish - The wish the title is for, when known: the entry is then the
 *   one that wish is behind (`myWishFor` in `myWish`), never an entry for another
 *   recording of its work.
 * @returns Title with wishers, identifiers, and store editions from the queue.
 */
export function attachWishersFromQueue(
  title: CatalogTitle,
  queue: readonly GlobalQueueEntry[],
  wish?: TitleRequest,
): CatalogTitle {
  const entry = wish
    ? queue.find((e) => myWishFor([wish], e) !== undefined)
    : findQueueWisherEntry(title, queue);
  if (!entry) {
    return {
      ...title,
      wishers: undefined,
      wish_count: undefined,
    };
  }
  const store_editions = mergeStoreEditions(title.store_editions, entry.store_editions ?? []);
  return withAudibleEditionFromAsin({
    ...title,
    asin: pickStr(title.asin, entry.asin),
    isbn: pickStr(title.isbn, entry.isbn),
    store_editions,
    sources: [
      ...new Set([...(title.sources ?? []), ...store_editions.map((edition) => edition.source)]),
    ],
    purchase_hints: mergePurchaseHints(title.purchase_hints, entry.purchase_hints),
    wishers: entry.wishers,
    wish_count: entry.wish_count,
  });
}

/**
 * True when two catalog identities refer to the same work (work key, ASIN, ISBN, or title).
 *
 * @param a - First identity.
 * @param b - Second identity.
 * @returns Whether the rows should share store editions and wishlist state.
 */
export function catalogIdentityMatches(
  a: {
    work_key?: string | null;
    asin?: string | null;
    isbn?: string | null;
    title?: string | null;
  },
  b: {
    work_key?: string | null;
    asin?: string | null;
    isbn?: string | null;
    title?: string | null;
  },
): boolean {
  const aKeys = identityKeys(a);
  for (const key of identityKeys(b)) {
    if (aKeys.has(key)) return true;
  }
  const aTitle = a.title?.trim().toLowerCase();
  const bTitle = b.title?.trim().toLowerCase();
  return Boolean(aTitle && bTitle && aTitle === bTitle);
}

function identityKeys(row: {
  work_key?: string | null;
  asin?: string | null;
  isbn?: string | null;
}): Set<string> {
  const keys = new Set<string>();
  const workKey = row.work_key?.trim();
  if (workKey) keys.add(workKey);
  const asin = row.asin?.trim().toUpperCase();
  if (asin) {
    keys.add(asin);
    keys.add(`asin:${asin}`);
  }
  const isbn = row.isbn?.replace(/[^0-9Xx]/g, "").toUpperCase();
  if (isbn) {
    keys.add(isbn);
    keys.add(`isbn:${isbn}`);
  }
  return keys;
}

/**
 * Unions snapshotted wishlist store editions / hints onto a Discover (or other)
 * catalog title so Where-to-buy matches the Wishlist detail for the same work.
 *
 * @param title - Catalog title from search or shelves.
 * @param wishlist - Open personal wishlist rows.
 * @returns Title with wishlist commerce merged when a row matches.
 */
export function attachWishlistCommerce(
  title: CatalogTitle,
  wishlist: readonly TitleRequest[],
): CatalogTitle {
  const req = wishlist.find((row) => row.status === "open" && catalogIdentityMatches(title, row));
  if (!req) return title;
  const fromWish = catalogTitleFromRequest(req);
  const store_editions = mergeStoreEditions(title.store_editions, fromWish.store_editions);
  // The radar measures the wish's work, so a title matched by its name
  // alone does not borrow it: the radar reads the shown title's text.
  // A `soft:` key is made from the title, so it says nothing of the work.
  const titleKeys = identityKeys(title);
  const sameWork = [...identityKeys(fromWish)].some(
    (key) => !key.startsWith("soft:") && titleKeys.has(key),
  );
  return withAudibleEditionFromAsin({
    ...title,
    asin: pickStr(title.asin, fromWish.asin),
    isbn: pickStr(title.isbn, fromWish.isbn),
    notes: pickStr(title.notes, fromWish.notes),
    store_editions,
    sources: [
      ...new Set([
        ...(title.sources ?? []),
        ...(fromWish.sources ?? []),
        ...store_editions.map((edition) => edition.source),
      ]),
    ],
    purchase_hints: mergePurchaseHints(title.purchase_hints, fromWish.purchase_hints),
    wishlist_uuid: title.wishlist_uuid ?? fromWish.wishlist_uuid,
    wish_work_id: title.wish_work_id ?? (sameWork ? fromWish.wish_work_id : null),
  });
}

function mergeStoreEditions(
  current: StoreEdition[] | undefined,
  incoming: StoreEdition[],
): StoreEdition[] {
  const out = [...(current ?? [])];
  for (const edition of incoming) {
    const source = edition.source.trim().toLowerCase();
    const productId = edition.product_id.trim();
    if (!source || !productId) continue;
    if (
      out.some(
        (row) => row.source.trim().toLowerCase() === source && row.product_id.trim() === productId,
      )
    ) {
      continue;
    }
    out.push(edition);
  }
  return out;
}

function mergePurchaseHints(
  current: PurchaseHint[] | undefined,
  incoming: PurchaseHint[] | undefined,
): PurchaseHint[] | undefined {
  const out = [...(current ?? [])];
  for (const hint of incoming ?? []) {
    const source = hint.source.trim().toLowerCase();
    const productId = hint.product_id.trim();
    if (!source || !productId) continue;
    if (
      out.some(
        (row) => row.source.trim().toLowerCase() === source && row.product_id.trim() === productId,
      )
    ) {
      continue;
    }
    out.push(hint);
  }
  return out.length > 0 ? out : undefined;
}

function findQueueWisherEntry(
  title: Pick<CatalogTitle, "work_key" | "asin" | "isbn">,
  queue: readonly GlobalQueueEntry[],
): GlobalQueueEntry | undefined {
  const key = title.work_key?.trim();
  const asin = title.asin?.trim().toUpperCase();
  const isbn = title.isbn?.replace(/[^0-9Xx]/g, "").toUpperCase();
  return queue.find((row) => {
    if (key && row.work_key === key) return true;
    const rowAsin = row.asin?.trim().toUpperCase();
    if (asin && rowAsin && asin === rowAsin) return true;
    const rowIsbn = row.isbn?.replace(/[^0-9Xx]/g, "").toUpperCase();
    return Boolean(isbn && rowIsbn && isbn === rowIsbn);
  });
}

function pickStr(
  current: string | null | undefined,
  incoming: string | null | undefined,
): string | null {
  const cur = current?.trim();
  if (cur) return current ?? null;
  const next = incoming?.trim();
  return next ? incoming! : (current ?? null);
}

function hasHtmlMarkup(raw: string): boolean {
  return /<[a-zA-Z]/.test(raw);
}

/**
 * Prefers richer store/Audnexus blurbs over short plain catalog teasers.
 *
 * HTML descriptions win over plain text; otherwise the longer string wins.
 *
 * @param a - Current description.
 * @param b - Incoming description.
 * @returns Preferred non-empty description, or `null`.
 */
export function pickBetterDescription(
  a: string | null | undefined,
  b: string | null | undefined,
): string | null {
  const left = a?.trim() ?? "";
  const right = b?.trim() ?? "";
  if (!left) return right || null;
  if (!right) return left || null;
  const leftHtml = hasHtmlMarkup(left);
  const rightHtml = hasHtmlMarkup(right);
  if (rightHtml && !leftHtml) return right;
  if (leftHtml && !rightHtml) return left;
  return right.length > left.length ? right : left;
}

/**
 * Returns whether a blurb looks like a full store description, not a truncated teaser.
 *
 * @param raw - Optional HTML/plain description.
 * @returns True when length and ending look complete.
 */
export function descriptionLooksComplete(raw: string | null | undefined): boolean {
  const t =
    raw
      ?.replace(/<[^>]+>/g, " ")
      .replace(/\s+/g, " ")
      .trim() ?? "";
  if (t.length < 480) return false;
  // Catalog / merchandising blurbs often end mid-sentence with an ellipsis.
  if (/(\.\.\.|…)\s*$/.test(t)) return false;
  return true;
}

/**
 * Overlays public Audnexus / catalog metadata onto a sparse {@link CatalogTitle}.
 *
 * An Audnexus ASIN is a trusted Audible product id (same rule as purchase-hint
 * resolve), so a missing Audible store edition is filled in for Where-to-buy.
 *
 * @param title - Existing title.
 * @param meta - Fetched metadata (no-op when nullish).
 * @returns Merged title.
 */
export function applyTitleMeta(
  title: CatalogTitle,
  meta: TitleMeta | null | undefined,
): CatalogTitle {
  if (!meta) return title;
  return withAudibleEditionFromAsin({
    ...title,
    subtitle: pickStr(title.subtitle, meta.subtitle),
    authors: pickStr(title.authors, meta.authors),
    narrators: pickStr(title.narrators, meta.narrators),
    series: pickStr(title.series, meta.series),
    series_index: pickStr(title.series_index, meta.series_index),
    asin: pickStr(title.asin, meta.asin),
    isbn: pickStr(title.isbn, meta.isbn),
    cover_url: pickStr(title.cover_url, meta.cover_url),
    // The path follows whichever cover URL won.
    cover_path: title.cover_url?.trim() ? title.cover_path : (meta.cover_path ?? null),
    description: pickBetterDescription(title.description, meta.description),
    publisher: pickStr(title.publisher, meta.publisher),
    length_minutes: title.length_minutes ?? meta.length_minutes ?? null,
    published_at: pickStr(title.published_at, meta.published_at),
    genres: pickStr(title.genres, meta.categories),
    is_abridged: title.is_abridged ?? meta.is_abridged ?? null,
    language: pickStr(title.language, meta.language),
    rating_overall: title.rating_overall ?? meta.rating_overall ?? null,
  });
}

/**
 * Adds an Audible store edition when an ASIN is known and no Audible row exists.
 *
 * Used by Discover shelves, Wishlist enrichment, and the shared detail modal so
 * Where-to-buy does not depend on which surface fetched title-meta first.
 *
 * @param row - Title or detail fields that carry editions.
 * @returns The same object, or a copy with an Audible edition appended.
 */
export function withAudibleEditionFromAsin<
  T extends {
    asin?: string | null;
    store_editions?: StoreEdition[];
    sources?: string[];
  },
>(row: T): T {
  const asin = row.asin?.trim();
  if (!asin) return row;
  const editions = [...(row.store_editions ?? [])];
  if (editions.some((edition) => edition.source.toLowerCase() === "audible")) {
    return row;
  }
  editions.push({ source: "audible", product_id: asin });
  const sources = [
    ...new Set([...(row.sources ?? []), ...editions.map((edition) => edition.source)]),
  ];
  return { ...row, store_editions: editions, sources };
}

/**
 * Returns whether a title still needs public metadata enrichment.
 *
 * @param title - Catalog title.
 * @returns True when core fields (description, length, publisher, narrators, series index) are incomplete.
 */
export function titleNeedsMeta(title: CatalogTitle): boolean {
  const hasCore = Boolean(
    descriptionLooksComplete(title.description) &&
    title.length_minutes != null &&
    title.publisher?.trim() &&
    title.narrators?.trim(),
  );
  // Series without a book number still needs enrichment for ordered series views.
  // Genres are nice-to-have and must not force enrichment of every search hit
  // (that stacked Audnexus calls and could empty the results page on failure).
  const seriesComplete = !title.series?.trim() || Boolean(title.series_index?.trim());
  return !(hasCore && seriesComplete);
}

/**
 * Returns whether a shelf card should pull title-meta (includes missing overall rating).
 *
 * @param title - Catalog title.
 * @returns True when {@link titleNeedsMeta} or `rating_overall` is unknown.
 */
export function titleNeedsShelfMeta(title: CatalogTitle): boolean {
  return titleNeedsMeta(title) || title.rating_overall == null;
}

/**
 * Maps a global request-queue entry into a {@link CatalogTitle}.
 *
 * @param entry - Queue entry.
 * @param wishlistUuid - Optional wishlist uuid when the current user also wished it.
 * @returns Unified catalog title.
 */
export function catalogTitleFromQueueEntry(
  entry: GlobalQueueEntry,
  wishlistUuid?: string | null,
): CatalogTitle {
  const editions = entry.store_editions ?? [];
  const sources = editions.length > 0 ? [...new Set(editions.map((e) => e.source))] : [];
  return withAudibleEditionFromAsin({
    work_key: entry.work_key,
    entry_key: queueEntryKey(entry),
    title: entry.title,
    authors: entry.authors,
    narrators: entry.narrators ?? null,
    series: entry.series ?? null,
    series_index: entry.series_index ?? null,
    asin: entry.asin,
    isbn: entry.isbn,
    cover_url: entry.cover_url ?? null,
    cover_path: entry.cover_path ?? null,
    store_editions: editions,
    sources,
    purchase_hints: entry.purchase_hints,
    description: entry.description ?? null,
    subtitle: entry.subtitle ?? null,
    publisher: entry.publisher ?? null,
    length_minutes: entry.length_minutes ?? null,
    published_at: entry.published_at ?? null,
    genres: entry.genres ?? null,
    language: entry.language ?? null,
    reasons: entry.reasons,
    wishlist_uuid: wishlistUuid ?? null,
    wishers: entry.wishers,
    wish_count: entry.wish_count,
    catalog_work_id: entry.work_id || null,
    queue_entry: queueEntryRef(entry),
  });
}

/**
 * Builds distinct local filter options from a title list.
 *
 * @param titles - Catalog titles.
 * @param kind - Filter category.
 * @returns Value/label pairs.
 */
export function catalogFilterValues(
  titles: CatalogTitle[],
  kind: CatalogFilterKind,
): { value: string; label: string }[] {
  switch (kind) {
    case "all":
      return [];
    case "authors":
      return uniqueSorted(titles.flatMap((t) => splitList(t.authors))).map((v) => ({
        value: v,
        label: v,
      }));
    case "series": {
      const named = seriesChoices(titles.map((t) => t.series ?? "")).map((v) => ({
        value: v,
        label: v,
      }));
      const hasNone = titles.some((t) => !t.series?.trim());
      return hasNone ? [{ value: "__none__", label: "No series" }, ...named] : named;
    }
    case "narrators":
      return uniqueSorted(titles.flatMap((t) => splitList(t.narrators))).map((v) => ({
        value: v,
        label: v,
      }));
    case "genres":
      return uniqueSorted(titles.flatMap((t) => splitGenres(t.genres))).map((v) => ({
        value: v,
        label: v,
      }));
    case "sources":
      return uniqueSorted(titles.flatMap((t) => t.sources)).map((v) => ({
        value: v,
        label: storeLabel(v),
      }));
  }
}

/**
 * Returns whether a title matches a local catalog filter.
 *
 * @param title - Catalog title.
 * @param kind - Filter category.
 * @param value - Selected value (`all` / empty always matches).
 * @returns True when visible under the filter.
 */
export function catalogMatchesFilter(
  title: CatalogTitle,
  kind: CatalogFilterKind,
  value: string,
): boolean {
  if (kind === "all" || !value) return true;
  switch (kind) {
    case "authors":
      return splitList(title.authors).some(
        (a) => a.localeCompare(value, undefined, { sensitivity: "base" }) === 0,
      );
    case "series":
      if (value === "__none__") return !title.series?.trim();
      return seriesKey(title.series ?? "") === seriesKey(value);
    case "narrators":
      return splitList(title.narrators).some(
        (a) => a.localeCompare(value, undefined, { sensitivity: "base" }) === 0,
      );
    case "genres":
      return splitGenres(title.genres).some(
        (g) => g.localeCompare(value, undefined, { sensitivity: "base" }) === 0,
      );
    case "sources":
      return title.sources.some((s) => s.toLowerCase() === value.toLowerCase());
  }
}

/**
 * Client-sorts catalog titles for keys the server does not re-rank locally.
 *
 * Relevance / popularity / rating keep input order (server ranking).
 *
 * @param titles - Catalog titles.
 * @param sortKey - Sort key.
 * @returns Sorted copy or original order for server-ranked keys.
 */
export function sortCatalogTitles(titles: CatalogTitle[], sortKey: CatalogSortKey): CatalogTitle[] {
  // Server already ranks relevance/popularity/rating; keep stable order.
  if (sortKey === "relevance" || sortKey === "popularity" || sortKey === "rating") {
    return titles;
  }
  const copy = [...titles];
  const cmp = (a: string, b: string) => a.localeCompare(b, undefined, { sensitivity: "base" });
  copy.sort((a, b) => {
    switch (sortKey) {
      case "author":
        return cmp(a.authors ?? "", b.authors ?? "") || cmp(a.title, b.title);
      case "title":
      default:
        return cmp(a.title, b.title);
    }
  });
  return copy;
}
