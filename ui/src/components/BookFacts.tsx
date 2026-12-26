import { useEffect, useState, type ReactNode } from "react";
import type { GenreFacet, StoreGenres, WorkEntities, WorkGenre } from "@/lib/api";
import { splitGenres, splitMetaList, storeLabel } from "@/lib/catalogTitle";
import { useOpenEntity } from "@/lib/entityNav";
import { formatDate, formatDuration } from "@/lib/libraryFilters";
import { useLatest } from "@/lib/hooks";
import { inAppClick } from "@/lib/links";
import { namedEntity } from "@/lib/entityNames";
import { languageName } from "@/lib/recording";
import { pathForEntity, type EntityRoute } from "@/lib/routes";
import type { TitleDetail } from "@/lib/titleDetail";

/** What a linked name or genre on a book's page is. */
export type MetaSearchKind = "authors" | "narrators" | "series" | "genres";

/**
 * Opens a search for one name or genre of a book.
 *
 * @param kind - What the value is.
 * @param value - The value as shown (a genre's name).
 * @param conceptId - For a genre from the vocabulary, its concept id, which
 *   the Library's genre filter takes; stores search by `value` instead.
 */
export type MetaSearch = (kind: MetaSearchKind, value: string, conceptId?: string) => void;

/** The page a name opens, when the work's names list it. */
function entityRouteFor(
  names: WorkEntities | null,
  kind: MetaSearchKind,
  value: string,
): EntityRoute | null {
  if (!names || kind === "genres") return null;
  const found = namedEntity(names[kind], value);
  return found ? { kind, id: found.id } : null;
}

/** How the names of a book open their pages. */
export interface NameLinks {
  /** The names the library has pages for, once read. */
  names: WorkEntities | null;
  /** Whether they are still being read. */
  namesBusy: boolean;
  /** Opens a search for a name without a page. */
  onSearch: MetaSearch;
}

/**
 * One author, narrator or series name: a link to its page when the library
 * has one, else a search for it. Pressed while the names are still being
 * read, it opens whichever it turns out to be.
 *
 * @param props - What the name is, and how names open.
 */
export function NameLink({
  kind,
  value,
  names,
  namesBusy,
  onSearch,
}: NameLinks & {
  kind: MetaSearchKind;
  value: string;
}) {
  const open = useOpenEntity();
  const route = entityRouteFor(names, kind, value);
  const [pressed, setPressed] = useState(false);
  const follow = useLatest(() => {
    setPressed(false);
    if (route) open(route);
    else onSearch(kind, value);
  });
  useEffect(() => {
    if (pressed && !namesBusy) follow.current();
  }, [pressed, namesBusy, follow]);
  const look =
    "rounded-sm text-left font-semibold text-teal-text hover:underline focus-visible:outline-2 focus-visible:outline-teal";
  return route ? (
    <a href={pathForEntity(route)} className={look} onClick={inAppClick(() => open(route))}>
      {value}
    </a>
  ) : (
    <button
      type="button"
      className={look}
      aria-busy={pressed || undefined}
      onClick={() => setPressed(true)}
    >
      {value}
    </button>
  );
}

/**
 * A comma-separated list of names, each a link ({@link NameLink}).
 *
 * @param props - The names as one line, what they are, and the links.
 */
export function NameList({
  raw,
  ...link
}: NameLinks & {
  raw: string | null | undefined;
  kind: MetaSearchKind;
}) {
  return splitMetaList(raw).map((name, i) => (
    <span key={name}>
      {i > 0 ? ", " : null}
      <NameLink {...link} value={name} />
    </span>
  ));
}

/** One line of the details, left out when there is nothing to say. */
function Fact({ label, children }: { label: string; children: ReactNode }) {
  if (children == null || children === "" || children === "—") return null;
  return (
    <div className="grid grid-cols-[8rem_minmax(0,1fr)] gap-x-4 border-t border-ink/10 py-2.5">
      <dt className="text-ink/70">{label}</dt>
      <dd className="min-w-0 break-words text-ink">{children}</dd>
    </div>
  );
}

