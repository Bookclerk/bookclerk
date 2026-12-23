import { useEffect, useState } from "react";
import type { WorkDetail } from "@/lib/api";
import { audioEditions, playableEdition } from "@/lib/playTarget";
import {
  fetchPlaybackManifest,
  fetchPlaybackProgress,
  type PlaybackManifest,
} from "@/lib/playback";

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
  return read && read.key === key ? read.manifest : null;
}
