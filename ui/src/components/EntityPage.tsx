import { useCallback, useEffect, useRef, useState, type MouseEvent, type ReactNode } from "react";
import { ArrowLeft, ChevronRight } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import type { LibraryActions } from "@/components/BookPage";
import {
  EntityBookCard,
  PlayIconButton,
  SampleIconButton,
  StoreBookCard,
  WishIconButton,
} from "@/components/EntityBookCard";
import {
  FollowControls,
  PersonHead,
  SeriesHead,
  SharedLabels,
  type ChangeFollow,
} from "@/components/EntityHead";
import { FormatTabs } from "@/components/FormatTabs";
import { SeriesTiles } from "@/components/SeriesTiles";
import { SimilarEntities } from "@/components/SimilarEntities";
import { WaveformThrobber } from "@/components/WaveformThrobber";
import { Button } from "@/components/ui/button";
import {
  ApiError,
  createWishlistItem,
  fetchPersonPage,
  fetchSeriesPage,
  fetchWishlist,
  removeFollow,
  setFollow,
  signOut,
  type EntityKind,
  type FollowKind,
  type PersonPage,
  type Recommendation,
  type SeriesPage,
  type SeriesTrack,
  type SharedLabel,
  type TitleRequest,
  type WorkFormat,
  type WorkSummary,
} from "@/lib/api";
import { wishOn } from "@/lib/bookDetail";
import { titleFromWork, useBookChanges, useOpenBook } from "@/lib/bookNav";
import { bookRouteFor } from "@/lib/bookRoute";
import { catalogTitleFromRec } from "@/lib/catalogTitle";
import {
  labelValue,
  readEntityAddress,
  writeEntityAddress,
  type EntityAddress,
} from "@/lib/entityAddress";
import { ENTITY_NOUN } from "@/lib/entityText";
import { formatTabs } from "@/lib/formats";
import { useLoad, useNewestRead } from "@/lib/hooks";
import { formatDuration } from "@/lib/libraryFilters";
import { useLiveRefresh } from "@/lib/live";
import { rowOffersPlay } from "@/lib/playTarget";
import { GROUP_TITLE, personGroups, type PersonSection } from "@/lib/personSections";
import { languageName, recordingLabel, workForms } from "@/lib/recording";
import { pathForEntity, type EntityRoute } from "@/lib/routes";
import { useServerCan } from "@/lib/serverCan";
import { useSimilarEntities } from "@/lib/similarEntities";
import { personSearch, writeStoreSearchAddress } from "@/lib/storeSearchAddress";
import { titleDetailFromCatalog, type TitleDetail } from "@/lib/titleDetail";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";
import { playWork, usePlayerState } from "@/lib/webPlayer";
import { workSeries, workStatus } from "@/lib/workStatus";

/** A page as read, by kind. */
type Loaded = { kind: "series"; page: SeriesPage } | { kind: "people"; page: PersonPage };

/** What the page shows while it reads, or why it shows nothing. */
type LoadState = "loading" | "ready" | "missing" | "failed";

/** The grid books lie in: at most three across, however wide the page. */
const booksGridClass =
  "grid grid-cols-[repeat(auto-fill,minmax(max(min(100%,21rem),calc((100%-2.5rem)/3)),1fr))] gap-x-5 gap-y-3.5";

/** The id of the series page's recording tab panel. */
const TRACK_PANEL_ID = "series-track-panel";

/**
 * The id of a series page's recording tab.
 *
 * @param index - The tab's place among the tracks.
 * @returns An id such as `series-track-tab-0`.
 */
function trackTabId(index: number): string {
  return `series-track-tab-${index}`;
}

/**
 * The kinds of recording a series is sold as, as tabs over its books. The
 * arrow keys, Home and End move between them.
 *
 * @param props - The recordings, the key of the one shown, and `onPick`.
 */
