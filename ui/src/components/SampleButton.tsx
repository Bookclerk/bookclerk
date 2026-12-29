import { useEffect, useRef, useState } from "react";
import { Headphones, Loader2, Pause, RotateCcw } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { TitleMetaQuery } from "@/lib/api";
import type { BookRoute, BookSeed } from "@/lib/bookRoute";
import { findSample, sampleSourceKey, storeSampleFallback, type FoundSample } from "@/lib/sample";
import type { SampleOffer } from "@/lib/samplePlayer";
import { useSampleState, webSamplePlayer } from "@/lib/webPlayer";

/**
 * The "Sample" control of a title's details: plays a short preview, cut
 * from the edition this library holds or offered by a storefront that
 * listed the title.
 *
 * The control is shown only once the daemon has said a sample can be
 * played here; a title with none (no store offers one, or nothing here can
 * cut one) shows no control at all.
 *
 * The preview plays in the player bar, through the sample player, never
 * the book player: it reports no listening position and does not count
 * toward recommendations. Starting it pauses a book that is playing. It
 * carries on when the details close, while the patron moves around the
 * app; the bar's cross stops it.
 *
 * The control shows the sample as playing while the bar holds this
 * title's sample (`sampleKey`), so details opened again find it as they
 * left it. When enrichment of the same title adds a held edition or an
 * identifier, the sample is looked up again, unless this title's is in
 * the bar.
 *
 * @param props - `sampleKey` names the title (the dialog's identity);
 *   `editionId` is the held edition, when there is one; `query` is the
 *   title as title-meta sees it; `narrators` read it, `book` is its page,
 *   `seed` what that page starts from and `coverPath` its cover, for the player;
 *   `offer` is what the full player says a title the library lacks can be
 *   had for.
 */
export function SampleButton({
  sampleKey,
  editionId,
  query,
  narrators,
  book,
  seed,
  coverPath,
  offer,
}: {
  sampleKey: string;
  editionId?: string | null;
  query: TitleMetaQuery;
  narrators?: string | null;
  book: BookRoute | null;
  seed?: BookSeed;
  coverPath?: string | null;
  offer?: SampleOffer;
}) {
  const sourceKey = sampleSourceKey(editionId, query);
  // The sample found for `sourceKey`; `null` while looking or when there
  // is none.
  const [found, setFound] = useState<{ key: string; sample: FoundSample } | null>(null);
  const sampleState = useSampleState();
  const mine = sampleState.target?.key === sampleKey;
  const status = mine ? sampleState.status : "ready";
  const queryRef = useRef(query);
  // The latest title, for the lookup and the fallback. Declared before the
  // lookup effect, so it runs first.
  useEffect(() => {
    queryRef.current = query;
  });

  // Looks the sample up when the title's sources change, and again when
  // this title's sample leaves the bar (stopped, or the book started), so
  // details opened while it played still offer it afterwards. While it is
  // in the bar it carries on, and nothing is looked up.
  useEffect(() => {
    if (mine) return;
    let live = true;
    findSample(editionId, queryRef.current)
      .then((sample) => {
        if (live) setFound(sample ? { key: sourceKey, sample } : null);
      })
      .catch(() => {
        // Offline or a server error: offer nothing rather than a control
        // that cannot play.
        if (live) setFound(null);
      });
    return () => {
      live = false;
    };
  }, [sourceKey, editionId, mine]);

  const sample = found && found.key === sourceKey ? found.sample : null;
  // Nothing to offer, and nothing of this title's in the bar: no control.
  const shown = sample !== null || mine;

  const onClick = () => {
    const player = webSamplePlayer();
    if (mine) {
      player.toggle();
      return;
    }
    if (!sample) return;
    player.play({
      key: sampleKey,
      title: query.title,
      authors: query.authors?.trim() || null,
      narrators: narrators?.trim() || null,
      book,
      seed,
      coverPath: coverPath ?? null,
      ...(offer ? { offer } : {}),
      sample,
      fallback: () => storeSampleFallback(queryRef.current),
    });
  };

  const label =
    status === "playing"
      ? "Pause sample"
      : status === "loading"
        ? "Loading sample…"
        : status === "error"
          ? "Retry sample"
          : "Sample";

  if (!shown) return null;
  return (
    <Button
      variant="secondary"
      className="min-h-11"
      onClick={onClick}
      aria-pressed={status === "playing"}
      title={
        status === "error"
          ? "The sample could not be loaded; press to try again"
          : "A short preview in the player; it does not count as listening"
      }
    >
      {status === "playing" ? (
        <Pause className="h-4 w-4" />
      ) : status === "loading" ? (
        <Loader2 className="h-4 w-4 animate-spin" />
      ) : status === "error" ? (
        <RotateCcw className="h-4 w-4" />
      ) : (
        <Headphones className="h-4 w-4" />
      )}
      {label}
    </Button>
  );
}
