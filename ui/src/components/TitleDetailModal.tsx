import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Bookmark, Download, ExternalLink, Play, Trash2, X } from "lucide-react";
import { BranchRequestButtons } from "@/components/BranchRequestButtons";
import { SampleButton } from "@/components/SampleButton";
import { StarRating } from "@/components/StarRating";
import { Badge } from "@/components/ui/badge";
import { storeBadgeSources } from "@/lib/storeBadges";
import { Button } from "@/components/ui/button";
import {
  acquirableEditions,
  coverSrc,
  createWishlistItem,
  editionCoverUrl,
  fetchWork,
  triggerAcquire,
  workAcquireStatus,
  type WorkDetail,
  fetchWorks,
  fetchPurchaseHints,
  fetchTitleMeta,
  fetchTitleReviews,
  type AcquireStatus,
  type PurchaseHint,
  type GenreFacet,
  type StoreEdition,
  type StoreGenres,
  type TitleMeta,
  type TitleReview,
  type TitleReviewsSort,
  type TitleRequest,
  type WorkGenre,
  fetchWorkEntities,
  type EntityLink,
  type WorkEntities,
} from "@/lib/api";
import {
  attachWishlistCommerce,
  descriptionLooksComplete,
  formatPurchasePrices,
  pickBetterDescription,
  splitGenres,
  splitMetaList,
  storeLabel,
  withAudibleEditionFromAsin,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import { titleDetailFromCatalog, titleDetailFromWork, type TitleDetail } from "@/lib/titleDetail";
import { formatDate, formatDuration } from "@/lib/libraryFilters";
import { StoreLogo } from "@/components/StoreLogo";
import { TasteRadar, type OpenWork } from "@/components/TasteRadar";
import { WisherAvatars } from "@/components/WisherAvatars";
import { WorkStateEditor } from "@/components/WorkStateEditor";
import { decodeHtmlEntities, parseGuidedReviewBody, prepareDescriptionHtml } from "@/lib/safeHtml";
import { pricesVisible } from "@/lib/pricesVisible";
import { playableEdition } from "@/lib/playTarget";
import { bestOffer, wishFrom } from "@/lib/playerExtras";
import { playWork } from "@/lib/webPlayer";
import { cn, titleDetailDialogClass } from "@/lib/utils";
import { useOpenEntity } from "@/lib/entityNav";
import { pathForEntity, type EntityRoute } from "@/lib/routes";
import { useKeyChanged } from "@/lib/hooks";
import { languageName } from "@/lib/recording";

const FALLBACK_COVER = "/bookclerk-mark.svg";

const statusStyles: Record<AcquireStatus, string> = {
  acquired: "bg-teal/15 text-teal-text",
  not_acquired: "bg-ink/10 text-ink/80",
  queued: "bg-parchment text-ink",
  downloading: "bg-teal/25 text-ink",
  error: "bg-brick/15 text-brick-text",
};

/**
 * Opens a search for one clicked metadata value on the parent surface.
 *
 * @param kind - What the value is.
 * @param value - The value as shown (a genre's name).
 * @param conceptId - For a genre from the vocabulary, its concept id, which
 *   the Library's genre filter takes; stores search by `value` instead.
 */
export type MetaSearch = (kind: TitleMetaSearchKind, value: string, conceptId?: string) => void;

/**
 * What the viewer may do with a library work a dialog loads for a held
 * store record, matching the Library page's own permissions.
 */
export type LibraryActions = {
  /** Whether the viewer may queue acquires. */
  canAcquire: boolean;
  /** Whether the viewer has a library user to play as. */
  canListen: boolean;
};

/**
 * Browse/search target for linked metadata in the detail dialog.
 */
export type TitleMetaSearchKind = "authors" | "narrators" | "series" | "genres";

function MetaRow({ label, value }: { label: string; value: ReactNode }) {
  if (value == null || value === "" || value === "—") return null;
  return (
    <div className="grid grid-cols-[7.5rem_1fr] gap-x-3 gap-y-1 text-sm sm:grid-cols-[9rem_1fr]">
      <dt className="text-ink/70">{label}</dt>
      <dd className="min-w-0 break-words text-ink">{value}</dd>
    </div>
  );
}

/**
 * Where a name in the dialog links: its series or person page, when the
 * library knows the work's names, and what to do before leaving.
 */
type NameLinks = {
  /** The work's names with their page ids. */
  names: WorkEntities;
  /** Closes the dialog before the page opens. */
  onLeave: () => void;
};

/** The page a name of `kind` opens, when the work's names list it. */
function entityRouteFor(
  links: NameLinks | undefined,
  kind: TitleMetaSearchKind,
  value: string,
): EntityRoute | null {
  if (!links || kind === "genres") return null;
  const list: EntityLink[] = links.names[kind];
  const key = value.trim().toLowerCase();
  const found = list.find((e) => e.name.trim().toLowerCase() === key);
  return found ? { kind, id: found.id } : null;
}

function MetaSearchLink({
  kind,
  value,
  onSearch,
  links,
  children,
}: {
  kind: TitleMetaSearchKind;
  value: string;
  onSearch?: MetaSearch;
  links?: NameLinks;
  children?: ReactNode;
}) {
  const open = useOpenEntity();
  const label = children ?? value;
  const route = entityRouteFor(links, kind, value);
  if (route) {
    return (
      <a
        href={pathForEntity(route)}
        className="text-left font-medium text-teal-text hover:underline"
        onClick={(e) => {
          if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
          e.preventDefault();
          links?.onLeave();
          open(route);
        }}
      >
        {label}
      </a>
    );
  }
  if (!onSearch) {
    return <span>{label}</span>;
  }
  return (
    <button
      type="button"
      className="text-left font-medium text-teal-text hover:underline"
      onClick={() => onSearch(kind, value)}
    >
      {label}
    </button>
  );
}

function LinkedListRow({
  label,
  raw,
  kind,
  onSearch,
  links,
}: {
  label: string;
  raw: string | null | undefined;
  kind: TitleMetaSearchKind;
  onSearch?: MetaSearch;
  links?: NameLinks;
}) {
  const items = splitMetaList(raw);
  if (items.length === 0) return null;
  return (
    <MetaRow
      label={label}
      value={
        <span className="inline">
          {items.map((item, i) => (
            <span key={`${kind}-${item}`}>
              {i > 0 ? <span className="text-ink/70">, </span> : null}
              <MetaSearchLink kind={kind} value={item} onSearch={onSearch} links={links}>
                {item}
              </MetaSearchLink>
            </span>
          ))}
        </span>
      }
    />
  );
}

function SeriesRow({
  series,
  seriesIndex,
  onSearch,
  links,
}: {
  series: string | null | undefined;
  seriesIndex: string | null | undefined;
  onSearch?: MetaSearch;
  links?: NameLinks;
}) {
  const name = series?.trim();
  if (!name) return null;
  const index = seriesIndex?.trim();
  return (
    <MetaRow
      label="Series"
      value={
        <span>
          <MetaSearchLink kind="series" value={name} onSearch={onSearch} links={links}>
            {name}
          </MetaSearchLink>
          {index ? <span className="text-ink/70"> #{index}</span> : null}
        </span>
      }
    />
  );
}

/** Classes of one genre chip; the button form adds hover colors. */
const GENRE_CHIP =
  "inline-flex items-center rounded-md bg-ink/8 px-2 py-0.5 text-xs font-medium normal-case tracking-normal text-ink/75";

/** One genre chip, a search button when `onSearch` is given. */
function GenreChip({
  label,
  conceptId,
  title,
  onSearch,
}: {
  label: string;
  /** The vocabulary concept the chip shows, when it is one. */
  conceptId?: string;
  title?: string;
  onSearch?: MetaSearch;
}) {
  return onSearch ? (
    <button
      type="button"
      title={title}
      onClick={() => onSearch("genres", label, conceptId)}
      className={`${GENRE_CHIP} transition-colors hover:bg-teal/15 hover:text-teal-text`}
    >
      {label}
    </button>
  ) : (
    <span title={title} className={GENRE_CHIP}>
      {label}
    </span>
  );
}

/** Heading of a genre concept's facet, shown as the chip's tooltip. */
const GENRE_FACET_NAMES: Record<GenreFacet, string> = {
  genre: "Genre",
  audience: "Audience",
  form: "Form",
  theme: "Theme",
};

/**
 * Labels with each one kept once, case aside, in the order first written.
 *
 * @param labels - Labels as a store's line names them.
 * @returns The first spelling of each label.
 */
function uniqueLabels(labels: string[]): string[] {
  const seen = new Set<string>();
  return labels.filter((label) => {
    const key = label.toLowerCase();
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}

/**
 * The genres row: the library work's vocabulary concepts with each source's
 * own labels behind "What the stores say", or the raw labels when the title
 * has no concepts (a store title not in the library). The stores' labels
 * are listed even when none of them matched a concept.
 */
function GenreTagsRow({
  raw,
  concepts,
  stores,
  rawSource,
  onSearch,
}: {
  raw: string | null | undefined;
  concepts?: WorkGenre[];
  stores?: StoreGenres[];
  /** The store `raw` came from, named when its labels are listed. */
  rawSource?: string | null;
  onSearch?: MetaSearch;
}) {
  const listed = (stores ?? []).filter((s) => s.labels.length > 0);
  // A store record shown by its concepts still lists the store's own labels.
  const rawLabels = splitGenres(raw);
  const said: StoreGenres[] =
    listed.length > 0 || !concepts?.length || rawLabels.length === 0
      ? listed
      : [{ plugin_key: null, store: rawSource ?? null, labels: rawLabels }];
  const chips =
    concepts && concepts.length > 0
      ? concepts.map((c) => (
          <GenreChip
            key={c.id}
            label={c.label}
            conceptId={c.id}
            title={GENRE_FACET_NAMES[c.facet]}
            onSearch={onSearch}
          />
        ))
      : // A store's ladders repeat their upper rungs ("Science Fiction &
        // Fantasy > Science Fiction" on each): each label is one chip.
        uniqueLabels(rawLabels).map((genre) => (
          <GenreChip key={genre.toLowerCase()} label={genre} onSearch={onSearch} />
        ));
  if (chips.length === 0 && said.length === 0) return null;
  return (
    <MetaRow
      label="Genres"
      value={
        <div className="flex flex-col gap-1.5">
          {chips.length > 0 ? <div className="flex flex-wrap gap-1.5">{chips}</div> : null}
          {said.length > 0 ? (
            <details className="text-xs normal-case tracking-normal text-ink/70">
              <summary className="cursor-pointer select-none">What the stores say</summary>
              <ul className="mt-1 flex flex-col gap-0.5">
                {said.map((s, i) => (
                  <li key={`${s.plugin_key ?? ""}-${i}`}>
                    <span className="font-medium text-ink/80">
                      {s.store
                        ? storeLabel(s.store)
                        : s.plugin_key
                          ? storeLabel(s.plugin_key)
                          : "Book metadata"}
                      :
                    </span>{" "}
                    {s.labels.join("; ")}
                  </li>
                ))}
              </ul>
            </details>
          ) : null}
        </div>
      }
    />
  );
}

/**
 * Whether the dialog offers acquire: a library work while it has held
 * editions left to acquire, anything else while it is not acquired.
 */
function canAcquireMore(detail: TitleDetail): boolean {
  if (typeof detail.acquirable_editions === "number") return detail.acquirable_editions > 0;
  return Boolean(detail.acquire_status) && detail.acquire_status !== "acquired";
}

function coversFor(detail: TitleDetail): string[] {
  const out: string[] = [];
  if (detail.library_edition_id) out.push(editionCoverUrl(detail.library_edition_id));
  // The storefront's cover only through the daemon, never from its own site.
  const remote = coverSrc(detail.cover_path, "full");
  if (remote) out.push(remote);
  out.push(FALLBACK_COVER);
  return out;
}

/**
 * Merges the library's own record of a title into `detail`. The library
 * leads where it keeps its own normalized data (genres, language, cover,
 * the patron's state and acquire state), so a book shows the same in every
 * dialog; the store record fills the rest, and the library fills what the
 * store record lacks (authors, its kind), so a book opened from
 * the radar with only its title shows what the library knows.
 */
function mergeLibraryWork(detail: TitleDetail, work: TitleDetail): TitleDetail {
  return {
    ...detail,
    subtitle: detail.subtitle ?? work.subtitle,
    // A book opened from the radar starts from its title and cover only.
    authors: detail.authors ?? work.authors,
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
 */
function librarySearchFor(
  d: Pick<TitleDetail, "title" | "asin" | "isbn">,
): { q: string; byId: boolean } | null {
  const asin = d.asin?.trim();
  if (asin) return { q: `asin:${asin.replace(/[^0-9A-Za-z]/g, "")}`, byId: true };
  const isbn = d.isbn?.replace(/[^0-9Xx]/g, "");
  if (isbn) return { q: `isbn:${isbn}`, byId: true };
  const title = d.title.replace(/["\\]/g, " ").trim();
  return title ? { q: `"${title}"`, byId: false } : null;
}

function nonempty(v: string | null | undefined): string | null {
  const t = v?.trim();
  return t ? v! : null;
}

/** Wishlist status is already shown as the teal badge — hide duplicate reasons. */
function displayReasons(reasons: string[] | null | undefined): string[] {
  return (reasons ?? []).filter((r) => {
    const t = r.trim().toLowerCase();
    return t !== "on the wishlist" && !/^wishlisted by \d+/.test(t);
  });
}

/** Whether `detail` already names a cover (a store's, or the library's). */
function hasOwnCover(detail: TitleDetail): boolean {
  return Boolean(nonempty(detail.cover_url) ?? nonempty(detail.cover_path));
}

function mergePublicMeta(detail: TitleDetail, meta: TitleMeta): TitleDetail {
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

function formatCount(n: number): string {
  return new Intl.NumberFormat(undefined, { maximumFractionDigits: 0 }).format(n);
}

function detailIdentityKey(d: TitleDetail): string {
  return [d.work_key ?? "", d.work_id ?? "", d.asin ?? "", d.isbn ?? "", d.title].join("|");
}

function ReviewBlock({ review }: { review: TitleReview }) {
  const [expanded, setExpanded] = useState(false);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const [needsTruncate, setNeedsTruncate] = useState(false);
  const guided = parseGuidedReviewBody(review.body);
  const html = guided ? "" : prepareDescriptionHtml(review.body);
  const title = review.title?.trim() ? decodeHtmlEntities(review.title.trim()) : null;
  const author = review.author_name?.trim() ? decodeHtmlEntities(review.author_name.trim()) : null;

  const clampClass = guided ? "line-clamp-6" : "line-clamp-4";

  useLayoutEffect(() => {
    const el = bodyRef.current;
    if (!el || expanded) return;
    el.classList.remove(clampClass);
    const fullHeight = el.scrollHeight;
    el.classList.add(clampClass);
    setNeedsTruncate(fullHeight > el.clientHeight + 2);
  }, [html, guided, expanded, clampClass]);

  const submitted = review.submitted_at ? formatDate(review.submitted_at) : null;

  return (
    <div className="space-y-1">
      {title ? <p className="text-sm font-semibold text-ink">{title}</p> : null}
      {review.overall_rating != null || author || submitted ? (
        <p className="flex flex-wrap items-center gap-x-1.5 text-xs text-ink/70">
          {review.overall_rating != null ? <StarRating value={review.overall_rating} /> : null}
          {author ? <span>· {author}</span> : null}
          {submitted ? <span>· {submitted}</span> : null}
        </p>
      ) : null}
      {guided ? (
        <div
          ref={bodyRef}
          className={cn(
            "space-y-3 rounded-md border border-teal/25 bg-teal/5 px-2.5 py-2 text-sm leading-relaxed text-ink/80",
            !expanded && clampClass,
          )}
        >
          {guided.map((section, i) => {
            const answerHtml = prepareDescriptionHtml(section.answer);
            return (
              <div key={`${section.type}-${i}`} className="space-y-1">
                {section.question ? (
                  <p className="text-[13px] font-medium leading-snug text-teal-text">
                    {section.question}
                  </p>
                ) : section.type ? (
                  <p className="text-[13px] font-medium leading-snug text-teal-text">
                    {section.type}
                  </p>
                ) : null}
                {answerHtml ? (
                  <div
                    className="prose-detail text-ink/80"
                    dangerouslySetInnerHTML={{ __html: answerHtml }}
                  />
                ) : null}
              </div>
            );
          })}
        </div>
      ) : (
        <div
          ref={bodyRef}
          className={cn(
            "prose-detail text-sm leading-relaxed text-ink/80",
            !expanded && clampClass,
          )}
          dangerouslySetInnerHTML={{ __html: html }}
        />
      )}
      {needsTruncate || expanded ? (
        <button
          type="button"
          className="text-sm font-semibold text-teal-text hover:underline"
          onClick={() => setExpanded((v) => !v)}
        >
          {expanded ? "Show less" : "Read more"}
        </button>
      ) : null}
    </div>
  );
}

function DescriptionBlock({
  text,
  expanded,
  onToggle,
}: {
  text: string;
  expanded: boolean;
  onToggle: () => void;
}) {
  const html = prepareDescriptionHtml(text);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const [needsTruncate, setNeedsTruncate] = useState(false);

  useLayoutEffect(() => {
    const el = bodyRef.current;
    if (!el || expanded) return;
    // `-webkit-line-clamp` often reports scrollHeight == clientHeight while
    // clipped; measure natural height with the clamp temporarily removed.
    el.classList.remove("line-clamp-6");
    const fullHeight = el.scrollHeight;
    el.classList.add("line-clamp-6");
    const clampedHeight = el.clientHeight;
    setNeedsTruncate(fullHeight > clampedHeight + 1);
  }, [html, expanded]);

  return (
    <div className="space-y-2">
      <div
        ref={bodyRef}
        className={cn(
          "title-description text-sm leading-relaxed text-ink/80 [&_b]:font-semibold [&_strong]:font-semibold [&_p]:mb-2 [&_p:last-child]:mb-0 [&_ul]:my-2 [&_ul]:list-disc [&_ul]:pl-5 [&_ol]:my-2 [&_ol]:list-decimal [&_ol]:pl-5",
          !expanded ? "line-clamp-6" : null,
        )}
        // Safe: prepareDescriptionHtml escapes text and emits only allowlisted tags.
        dangerouslySetInnerHTML={{ __html: html }}
      />
      {needsTruncate ? (
        <button
          type="button"
          onClick={onToggle}
          className="text-sm font-semibold text-teal-text hover:underline"
        >
          {expanded ? "Show less" : "Read more"}
        </button>
      ) : null}
    </div>
  );
}

/** Props of {@link TitleDetailModal}. */
type TitleDetailModalProps = Parameters<typeof TitleDetailDialog>[0];

/** A book opened from the taste radar's nearest books, over the dialog it was opened from. */
interface OpenedBook {
  /** Its title detail: the library's whole record once loaded, else its title and cover. */
  detail: TitleDetail;
  /** The library's record of it, so the dialog can play and acquire it. */
  work: WorkDetail | null;
}

/** The books opened over one dialog, and which dialog that is. */
interface OpenedStack {
  /** {@link detailIdentityKey} of the dialog they were opened over. */
  over: string;
  /** The books, the one shown last. */
  books: OpenedBook[];
}

/**
 * Rich title detail dialog (covers, meta links, wishlist/acquire, reviews).
 *
 * A book opened from the taste radar's "Nearest of yours" takes the
 * dialog's place once the library's record of it has loaded, so its
 * authors and identifiers are there before the public lookup asks for
 * it; closing it goes back to the book it was opened from. Only the
 * latest choice opens: a book still loading when another is chosen, or
 * when a dialog is closed, is dropped. A new title given to the dialog
 * closes them all.
 *
 * @param props - Detail model, busy flag, close/wishlist/acquire/search handlers.
 */
export function TitleDetailModal(props: TitleDetailModalProps) {
  const over = detailIdentityKey(props.detail);
  const [stack, setStack] = useState<OpenedStack>({ over, books: [] });
  const opened = stack.over === over ? stack.books : [];
  // The latest navigation: a load that finishes after another book was
  // chosen, or after a dialog was closed, is dropped.
  const navigation = useRef(0);
  const open: OpenWork = (book) => {
    navigation.current += 1;
    const ticket = navigation.current;
    const push = (next: OpenedBook) => {
      if (ticket !== navigation.current) return;
      setStack((s) => ({ over, books: [...(s.over === over ? s.books : []), next] }));
    };
    void fetchWork(book.work_id)
      .then((work) =>
        push({
          detail: { ...titleDetailFromWork(work, workAcquireStatus(work)), held_work_id: work.id },
          work,
        }),
      )
      .catch(() =>
        // Only its title and cover: the dialog tries the library again.
        push({
          detail: {
            title: book.title,
            cover_path: book.cover_path ?? null,
            held_work_id: book.work_id,
            showCommerce: false,
          },
          work: null,
        }),
      );
  };
  const top = opened[opened.length - 1];
  if (!top) return <TitleDetailDialog {...props} onOpenWork={open} />;
  return (
    <TitleDetailDialog
      key={`${opened.length}:${top.detail.work_id ?? top.detail.held_work_id ?? ""}`}
      detail={top.detail}
      libraryWork={top.work}
      library={props.library}
      onClose={() => {
        navigation.current += 1;
        setStack((s) => ({ over, books: s.books.slice(0, -1) }));
      }}
      onOpenWork={open}
    />
  );
}

/**
 * The dialog {@link TitleDetailModal} shows.
 *
 * @param props - Detail model, busy flag, close/wishlist/acquire/search handlers.
 */
function TitleDetailDialog({
  detail: initial,
  busy = false,
  onClose,
  onWishlist,
  onRemoveWishlist,
  onAcquire,
  onPlay,
  onMetaSearch,
  showAcquire = false,
  library,
  libraryWork: loadedWork = null,
  extra,
  onOpenWork,
}: {
  detail: TitleDetail;
  busy?: boolean;
  onClose: () => void;
  onWishlist?: (detail: TitleDetail) => void;
  onRemoveWishlist?: (detail: TitleDetail) => void;
  onAcquire?: (detail: TitleDetail) => void;
  /** Play the title's audio; given only when some is on this server. */
  onPlay?: () => void;
  /** Open an author / narrator / series / genre search on the parent surface. */
  onMetaSearch?: MetaSearch;
  showAcquire?: boolean;
  /**
   * What the viewer may do with a held title the dialog loads from the
   * library (a store record the library holds): with this, the dialog
   * offers the Library's Play and Acquire for it, as the Library does.
   */
  library?: LibraryActions;
  /** Shown under the details, such as the library tag editor. */
  extra?: ReactNode;
  /** Opens a book from the taste radar's nearest books in this dialog's place. */
  onOpenWork?: OpenWork;
  /** The library's record of the title, when the caller has already loaded it. */
  libraryWork?: WorkDetail | null;
}) {
  const [detail, setDetail] = useState(initial);
  const [libraryWork, setLibraryWork] = useState<WorkDetail | null>(loadedWork);
  const [libraryBusy, setLibraryBusy] = useState(false);
  const [libraryNote, setLibraryNote] = useState<string | null>(null);
  const [hints, setHints] = useState<PurchaseHint[]>(initial.purchase_hints ?? []);
  // Store links are read as the modal opens (unless it shows no commerce).
  const [hintsBusy, setHintsBusy] = useState(initial.showCommerce !== false);
  const [descExpanded, setDescExpanded] = useState(false);
  const [reviews, setReviews] = useState<TitleReview[]>([]);
  const [reviewsPage, setReviewsPage] = useState(0);
  const [reviewsSort, setReviewsSort] = useState<TitleReviewsSort>("MostHelpful");
  const [reviewsHasMore, setReviewsHasMore] = useState(false);
  const [reviewsLoading, setReviewsLoading] = useState(() => Boolean(initial.asin?.trim()));
  const scrollBodyRef = useRef<HTMLDivElement | null>(null);
  const reviewsSentinelRef = useRef<HTMLDivElement | null>(null);
  const reviewsLoadingRef = useRef(false);
  const reviewsSortRef = useRef<TitleReviewsSort>("MostHelpful");
  const candidates = coversFor(detail);
  const [coverIndex, setCoverIndex] = useState(0);
  const src = candidates[Math.min(coverIndex, candidates.length - 1)]!;
  const isFallback = src === FALLBACK_COVER;
  // The card-sized store cover, shown until the full one has loaded.
  const placeholder = coverSrc(detail.cover_path, 360);
  const [placeholderFailed, setPlaceholderFailed] = useState(false);
  const [coverLoaded, setCoverLoaded] = useState(false);
  const wishlisted = Boolean(detail.wishlist_uuid);
  const showCommerce = detail.showCommerce !== false;

  // The caller's own Play and Acquire, else the Library's for a held title
  // this dialog loaded from the library.
  const heldWork = library ? libraryWork : null;
  const playAction: (() => void) | undefined =
    onPlay ??
    (heldWork && library?.canListen && playableEdition(heldWork)
      ? () => {
          void playWork(heldWork.id, heldWork)
            .then(setLibraryNote)
            .catch((err: unknown) =>
              setLibraryNote(err instanceof Error ? err.message : "Could not play this book"),
            );
        }
      : undefined);
  const acquireAction: (() => void) | undefined =
    showAcquire && onAcquire
      ? () => onAcquire(detail)
      : heldWork && library?.canAcquire
        ? () => {
            const editions = acquirableEditions(heldWork);
            if (editions.length === 0) return;
            setLibraryBusy(true);
            void triggerAcquire({ editions })
              .then(() => {
                setLibraryNote(null);
                setDetail((d) => ({ ...d, acquire_status: "queued", acquirable_editions: 0 }));
              })
              .catch((err: unknown) =>
                setLibraryNote(err instanceof Error ? err.message : "Acquire failed"),
              )
              .finally(() => setLibraryBusy(false));
          }
        : undefined;

  const identityKey = detailIdentityKey(initial);
  const reviewAsin = (detail.asin ?? initial.asin)?.trim() || "";

  // Another title starts from its own seed. Parents often recreate the detail
  // object each render; identityKey is the stable open-title gate (and pages
  // also remount via `key`). The reset runs while rendering, so the last
  // title is never painted under the new one.
  const identityChanged = useKeyChanged(identityKey);
  if (identityChanged) {
    setDetail(initial);
    setLibraryWork(null);
    setLibraryNote(null);
    setHints(initial.purchase_hints ?? []);
    setCoverIndex(0);
    setPlaceholderFailed(false);
    setCoverLoaded(false);
    setDescExpanded(false);
    setReviews([]);
    setReviewsPage(0);
    setReviewsSort("MostHelpful");
    setReviewsHasMore(false);
    setReviewsLoading(false);
  }

  // Wishlist add/remove (and household wisher stacks) update the parent prop
  // without changing identityKey. Fingerprint avoids re-copying on every
  // parent render of a new `detail` object.
  const wishlistSyncKey = `${initial.wishlist_uuid ?? ""}:${initial.wish_count ?? ""}:${(
    initial.wishers ?? []
  )
    .map((wisher) => wisher.user_id ?? wisher.identity_id ?? "")
    .join(",")}`;
  const wishlistChanged = useKeyChanged(wishlistSyncKey);
  if (wishlistChanged) {
    setDetail((d) => ({
      ...d,
      wishlist_uuid: initial.wishlist_uuid ?? null,
      wishers: initial.wishers,
      wish_count: initial.wish_count,
    }));
  }

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    const prev = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    return () => {
      window.removeEventListener("keydown", onKey);
      document.body.style.overflow = prev;
    };
  }, [onClose]);

  // The work's series and people, so their names open their pages.
  const namesWork = (detail.work_id ?? detail.held_work_id ?? detail.catalog_work_id ?? "").trim();
  const [names, setNames] = useState<{ work: string; names: WorkEntities } | null>(null);
  useEffect(() => {
    if (!namesWork) return;
    let cancelled = false;
    void fetchWorkEntities(namesWork)
      .then((found) => {
        if (!cancelled) setNames({ work: namesWork, names: found });
      })
      .catch(() => {
        // the names keep their search links
      });
    return () => {
      cancelled = true;
    };
  }, [namesWork]);
  const links: NameLinks | undefined =
    names && names.work === namesWork ? { names: names.names, onLeave: onClose } : undefined;

  // The library's own record of a held title: the search answers which work
  // the title is a copy of, so the dialog shows what the Library shows.
  useEffect(() => {
    const workId = initial.held_work_id?.trim();
    if (!workId || initial.work_id) return;
    let cancelled = false;
    void (async () => {
      try {
        const work = await fetchWork(workId);
        if (cancelled) return;
        setLibraryWork(work);
        setDetail((d) => mergeLibraryWork(d, titleDetailFromWork(work, workAcquireStatus(work))));
      } catch {
        // optional: the store record still shows
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [identityKey, initial.held_work_id, initial.work_id]);

  // Hydrate missing bibliographic fields from the local library when possible.
  useEffect(() => {
    const search = librarySearchFor({
      title: initial.title,
      asin: initial.asin,
      isbn: initial.isbn,
    });
    if (
      !search ||
      initial.work_id ||
      initial.held_work_id ||
      descriptionLooksComplete(initial.description)
    )
      return;
    let cancelled = false;
    void (async () => {
      try {
        const res = await fetchWorks({ q: search.q, limit: 8 });
        if (cancelled) return;
        const needle = initial.title.trim().toLowerCase();
        // Two works can share a title; by title, the author must match too.
        const author = (initial.authors ?? "").split(",")[0]?.trim().toLowerCase() ?? "";
        const match = search.byId
          ? res.works[0]
          : res.works.find(
              (w) =>
                w.title.trim().toLowerCase() === needle &&
                (author === "" ||
                  (w.authors ?? "")
                    .split(",")
                    .some((name) => name.trim().toLowerCase() === author)),
            );
        if (!match) return;
        const work = await fetchWork(match.id);
        if (cancelled) return;
        setDetail((d) => mergeLibraryWork(d, titleDetailFromWork(work, match.acquire_status)));
      } catch {
        // optional enrichment (also before the node's works search is built)
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [
    identityKey,
    initial.asin,
    initial.isbn,
    initial.title,
    initial.authors,
    initial.description,
    initial.work_id,
    initial.held_work_id,
  ]);

  // The stores that listed the title, so title-meta can ask them for their
  // own product pages (a stable key for the effect below).
  const metaEditionsKey = JSON.stringify(initial.store_editions ?? []);

  // Public Audnexus / catalog blurb, runtime, publisher, ratings (all detail surfaces).
  useEffect(() => {
    const hasBlurb = descriptionLooksComplete(initial.description);
    const hasRuntime = initial.length_minutes != null;
    const hasPublisher = Boolean(initial.publisher?.trim());
    const hasNarrators = Boolean(initial.narrators?.trim());
    const hasGenres = Boolean(initial.categories?.trim());
    const hasRatings = initial.rating_overall != null;
    const hasAsin = Boolean(initial.asin?.trim());
    if (
      hasBlurb &&
      hasRuntime &&
      hasPublisher &&
      hasNarrators &&
      hasGenres &&
      hasRatings &&
      hasAsin
    ) {
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const meta = await fetchTitleMeta({
          title: initial.title,
          authors: initial.authors,
          asin: initial.asin,
          isbn: initial.isbn,
          narrators: initial.narrators,
          length_minutes: initial.length_minutes,
          store_editions: JSON.parse(metaEditionsKey) as StoreEdition[],
        });
        if (cancelled || !meta) return;
        setDetail((d) => mergePublicMeta(d, meta));
      } catch {
        // optional
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [
    identityKey,
    initial.title,
    initial.authors,
    initial.asin,
    initial.isbn,
    initial.narrators,
    initial.length_minutes,
    initial.description,
    initial.publisher,
    initial.categories,
    initial.rating_overall,
    metaEditionsKey,
  ]);

  // Paginated Audible reviews: seed MostHelpful, then continue MostRecent
  // (Roger Baer / guided questionnaire reviews only appear in MostRecent).
  // A new title or ASIN starts again while rendering; the effect reads.
  const reviewsChanged = useKeyChanged(`${identityKey}|${reviewAsin}`);
  if (reviewsChanged) {
    setReviews([]);
    setReviewsPage(0);
    setReviewsHasMore(false);
    setReviewsSort("MostHelpful");
    setReviewsLoading(Boolean(reviewAsin));
  }
  useEffect(() => {
    if (!reviewAsin) return;
    let cancelled = false;
    reviewsLoadingRef.current = true;
    reviewsSortRef.current = "MostHelpful";
    void (async () => {
      try {
        const page = await fetchTitleReviews({
          asin: reviewAsin,
          page: 1,
          page_size: 20,
          sort_by: "MostHelpful",
        });
        if (cancelled) return;
        setReviews(page.reviews);
        // After the helpful seed, scroll continues in MostRecent.
        reviewsSortRef.current = "MostRecent";
        setReviewsSort("MostRecent");
        setReviewsPage(0);
        setReviewsHasMore(true);
      } catch {
        if (!cancelled) {
          setReviews([]);
          setReviewsHasMore(false);
        }
      } finally {
        reviewsLoadingRef.current = false;
        if (!cancelled) setReviewsLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [identityKey, reviewAsin]);

  useEffect(() => {
    const root = scrollBodyRef.current;
    const sentinel = reviewsSentinelRef.current;
    if (!root || !sentinel || !reviewAsin || !reviewsHasMore) return;

    const obs = new IntersectionObserver(
      (entries) => {
        if (!entries.some((e) => e.isIntersecting)) return;
        if (reviewsLoadingRef.current || !reviewsHasMore) return;
        const sort = reviewsSortRef.current;
        const nextPage = reviewsPage + 1;
        reviewsLoadingRef.current = true;
        setReviewsLoading(true);
        void (async () => {
          try {
            const page = await fetchTitleReviews({
              asin: reviewAsin,
              page: nextPage,
              page_size: 20,
              sort_by: sort,
            });
            setReviews((prev) => {
              const seen = new Set(
                prev.map((r) => r.id?.trim() || `${r.author_name}|${r.title}|${r.body}`),
              );
              const merged = [...prev];
              for (const review of page.reviews) {
                const key =
                  review.id?.trim() || `${review.author_name}|${review.title}|${review.body}`;
                if (seen.has(key)) continue;
                seen.add(key);
                merged.push(review);
              }
              // Keep paging while Audible reports more, even if this chunk was
              // all duplicates of the MostHelpful seed.
              setReviewsHasMore(page.has_more);
              return merged;
            });
            setReviewsPage(page.page);
          } catch {
            setReviewsHasMore(false);
          } finally {
            reviewsLoadingRef.current = false;
            setReviewsLoading(false);
          }
        })();
      },
      { root, rootMargin: "120px" },
    );
    obs.observe(sentinel);
    return () => obs.disconnect();
  }, [identityKey, reviewAsin, reviewsHasMore, reviewsPage, reviewsSort]);

  // Commerce ids may arrive later from title-meta (ASIN/ISBN gap-fill).
  const commerceAsin = (detail.asin ?? initial.asin)?.trim() || undefined;
  const commerceIsbn = (detail.isbn ?? initial.isbn)?.trim() || undefined;
  const commerceEditions = detail.store_editions ?? initial.store_editions;
  const commerceEditionsKey = JSON.stringify(commerceEditions ?? []);
  const commerceSourcesKey = JSON.stringify(detail.sources ?? []);

  // Live store links + pricing for Discover / Wishlist. What the read below
  // depends on changing shows it as in progress again.
  const hintsChanged = useKeyChanged(
    JSON.stringify([
      identityKey,
      showCommerce,
      initial.title,
      initial.authors,
      detail.authors,
      commerceAsin,
      commerceIsbn,
      commerceEditionsKey,
      commerceSourcesKey,
    ]),
  );
  if (hintsChanged && showCommerce) setHintsBusy(true);
  useEffect(() => {
    if (!showCommerce) return;
    const editions = JSON.parse(commerceEditionsKey) as StoreEdition[];
    const sources = JSON.parse(commerceSourcesKey) as string[];
    let cancelled = false;
    void (async () => {
      try {
        const primaryEdition =
          editions.find((e) => sources.some((s) => s.toLowerCase() === e.source.toLowerCase())) ??
          editions[0];
        const res = await fetchPurchaseHints({
          title: initial.title,
          authors: initial.authors ?? detail.authors,
          asin: commerceAsin,
          isbn: commerceIsbn,
          store_editions: editions,
          candidate_source: primaryEdition?.source,
          candidate_product_id: primaryEdition?.product_id,
        });
        if (cancelled) return;
        setHints(res.hints);
      } catch {
        // keep seeds
      } finally {
        if (!cancelled) setHintsBusy(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [
    identityKey,
    showCommerce,
    initial.title,
    initial.authors,
    detail.authors,
    commerceAsin,
    commerceIsbn,
    // Serialize editions/sources so parent array identity churn does not refetch.
    commerceEditionsKey,
    commerceSourcesKey,
  ]);

  // Keep known catalog editions visible in Where-to-buy while priced resolve
  // catches up (and if a store is briefly missing from the API response).
  const commerceHints = (() => {
    const out = [...hints];
    const have = new Set(out.map((h) => h.source.toLowerCase()));
    const seedUrl = (source: string, productId: string): string | null => {
      const pid = productId.trim();
      if (!pid) return null;
      switch (source.toLowerCase()) {
        case "audible":
          return `https://www.audible.com/pd/${encodeURIComponent(pid)}`;
        case "libro":
          return `https://libro.fm/audiobooks/${encodeURIComponent(pid)}`;
        case "chirp":
          return `https://www.chirpbooks.com/audiobooks/${encodeURIComponent(pid)}`;
        case "graphicaudio":
          return `https://www.graphicaudio.net/catalog/product/view/id/${encodeURIComponent(pid)}`;
        default:
          return null;
      }
    };
    // A patron who may not see store links gets none the app builds, as
    // the library already drops them from its own answers.
    const linksVisible = pricesVisible();
    const pushSeed = (source: string, productId: string) => {
      const key = source.toLowerCase();
      if (have.has(key)) return;
      const url = seedUrl(source, productId);
      if (!url) return;
      have.add(key);
      out.push({
        source: key,
        product_id: productId.trim(),
        title: detail.title,
        url: linksVisible ? url : null,
      });
    };
    for (const e of commerceEditions ?? []) {
      pushSeed(e.source, e.product_id);
    }
    if (commerceAsin) pushSeed("audible", commerceAsin);
    return out;
  })();

  // Union known catalog editions with live hints. Do not replace search
  // sources with a partial hint set (e.g. Audible-only while Chirp is still
  // resolving). Dropping a store still happens when it is absent from both
  // editions and the final hint list.
  const sourceBadges = storeBadgeSources({
    primary: detail.source,
    sources: detail.sources ?? [],
    editions: (detail.store_editions ?? []).map((e) => e.source),
    hints: showCommerce ? commerceHints.map((h) => h.source) : [],
    audible: Boolean(commerceAsin),
  });

  return (
    <div
      className="fixed inset-0 z-50 flex items-end justify-center bg-scrim p-0 backdrop-blur-[2px] sm:items-center sm:p-6 lg:p-8"
      role="presentation"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="title-detail-heading"
        className={cn(
          "animate-[detailIn_220ms_ease-out] flex max-h-[92vh] flex-col overflow-hidden rounded-t-xl bg-paper shadow-xl sm:rounded-xl",
          titleDetailDialogClass,
        )}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-start justify-between gap-3 border-b border-ink/10 px-4 py-3 sm:px-6 lg:px-8">
          <div className="min-w-0">
            <p className="text-xs font-semibold uppercase tracking-wide text-ink/70">
              Title details
            </p>
            <h2
              id="title-detail-heading"
              className="mt-0.5 font-display text-xl font-bold leading-tight text-ink sm:text-2xl"
            >
              {detail.title}
            </h2>
            {detail.subtitle ? <p className="mt-1 text-sm text-ink/70">{detail.subtitle}</p> : null}
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-md p-1.5 text-ink/70 transition-colors hover:bg-ink/5 hover:text-ink"
            aria-label="Close"
          >
            <X className="h-5 w-5" />
          </button>
        </div>

        <div ref={scrollBodyRef} className="overflow-y-auto px-4 py-4 sm:px-6 sm:py-5 lg:px-8">
          <div className="flex flex-col gap-5 sm:flex-row sm:gap-6 lg:gap-8">
            <div className="relative mx-auto aspect-square h-44 w-44 shrink-0 overflow-hidden rounded-md bg-fold shadow-md sm:mx-0 sm:h-52 sm:w-52 lg:h-60 lg:w-60">
              {/* Underneath while the full cover loads: the mark, then the
                  card-sized cover the shelf or result row most likely
                  already loaded, so the square is never blank. */}
              {!isFallback ? (
                <img
                  src={FALLBACK_COVER}
                  alt=""
                  aria-hidden="true"
                  className="absolute inset-0 h-full w-full object-contain p-6 opacity-40"
                />
              ) : null}
              {!isFallback && placeholder && !placeholderFailed ? (
                <img
                  src={placeholder}
                  alt=""
                  aria-hidden="true"
                  className="absolute inset-0 h-full w-full object-cover"
                  onError={() => setPlaceholderFailed(true)}
                />
              ) : null}
              <img
                key={src}
                src={src}
                alt={isFallback ? "" : `Cover for ${detail.title}`}
                className={cn(
                  "relative h-full w-full transition-opacity duration-200",
                  isFallback ? "object-contain p-6 opacity-80" : "object-cover",
                  !isFallback && !coverLoaded && "opacity-0",
                )}
                onLoad={() => setCoverLoaded(true)}
                onError={() => {
                  setCoverLoaded(false);
                  // A shown card-sized cover is better than the mark.
                  const next = Math.min(coverIndex + 1, candidates.length - 1);
                  if (candidates[next] === FALLBACK_COVER && placeholder && !placeholderFailed) {
                    return;
                  }
                  setCoverIndex(next);
                }}
              />
            </div>
            <div className="min-w-0 flex-1 space-y-3">
              <div className="flex flex-wrap gap-2">
                {detail.acquire_status ? (
                  <Badge className={cn(statusStyles[detail.acquire_status])}>
                    {detail.acquire_status.replaceAll("_", " ")}
                  </Badge>
                ) : null}
                {detail.no_longer_included ? (
                  <Badge className="bg-ink/8 text-ink/70">No longer included</Badge>
                ) : null}
                {wishlisted ? (
                  <Badge className="bg-teal/15 text-teal-text">On wishlist</Badge>
                ) : null}
                {sourceBadges.map((s) => (
                  <Badge key={s} className="bg-ink/8 text-ink/70">
                    {storeLabel(s)}
                  </Badge>
                ))}
              </div>
              {(detail.wishers?.length ?? 0) > 0 ? (
                <div className="flex flex-wrap items-center gap-2">
                  <WisherAvatars
                    wishers={detail.wishers ?? []}
                    wishCount={detail.wish_count}
                    max={8}
                    avatarClassName="h-7 w-7 text-[11px]"
                  />
                  <p className="text-sm text-ink/70">
                    Wishlisted by{" "}
                    <span className="tabular-nums font-medium text-ink">
                      {detail.wish_count ?? detail.wishers?.length ?? 0}
                    </span>
                    {(detail.wish_count ?? detail.wishers?.length ?? 0) === 1
                      ? " person"
                      : " people"}
                  </p>
                </div>
              ) : null}
              <dl className="space-y-2">
                <LinkedListRow
                  label="Authors"
                  raw={detail.authors}
                  kind="authors"
                  onSearch={onMetaSearch}
                  links={links}
                />
                <LinkedListRow
                  label="Narrators"
                  raw={detail.narrators}
                  kind="narrators"
                  onSearch={onMetaSearch}
                  links={links}
                />
                <SeriesRow
                  series={detail.series}
                  seriesIndex={detail.series_index}
                  onSearch={onMetaSearch}
                  links={links}
                />
                <MetaRow label="Publisher" value={detail.publisher} />
                <MetaRow label="Duration" value={formatDuration(detail.length_minutes ?? null)} />
                <MetaRow label="Published" value={formatDate(detail.published_at ?? null)} />
                <MetaRow
                  label="Format"
                  value={
                    detail.is_abridged == null
                      ? null
                      : detail.is_abridged
                        ? "Abridged"
                        : "Unabridged"
                  }
                />
                <GenreTagsRow
                  raw={detail.categories}
                  concepts={detail.genre_concepts}
                  stores={detail.store_genres}
                  rawSource={detail.source ?? detail.sources?.[0] ?? null}
                  onSearch={onMetaSearch}
                />
                <MetaRow label="Tags" value={detail.tags} />
                {detail.languages?.length ? (
                  <MetaRow
                    label={detail.languages.length > 1 ? "Languages" : "Language"}
                    value={detail.languages.map((code) => languageName(code)).join(", ")}
                  />
                ) : (
                  <MetaRow label="Language" value={detail.language} />
                )}
                <MetaRow label="Kind" value={detail.content_kind} />
                <MetaRow label="Marketplace" value={detail.marketplace} />
                <MetaRow label="Account" value={detail.account_id} />
                <MetaRow label="ASIN" value={detail.asin} />
                <MetaRow label="ISBN" value={detail.isbn} />
                <MetaRow label="Product ID" value={detail.product_id} />
                <MetaRow label="Storage" value={detail.storage_key} />
                <MetaRow label="Notes" value={detail.notes} />
                <MetaRow label="Added" value={formatDate(detail.created_at ?? null)} />
                <MetaRow label="Updated" value={formatDate(detail.updated_at ?? null)} />
              </dl>
              <TasteRadar
                workId={detail.work_id}
                knownWorkId={detail.wish_work_id ?? detail.held_work_id ?? detail.catalog_work_id}
                title={detail.title}
                authors={detail.authors}
                series={detail.series}
                genres={detail.categories}
                description={detail.description}
                onOpenWork={onOpenWork}
              />
              {extra}
              <BranchRequestButtons through={detail.available_through} />
              {(() => {
                const reason = displayReasons(detail.reasons)[0];
                return reason ? (
                  <p className="rounded-md bg-ink/5 px-3 py-2 text-sm text-ink/70">{reason}</p>
                ) : null;
              })()}
              {detail.error_message ? (
                <p className="rounded-md bg-brick/10 px-3 py-2 text-sm text-brick-text">
                  {detail.error_message}
                </p>
              ) : null}
            </div>
          </div>

          {showCommerce ? (
            <div className="mt-5 space-y-2 border-t border-ink/10 pt-4">
              <div className="flex items-baseline justify-between gap-2">
                <p className="text-xs font-semibold uppercase tracking-wide text-ink/70">
                  Where to buy
                </p>
                {hintsBusy ? (
                  <span className="text-[11px] text-ink/70">Checking stores…</span>
                ) : null}
              </div>
              {commerceHints.length === 0 && !hintsBusy ? (
                <p className="text-sm text-ink/70">No verified storefront matches yet.</p>
              ) : (
                <ul className="space-y-2">
                  {commerceHints.map((h) => (
                    <li
                      key={`${h.source}-${h.product_id}`}
                      className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-card-mid px-3 py-2 ring-1 ring-ink/5"
                    >
                      <div className="flex min-w-0 items-start gap-2.5">
                        <StoreLogo source={h.source} className="mt-0.5" />
                        <div className="min-w-0">
                          <p className="text-sm font-semibold text-ink">
                            {storeLabel(h.source)}
                            {(() => {
                              const price = formatPurchasePrices(h);
                              return price ? (
                                <span className="ml-2 tabular-nums text-teal-text">{price}</span>
                              ) : null;
                            })()}
                          </p>
                          {h.title ? (
                            <p className="truncate text-xs text-ink/70">{h.title}</p>
                          ) : null}
                        </div>
                      </div>
                      {h.url ? (
                        <a
                          href={h.url}
                          target="_blank"
                          rel="noreferrer"
                          className="inline-flex shrink-0 items-center gap-1 text-sm font-semibold text-teal-text hover:underline"
                        >
                          <ExternalLink className="h-3.5 w-3.5" />
                          Open
                        </a>
                      ) : null}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          ) : null}

          {detail.work_id && detail.can_edit_state ? (
            <WorkStateEditor
              key={detail.work_id}
              workId={detail.work_id}
              state={detail.user_state ?? null}
              postStore={detail.sources?.length === 1 ? storeLabel(detail.sources[0]) : undefined}
              onSaved={(state) =>
                setDetail((d) => ({
                  ...d,
                  user_state: state,
                  tags: state.tags,
                  rating_overall: state.rating_overall,
                  rating_performance: state.rating_performance,
                  rating_story: state.rating_story,
                }))
              }
            />
          ) : null}

          {detail.description ? (
            <div className="mt-5 space-y-1.5 border-t border-ink/10 pt-4">
              <p className="text-xs font-semibold uppercase tracking-wide text-ink/70">
                Description
              </p>
              <DescriptionBlock
                text={detail.description}
                expanded={descExpanded}
                onToggle={() => setDescExpanded((v) => !v)}
              />
            </div>
          ) : null}

          {detail.rating_overall != null ||
          detail.rating_count != null ||
          detail.review_count != null ||
          reviews.length > 0 ||
          (Boolean(reviewAsin) && reviewsLoading) ? (
            <div
              className={cn(
                "space-y-3",
                detail.description ? "mt-4" : "mt-5 border-t border-ink/10 pt-4",
              )}
            >
              <div className="space-y-1.5">
                <p className="text-xs font-semibold uppercase tracking-wide text-ink/70">
                  Ratings & reviews
                </p>
                {detail.rating_overall != null ? (
                  <p className="text-sm text-ink">
                    <span className="tabular-nums font-semibold text-teal-text">
                      {detail.rating_overall.toFixed(1)}
                    </span>
                    <span className="text-ink/70"> overall</span>
                    {detail.rating_performance != null ? (
                      <span className="text-ink/70">
                        {" "}
                        ·{" "}
                        <span className="tabular-nums text-ink">
                          {detail.rating_performance.toFixed(1)}
                        </span>{" "}
                        performance
                      </span>
                    ) : null}
                    {detail.rating_story != null ? (
                      <span className="text-ink/70">
                        {" "}
                        ·{" "}
                        <span className="tabular-nums text-ink">
                          {detail.rating_story.toFixed(1)}
                        </span>{" "}
                        story
                      </span>
                    ) : null}
                  </p>
                ) : null}
                {detail.rating_count != null || detail.review_count != null ? (
                  <p className="text-xs text-ink/70">
                    {[
                      detail.rating_count != null
                        ? `${formatCount(detail.rating_count)} ratings`
                        : null,
                      detail.review_count != null
                        ? `${formatCount(detail.review_count)} reviews`
                        : null,
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                    {" · Audible"}
                  </p>
                ) : (
                  <p className="text-xs text-ink/70">Audible community reviews</p>
                )}
              </div>
              {reviews.length > 0 ? (
                <ul className="space-y-3">
                  {reviews.map((review, idx) => (
                    <li
                      key={review.id ?? `${review.author_name ?? "review"}-${idx}`}
                      className="rounded-md bg-card-mid px-3 py-2.5 ring-1 ring-ink/5"
                    >
                      <ReviewBlock review={review} />
                    </li>
                  ))}
                </ul>
              ) : reviewsLoading ? (
                <p className="text-xs text-ink/70">Loading reviews…</p>
              ) : null}
              {reviewAsin && reviewsHasMore ? (
                <div
                  ref={reviewsSentinelRef}
                  className="flex h-8 items-center justify-center text-xs text-ink/70"
                  aria-hidden
                >
                  {reviewsLoading ? "Loading more…" : null}
                </div>
              ) : null}
            </div>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center justify-end gap-2 border-t border-ink/10 px-4 py-3 sm:px-6 lg:px-8">
          {libraryNote ? (
            <p role="status" className="mr-auto text-sm text-brick-text">
              {libraryNote}
            </p>
          ) : null}
          <Button variant="ghost" onClick={onClose}>
            Close
          </Button>
          {wishlisted && onRemoveWishlist ? (
            <Button variant="secondary" disabled={busy} onClick={() => onRemoveWishlist(detail)}>
              <Trash2 className="h-4 w-4" />
              Remove
            </Button>
          ) : null}
          {!wishlisted && onWishlist ? (
            <Button disabled={busy} onClick={() => onWishlist(detail)}>
              <Bookmark className="h-4 w-4" />
              Wishlist
            </Button>
          ) : null}
          {wishlisted && !onRemoveWishlist ? (
            <Button variant="secondary" disabled>
              <Bookmark className="h-4 w-4 fill-current" />
              Wishlisted
            </Button>
          ) : null}
          <SampleButton
            key={identityKey}
            sampleKey={identityKey}
            editionId={detail.library_edition_id}
            query={{
              title: detail.title,
              authors: detail.authors,
              asin: detail.asin,
              isbn: detail.isbn,
              store_editions: detail.store_editions ?? [],
            }}
            coverPath={detail.cover_path}
            offer={
              heldWork || detail.library_edition_id
                ? undefined
                : {
                    narrators: detail.narrators ?? null,
                    price: bestOffer(detail.purchase_hints ?? []),
                    wished: wishlisted,
                    wish: onWishlist
                      ? async () => {
                          await createWishlistItem(
                            wishFrom({ ...detail, genres: detail.categories }),
                          );
                        }
                      : null,
                  }
            }
          />
          {playAction ? (
            <Button onClick={playAction}>
              <Play className="h-4 w-4" />
              Play
            </Button>
          ) : null}
          {acquireAction && canAcquireMore(detail) ? (
            <Button
              onClick={acquireAction}
              disabled={busy || libraryBusy || detail.acquire_status === "downloading"}
            >
              <Download className="h-4 w-4" />
              Acquire
            </Button>
          ) : null}
        </div>
      </div>
      <style>{`
        @keyframes detailIn {
          from { opacity: 0; transform: translateY(12px) scale(0.985); }
          to { opacity: 1; transform: translateY(0) scale(1); }
        }
      `}</style>
    </div>
  );
}

type CatalogTitleDetailModalProps = {
  title: CatalogTitle;
  /** Personal wishlist rows whose snapshotted stores should appear in Where-to-buy. */
  wishlist?: TitleRequest[];
  busy?: boolean;
  onClose: () => void;
  onWishlist?: (detail: TitleDetail) => void;
  onRemoveWishlist?: (detail: TitleDetail) => void;
  onMetaSearch?: MetaSearch;
  /** What the viewer may do with a title the library holds. */
  library?: LibraryActions;
};

/**
 * Shared Discover / Wishlist title dialog. Hydrates store editions from the
 * matching wishlist snapshot so both surfaces show the same Where-to-buy list.
 *
 * @param props - Catalog title, optional wishlist rows, and dialog handlers.
 */
export function CatalogTitleDetailModal({
  title,
  wishlist = [],
  busy,
  onClose,
  onWishlist,
  onRemoveWishlist,
  onMetaSearch,
  library,
}: CatalogTitleDetailModalProps) {
  const hydrated = attachWishlistCommerce(title, wishlist);
  const commerceKey = (hydrated.store_editions ?? [])
    .map((edition) => `${edition.source}:${edition.product_id}`)
    .sort()
    .join("|");
  return (
    <TitleDetailModal
      key={`${hydrated.work_key}|${hydrated.wishlist_uuid ?? ""}|${commerceKey}`}
      detail={titleDetailFromCatalog(hydrated)}
      busy={busy}
      onClose={onClose}
      onWishlist={onWishlist}
      onRemoveWishlist={onRemoveWishlist}
      onMetaSearch={onMetaSearch}
      library={library}
    />
  );
}