function RecordingTabs({
  tracks,
  shown,
  onPick,
}: {
  tracks: readonly SeriesTrack[];
  shown?: string;
  onPick: (key: string) => void;
}) {
  // The language only tells recordings apart when they differ in it.
  const oneLanguage = new Set(tracks.map((t) => t.recording.language)).size < 2;
  return (
    <div
      role="tablist"
      aria-label="Recordings"
      className="flex overflow-x-auto border-b border-ink/15"
      onKeyDown={(e) => {
        const keys = tracks.map((t) => t.key);
        // Move from the focused tab, not the loaded track: a second key
        // press can come before the first track's page arrives.
        const focused = (e.target as HTMLElement).closest('[role="tab"]')?.id;
        const fromFocus = keys.findIndex((_, i) => trackTabId(i) === focused);
        const at = fromFocus >= 0 ? fromFocus : keys.indexOf(shown ?? "");
        const next =
          e.key === "ArrowRight" || e.key === "ArrowDown"
            ? (at + 1) % keys.length
            : e.key === "ArrowLeft" || e.key === "ArrowUp"
              ? (at - 1 + keys.length) % keys.length
              : e.key === "Home"
                ? 0
                : e.key === "End"
                  ? keys.length - 1
                  : -1;
        const key = keys[next];
        if (key === undefined) return;
        e.preventDefault();
        onPick(key);
        document.getElementById(trackTabId(next))?.focus();
      }}
    >
      {tracks.map((t, i) => {
        const selected = t.key === shown;
        return (
          <button
            key={t.key}
            id={trackTabId(i)}
            type="button"
            role="tab"
            aria-selected={selected}
            aria-controls={TRACK_PANEL_ID}
            tabIndex={selected ? 0 : -1}
            onClick={() => onPick(t.key)}
            className={cn(
              "min-h-11 shrink-0 border-b-3 px-3 font-semibold focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal",
              selected ? "border-teal text-ink" : "border-transparent text-ink/70 hover:text-ink",
            )}
          >
            {recordingLabel(oneLanguage ? { ...t.recording, language: null } : t.recording)}{" "}
            <span className="font-normal tabular-nums">
              ({t.held} of {t.entries})
            </span>
          </button>
        );
      })}
    </div>
  );
}

/** A card of the page's list, with the work a genre or theme names it by. */
interface ListedBook {
  /** The book's work; `null` for a store card without one. */
  workId: string | null;
  /** The card. */
  card: ReactNode;
}

/**
 * A page's books in the order it lists them: a series in reading order, a
 * person's own library first, by title, then the stores', newest first.
 *
 * @param loaded - The page.
 * @param heldCard - Makes the card of a book the library has.
 * @param storeCard - Makes the card of one it lacks.
 * @returns The cards.
 */
function booksOf(
  loaded: Loaded,
  heldCard: (work: WorkSummary, eyebrow: string | null) => ReactNode,
  storeCard: (card: Recommendation, eyebrow: string | null, wished?: boolean) => ReactNode,
): ListedBook[] {
  if (loaded.kind === "series") {
    return loaded.page.entries.flatMap((entry) => {
      const eyebrow = entry.position ? `Book ${entry.position}` : null;
      const card = entry.held
        ? heldCard(entry.held, eyebrow)
        : entry.card
          ? storeCard(entry.card, eyebrow, entry.wished)
          : null;
      return card ? [{ workId: entry.work_id, card }] : [];
    });
  }
  return [
    ...loaded.page.held.map((work) => ({
      workId: work.id,
      card: heldCard(work, workSeries(work)),
    })),
    ...loaded.page.others.map((card) => ({
      workId: card.work_id,
      card: storeCard(
        card,
        workSeries({ series: card.series, series_position: card.series_index }) ??
          card.published_at?.slice(0, 4) ??
          null,
      ),
    })),
  ];
}

/** The heading over a part of a person's page. */
const partHeadingClass = "font-display text-2xl leading-tight font-semibold text-ink";

/** The heading over a group of a person's page that has more than one. */
const groupHeadingClass = "font-display text-3xl leading-tight font-semibold text-ink";

/**
 * A person's works: what they wrote, what they only read, their comics and
 * their podcasts, each under its name when there is more than one of these.
 *
 * @param props - The page, and the cards of the works to show, in order.
 */
