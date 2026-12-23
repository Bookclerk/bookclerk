import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { ArrowLeft, Bell, BellOff, Check, ExternalLink, Plus } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { CoverThumb } from "@/components/CoverThumb";
import {
  CatalogTitleDetailModal,
  TitleDetailModal,
  type LibraryActions,
} from "@/components/TitleDetailModal";
import { PersonAboutSection } from "@/components/PersonAbout";
import { WaveformThrobber } from "@/components/WaveformThrobber";
import { Button } from "@/components/ui/button";
import {
  ApiError,
  createWishlistItem,
  fetchPersonPage,
  fetchSeriesPage,
  removeFollow,
  setFollow,
  signOut,
  wishForSeries,
  type EntityKind,
  type EntityStoreText,
  type Follow,
  type FollowKind,
  type MissingPrice,
  type PersonPage,
  type Recommendation,
  type SeriesPage,
  type WorkSummary,
} from "@/lib/api";
import { catalogTitleFromRec, storeLabel, type CatalogTitle } from "@/lib/catalogTitle";
import { useOpenEntity } from "@/lib/entityNav";
import { useLiveRefresh } from "@/lib/live";
import { recordingLabel } from "@/lib/recording";
import { pathForEntity, type EntityRoute } from "@/lib/routes";
import type { TitleDetail } from "@/lib/titleDetail";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";
import { useLoad } from "@/lib/hooks";

/** A page as read, by kind. */
type Loaded =
  { kind: "series"; page: SeriesPage } | { kind: "authors" | "narrators"; page: PersonPage };

/** What the page shows while it reads, or why it shows nothing. */
type LoadState = "loading" | "ready" | "missing" | "failed";

/** The singular noun for a page kind, for headings and messages. */
const NOUN: Record<EntityKind, string> = {
  series: "Series",
  authors: "Author",
  narrators: "Narrator",
};

/**
 * Formats minor units of a currency for display.
 *
 * @param cents - Amount in minor units.
 * @param currency - ISO 4217 code.
 * @returns Text such as `$44.97`.
 */
function formatMoney(cents: number, currency: string): string {
  try {
    const format = new Intl.NumberFormat(undefined, { style: "currency", currency });
    // Minor units follow the currency: none for JPY, three for KWD.
    const digits = format.resolvedOptions().maximumFractionDigits ?? 2;
    return format.format(cents / 10 ** digits);
  } catch {
    return `${(cents / 100).toFixed(2)} ${currency}`;
  }
}

/**
 * The line that sums what the library lacks of a series.
 *
 * @param missing - The sum, from the page.
 * @returns Text such as "The 3 you don't have: $44.97 on Audible".
 */
function missingLine(missing: MissingPrice): string {
  const count = missing.priced + missing.unpriced;
  const books = count === 1 ? "The 1 you don't have" : `The ${count} you don't have`;
  const where = missing.source ? ` on ${storeLabel(missing.source)}` : "";
  const unpriced = missing.unpriced > 0 ? ` (${missing.unpriced} not included in this total)` : "";
  return `${books}: ${formatMoney(missing.total_cents, missing.currency)}${where}${unpriced}`;
}

/** One book on a page: a held work or a store card. */
function BookTile({
  title,
  coverPath,
  caption,
  badge,
  onOpen,
}: {
  title: string;
  coverPath?: string | null;
  caption?: string | null;
  badge?: string | null;
  onOpen: () => void;
}) {
  return (
    <li className="min-w-0">
      <button
        type="button"
        onClick={onOpen}
        className="group flex w-full flex-col gap-1.5 rounded-md text-left focus:outline-none focus-visible:ring-2 focus-visible:ring-teal/50"
      >
        <span className="relative block aspect-square w-full overflow-hidden rounded-md bg-fold shadow-sm">
          <CoverThumb path={coverPath} size={360} className="h-full w-full" />
          {badge ? (
            <span className="absolute left-1.5 top-1.5 rounded bg-paper/90 px-1.5 py-0.5 text-[11px] font-semibold text-ink shadow-sm">
              {badge}
            </span>
          ) : null}
        </span>
        <span className="line-clamp-2 text-sm font-medium text-ink group-hover:underline">
          {title}
        </span>
        {caption ? <span className="text-xs text-ink/70">{caption}</span> : null}
      </button>
    </li>
  );
}

