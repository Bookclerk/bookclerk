/**
 * The page's one {@link Player}, wired to the daemon's routes and the
 * browser, and its React binding.
 *
 * @module
 */
import { useSyncExternalStore } from "react";
import { beforeSignOut, coverSrc, fetchWork, type WorkDetail } from "@/lib/api";
import { isDesktopWindow } from "@/lib/desktop";
import { tauriBridge } from "@/lib/desktopLive";
import {
  bindMediaSession,
  type MediaDescription,
  type MediaSessionLike,
  type MediaSource,
  type MediaSourceState,
} from "@/lib/mediaSession";
import { NativeAudio, NativeBridge, NativeMediaSession, nativeProbe } from "@/lib/nativePlayer";
import {
  addBookmark,
  closePlaybackSession,
  deleteBookmark,
  editBookmark,
  fetchCaptions,
  fetchPlaybackManifest,
  fetchPlaybackProgress,
  openPlaybackSession,
  putPlaybackProgress,
  syncPlaybackSession,
} from "@/lib/playback";
import { Player, type PlayTarget, type PlayerState } from "@/lib/player";
import { audioEditions, playableEdition, targetFor } from "@/lib/playTarget";
import { pauseBookFor } from "@/lib/sample";
import { SamplePlayer, type SampleState } from "@/lib/samplePlayer";
import { upNext } from "@/lib/upNext";

/** Where the chosen speed is kept between visits. */
const SPEED_KEY = "bookclerk.player.speed";

/** Where the chosen loudness is kept between visits. */
const VOLUME_KEY = "bookclerk.player.volume";

/** Where the choice of captions (`on` or `off`) is kept between visits. */
const CAPTIONS_KEY = "bookclerk.player.captions";

/**
 * Reads a value kept in this browser.
 *
 * @param key - Its name.
 * @returns The text; `null` when there is none or storage is off.
 */