function PersonBooks({ page, books }: { page: PersonPage; books: readonly ListedBook[] }) {
  const groups = personGroups(
    page,
    books.flatMap(({ workId }) => workId ?? []),
  );
  return groups.map(({ kind, sections }, i) => {
    const here = new Set(sections.flatMap((s) => s.workIds));
    // A card without a work is in no group, so it goes with the first.
    const cards = books.filter(({ workId }) => (workId === null ? i === 0 : here.has(workId)));
    if (groups.length === 1) return <GroupBooks key={kind} sections={sections} books={cards} />;
    return (
      <section key={kind} aria-labelledby={`person-${kind}`} className="flex flex-col gap-4 pb-6">
        <h2 id={`person-${kind}`} className={groupHeadingClass}>
          {GROUP_TITLE[kind]}{" "}
          <span className="font-sans text-lg font-normal text-ink/70 tabular-nums">
            {cards.length}
          </span>
        </h2>
        <GroupBooks sections={sections} books={cards} named />
      </section>
    );
  });
}

/**
 * One group of a person's works: its series as tiles, the books in the
 * viewer's languages, then each other language on its own, closed until the
 * viewer opens it (unless there is nothing else to show).
 *
 * @param props - The group's parts, the cards of its works, in order, and
 *   whether the group has a heading of its own.
 */
function GroupBooks({
  sections,
  books,
  named = false,
}: {
  sections: readonly PersonSection[];
  books: readonly ListedBook[];
  named?: boolean;
}) {
  const elsewhere = new Set(sections.flatMap((s) => (s.language ? s.workIds : [])));
  return sections.map(({ language, series, workIds }) => {
    const here = new Set(workIds);
    // A card without a work is in no language group, so it goes with the
    // viewer's own.
    const cards = books.filter(({ workId }) =>
      language ? workId !== null && here.has(workId) : workId === null || !elsewhere.has(workId),
    );
    if (language) {
      const name = languageName(language);
      return (
        <details
          key={language}
          open={sections[0]?.language ? true : undefined}
          className="group/language border-t border-ink/15 pt-2"
        >
          <summary className="flex min-h-11 w-fit cursor-pointer list-none items-center gap-2 rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal [&::-webkit-details-marker]:hidden">
            <ChevronRight
              className="h-5 w-5 shrink-0 text-ink/70 transition-transform group-open/language:rotate-90 motion-reduce:transition-none"
              aria-hidden
            />
            <h3 className={partHeadingClass}>In {name}</h3>
            <span className="text-ink/70">
              {cards.length} {cards.length === 1 ? "book" : "books"}
            </span>
          </summary>
          <div className="mt-2 flex flex-col gap-4 pb-4">
            <SeriesTiles series={series} label={`Series in ${name}`} />
            <ol className={booksGridClass}>{cards.map(({ card }) => card)}</ol>
          </div>
        </details>
      );
    }
    return (
      <div key="own" className="flex flex-col gap-4">
        {series.length > 0 ? (
          <>
            <h3 className={partHeadingClass}>Series</h3>
            <SeriesTiles series={series} label="Series" />
            <h3 className={cn(partHeadingClass, "mt-4")}>{named ? "All titles" : "Books"}</h3>
          </>
        ) : sections.length > 1 && !named ? (
          <h3 className={partHeadingClass}>Books</h3>
        ) : null}
        <ol className={booksGridClass}>{cards.map(({ card }) => card)}</ol>
      </div>
    );
  });
}

/**
 * What a person is looked for as in the stores: a narrator only when they
 * read something, and an author unless that is all they do.
 *
 * @param page - Their page.
 * @returns The searches to offer, in order.
 */
function searchRoles({ works }: PersonPage): ("authors" | "narrators")[] {
  const reads = works.some((w) => w.roles.includes("narrator"));
  const writes = !reads || works.some((w) => w.roles.includes("author"));
  return [...(writes ? (["authors"] as const) : []), ...(reads ? (["narrators"] as const) : [])];
}

/** What a page kind is followed as. */
const FOLLOW_KIND: Record<EntityKind, FollowKind> = {
  series: "series",
  people: "person",
};

