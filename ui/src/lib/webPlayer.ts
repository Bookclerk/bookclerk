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
  fetchPlaybackManifest,
  fetchPlaybackProgress,
  openPlaybackSession,
  putPlaybackProgress,
  syncPlaybackSession,
} from "@/lib/playback";
import { Player, type PlayerState } from "@/lib/player";
import { audioEditions, playableEdition, targetFor } from "@/lib/playTarget";
import { pauseBookFor } from "@/lib/sample";
import { SamplePlayer, type SampleState } from "@/lib/samplePlayer";

/** Where the chosen speed is kept between visits. */
const SPEED_KEY = "bookclerk.player.speed";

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
  const large = coverSrc(coverPath, 360);
  return [
    ...(small ? [{ src: small, sizes: "128x128" }] : []),
    ...(large ? [{ src: large, sizes: "360x360" }] : []),
  ];
}

/** The page's player, made on first use. */
let shared: Player | null = null;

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
    open: (editionId) => openPlaybackSession(editionId, name),
    sync: syncPlaybackSession,
    close: closePlaybackSession,
    addBookmark,
    deleteBookmark,
    setProgress: putPlaybackProgress,
    probe: native ? (path) => nativeProbe(native, path) : probe,
    now: () => performance.now(),
    wait: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    loadSpeed: () => {
      try {
        return window.localStorage.getItem(SPEED_KEY);
      } catch {
        return null;
      }
    },
    saveSpeed: (speed) => {
      try {
        window.localStorage.setItem(SPEED_KEY, String(speed));
      } catch {
        // Storage is off: the speed lasts for this visit.
      }
    },
  });
  const sample = new SamplePlayer({
    audio: () => {
      const audio = new Audio();
      audio.preload = "auto";
      return audio;
    },
    pauseBook: () => pauseBookFor(player),
    probeLength: probeAudioLength,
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
      return player.retire();
    },
    () => player.readmit(),
  );
  shared = player;
  sharedSample = sample;
  return player;
}

/** How long a length probe waits for the daemon to keep a sample. */
const PROBE_TIMEOUT_MS = 120_000;

/**
 * Reads the length of the audio at `url` with an element of its own that
 * loads only the metadata, then unloads it.
 *
 * @param url - Same-origin URL of the audio.
 * @returns The length in seconds, or `null` when the element reported
 *   none (an error, a length-less answer, or no answer in time).
 */
export function probeAudioLength(url: string): Promise<number | null> {
  return new Promise((resolve) => {
    const probe = new Audio();
    probe.preload = "metadata";
    let done = false;
    const finish = (seconds: number | null) => {
      if (done) return;
      done = true;
      window.clearTimeout(timer);
      probe.removeAttribute("src");
      probe.load();
      resolve(seconds);
    };
    const timer = window.setTimeout(() => finish(null), PROBE_TIMEOUT_MS);
    probe.addEventListener(
      "loadedmetadata",
      () => finish(Number.isFinite(probe.duration) && probe.duration > 0 ? probe.duration : null),
      { once: true },
    );
    probe.addEventListener("error", () => finish(null), { once: true });
    probe.src = url;
  });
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

/**
 * Plays a work: the acquired audio edition the listener was last in, else
 * the first one.
 *
 * @param workId - The work.
 * @param known - The work's detail, when the caller already read it.
 * @returns `null` once playback was asked for; words for the listener
 *   when the work has no audio on this server.
 */
export async function playWork(workId: string, known?: WorkDetail | null): Promise<string | null> {
  const player = webPlayer();
  const latest = player.claim();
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
    if (!latest()) return null;
    throw err;
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  const recent =
    audioEditions(work).length > 1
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
  if (!latest()) return null;
  const edition = playableEdition(work, recent);
  if (!edition) return `No audio of “${work.title}” is on this server yet.`;
  void player.play(targetFor(work, edition));
  return null;
}
