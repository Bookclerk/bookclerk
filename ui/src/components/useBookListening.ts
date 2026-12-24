import { useEffect, useMemo, useState } from "react";
import type { WorkDetail } from "@/lib/api";
import { audioEditions, playableEdition } from "@/lib/playTarget";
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
  // Where the player let one of the editions go, until the stored place is in.
  const [left, setLeft] = useState<{ key: string; edition: string; place: number } | null>(null);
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
        // One read after the player let the book go is newer than this.
        if (!cancelled) setRead((was) => (was?.key === key ? was : { key, manifest }));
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

  // While the player holds an edition it knows the place better than the
  // read did, also when it started before the read was in.
  const loaded = useLoadedEdition();
  const mine = loaded !== null && editions.includes(loaded) ? loaded : null;
  const readEdition = read && read.key === key ? read.manifest.edition_id : null;
  // The history can name another edition than the one that plays: the page
  // follows the player.
  useEffect(() => {
    if (mine === null || readEdition === null || readEdition === mine) return;
    let cancelled = false;
    void fetchPlaybackManifest(mine)
      .then((manifest) => {
        if (!cancelled) setRead({ key, manifest });
      })
      .catch(() => {
        // The edition read first stands.
      });
    return () => {
      cancelled = true;
    };
  }, [mine, key, readEdition]);
  useEffect(() => {
    if (mine === null) return;
    const player = webPlayer();
    let place = player.state.positionMs;
    const stop = player.subscribe(() => {
      if (player.state.target?.editionId === mine) place = player.state.positionMs;
    });
    return () => {
      stop();
      setLeft({ key, edition: mine, place });
    };
  }, [mine, key]);
  // Once it lets go, its last place stands until the server has the
  // player's last report and the stored one is read again.
  useEffect(() => {
    if (!left) return;
    let cancelled = false;
    void webPlayer()
      .settled()
      .then(() => fetchPlaybackManifest(left.edition))
      .then((manifest) => {
        if (cancelled) return;
        setRead({ key: left.key, manifest });
        setLeft(null);
      })
      .catch(() => {
        // The place the player left stands.
      });
    return () => {
      cancelled = true;
    };
  }, [left]);

  const manifest = read && read.key === key ? read.manifest : null;
  return useMemo(
    () =>
      manifest && left?.edition === manifest.edition_id
        ? { ...manifest, progress: progressAt(manifest, left.place) }
        : manifest,
    [manifest, left],
  );
}