/**
 * Follows a link to another view without loading the app again, so a book
 * that plays goes on.
 *
 * @param e - The press on the link.
 */
function openInApp(e: MouseEvent<HTMLAnchorElement>) {
  if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
  e.preventDefault();
  window.history.pushState(null, "", e.currentTarget.href);
  window.dispatchEvent(new PopStateEvent("popstate"));
}

/**
 * A series or person page: what the library holds first, then what the
 * stores sell, from stored data; the stores' cards then ask for the current
 * prices as they come near the screen. Opened from Discover and the Library
 * alike.
 *
 * @param props - The page to show, the navigation and what the viewer may
 *   do with a held title.
 */
export function EntityPage({
  route,
  nav,
  library,
  onLogout,
}: {
  route: EntityRoute;
  nav: AppNavProps;
  library: LibraryActions;
  onLogout: () => void;
}) {
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [state, setState] = useState<LoadState>("loading");
  const openBook = useOpenBook();
  const serverCan = useServerCan();
  const [busy, setBusy] = useState(false);
  // The patron's wishes, on a person's page: they mark the stores' books the
  // patron wished for, on this visit or before.
  const [wishes, setWishes] = useState<readonly TitleRequest[]>([]);
  const [note, setNote] = useState<string | null>(null);
  // A confirmation after a follow or series wish.
  const [done, setDone] = useState<string | null>(null);
  // What the address says to show: the series track the patron picked
  // (undefined lets the server choose) and the genre or theme.
  const [address, setAddress] = useState(() => readEntityAddress(window.location.search));
  const track = address.recording;
  const { speed } = usePlayerState();

  /** Shows another recording or label, and says so in the page's address. */
  function show(next: EntityAddress) {
    setAddress(next);
    const { pathname, search, hash } = window.location;
    window.history.replaceState(
      window.history.state,
      "",
      `${pathname}${writeEntityAddress(search, next)}${hash}`,
    );
  }

  // A person's older addresses, one a role, lead here: name the page by the
  // one it has now, so it is the same page in the history and in a link.
  const pathname = pathForEntity(route);
  useEffect(() => {
    const { pathname: now, search, hash } = window.location;
    if (/^\/(authors|narrators)\//.test(now)) {
      window.history.replaceState(window.history.state, "", `${pathname}${search}${hash}`);
    }
  }, [pathname]);

  // Each load takes a number; only the newest may write, so a slow read
  // started before a refresh cannot overwrite the refresh's answer.
  const generation = useRef(0);
  const load = useCallback(async () => {
    const mine = ++generation.current;
    try {
      const next: Loaded =
        route.kind === "series"
          ? { kind: "series", page: await fetchSeriesPage(route.id, track) }
          : { kind: "people", page: await fetchPersonPage(route.id) };
      if (mine !== generation.current) return;
      setLoaded(next);
      setState("ready");
    } catch (err) {
      if (mine !== generation.current) return;
      setState(err instanceof ApiError && err.status === 404 ? "missing" : "failed");
    }
  }, [route.kind, route.id, track]);

  const kind = route.kind;
  const newestWishes = useNewestRead();
  const readWishes = useCallback(async () => {
    if (kind === "series") return;
    const current = newestWishes();
    try {
      const next = await fetchWishlist();
      if (current()) setWishes(next);
    } catch {
      // The page works without them: a wished book only lacks its mark.
    }
  }, [kind, newestWishes]);
  useLoad(readWishes);

  // The newest `load`, for work that finishes after the patron may have
  // picked another track (a change still saving).
  const latestLoad = useRef(load);
  useEffect(() => {
    latestLoad.current = load;
  }, [load]);

  // The app mounts a new page for each route, so a load here is either the
  // first or a change of track; the shown page stays until the new one reads.
  useLoad(load);

  // While a catalog fill or a person lookup for this page runs, read again when jobs change.
  const filling =
    loaded != null &&
    (loaded.page.store.filling || (loaded.kind !== "series" && loaded.page.about.filling));
  // Only staff see the jobs topic, so the page also polls while the live
  // socket is up: a patron's page still learns when the fill ends.
  useLiveRefresh(["jobs"], load, {
    pollMs: filling ? 30_000 : 0,
    openPollMs: filling ? 30_000 : undefined,
    enabled: filling,
  });

  const similar = useSimilarEntities(route, state === "ready");

  /** Wishes for a book from its card. */
  async function onWishlist(detail: TitleDetail) {
    if (detail.wishlist_uuid) return;
    setBusy(true);
    setNote(null);
    try {
      await createWishlistItem({
        title: detail.title,
        authors: detail.authors ?? undefined,
        asin: detail.asin ?? undefined,
        isbn: detail.isbn ?? undefined,
        store_editions: detail.store_editions ?? undefined,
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
        queue_entry: detail.queue_entry ?? undefined,
        notes: `Wishlisted from a ${ENTITY_NOUN[route.kind]} page`,
      });
      await Promise.all([latestLoad.current(), readWishes()]);
    } catch {
      setNote("Couldn't add that title to your wishlist.");
    } finally {
      setBusy(false);
    }
  }

  useBookChanges((change) => {
    void latestLoad.current();
    if (change === "wish") void readWishes();
  });

  const changeFollow: ChangeFollow = async (change, failed, confirm) => {
    setBusy(true);
    setNote(null);
    setDone(null);
    try {
      const result = await change();
      setDone(confirm?.(result) ?? null);
      // The latest read, so a track picked while this ran stays picked.
      await latestLoad.current();
    } catch {
      setNote(failed);
    } finally {
      setBusy(false);
    }
  };

  const followKind = FOLLOW_KIND[route.kind];
  const follow = loaded?.page.follow;
  const followControls = (
    <FollowControls
      follow={follow}
      busy={busy}
      onFollow={() =>
        void changeFollow(
          () => setFollow(followKind, route.id),
          "Couldn't follow this page.",
          () => "Following. You'll hear about new titles.",
        )
      }
      onUnfollow={() =>
        void changeFollow(() => removeFollow(followKind, route.id), "Couldn't stop following.")
      }
      onNotify={(notify) =>
        void changeFollow(
          () => setFollow(followKind, route.id, { notify, wish_track: follow?.wish_track }),
          "Couldn't change notifications.",
        )
      }
    />
  );

  async function onSignOut() {
    await signOut();
    onLogout();
  }

  /** Plays a held book, and says so when this server has no audio of it. */
  async function play(work: WorkSummary) {
    setNote(null);
    try {
      setNote(await playWork(work.id));
    } catch {
      setNote("Couldn't play that book.");
    }
  }

  // A person's page lists each work once, so its card says what forms it
  // comes in; a series page has a tab for each instead.
  const formsOf = (workId: string | null | undefined): string | null => {
    if (!loaded || loaded.kind === "series" || !workId) return null;
    const work = loaded.page.recordings.find((r) => r.work_id === workId);
    const group = loaded.page.other_languages.find((g) => g.work_ids.includes(workId));
    return work ? workForms(work.recordings, group?.language ?? null) : null;
  };
  const personWorks = new Map(
    loaded?.kind === "people" ? loaded.page.works.map((w) => [w.work_id, w]) : [],
  );
  const tabs = formatTabs(
    [...personWorks.values()].flatMap((w) => w.formats),
    address.format ?? null,
  );
  /** A work's marks, on a page with more than one format to tell apart. */
  const marksOf = (
    workId: string | null | undefined,
    held_formats: readonly WorkFormat[] = [],
  ): Pick<WorkSummary, "formats" | "held_formats"> | null => {
    const work = tabs.length > 0 && workId ? personWorks.get(workId) : undefined;
    return work ? { formats: work.formats, held_formats: [...held_formats] } : null;
  };
  const heldCard = (work: WorkSummary, eyebrow: string | null) => {
    const status = workStatus(work, work.listening, { personal: library.canListen, speed });
    const untouched = status.label === "Not started" || status.label === "Acquired";
    const rest =
      untouched && work.length_minutes ? formatDuration(work.length_minutes) : status.label;
    return (
      <EntityBookCard
        key={work.id}
        title={work.title}
        coverPath={work.cover_path}
        eyebrow={eyebrow}
        note={`In your library, ${/^\d/.test(rest) ? rest : rest.toLowerCase()}`}
        forms={formsOf(work.id)}
        marks={marksOf(work.id, work.held_formats)}
        match={work.taste_match}
        listening={work.listening}
        onOpen={() => openBook({ work: work.id }, { title: titleFromWork(work) })}
      >
        {library.canListen && serverCan.play && rowOffersPlay(work) ? (
          <PlayIconButton title={work.title} onPlay={() => void play(work)} />
        ) : null}
      </EntityBookCard>
    );
  };
  const storeCard = (card: Recommendation, eyebrow: string | null, isWished = false) => {
    const title = catalogTitleFromRec(card, null);
    const book = bookRouteFor(title);
    const wished = isWished || wishOn(wishes, title, true) !== undefined;
    return (
      <StoreBookCard
        key={card.work_id ?? card.title}
        card={card}
        wished={wished}
        eyebrow={eyebrow}
        forms={formsOf(card.work_id)}
        marks={marksOf(card.work_id)}
        onOpen={(priced) => {
          if (book) openBook(book, { title: priced });
        }}
      >
        <SampleIconButton
          query={{
            title: card.title,
            authors: card.authors,
            asin: card.asin,
            isbn: card.isbn,
            store_editions: card.store_editions ?? [],
          }}
          narrators={card.narrators}
          book={book}
          seed={{ title }}
          coverPath={card.cover_path}
          onNote={setNote}
        />
        <WishIconButton
          title={card.title}
          wished={wished}
          busy={busy}
          onWish={() => void onWishlist(titleDetailFromCatalog(title))}
        />
      </StoreBookCard>
    );
  };

  let body: ReactNode;
  if (state === "loading") {
    body = (
      <div className="flex justify-center px-4 py-16" role="status">
        <WaveformThrobber size="sm" />
        <span className="sr-only">Loading…</span>
      </div>
    );
  } else if (state === "missing" || state === "failed" || !loaded) {
    body = (
      <div className="flex flex-col items-start gap-3 px-4 py-16">
        <p className="text-sm text-ink/70" role="alert">
          {state === "missing"
            ? `This ${ENTITY_NOUN[route.kind]} isn't in the library.`
            : "Couldn't load this page."}
        </p>
        {state === "failed" ? (
          <Button variant="secondary" onClick={() => void load()}>
            Try again
          </Button>
        ) : null}
      </div>
    );
  } else {
    // Until the slower answer comes, a narrator's own genre rows stand in.
    const genres: readonly SharedLabel[] =
      similar?.known_for.genres ??
      (loaded.kind === "series"
        ? []
        : loaded.page.genres.map((g) => ({ label: g.name, work_ids: g.work_ids })));
    const themes = similar?.known_for.themes ?? [];
    const labels = address.label?.kind === "theme" ? themes : genres;
    const chosen = labels.find((l) => labelValue(l) === address.label?.value);
    const { format } = address;
    const books = booksOf(loaded, heldCard, storeCard).filter(
      ({ workId }) =>
        (!chosen || (workId !== null && chosen.work_ids.includes(workId))) &&
        (!format ||
          loaded.kind === "series" ||
          (workId !== null && personWorks.get(workId)?.formats.includes(format))),
    );
    const labelButtons = (
      <SharedLabels
        genres={genres}
        themes={themes}
        chosen={address.label}
        onChoose={(label) => show({ ...address, label })}
      />
    );
    const list = (
      <>
        {chosen ? (
          <p className="flex flex-wrap items-center gap-x-4 gap-y-1" role="status">
            <span>
              {books.length === 1 ? "1 book" : `${books.length} books`} here with{" "}
              <b className="font-semibold">{chosen.label}</b>
            </span>
            <button
              type="button"
              onClick={() => show({ ...address, label: undefined })}
              className="font-semibold text-teal-text hover:underline"
            >
              Show all
            </button>
            {chosen.id ? (
              <a
                href={`/library?genre=${encodeURIComponent(chosen.id)}`}
                onClick={openInApp}
                className="font-semibold text-teal-text hover:underline"
              >
                All {chosen.label} in the Library
              </a>
            ) : null}
          </p>
        ) : null}
        {loaded.kind === "series" ? (
          <ol className={booksGridClass}>{books.map(({ card }) => card)}</ol>
        ) : (
          <>
            {books.length === 0 && format ? (
              <p className="text-ink/70">Nothing here in this format.</p>
            ) : (
              <PersonBooks page={loaded.page} books={books} />
            )}
            <p className="flex flex-col items-start gap-1">
              {searchRoles(loaded.page).map((role) => (
                <a
                  key={role}
                  href={`/discover${writeStoreSearchAddress("", personSearch(role, loaded.page.name))}`}
                  onClick={openInApp}
                  className="font-semibold text-teal-text hover:underline focus-visible:outline-2 focus-visible:outline-teal"
                >
                  Search the stores for more {role === "authors" ? "by" : "read by"}{" "}
                  {loaded.page.name}
                </a>
              ))}
            </p>
          </>
        )}
      </>
    );
    body = (
      <div className="flex flex-col gap-8 px-3 py-5 sm:px-5 short:gap-5 short:py-3">
        <div className="grid items-start gap-x-10 gap-y-7 min-[152rem]:grid-cols-[minmax(0,1fr)_minmax(0,1.35fr)] min-[187rem]:grid-cols-[minmax(0,1fr)_minmax(0,2.4fr)] short:gap-y-4">
          {loaded.kind === "series" ? (
            <SeriesHead
              series={loaded.page}
              busy={busy}
              onChange={changeFollow}
              controls={followControls}
              labels={labelButtons}
            />
          ) : (
            <PersonHead
              person={loaded.page}
              onChanged={() => latestLoad.current()}
              controls={followControls}
              labels={labelButtons}
            />
          )}
          <section aria-labelledby="entity-books" className="flex min-w-0 flex-col gap-4">
            <h2 id="entity-books" className="sr-only">
              {loaded.kind === "series" ? "Books" : "Series and books"}
            </h2>
            {loaded.kind === "people" ? (
              <FormatTabs
                formats={tabs}
                format={format ?? null}
                onFormat={(next) => show({ ...address, format: next ?? undefined })}
              />
            ) : null}
            {loaded.kind === "series" && loaded.page.tracks.length > 1 ? (
              <>
                <RecordingTabs
                  tracks={loaded.page.tracks}
                  shown={loaded.page.track}
                  onPick={(recording) => show({ recording })}
                />
                <div
                  role="tabpanel"
                  id={TRACK_PANEL_ID}
                  aria-labelledby={trackTabId(
                    Math.max(
                      0,
                      loaded.page.tracks.findIndex((t) => t.key === loaded.page.track),
                    ),
                  )}
                  className="flex flex-col gap-4"
                >
                  {list}
                </div>
              </>
            ) : (
              list
            )}
          </section>
        </div>
        <SimilarEntities
          kind={loaded.kind === "series" ? "series" : (similar?.role ?? "author")}
          similar={similar?.similar ?? []}
        />
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={cn("flex flex-col gap-3", pageWidthClass)}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
          {note ? (
            <p className="text-sm font-medium text-brick-text" role="alert">
              {note}
            </p>
          ) : null}
          {done ? (
            <p className="text-sm font-medium text-ink/80" role="status">
              {done}
            </p>
          ) : null}
        </div>
      </header>
      <div className="min-h-0 flex-1 overflow-auto">
        <main className={cn("w-full", pageWidthClass)}>
          <div className="px-3 pt-4 sm:px-5 short:pt-2">
            <Button
              variant="secondary"
              className="min-h-10 px-3"
              onClick={() => window.history.back()}
            >
              <ArrowLeft className="h-4 w-4" aria-hidden />
              Back
            </Button>
          </div>
          {body}
        </main>
      </div>
    </div>
  );
}
