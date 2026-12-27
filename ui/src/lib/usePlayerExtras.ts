/**
 * Loads what the players show around the book, and keeps it current.
 *
 * @module
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  createWishlistItem,
  fetchSeriesPage,
  fetchWorkEntities,
  type WorkEntities,
} from "@/lib/api";
import { useOpenBook } from "@/lib/bookNav";
import { bookFromPath, sameBook } from "@/lib/bookRoute";
import { useOpenEntity } from "@/lib/entityNav";
import { useLiveRefresh } from "@/lib/live";
import {
  fetchEditionPatrons,
  fetchHeardPlaces,
  shareMyPlaces,
  type EditionPatrons,
  type HeardPlace,
} from "@/lib/playback";
import type { PlayTarget } from "@/lib/player";
import { closePlayer, leavePlayer } from "@/lib/playerAddress";
import {
  bestOffer,
  nextInSeries,
  wishFrom,
  type NextInSeries,
  type PlayerActions,
  type PlayerExtras,
} from "@/lib/playerExtras";
import { findPressedSample, findSample } from "@/lib/sample";
import { upNext, useUpNext } from "@/lib/upNext";
import { playWork, webPlayer, webSamplePlayer } from "@/lib/webPlayer";

/**
 * Milliseconds between two reads that a change elsewhere asked for: every
 * position report, this player's own included, announces one.
 */
const READ_EVERY_MS = 30_000;

/** What was read for one book, so an answer for the last one is not shown. */
interface Loaded {
  /** The edition and language it was read for. */
  key: string;
  /** The other patrons; `null` when unreadable. */
  patrons: EditionPatrons | null;
  /** Where the listener stopped before. */
  heard: HeardPlace[];
}

/** What was read for one work. */
interface Around {
  /** The work. */
  workId: string;
  /** Its series and people. */
  names: WorkEntities | null;
  /** The next book of the series. */
  next: NextInSeries | null;
}

/**
 * The patrons, Up next, the next in the series and the history of the book
 * that is loaded, with the commands their lists give.
 *
 * @param target - The book; `null` with none.
 * @param language - The language that plays, when there is a choice.
 * @param playing - Whether it plays now.
 * @returns What the players show, and what they can ask for.
 */
export function usePlayerExtras(
  target: PlayTarget | null,
  language: string | null,
  playing: boolean,
): { extras: PlayerExtras; actions: PlayerActions } {
  const openEntity = useOpenEntity();
  const openBook = useOpenBook();
  const queue = useUpNext();
  const editionId = target?.editionId ?? null;
  const workId = target?.workId ?? null;
  const key = `${editionId ?? ""}|${language ?? ""}`;
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [around, setAround] = useState<Around | null>(null);
  const [today, setToday] = useState(() => Date.now());
  const wantedKey = useRef(key);
  const readAt = useRef(0);
  const waiting = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const read = useCallback(async () => {
    if (editionId === null) return;
    clearTimeout(waiting.current);
    waiting.current = undefined;
    readAt.current = Date.now();
    void upNext.refresh();
    const [patrons, heard] = await Promise.all([
      fetchEditionPatrons(editionId, language).catch(() => null),
      fetchHeardPlaces(editionId, language).catch(() => []),
    ]);
    if (wantedKey.current !== key) return;
    setToday(Date.now());
    setLoaded({ key, patrons, heard });
  }, [editionId, language, key]);

  useEffect(() => {
    wantedKey.current = key;
    // The first read of a book, after the render that shows it.
    const timer = setTimeout(() => void read(), 0);
    return () => {
      clearTimeout(timer);
      clearTimeout(waiting.current);
      waiting.current = undefined;
    };
  }, [key, read]);

  useLiveRefresh(
    ["playback"],
    () => {
      if (waiting.current !== undefined) return;
      const wait = Math.max(0, readAt.current + READ_EVERY_MS - Date.now());
      waiting.current = setTimeout(() => void read(), wait);
    },
    { pollMs: 60_000, enabled: editionId !== null },
  );

  useEffect(() => {
    if (workId === null) return;
    let live = true;
    void (async () => {
      const names = await fetchWorkEntities(workId).catch(() => null);
      if (!live) return;
      setAround({ workId, names, next: null });
      const series = names?.series[0];
      if (!series) return;
      const page = await fetchSeriesPage(series.id).catch(() => null);
      if (live && page) setAround({ workId, names, next: nextInSeries(page, workId) });
    })();
    return () => {
      live = false;
    };
  }, [workId]);

  // A book that starts here has had its turn, however it was started. Only
  // once: put up next again later, here or on another device, it stays.
  const hadTurn = useRef<string | null>(null);
  useEffect(() => {
    if (workId === null) hadTurn.current = null;
    if (workId === null || !playing || hadTurn.current === workId) return;
    hadTurn.current = workId;
    void upNext.remove(workId).catch(() => {});
  }, [workId, playing]);

  // Somebody else's list is not this one's, after a sign-out.
  useEffect(() => () => upNext.forget(), []);

  const now = loaded?.key === key ? loaded : null;
  const near = around?.workId === workId ? around : null;
  const extras = useMemo<PlayerExtras>(
    () => ({
      patrons: now?.patrons ?? null,
      upNext: queue,
      nextInSeries: near?.next ?? null,
      heard: now?.heard ?? [],
      series: near?.names?.series[0] ?? null,
      author: near?.names?.authors[0] ?? null,
      today,
    }),
    [now, near, queue, today],
  );

  const actions = useMemo<PlayerActions>(() => {
    const wish = async (next: NextInSeries) => {
      if (!next.card) return;
      await createWishlistItem(wishFrom(next.card));
      setAround((before) =>
        before?.next?.workId === next.workId
          ? { ...before, next: { ...before.next, wished: true } }
          : before,
      );
    };
    return {
      playNow: async (id) => {
        const refusal = await playWork(id);
        if (refusal) throw new Error(refusal);
      },
      playNext: (id) => upNext.playNext(id),
      move: (id, to) => upNext.move(id, to),
      remove: (id) => upNext.remove(id),
      sample: async (next) => {
        const { card } = next;
        const query = {
          title: next.title,
          authors: card?.authors,
          asin: card?.asin,
          isbn: card?.isbn,
          store_editions: card?.store_editions ?? [],
        };
        const sample = await findPressedSample(webPlayer(), () => findSample(null, query));
        if (sample === "overtaken") return;
        if (!sample) throw new Error(`There is no sample of ${next.title}.`);
        webSamplePlayer().play({
          key: `player-next:${next.workId}`,
          title: next.title,
          authors: card?.authors ?? null,
          narrators: card?.narrators ?? null,
          book: { work: next.workId },
          coverPath: next.coverPath,
          sample,
          offer: {
            price: bestOffer(card?.purchase_hints ?? []),
            wished: next.wished,
            wish: () => wish(next),
          },
        });
      },
      wish,
      shareMyPlace: async (on) => {
        await shareMyPlaces(on);
        await read();
      },
      openEntity: (kind, id) => {
        leavePlayer();
        openEntity({ kind, id });
      },
      openBook: (book, seed) => {
        // Its page may be the one under the player.
        const shown = bookFromPath(window.location.pathname);
        if (shown && sameBook(shown, book)) {
          closePlayer();
          return;
        }
        leavePlayer();
        openBook(book, seed);
      },
    };
  }, [openBook, openEntity, read]);

  return { extras, actions };
}
