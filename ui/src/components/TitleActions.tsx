import { useEffect, useRef, useState } from "react";
import {
  Bookmark,
  Check,
  Headphones,
  Loader2,
  Pause,
  Play,
  RotateCcw,
  type LucideIcon,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { detailIdentityKey } from "@/lib/bookDetail";
import { bookRouteFor } from "@/lib/bookRoute";
import type { CatalogTitle } from "@/lib/catalogTitle";
import { findPressedSample, findSample, storeSampleFallback } from "@/lib/sample";
import { useKeyChanged } from "@/lib/hooks";
import type { SampleState } from "@/lib/samplePlayer";
import { titleDetailFromCatalog } from "@/lib/titleDetail";
import { cn } from "@/lib/utils";
import { useSampleState, webPlayer, webSamplePlayer } from "@/lib/webPlayer";

/** A small button that shows its icon alone. */
const iconButtonClass =
  "flex h-10 w-10 shrink-0 items-center justify-center rounded-md text-ink transition-colors hover:bg-ink/8 focus-visible:outline-2 focus-visible:outline-teal disabled:cursor-not-allowed disabled:opacity-50 pointer-coarse:h-11 pointer-coarse:w-11";

/** What the buttons of a result have in common. */
type ActionProps = {
  /** The result. */
  title: CatalogTitle;
  /** Classes over the button's own. */
  className?: string;
};

/** What a sample button says and does. */
type SampleButton = {
  /** What is known: whether a store has one, and how it plays. */
  status: SampleState["status"] | "looking" | "none" | "failed";
  /** Its picture. */
  icon: LucideIcon;
  /** What pressing it does, before the book's name. */
  words: string;
  /** The press. */
  press: () => void;
};

/**
 * A button that plays a short preview of a book in the player bar. Whether
 * a store offers one is only asked when it is pressed: a page of results
 * would otherwise ask every store about each of them.
 *
 * @param title - The book.
 * @returns What the button says and does.
 */
function useSampleButton(title: CatalogTitle): SampleButton {
  const [look, setLook] = useState<"idle" | "looking" | "none" | "failed">("idle");
  const playing = useSampleState();
  const key = detailIdentityKey(titleDetailFromCatalog(title));
  const mine = playing.target?.key === key;
  const status = mine ? playing.status : look;
  // The spotlight's button moves on to another book.
  if (useKeyChanged(key)) setLook("idle");
  // The book shown now; null once the button is gone.
  const showing = useRef<string | null>(null);
  useEffect(() => {
    showing.current = key;
    return () => {
      showing.current = null;
    };
  }, [key]);

  const press = () => {
    if (status === "none" || status === "looking") return;
    const player = webSamplePlayer();
    if (mine) {
      // Going on with this one stands over a sample still being looked up.
      if (status !== "playing" && status !== "loading") {
        webPlayer().drop(webPlayer().claim());
      }
      player.toggle();
      return;
    }
    const query = {
      title: title.title,
      authors: title.authors,
      asin: title.asin,
      isbn: title.isbn,
      store_editions: title.store_editions,
    };
    setLook("looking");
    // Another sample or book chosen while this one is looked up stands.
    findPressedSample(webPlayer(), () => findSample(null, query))
      .then((sample) => {
        if (showing.current !== key) return;
        setLook(sample ? "idle" : "none");
        if (!sample || sample === "overtaken") return;
        player.play({
          key,
          title: title.title,
          authors: title.authors?.trim() || null,
          narrators: title.narrators?.trim() || null,
          book: bookRouteFor(title),
          seed: { title, commerce: true },
          coverPath: title.cover_path,
          sample,
          fallback: () => storeSampleFallback(query),
        });
      })
      .catch(() => {
        if (showing.current === key) setLook("failed");
      });
  };

  const [icon, words] =
    status === "playing"
      ? ([Pause, "Pause the sample of"] as const)
      : status === "looking" || status === "loading"
        ? ([Loader2, "Loading a sample of"] as const)
        : status === "failed" || status === "error"
          ? ([RotateCcw, "Try again to play a sample of"] as const)
          : status === "none"
            ? ([Headphones, "No store has a sample of"] as const)
            : ([Headphones, "Play a sample of"] as const);
  return { status, icon, words, press };
}

/**
 * Plays a short preview of a result: the button's picture alone.
 *
 * @param props - The result, and classes for the button.
 */
export function SampleIconButton({ title, className }: ActionProps) {
  const { status, icon: Icon, words, press } = useSampleButton(title);
  return (
    <button
      type="button"
      className={cn(iconButtonClass, className)}
      onClick={press}
      // Focusable while off, so a screen reader hears what became of it.
      aria-disabled={status === "none" || undefined}
      aria-label={`${words} ${title.title}`}
      title={status === "none" ? "No sample" : "Sample"}
    >
      <Icon
        className={cn(
          "h-4.5 w-4.5",
          Icon === Loader2 && "animate-spin",
          status === "none" && "opacity-40",
        )}
        aria-hidden
      />
    </button>
  );
}

/**
 * Plays a short preview of a book: a page's main button, with its words.
 *
 * @param props - The book, and classes for the button.
 */
export function SampleWideButton({ title, className }: ActionProps) {
  const { status, icon: Icon, press } = useSampleButton(title);
  return (
    <Button className={className} onClick={press} aria-disabled={status === "none" || undefined}>
      <Icon className={cn("h-4.5 w-4.5", Icon === Loader2 && "animate-spin")} aria-hidden />
      {status === "playing"
        ? "Pause sample"
        : status === "looking" || status === "loading"
          ? "Loading sample…"
          : status === "none"
            ? "No sample"
            : status === "failed" || status === "error"
              ? "Try the sample again"
              : "Play sample"}
    </Button>
  );
}

/**
 * Puts a result on the viewer's wishlist, or takes it off.
 *
 * @param props - The result, what each press does, whether another change
 *   is being saved, and classes for the button.
 */
export function WishIconButton({
  title,
  busy,
  onWishlist,
  onRemoveWishlist,
  className,
}: ActionProps & {
  busy: boolean;
  onWishlist: (title: CatalogTitle) => void;
  onRemoveWishlist: (title: CatalogTitle) => void;
}) {
  const wished = Boolean(title.wishlist_uuid);
  const Icon = wished ? Check : Bookmark;
  return (
    <button
      type="button"
      className={cn(iconButtonClass, className)}
      disabled={busy}
      aria-pressed={wished}
      aria-label={`Wishlist ${title.title}`}
      title={wished ? "On your wishlist; press to take it off" : "Add to your wishlist"}
      onClick={() => (wished ? onRemoveWishlist(title) : onWishlist(title))}
    >
      <Icon className={cn("h-4.5 w-4.5", wished && "text-teal-text")} aria-hidden />
    </button>
  );
}

/**
 * Plays a book the library holds.
 *
 * @param props - The result, the press, and classes for the button.
 */
export function PlayIconButton({ title, onPlay, className }: ActionProps & { onPlay: () => void }) {
  return (
    <button
      type="button"
      className={cn(iconButtonClass, className)}
      onClick={onPlay}
      aria-label={`Play ${title.title}`}
      title="Play"
    >
      <Play className="h-4.5 w-4.5 fill-current" aria-hidden />
    </button>
  );
}