/** Classes of one genre chip. */
const GENRE_CHIP =
  "inline-flex min-h-7 items-center rounded-md bg-ink/8 px-2.5 py-0.5 text-sm font-medium text-ink/80";

/** One genre, a button that finds the books in it. */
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
  onSearch: MetaSearch;
}) {
  return (
    <button
      type="button"
      title={title}
      onClick={() => onSearch("genres", label, conceptId)}
      className={`${GENRE_CHIP} transition-colors hover:bg-teal/15 hover:text-teal-text focus-visible:outline-2 focus-visible:outline-teal`}
    >
      {label}
    </button>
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
  onSearch: MetaSearch;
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
    <Fact label="Genres">
      <div className="flex flex-col gap-1.5">
        {chips.length > 0 ? <div className="flex flex-wrap gap-1.5">{chips}</div> : null}
        {said.length > 0 ? (
          <details className="text-sm text-ink/70">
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
    </Fact>
  );
}

/**
 * Everything the library and the stores record about a book, as a list.
 *
 * @param props - The book, its names' pages and the search its names and
 *   genres open.
 */
export function BookFacts({
  detail,
  ...link
}: NameLinks & {
  detail: TitleDetail;
}) {
  const series = detail.series?.trim();
  const index = detail.series_index?.trim();
  const has = (raw: string | null | undefined) => splitMetaList(raw).length > 0;
  return (
    <dl className="border-b border-ink/10 text-[0.95rem] leading-snug">
      <Fact label="Authors">
        {has(detail.authors) ? <NameList raw={detail.authors} kind="authors" {...link} /> : null}
      </Fact>
      <Fact label="Narrators">
        {has(detail.narrators) ? (
          <NameList raw={detail.narrators} kind="narrators" {...link} />
        ) : null}
      </Fact>
      <Fact label="Series">
        {series ? (
          <>
            <NameLink kind="series" value={series} {...link} />
            {index ? <span className="text-ink/70"> #{index}</span> : null}
          </>
        ) : null}
      </Fact>
      <Fact label="Publisher">{detail.publisher}</Fact>
      <Fact label="Length">{formatDuration(detail.length_minutes ?? null)}</Fact>
      <Fact label="Published">{formatDate(detail.published_at ?? null)}</Fact>
      <Fact label="Format">
        {detail.is_abridged == null ? null : detail.is_abridged ? "Abridged" : "Unabridged"}
      </Fact>
      <GenreTagsRow
        raw={detail.categories}
        concepts={detail.genre_concepts}
        stores={detail.store_genres}
        rawSource={detail.source ?? detail.sources?.[0] ?? null}
        onSearch={link.onSearch}
      />
      <Fact label={(detail.languages?.length ?? 0) > 1 ? "Languages" : "Language"}>
        {detail.languages?.length
          ? detail.languages.map((code) => languageName(code)).join(", ")
          : // A store may write the name itself.
            detail.language && /^[a-z]{2,3}(-|$)/i.test(detail.language)
            ? languageName(detail.language)
            : detail.language}
      </Fact>
      <Fact label="Kind">
        {detail.content_kind
          ? detail.content_kind.charAt(0).toUpperCase() + detail.content_kind.slice(1)
          : null}
      </Fact>
      <Fact label="Marketplace">{detail.marketplace?.toUpperCase()}</Fact>
      <Fact label="Account">{detail.account_id}</Fact>
      <Fact label="ASIN">{detail.asin}</Fact>
      <Fact label="ISBN">{detail.isbn}</Fact>
      <Fact label="Product ID">{detail.product_id}</Fact>
      <Fact label="Storage">{detail.storage_key}</Fact>
      <Fact label="Notes">{detail.notes}</Fact>
      <Fact label="Added">{formatDate(detail.created_at ?? null)}</Fact>
      <Fact label="Updated">{formatDate(detail.updated_at ?? null)}</Fact>
    </dl>
  );
}
