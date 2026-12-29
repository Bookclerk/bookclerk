import { useCallback, useState } from "react";
import { Play } from "lucide-react";
import { CoverThumb } from "@/components/CoverThumb";
import { ShelfHeading } from "@/components/LibraryShelf";
import { fetchWork, type WorkFormat } from "@/lib/api";
import { useLiveRefresh } from "@/lib/live";
import { fetchPlaybackProgress } from "@/lib/playback";
import { formatRemaining } from "@/lib/playerTimeline";
import { percentDone, readShelf, type ShelfItem } from "@/lib/playTarget";
import { usePlayerState, webPlayer } from "@/lib/webPlayer";
import { useLoad } from "@/lib/hooks";

/**
 * The Continue listening shelf: the books the listener is part way
 * through, most recent first, as wide cards that play when pressed.
 * Renders nothing when there are none, or for a caller with no listening
 * state (the operator token).
 *
 * @param props - The only format to show, `null` for every one. Give it a
 *   `key` with the format, so another format starts empty.
 */
export function ContinueListening({ format }: { format: WorkFormat | null }) {
  const [items, setItems] = useState<ShelfItem[]>([]);
  const { speed, target } = usePlayerState();
  const refresh = useCallback(async () => {
    try {
      setItems(await readShelf(fetchPlaybackProgress, fetchWork, format));
    } catch {
      // The shelf is a convenience: a failed read leaves what it showed.
    }
  }, [format]);
  useLoad(refresh);
  useLiveRefresh(["playback"], refresh, { pollMs: 120_000 });

  if (items.length === 0) return null;
  return (
    <section aria-labelledby="continue-listening-heading">
      <ShelfHeading id="continue-listening-heading" title="Continue listening" />
      <ul className="-mx-3 flex gap-4 overflow-x-auto px-3 pb-3 sm:-mx-5 sm:px-5">
        {items.map(({ target: book, progress }) => {
          const percent = percentDone(progress);
          const left =
            progress.duration_ms !== null
              ? `${formatRemaining(progress.duration_ms - progress.position_ms, speed)} left`
              : "Started";
          return (
            <li key={book.editionId} className="w-72 shrink-0 sm:w-80">
              <button
                type="button"
                className="group relative block aspect-video w-full overflow-hidden rounded-lg bg-fold text-left shadow-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
                onClick={() => void webPlayer().play(book)}
              >
                <CoverThumb
                  path={book.coverPath}
                  size={360}
                  className="absolute inset-0 h-full w-full rounded-none shadow-none"
                />
                {/* Dark enough under the words for any cover, in both themes. */}
                <span
                  className="absolute inset-0 bg-linear-to-t from-black/90 via-black/65 to-black/10"
                  aria-hidden
                />
                <span
                  className="absolute right-3 top-3 flex h-9 w-9 items-center justify-center rounded-full bg-black/60 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100"
                  aria-hidden
                >
                  <Play className="h-5 w-5 fill-white text-white" />
                </span>
                <span className="absolute inset-x-0 bottom-0 block p-4 text-white">
                  <span className="sr-only">Continue </span>
                  <span className="line-clamp-2 font-display text-lg font-semibold leading-tight">
                    {book.title}
                  </span>
                  <span className="mt-0.5 block truncate text-sm">
                    {target?.editionId === book.editionId ? "Playing now" : left}
                  </span>
                  <span
                    className="mt-2 block h-1 overflow-hidden rounded-full bg-white/35"
                    role="progressbar"
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={percent}
                    aria-label={`${percent}% listened`}
                  >
                    <span
                      className="block h-full rounded-full bg-player-accent"
                      style={{ width: `${percent}%` }}
                    />
                  </span>
                </span>
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