function kept(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

/**
 * Keeps a value in this browser. With storage off it lasts for this visit.
 *
 * @param key - Its name.
 * @param value - The value.
 */
function keep(key: string, value: number | string): void {
  try {
    window.localStorage.setItem(key, String(value));
  } catch {
    // The player still has it.
  }
}

/**
 * A short name for this browser, shown in a listener's play history.
 *
 * @param userAgent - `navigator.userAgent`.
 * @returns Such as `Web (Firefox)`; `Web` when the browser is not recognized.
 */
export function playerName(userAgent: string): string {
  // Order matters: Edge and Opera also say Chrome, Chrome also says Safari.
  const known: [RegExp, string][] = [
    [/Edg\//, "Edge"],
    [/OPR\//, "Opera"],
    [/Firefox\//, "Firefox"],
    [/Chrome\//, "Chrome"],
    [/Safari\//, "Safari"],
  ];
  const match = known.find(([pattern]) => pattern.test(userAgent));
  return match ? `Web (${match[1]})` : "Web";
}

/** How long a track's metadata may take to arrive, in milliseconds. */
const PROBE_WAIT_MS = 15_000;

/**
 * How long Play waits for the listener's history to pick between several
 * editions of a work, in milliseconds.
 */
export const HISTORY_WAIT_MS = 2000;

/**
 * Reads a track's length from its stream's metadata.
 *
 * @param path - The track's stream path.
 * @returns Its length in milliseconds.
 */
function probe(path: string): Promise<number> {
  return new Promise((resolve, reject) => {
    const audio = new Audio();
    audio.preload = "metadata";
    const onMetadata = () => {
      const ms = audio.duration * 1000;
      done(() => (Number.isFinite(ms) ? resolve(ms) : reject(new Error("unknown length"))));
    };
    const onError = () => done(() => reject(new Error("unreadable track")));
    // A stream that stalls sends neither event.
    const timer = setTimeout(
      () => done(() => reject(new Error("the track did not answer"))),
      PROBE_WAIT_MS,
    );
    const done = (settle: () => void) => {
      clearTimeout(timer);
      audio.removeEventListener("loadedmetadata", onMetadata);
      audio.removeEventListener("error", onError);
      audio.removeAttribute("src");
      audio.load();
      settle();
    };
    audio.addEventListener("loadedmetadata", onMetadata);
    audio.addEventListener("error", onError);
    audio.src = path;
  });
}

/**
 * The cover images the OS media panel may show for a cover path.
 *
 * @param coverPath - A same-origin `cover_path`.
 * @returns Artwork entries; empty without a cover.
 */
export function coverArtwork(coverPath: string | null): MediaDescription["artwork"] {
  const small = coverSrc(coverPath, 128);
  const large = coverSrc(coverPath, 720);
  return [
    ...(small ? [{ src: small, sizes: "128x128" }] : []),
    ...(large ? [{ src: large, sizes: "720x720" }] : []),
  ];
}

/** The page's player, made on first use. */
let shared: Player | null = null;

/** Told when a book played to its end; see {@link whenBookEnds}. */
let endedListener: ((target: PlayTarget) => void) | null = null;

/**
 * Sets who is told when a book played to its end by itself: what plays the
 * next book in Up next.
 *
 * @param listener - The one to tell; replaces the one before.
 */
export function whenBookEnds(listener: (target: PlayTarget) => void): void {
  endedListener = listener;
}

/**
 * The page's player. The first call makes it and binds the browser's
 * Media Session and the page's departure to it.
 *
 * In the desktop window it drives the window's own player instead of an
 * audio element (see {@link NativeAudio}), and shows the book in the
 * system's media controls through the window rather than the webview.
 *
 * @returns The player.
 */
export function webPlayer(): Player {
  if (shared) return shared;
  const bridge = isDesktopWindow() ? tauriBridge() : null;
  const native = bridge ? new NativeBridge(bridge) : null;
  const name = native ? "Desktop" : playerName(navigator.userAgent);
  const player = new Player({
    audio: () => {
      if (native) return new NativeAudio(native);
      const audio = new Audio();
      audio.preload = "auto";
      return audio;
    },
    manifest: fetchPlaybackManifest,
    open: (editionId, language) =>
      openPlaybackSession(editionId, name, language, navigator.languages ?? []),
    sync: syncPlaybackSession,
    close: closePlaybackSession,
    addBookmark,
    deleteBookmark,
    editBookmark,
    setProgress: putPlaybackProgress,
    probe: native ? (path) => nativeProbe(native, path) : probe,
    now: () => performance.now(),
    wait: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    today: () => Date.now(),
    ended: (target) => endedListener?.(target),
    // The window's own player leaves the loudness to the system.
    hasVolume: native === null,
    loadSpeed: () => kept(SPEED_KEY),
    saveSpeed: (speed) => keep(SPEED_KEY, speed),
    loadVolume: () => kept(VOLUME_KEY),
    saveVolume: (volume) => keep(VOLUME_KEY, volume),
    captions: fetchCaptions,
    loadCaptions: () => kept(CAPTIONS_KEY),
    saveCaptions: (on) => keep(CAPTIONS_KEY, on ? "on" : "off"),
  });
  const sample = new SamplePlayer({
    audio: () => {
      const audio = new Audio();
      audio.preload = "auto";
      return audio;
    },
    pauseBook: () => pauseBookFor(player),
  });
  // The bar holds one recording at a time: starting the book (its button,
  // a media key, Continue listening) puts the sample away.
  player.subscribe(stopSampleWhenBookStarts(player, sample));
  if (native) {
    // The window's controls take the description itself and show no cover yet.
    const session = new NativeMediaSession(native);
    followBarInSession(player, sample, (source, describe) =>
      bindMediaSession(source, session, describe, () => []),
    );
  } else {
    const session = (navigator as { mediaSession?: MediaSessionLike }).mediaSession;
    followBarInSession(player, sample, (source, describe) =>
      bindMediaSession(
        source,
        session,
        (description) => new MediaMetadata(describe(description)),
        coverArtwork,
      ),
    );
  }
  // The last report must outlive the page, so it goes out as a keepalive
  // request when the page is hidden for good.
  window.addEventListener("pagehide", () => void player.stop(true));
  // Signing out revokes the session the close needs, so close first, and
  // start nothing until the identity has changed.
  beforeSignOut(
    () => {
      sample.stop();
      upNext.forget();
      return player.retire();
    },
    () => {
      // Whatever was pressed while the identity changed.
      upNext.forget();
      player.readmit();
    },
  );
  shared = player;
  sharedSample = sample;
  return player;
}

/**
 * A book player listener that stops the sample when the book starts: when
 * its status moves into playing or loading from anything else. Changes
 * while the book is already playing (a position tick before a pause the
 * sample asked for lands) leave the sample alone.
 *
 * @param book - The book player.
 * @param sample - The sample player.
 * @returns The listener.
 */
export function stopSampleWhenBookStarts(
  book: { readonly state: { status: MediaSourceState["status"] } },
  sample: Pick<SamplePlayer, "state" | "stop">,
): () => void {
  const starting = (status: MediaSourceState["status"]) =>
    status === "playing" || status === "loading";
  let was = starting(book.state.status);
  return () => {
    const now = starting(book.state.status);
    if (now && !was && sample.state.target) sample.stop();
    was = now;
  };
}

/**
 * Keeps the system's media controls on whatever the player bar shows: the
 * sample while one is loaded, else the book. Switching unbinds the one and
 * binds the other, so the media keys always reach what is on screen.
 *
 * @param book - The book player.
 * @param sample - The sample player.
 * @param bind - Binds one of them to the session, with how to describe
 *   what it plays; returns its unbinding.
 */
export function followBarInSession(
  book: MediaSource,
  sample: SamplePlayer,
  bind: (
    source: MediaSource,
    describe: (description: MediaDescription) => MediaDescription,
  ) => () => void,
): void {
  let bound: MediaSource | null = null;
  let unbind = () => {};
  const update = () => {
    const wanted: MediaSource = sample.state.target ? sample : book;
    if (wanted === bound) return;
    unbind();
    bound = wanted;
    unbind = bind(
      wanted,
      wanted === sample
        ? (description) => ({ ...description, title: `${description.title} (sample)` })
        : (description) => description,
    );
  };
  sample.subscribe(update);
  update();
}

/** The page's sample player, made with the book player. */
let sharedSample: SamplePlayer | null = null;

/**
 * The page's sample player, which plays a title's preview in the player
 * bar. Made, with the book player, on first use.
 *
 * @returns The sample player.
 */
export function webSamplePlayer(): SamplePlayer {
  if (!sharedSample) webPlayer();
  // `webPlayer` always makes both.
  return sharedSample as SamplePlayer;
}

/**
 * The sample player's state, re-rendering the caller when it changes.
 *
 * @returns The current state.
 */
export function useSampleState(): SampleState {
  const sample = webSamplePlayer();
  return useSyncExternalStore(sample.subscribe, () => sample.state);
}

/**
 * The player's state, re-rendering the caller when it changes.
 *
 * @returns The current state.
 */
export function usePlayerState(): PlayerState {
  const player = webPlayer();
  return useSyncExternalStore(player.subscribe, () => player.state);
}

/** How a request to play a work ended. */
export type StartedWork =
  /** Playback was asked for. */
  | { outcome: "started" }
  /** The listener chose something else meanwhile. */
  | { outcome: "overtaken" }
  /** The work or the edition asked for has no audio here; `words` say so. */
  | { outcome: "refused"; words: string };

/**
 * Which edition the player holds, re-rendering the caller only when that
 * changes, not as the position moves.
 *
 * @returns The edition's id, or null with nothing loaded.
 */
export function useLoadedEdition(): string | null {
  const player = webPlayer();
  return useSyncExternalStore(player.subscribe, () => player.state.target?.editionId ?? null);
}

/**
 * Plays a work: the acquired audio edition the listener was last in, else
 * the first one.
 *
 * @param workId - The work.
 * @param known - The work's detail, when the caller already read it.
 * @param editionId - The only edition to play, for a listener who asked for
 *   one recording; no other is played in its place.
 * @returns `null` once playback was asked for, or when the listener chose
 *   something else meanwhile; words for the listener when the work, or the
 *   edition asked for, has no audio on this server.
 */
export async function playWork(
  workId: string,
  known?: WorkDetail | null,
  editionId?: string | null,
): Promise<string | null> {
  const latest = webPlayer().claim();
  try {
    const started = await startWork(workId, latest, known, editionId);
    return started.outcome === "refused" ? started.words : null;
  } finally {
    // Started or overtaken, the claim is no longer the latest.
    webPlayer().drop(latest);
  }
}

/**
 * As {@link playWork}, under a claim the caller took earlier.
 *
 * @param workId - The work.
 * @param latest - What {@link Player.claim} returned.
 * @param known - The work's detail, when the caller already read it.
 * @param editionId - The only edition to play, for a listener who asked for
 *   one recording; no other is played in its place.
 * @returns How it ended.
 */
export async function startWork(
  workId: string,
  latest: () => boolean,
  known?: WorkDetail | null,
  editionId?: string | null,
): Promise<StartedWork> {
  const player = webPlayer();
  // Only a preference between editions, read alongside the work: a read
  // that fails or is slow means the first edition.
  const history = fetchPlaybackProgress({ limit: 50, includeFinished: true })
    .then((page) => page.items)
    .catch(() => []);
  let work: WorkDetail;
  try {
    work = known ?? (await fetchWork(workId));
  } catch (err) {
    // A failure of a choice the listener has since replaced is not shown.
    if (!latest()) return { outcome: "overtaken" };
    throw err;
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  const recent =
    !editionId && audioEditions(work).length > 1
      ? await Promise.race([
          history,
          new Promise<[]>((resolve) => {
            timer = setTimeout(() => resolve([]), HISTORY_WAIT_MS);
          }),
        ])
      : [];
  clearTimeout(timer);
  // The listener chose, started or stopped another book while this one
  // was being read: that later choice stands, and nothing is said of this.
  if (!latest()) return { outcome: "overtaken" };
  const edition = editionId
    ? audioEditions(work).find(({ id }) => id === editionId)
    : playableEdition(work, recent);
  if (!edition) {
    const words = editionId
      ? `This recording of “${work.title}” is no longer on this server.`
      : `No audio of “${work.title}” is on this server yet.`;
    return { outcome: "refused", words };
  }
  void player.play(targetFor(work, edition));
  return { outcome: "started" };
}
