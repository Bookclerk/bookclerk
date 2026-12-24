import { useEffect, useMemo, useState } from "react";
import type { WorkDetail } from "@/lib/api";
import { audioEditions, playableEdition } from "@/lib/playTarget";
import { CLOSE_WAIT_MS } from "@/lib/player";
import { useLoadedEdition, webPlayer } from "@/lib/webPlayer";
import {
  fetchPlaybackManifest,
  fetchPlaybackProgress,
  type PlaybackManifest,
  type PlaybackProgress,
} from "@/lib/playback";

/** The patron's progress with the place the player left the edition at. */
function progressAt(manifest: PlaybackManifest, place: number): PlaybackProgress {
  const now = new Date().toISOString();
  return {
    edition_id: manifest.edition_id,
    work_id: manifest.work_id,
    duration_ms: manifest.duration_ms,
    started_at: now,
    finished_at: null,
    ...manifest.progress,
    position_ms: place,
    is_finished: false,
    updated_at: now,
  };
}

/**
 * What the patron can listen to of a held book: the edition Play starts,
 * its chapters and how far they are in it.
 *
 * @param work - The library's record, or null when the book is not held.
 * @param canListen - Whether the viewer has a library user to play as.
 * @returns The edition's manifest; null until read, or when none is here.
 */
export function useBookListening(
  work: WorkDetail | null,
  canListen: boolean,
): PlaybackManifest | null {
  const editions = work && canListen ? audioEditions(work).map((e) => e.id) : [];
  const key = editions.join(" ");
  const [read, setRead] = useState<{ key: string; manifest: PlaybackManifest } | null>(null);
  useEffect(() => {
    if (!work || !key) return;
    let cancelled = false;
    void (async () => {
      try {
        // Only a choice between editions needs the history.
        const recent = key.includes(" ")
          ? (await fetchPlaybackProgress({ limit: 50, includeFinished: true })).items
          : [];
        const edition = playableEdition(work, recent);
        if (!edition || cancelled) return;
        const manifest = await fetchPlaybackManifest(edition.id);
        if (!cancelled) setRead({ key, manifest });
      } catch {
        // The page offers Play without the place or the chapters.
      }
    })();
    return () => {
      cancelled = true;
    };
    // The same editions read the same; a new object of the same work is no reason.
    // oxlint-disable-next-line react/exhaustive-deps
  }, [key]);
  const manifest = read && read.key === key ? read.manifest : null;

  // While the player holds the edition it knows the place better than the
  // read did. Once it lets go, its last place stands until the stored one
  // is read again, which waits for the player's last report.
  const [left, setLeft] = useState<{ edition: string; place: number } | null>(null);
  const edition = manifest?.edition_id ?? null;
  const loaded = useLoadedEdition() === edition && edition !== null;
  useEffect(() => {
    if (!loaded || !edition) return;
    const player = webPlayer();
    let place = player.state.positionMs;
    const stop = player.subscribe(() => {
      if (player.state.target?.editionId === edition) place = player.state.positionMs;
    });
    return () => {
      stop();
      setLeft({ edition, place });
    };
  }, [loaded, edition]);
  useEffect(() => {
    if (!left) return;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void fetchPlaybackManifest(left.edition)
        .then((fresh) => {
          if (cancelled) return;
          setRead((was) =>
            was?.manifest.edition_id === left.edition ? { ...was, manifest: fresh } : was,
          );
          setLeft(null);
        })
        .catch(() => {
          // The place the player left stands.
        });
    }, CLOSE_WAIT_MS);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [left]);
  return useMemo(
    () =>
      manifest && left?.edition === manifest.edition_id
        ? { ...manifest, progress: progressAt(manifest, left.place) }
        : manifest,
    [manifest, left],
  );
}