/** A grid of book tiles under a heading; nothing when it is empty. */
function Shelf({ heading, children }: { heading: string; children: ReactNode[] }) {
  if (children.length === 0) return null;
  return (
    <section className="flex flex-col gap-3">
      <h2 className="font-display text-lg font-semibold text-ink">{heading}</h2>
      <ul className="grid grid-cols-2 gap-4 sm:grid-cols-4 lg:grid-cols-6">{children}</ul>
    </section>
  );
}

/** The cheapest price a card shows, as its label. */
function priceOf(card: Recommendation): string | null {
  const priced = card.purchase_hints.filter((h) => h.price_cents != null);
  priced.sort((a, b) => (a.price_cents ?? 0) - (b.price_cents ?? 0));
  return priced[0]?.price_label ?? null;
}

/** The store's text about the series or person, with its image. */
function StoreIntro({ store }: { store: EntityStoreText }) {
  if (!store.image_path && !store.description && !store.page_url && !store.filling) return null;
  return (
    <div className="flex flex-col gap-3 sm:flex-row sm:items-start">
      {store.image_path ? (
        <CoverThumb
          path={store.image_path}
          size={360}
          className="h-32 w-32 shrink-0 rounded-md shadow-sm"
        />
      ) : null}
      <div className="flex min-w-0 flex-col gap-2">
        {store.description ? (
          <p className="whitespace-pre-line text-sm text-ink/80">{store.description}</p>
        ) : null}
        {store.page_url ? (
          <a
            href={store.page_url}
            target="_blank"
            rel="noopener noreferrer"
            className="inline-flex items-center gap-1 text-sm font-medium text-teal-text hover:underline"
          >
            At the store <ExternalLink className="h-3.5 w-3.5" aria-hidden />
          </a>
        ) : null}
        {store.filling ? (
          <p className="text-xs text-ink/70" role="status">
            Looking up the rest at the stores…
          </p>
        ) : null}
      </div>
    </div>
  );
}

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

/** What a page kind is followed as. */
const FOLLOW_KIND: Record<EntityKind, FollowKind> = {
  series: "series",
  authors: "author",
  narrators: "narrator",
};

/**
 * Follow, unfollow and the new-title notification switch for a page.
 *
 * @param props - The follow as the page read it, whether a change is under
 *   way, and the handlers.
 */
function FollowControls({
  follow,
  busy,
  onFollow,
  onUnfollow,
  onNotify,
}: {
  follow?: Follow;
  busy: boolean;
  onFollow: () => void;
  onUnfollow: () => void;
  onNotify: (notify: boolean) => void;
}) {
  if (!follow) {
    return (
      <Button variant="secondary" className="h-8 px-3" disabled={busy} onClick={onFollow}>
        <Plus className="h-4 w-4" aria-hidden />
        Follow
      </Button>
    );
  }
  return (
    <>
      <Button
        variant="secondary"
        className="h-8 px-3"
        disabled={busy}
        onClick={onUnfollow}
        aria-label="Following; select to stop following"
      >
        <Check className="h-4 w-4" aria-hidden />
        Following
      </Button>
      <Button
        variant="secondary"
        className="h-8 px-2"
        disabled={busy}
        aria-pressed={follow.notify}
        onClick={() => onNotify(!follow.notify)}
        title={follow.notify ? "Notifying you about new titles" : "Not notifying you"}
      >
        {follow.notify ? (
          <Bell className="h-4 w-4" aria-hidden />
        ) : (
          <BellOff className="h-4 w-4" aria-hidden />
        )}
        <span className="sr-only">Notify me about new titles</span>
      </Button>
    </>
  );
}

/** A link to another series or person page, kept inside the app. */
function EntityLinkButton({ route, children }: { route: EntityRoute; children: ReactNode }) {
  const open = useOpenEntity();
  return (
    <a
      href={pathForEntity(route)}
      onClick={(e) => {
        if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
        e.preventDefault();
        open(route);
      }}
      className="font-medium text-teal-text hover:underline"
    >
      {children}
    </a>
  );
}

