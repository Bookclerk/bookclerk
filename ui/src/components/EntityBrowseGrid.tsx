import { useCallback, useEffect, useRef, useState } from "react";
import { CoverStack } from "@/components/CoverFan";
import { EntityLinkButton } from "@/components/EntityLinkButton";
import { PersonPortrait } from "@/components/PersonAbout";
import { TasteMatch } from "@/components/TasteMatch";
import { WaveformThrobber } from "@/components/WaveformThrobber";
import { Button } from "@/components/ui/button";
import { fetchLibraryEntities, type EntityKind, type EntityTile, type WorkFormat } from "@/lib/api";
import { titlesNoun } from "@/lib/formats";
import { watchNearScreen } from "@/lib/nearScreen";
import { useKeyChanged, useLoadOn } from "@/lib/hooks";

/** Empty-list text for each list. */
const EMPTY: Record<EntityKind, (format: WorkFormat | null) => string> = {
  series: (format) =>
    format
      ? `None of the library's ${titlesNoun(format, 2)} are in a series.`
      : "No series in the library yet.",
  authors: (format) =>
    format
      ? `None of the library's ${titlesNoun(format, 2)} name who made them.`
      : "No authors in the library yet.",
  narrators: (format) =>
    format
      ? `None of the library's ${titlesNoun(format, 2)} name a narrator.`
      : "No narrators in the library yet.",
};

/**
 * The Library's Series, Authors or Narrators view: a grid of tiles, by
 * name, each opening its page. Reads a page at a time as it scrolls; a
 * page that fails to load waits for the patron's retry.
 *
 * @param props - Which list to show; the only format whose works count,
 *   `null` for every one; and `reload`, a counter whose every change reads
 *   the first page again (the Library's Refresh).
 */
export function EntityBrowseGrid({
  kind,
  format,
  reload = 0,
}: {
  kind: EntityKind;
  format: WorkFormat | null;
  reload?: number;
}) {
  const [items, setItems] = useState<EntityTile[]>([]);
  const [next, setNext] = useState<string | null>(null);
  const [state, setState] = useState<"loading" | "ready" | "failed">("loading");
  const [loadingMore, setLoadingMore] = useState(false);
  const [moreFailed, setMoreFailed] = useState(false);
  const sentinel = useRef<HTMLDivElement | null>(null);
  // Each first-page read starts a new generation; a read (first page or
  // later) from an older one is dropped, so a slow answer cannot overwrite
  // a refresh or append a stale page.
  const generation = useRef(0);

  const readFirst = useCallback(async () => {
    const mine = ++generation.current;
    try {
      const page = await fetchLibraryEntities(kind, format);
      if (mine !== generation.current) return;
      setItems(page.items);
      setNext(page.next_cursor ?? null);
      setState("ready");
    } catch {
      if (mine !== generation.current) return;
      setState("failed");
    }
  }, [kind, format]);

  /** Reads the first page again (Try again). */
  function loadFirst() {
    setState("loading");
    setLoadingMore(false);
    return readFirst();
  }

  // Another list, or a reload, starts empty; the reset runs while
  // rendering, so the last list is never painted under the new one.
  const listKey = `${kind}|${format ?? ""}|${reload}`;
  const listChanged = useKeyChanged(listKey);
  if (listChanged) {
    setItems([]);
    setNext(null);
    setMoreFailed(false);
    setState("loading");
    setLoadingMore(false);
  }
  useLoadOn(listKey, readFirst);

  const loadMore = useCallback(async () => {
    if (!next || loadingMore) return;
    const mine = generation.current;
    setLoadingMore(true);
    setMoreFailed(false);
    try {
      const page = await fetchLibraryEntities(kind, format, next);
      if (mine !== generation.current) return;
      setItems((prev) => [...prev, ...page.items]);
      setNext(page.next_cursor ?? null);
    } catch {
      if (mine !== generation.current) return;
      // Stop the sentinel from asking again at once: a failing server
      // would otherwise be called in a loop. The patron retries by hand.
      setMoreFailed(true);
    } finally {
      if (mine === generation.current) setLoadingMore(false);
    }
  }, [kind, format, next, loadingMore]);

  useEffect(() => {
    const el = sentinel.current;
    if (!el || !next || moreFailed) return;
    // A screen ahead, so the next page is in before the viewer reaches it.
    return watchNearScreen(el, 1, (near) => {
      if (near) void loadMore();
    });
  }, [next, loadMore, moreFailed]);

  if (state === "loading") {
    return (
      <div className="flex justify-center px-4 py-16" role="status">
        <WaveformThrobber size="sm" />
        <span className="sr-only">Loading…</span>
      </div>
    );
  }
  if (state === "failed") {
    return (
      <div className="flex flex-col items-center gap-3 px-4 py-16">
        <p className="text-sm text-ink/70" role="alert">
          Couldn&apos;t load this list.
        </p>
        <Button variant="secondary" onClick={() => void loadFirst()}>
          Try again
        </Button>
      </div>
    );
  }
  // A page can come back empty while more follow (the database's row cap
  // ends a page early): keep reading until one has tiles or none follow.
  if (items.length === 0 && !next) {
    return <p className="px-4 py-16 text-center text-sm text-ink/70">{EMPTY[kind](format)}</p>;
  }
  return (
    <div className="py-4">
      <ul className="grid grid-cols-[repeat(auto-fill,minmax(min(100%,20rem),1fr))] gap-3 sm:gap-4">
        {items.map((tile) => (
          <li key={tile.id} className="min-w-0">
            <EntityLinkButton
              route={{ kind, id: tile.id }}
              fromLibrary
              className="group flex h-full items-center gap-4 rounded-xl bg-card p-3 shadow-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
            >
              {tile.picture_path || tile.cover_paths.length === 0 ? (
                <PersonPortrait
                  name={tile.name}
                  path={tile.picture_path}
                  className="h-20 w-20 rounded-full"
                />
              ) : (
                <CoverStack paths={tile.cover_paths} books={tile.works} className="h-20 w-26" />
              )}
              <span className="flex min-w-0 flex-col">
                <span className="line-clamp-2 font-display text-lg leading-snug font-semibold text-ink group-hover:underline">
                  {tile.name}
                </span>
                <span className="flex flex-wrap gap-x-2.5 text-ink/70">
                  {tile.works === 1 ? "1 book" : `${tile.works} books`}
                  <TasteMatch match={tile.taste_match} of="books" />
                </span>
              </span>
            </EntityLinkButton>
          </li>
        ))}
      </ul>
      <div ref={sentinel} className="h-8" aria-hidden />
      {loadingMore ? <p className="text-center text-xs text-ink/70">Loading more…</p> : null}
      {moreFailed ? (
        <div className="flex flex-col items-center gap-2">
          <p className="text-xs text-ink/70" role="alert">
            Couldn&apos;t load more.
          </p>
          <Button variant="secondary" onClick={() => void loadMore()}>
            Try again
          </Button>
        </div>
      ) : null}
    </div>
  );
}
