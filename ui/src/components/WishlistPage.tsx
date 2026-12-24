import { useState } from "react";
import { Trash2 } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { CoverThumb } from "@/components/CoverThumb";
import { WisherAvatars } from "@/components/WisherAvatars";
import { Button } from "@/components/ui/button";
import {
  applyTitleMeta,
  attachWishersFromQueue,
  catalogTitleFromQueueEntry,
  catalogTitleFromRequest,
  formatSeriesLabel,
  titleNeedsShelfMeta,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import {
  fetchRequestQueue,
  fetchTitleMetaBatch,
  fetchWishlist,
  removeWishlistItem,
  signOut,
  type GlobalQueueEntry,
  type TitleRequest,
} from "@/lib/api";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";
import { formatDuration } from "@/lib/libraryFilters";
import { useBookChanges, useOpenBook } from "@/lib/bookNav";
import { bookRouteFor } from "@/lib/bookRoute";
import { myWishFor } from "@/lib/myWish";
import { languagesDiffer, notableRecording } from "@/lib/recording";
import { useLoadOn, useNewestRead } from "@/lib/hooks";

/**
 * Wishlist view — personal wishes and the global request queue.
 *
 * @param props - Logout handler and nav props.
 */
export function WishlistPage({ onLogout, nav }: { onLogout: () => void; nav: AppNavProps }) {
  const [mine, setMine] = useState<TitleRequest[]>([]);
  const [mineTitles, setMineTitles] = useState<CatalogTitle[]>([]);
  const [queue, setQueue] = useState<GlobalQueueEntry[]>([]);
  const [queueTitles, setQueueTitles] = useState<CatalogTitle[]>([]);
  const [error, setError] = useState<string | null>(null);
  // The first read starts as the panel mounts.
  const [busy, setBusy] = useState(true);
  // False until the first load answers, so the lists say they are loading
  // instead of showing their empty messages.
  const [loaded, setLoaded] = useState(false);
  const openBookPage = useOpenBook();
  /** Opens a wished-for title's page. */
  function openTitle(title: CatalogTitle) {
    const book = bookRouteFor(title);
    if (book) openBookPage(book, { title, commerce: true });
    else setError(`“${title.title}” has no page: nothing says which book it is.`);
  }

  async function enrichTitles(titles: CatalogTitle[]): Promise<CatalogTitle[]> {
    const sparse = titles
      .map((t, index) => ({ t, index }))
      .filter(({ t }) => titleNeedsShelfMeta(t));
    if (sparse.length === 0) return titles;
    try {
      const metas = await fetchTitleMetaBatch(
        sparse.map(({ t }) => ({
          title: t.title,
          authors: t.authors,
          asin: t.asin,
          isbn: t.isbn,
          narrators: t.narrators,
          length_minutes: t.length_minutes,
          store_editions: t.store_editions,
        })),
      );
      const next = [...titles];
      sparse.forEach(({ index }, i) => {
        next[index] = applyTitleMeta(next[index]!, metas[i]);
      });
      return next;
    } catch {
      return titles;
    }
  }

  const newest = useNewestRead();
  async function read() {
    const current = newest();
    try {
      const [w, q] = await Promise.all([fetchWishlist(), fetchRequestQueue()]);
      if (!current()) return;
      setMine(w);
      setQueue(q);
      const baseMine = w.map((r) => attachWishersFromQueue(catalogTitleFromRequest(r), q, r));
      const baseQueue = q.map((entry) =>
        catalogTitleFromQueueEntry(entry, myWishFor(w, entry)?.uuid ?? null),
      );
      setMineTitles(baseMine);
      setQueueTitles(baseQueue);
      setLoaded(true);
      const [enrichedMine, enrichedQueue] = await Promise.all([
        enrichTitles(baseMine),
        enrichTitles(baseQueue),
      ]);
      if (!current()) return;
      setMineTitles(enrichedMine);
      setQueueTitles(enrichedQueue);
    } catch (err) {
      if (!current()) return;
      setError(err instanceof Error ? err.message : "Failed to load wishlist");
      setLoaded(true);
    } finally {
      if (current()) setBusy(false);
    }
  }

  /** Reads again, showing the read in progress. */
  function refresh() {
    setError(null);
    setBusy(true);
    return read();
  }

  useLoadOn(null, read);
  useBookChanges(() => void refresh());

  async function onRemove(uuid: string) {
    setBusy(true);
    setError(null);
    try {
      await removeWishlistItem(uuid);
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to remove wishlist item");
      setBusy(false);
    }
  }

  async function onSignOut() {
    await signOut();
    onLogout();
  }

  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={pageWidthClass}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
        </div>
      </header>

      <div className="flex-1 overflow-y-auto px-3 py-5 sm:px-5">
        <main className={cn("grid gap-8 lg:grid-cols-[1.2fr_1fr]", pageWidthClass)}>
          <section className="space-y-4">
            <div className="space-y-1">
              <h1 className="font-display text-2xl font-semibold tracking-tight text-ink">
                Your wishlist
              </h1>
              <p className="text-sm text-ink/70">
                Titles you want acquired. Click a title for details. Un-wishlist to remove them from
                your list and the shared queue.
              </p>
            </div>

            {error ? (
              <p className="text-sm font-medium text-brick-text" role="alert">
                {error}
              </p>
            ) : null}

            {mineTitles.length === 0 ? (
              <p className="text-sm text-ink/70">
                {loaded
                  ? "Nothing yet — wishlist from Discover cards or catalog search."
                  : "Loading…"}
              </p>
            ) : (
              <ul className="divide-y divide-ink/10 border border-ink/10 bg-card">
                {mineTitles.map((title) => (
                  <li
                    key={title.wishlist_uuid ?? title.work_key}
                    className="flex flex-wrap items-center justify-between gap-3 px-4 py-3"
                  >
                    <button
                      type="button"
                      className="flex min-w-0 flex-1 items-center gap-3 text-left"
                      onClick={() => openTitle(title)}
                    >
                      <CoverThumb path={title.cover_path} className="h-14 w-14" />
                      <div className="min-w-0 flex-1">
                        <div className="flex items-start justify-between gap-2">
                          <p className="font-medium text-ink hover:underline">{title.title}</p>
                          {(title.wishers?.length ?? 0) > 0 ? (
                            <span className="flex shrink-0 items-center gap-1.5">
                              <WisherAvatars
                                wishers={title.wishers ?? []}
                                wishCount={title.wish_count}
                              />
                              <span className="tabular-nums text-xs font-semibold text-teal-text">
                                ×{title.wish_count ?? title.wishers?.length}
                              </span>
                            </span>
                          ) : null}
                        </div>
                        <p className="text-xs text-ink/70">
                          {[
                            title.authors ?? "Unknown author",
                            (() => {
                              const wish = mine.find((r) => r.uuid === title.wishlist_uuid);
                              return notableRecording(
                                wish?.recording,
                                undefined,
                                languagesDiffer(mine, wish?.work_id),
                              );
                            })(),
                            title.narrators ? `narr. ${title.narrators}` : null,
                            formatSeriesLabel(title.series, title.series_index),
                            title.length_minutes ? formatDuration(title.length_minutes) : null,
                            title.asin,
                            title.isbn,
                          ]
                            .filter(Boolean)
                            .join(" · ")}
                        </p>
                        {(title.wish_count ?? title.wishers?.length ?? 0) > 0 ? (
                          <p className="text-[11px] text-ink/70">
                            wishlisted by {title.wish_count ?? title.wishers?.length}{" "}
                            {(title.wish_count ?? title.wishers?.length) === 1
                              ? "person"
                              : "people"}
                          </p>
                        ) : null}
                      </div>
                    </button>
                    <Button
                      variant="ghost"
                      disabled={busy || !title.wishlist_uuid}
                      onClick={() =>
                        title.wishlist_uuid ? void onRemove(title.wishlist_uuid) : undefined
                      }
                      aria-label="Remove from wishlist"
                    >
                      <Trash2 className="h-4 w-4" />
                      Remove
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </section>

          <aside className="space-y-3 lg:border-l lg:border-ink/10 lg:pl-6">
            <div className="space-y-1">
              <h2 className="text-base font-semibold text-ink">Global queue</h2>
              <p className="text-xs text-ink/70">
                Shared household ranking: overall Discover taste, heavily boosted by how many people
                wishlisted each title. Titles already in the library, in the kind of recording
                wished for, are omitted.
              </p>
            </div>
            {queueTitles.length === 0 ? (
              <p className="text-sm text-ink/70">{loaded ? "Queue is empty." : "Loading…"}</p>
            ) : (
              <ol className="space-y-3">
                {queueTitles.map((title, i) => {
                  const entry = queue[i];
                  return (
                    <li key={title.entry_key ?? title.work_key}>
                      <button
                        type="button"
                        className="flex w-full gap-2.5 text-left text-sm"
                        onClick={() => openTitle(title)}
                      >
                        <span className="w-5 shrink-0 pt-1 text-xs tabular-nums text-ink/70">
                          {i + 1}
                        </span>
                        <CoverThumb path={title.cover_path} className="h-12 w-12" />
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center justify-between gap-2">
                            <p className="truncate font-medium text-ink hover:underline">
                              {title.title}
                            </p>
                            {entry ? (
                              <span className="flex shrink-0 items-center gap-1.5">
                                <WisherAvatars
                                  wishers={entry.wishers ?? []}
                                  wishCount={entry.wish_count}
                                />
                                <span className="tabular-nums text-xs font-semibold text-teal-text">
                                  ×{entry.wish_count}
                                </span>
                              </span>
                            ) : null}
                          </div>
                          <p className="text-xs text-ink/70">
                            {[
                              title.authors ?? "Unknown author",
                              notableRecording(
                                entry?.recording,
                                undefined,
                                languagesDiffer(queue, entry?.work_id),
                              ),
                              formatSeriesLabel(title.series, title.series_index),
                              title.length_minutes ? formatDuration(title.length_minutes) : null,
                              entry && myWishFor(mine, entry) ? "on your list" : null,
                            ]
                              .filter(Boolean)
                              .join(" · ")}
                          </p>
                          {title.reasons?.[0] ? (
                            <p className="text-[11px] text-ink/70">{title.reasons[0]}</p>
                          ) : null}
                        </div>
                      </button>
                    </li>
                  );
                })}
              </ol>
            )}
          </aside>
        </main>
      </div>
    </div>
  );
}