/**
 * A series, author or narrator page: what the library holds first, then
 * what the stores sell, all from stored data. Opened from Discover and the
 * Library alike.
 *
 * @param props - The page to show, the navigation and what the viewer may
 *   do with a held title.
 */
export function EntityPage({
  route,
  nav,
  onLogout,
  library,
}: {
  route: EntityRoute;
  nav: AppNavProps;
  onLogout: () => void;
  library: LibraryActions;
}) {
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [state, setState] = useState<LoadState>("loading");
  const [heldOpen, setHeldOpen] = useState<WorkSummary | null>(null);
  const [cardOpen, setCardOpen] = useState<CatalogTitle | null>(null);
  // Whether the open card is already on the patron's wishlist.
  const [cardWished, setCardWished] = useState(false);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  // A confirmation after a follow or series wish.
  const [done, setDone] = useState<string | null>(null);
  // The series track the patron picked; undefined lets the server choose.
  const [track, setTrack] = useState<string | undefined>(undefined);

  // Each load takes a number; only the newest may write, so a slow read
  // started before a refresh cannot overwrite the refresh's answer.
  const generation = useRef(0);
  const load = useCallback(async () => {
    const mine = ++generation.current;
    try {
      const next: Loaded =
        route.kind === "series"
          ? { kind: "series", page: await fetchSeriesPage(route.id, track) }
          : {
              kind: route.kind,
              page: await fetchPersonPage(
                route.id,
                route.kind === "authors" ? "author" : "narrator",
              ),
            };
      if (mine !== generation.current) return;
      setLoaded(next);
      setState("ready");
    } catch (err) {
      if (mine !== generation.current) return;
      setState(err instanceof ApiError && err.status === 404 ? "missing" : "failed");
    }
  }, [route.kind, route.id, track]);

  // The newest `load`, for work that finishes after the patron may have
  // picked another track (a wish still saving when its dialog closed).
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
        notes: `Wishlisted from a ${NOUN[route.kind].toLowerCase()} page`,
      });
      setCardOpen(null);
      await latestLoad.current();
    } catch {
      setNote("Couldn't add that title to your wishlist.");
    } finally {
      setBusy(false);
    }
  }

  /**
   * Runs a follow change, then reads the page again.
   *
   * @param change - The request to send.
   * @param failed - What to say when it fails.
   * @param confirm - What to say when it succeeds, if anything.
   */
  async function changeFollow<T>(
    change: () => Promise<T>,
    failed: string,
    confirm?: (result: T) => string | null,
  ) {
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
  }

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

  const openCard = (card: Recommendation, wished = false) => {
    setCardWished(wished);
    setCardOpen(catalogTitleFromRec(card, null));
  };
  const heldTile = (work: WorkSummary, caption?: string | null) => (
    <BookTile
      key={work.id}
      title={work.title}
      coverPath={work.cover_path}
      caption={caption}
      badge="In your library"
      onOpen={() => setHeldOpen(work)}
    />
  );
  const cardTile = (card: Recommendation, caption?: string | null, wished = false) => (
    <BookTile
      key={card.work_id ?? card.title}
      title={card.title}
      coverPath={card.cover_path}
      caption={caption ?? priceOf(card)}
      badge={wished ? "On your wishlist" : null}
      onOpen={() => openCard(card, wished)}
    />
  );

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
            ? `This ${NOUN[route.kind].toLowerCase()} isn't in the library.`
            : "Couldn't load this page."}
        </p>
        {state === "failed" ? (
          <Button variant="secondary" onClick={() => void load()}>
            Try again
          </Button>
        ) : null}
      </div>
    );
  } else if (loaded.kind === "series") {
    const page = loaded.page;
    const shown = page.tracks.find((t) => t.key === page.track);
    // A series already wished for in this track still offers the entries
    // shown without a wish: a wish for the series stopped part way, or
    // past its first 100 entries, or the listener dropped some and wants
    // them back.
    const wishingTrack = page.follow?.wish_track === page.track;
    const unwishedEntries = page.entries.filter((e) => e.card && !e.wished).length;
    // The store's count is for the series as a whole, so it only stands in
    // for the total when the series has a single recording.
    const total =
      page.tracks.length > 1
        ? (shown?.entries ?? page.entries.length)
        : Math.max(page.store.book_count ?? 0, page.entries.length);
    const trackLabel = page.tracks.length > 1 && shown ? recordingLabel(shown.recording) : null;
    body = (
      <div className="flex flex-col gap-6 px-4 py-6">
        <div className="flex flex-col gap-2">
          <p className="text-xs font-semibold uppercase tracking-wider text-ink/70">Series</p>
          <h1 className="font-display text-3xl font-bold tracking-tight text-ink">
            {page.name}
            {trackLabel ? <span className="font-normal text-ink/70"> ({trackLabel})</span> : null}
          </h1>
          {page.authors.length > 0 ? (
            <p className="text-sm text-ink/80">
              By{" "}
              {page.authors.map((a, i) => (
                <span key={a.id}>
                  {i > 0 ? ", " : null}
                  <EntityLinkButton route={{ kind: "authors", id: a.id }}>
                    {a.name}
                  </EntityLinkButton>
                </span>
              ))}
            </p>
          ) : null}
          <p className="text-sm text-ink/80">
            {page.held} of {total} in your library
          </p>
          {page.missing ? <p className="text-sm text-ink/80">{missingLine(page.missing)}</p> : null}
          <div className="flex flex-wrap items-center gap-2">
            {followControls}
            {page.track ? (
              <Button
                variant="secondary"
                className="h-8 px-3"
                disabled={busy || (wishingTrack && unwishedEntries === 0)}
                onClick={() =>
                  void changeFollow(
                    () => wishForSeries(page.id, page.track),
                    "Couldn't wish for this series.",
                    ({ wished }) => {
                      const books = wished === 1 ? "1 book" : `${wished} books`;
                      return `Wished for ${books}. New ones will be wished for too.`;
                    },
                  )
                }
              >
                {!wishingTrack
                  ? "Wish for the series"
                  : unwishedEntries > 0
                    ? "Wish for the rest"
                    : "Wishing for new entries"}
              </Button>
            ) : null}
          </div>
        </div>
        <StoreIntro store={page.store} />
        {page.tracks.length > 1 ? (
          <div
            role="tablist"
            aria-label="Recordings"
            className="flex flex-wrap gap-2"
            onKeyDown={(e) => {
              const keys = page.tracks.map((t) => t.key);
              // Move from the focused tab, not the loaded track: a second
              // key press can come before the first track's page arrives.
              const focused = (e.target as HTMLElement).closest('[role="tab"]')?.id;
              const fromFocus = keys.findIndex((_, i) => trackTabId(i) === focused);
              const at = fromFocus >= 0 ? fromFocus : keys.indexOf(page.track ?? "");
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
              if (next < 0) return;
              e.preventDefault();
              setTrack(keys[next]);
              document.getElementById(trackTabId(next))?.focus();
            }}
          >
            {page.tracks.map((t, i) => {
              const selected = t.key === page.track;
              return (
                <button
                  key={t.key}
                  id={trackTabId(i)}
                  type="button"
                  role="tab"
                  aria-selected={selected}
                  aria-controls={TRACK_PANEL_ID}
                  tabIndex={selected ? 0 : -1}
                  onClick={() => setTrack(t.key)}
                  className={cn(
                    "rounded-full border px-3 py-1 text-sm font-medium focus:outline-none focus-visible:ring-2 focus-visible:ring-teal/50",
                    selected
                      ? "border-ink bg-ink text-paper"
                      : "border-ink/20 text-ink hover:border-ink/40",
                  )}
                >
                  {recordingLabel(t.recording)}
                  <span className={cn("ml-1.5 tabular-nums", selected ? "" : "text-ink/70")}>
                    {t.held}/{t.entries}
                  </span>
                </button>
              );
            })}
          </div>
        ) : null}
        <div
          {...(page.tracks.length > 1
            ? {
                role: "tabpanel",
                id: TRACK_PANEL_ID,
                "aria-labelledby": trackTabId(
                  Math.max(
                    0,
                    page.tracks.findIndex((t) => t.key === page.track),
                  ),
                ),
              }
            : {})}
        >
          <Shelf heading="Reading order">
            {page.entries.map((entry) => {
              const position = entry.position ? `#${entry.position}` : null;
              if (entry.held) return heldTile(entry.held, position);
              if (!entry.card) return null;
              const price = priceOf(entry.card);
              return cardTile(
                entry.card,
                [position, price].filter(Boolean).join(" · ") || null,
                entry.wished,
              );
            })}
          </Shelf>
        </div>
      </div>
    );
  } else {
    const page = loaded.page;
    const byWork = new Map(page.others.map((c) => [c.work_id ?? "", c]));
    const inGenreRow = new Set(page.genres.flatMap((g) => g.work_ids));
    body = (
      <div className="flex flex-col gap-6 px-4 py-6">
        <div className="flex flex-col gap-2">
          <p className="text-xs font-semibold uppercase tracking-wider text-ink/70">
            {NOUN[loaded.kind]}
          </p>
          <h1 className="font-display text-3xl font-bold tracking-tight text-ink">{page.name}</h1>
          <p className="text-sm text-ink/80">
            {page.held.length} in your library
            {page.others.length > 0 ? ` · ${page.others.length} more at the stores` : ""}
          </p>
          <div className="flex flex-wrap items-center gap-2">{followControls}</div>
        </div>
        <PersonAboutSection
          personId={page.id}
          name={page.name}
          about={page.about}
          onChanged={() => latestLoad.current()}
        />
        {/* The store's text and image are among the sources above. */}
        <StoreIntro store={{ ...page.store, description: undefined, image_path: undefined }} />
        <Shelf heading="In your library">{page.held.map((w) => heldTile(w))}</Shelf>
        {page.series.length > 0 ? (
          <section className="flex flex-col gap-3">
            <h2 className="font-display text-lg font-semibold text-ink">Series</h2>
            <ul className="flex flex-wrap gap-x-6 gap-y-2 text-sm">
              {page.series.map((s) => (
                <li key={s.id}>
                  <EntityLinkButton route={{ kind: "series", id: s.id }}>{s.name}</EntityLinkButton>
                  <span className="text-ink/70">
                    {" "}
                    · {s.held} of {s.books} held
                  </span>
                </li>
              ))}
            </ul>
          </section>
        ) : null}
        {page.genres.map((g) => (
          <Shelf key={g.name} heading={g.name}>
            {g.work_ids.flatMap((id) => {
              const card = byWork.get(id);
              return card ? [cardTile(card)] : [];
            })}
          </Shelf>
        ))}
        <Shelf heading={page.genres.length > 0 ? "More books" : "Other books"}>
          {page.others
            .filter((c) => !c.work_id || !inGenreRow.has(c.work_id))
            .map((c) => cardTile(c))}
        </Shelf>
        {page.collaborators.length > 0 ? (
          <section className="flex flex-col gap-3">
            <h2 className="font-display text-lg font-semibold text-ink">
              Narrators they work with
            </h2>
            <ul className="flex flex-wrap gap-x-6 gap-y-2 text-sm">
              {page.collaborators.map((p) => (
                <li key={p.id}>
                  <EntityLinkButton route={{ kind: "narrators", id: p.id }}>
                    {p.name}
                  </EntityLinkButton>
                  <span className="text-ink/70">
                    {" "}
                    · {p.works} {p.works === 1 ? "book" : "books"}
                  </span>
                </li>
              ))}
            </ul>
          </section>
        ) : null}
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={cn("flex flex-col gap-3", pageWidthClass)}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
          <div>
            <Button variant="secondary" className="h-8 px-2" onClick={() => window.history.back()}>
              <ArrowLeft className="h-4 w-4" />
              Back
            </Button>
          </div>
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
        <main className={cn("w-full", pageWidthClass)}>{body}</main>
      </div>
      {heldOpen ? (
        <TitleDetailModal
          key={heldOpen.id}
          detail={{
            title: heldOpen.title,
            authors: heldOpen.authors,
            series: heldOpen.series,
            series_index: heldOpen.series_position,
            cover_path: heldOpen.cover_path,
            held_work_id: heldOpen.id,
            showCommerce: false,
          }}
          library={library}
          onClose={() => setHeldOpen(null)}
        />
      ) : null}
      {cardOpen ? (
        <CatalogTitleDetailModal
          title={cardOpen}
          busy={busy}
          library={library}
          onClose={() => setCardOpen(null)}
          onWishlist={cardWished ? undefined : (detail) => void onWishlist(detail)}
        />
      ) : null}
    </div>
  );
}
