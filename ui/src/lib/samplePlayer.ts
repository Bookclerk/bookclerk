/**
 * The sample engine: plays a title's short preview through the page's
 * player bar, so it carries on while the patron moves between screens.
 *
 * It is kept apart from the book {@link Player} on purpose. A sample opens
 * no play session, reports no position, keeps no bookmark and never
 * reaches recommendations (see the book samples ADR), so it has its own
 * audio element and its own small state. The bar shows whichever of the
 * two is in use: starting a sample pauses the book, and starting the book
 * stops the sample.
 *
 * A sample not yet kept by the daemon streams as it is cut, with no
 * length (the element reports an infinite duration). The engine then asks
 * for the sample once more through {@link SampleDeps.probeLength}: that
 * request waits until the daemon has kept the whole sample, so it answers
 * with a length, which the bar's timeline uses until the element learns
 * its own. A seek the streaming element cannot make (a browser that seeks
 * a length-less stream only within what it holds) moves to that kept copy.
 *
 * The engine knows nothing of React; tests drive it with a fake audio
 * element.
 *
 * @module
 */
import type { FoundSample } from "@/lib/sample";

/** What the sample engine needs of an audio element (an `HTMLAudioElement` has it). */
export interface SampleAudio {
  /** The sample's URL; empty with nothing loaded. */
  src: string;
  /** Seconds from the start of the sample. */
  currentTime: number;
  /** The sample's length in seconds; `NaN` or `Infinity` until known. */
  readonly duration: number;
  /** The time ranges the element can seek to now. */
  readonly seekable: SeekableRanges;
  /** Set once the element failed to load or decode its source. */
  readonly error: unknown;
  /** True once playback reached the end of the sample. */
  readonly ended: boolean;
  /** Starts playback. */
  play(): Promise<void>;
  /** Pauses playback. */
  pause(): void;
  /** Reloads the element, which drops a source that was removed. */
  load(): void;
  /** Removes an attribute; used to unload the source. */
  removeAttribute(name: string): void;
  /** Listens for a media event. */
  addEventListener(type: string, listener: () => void): void;
}

/** The part of `TimeRanges` the engine reads. */
export interface SeekableRanges {
  /** How many ranges there are. */
  readonly length: number;
  /**
   * Where a range starts.
   *
   * @param index - The range, from 0.
   * @returns Seconds.
   */
  start(index: number): number;
  /**
   * Where a range ends.
   *
   * @param index - The range, from 0.
   * @returns Seconds.
   */
  end(index: number): number;
}

/** What the engine uses of the page. */
export interface SampleDeps {
  /**
   * Makes the audio element. Called once, on the first sample.
   *
   * @returns The element samples play through.
   */
  audio(): SampleAudio;
  /** Pauses the book player, so a sample never plays over a book. */
  pauseBook(): void;
  /**
   * Asks for the sample at `url` once more and reads its length, for a
   * sample the element plays without one (still being cut). The request
   * waits until the daemon has kept the sample.
   *
   * @param url - The {@link keptUrl} of the sample.
   * @returns Its length in seconds, or `null` when none could be read.
   */
  probeLength(url: string): Promise<number | null>;
}

/**
 * The URL that asks for a sample again, as a request of its own: the
 * browser shares a media request between elements that load the same URL,
 * and the playing one has no length while the sample is being cut. The
 * daemon ignores the query and answers the sample it kept, whole, with its
 * length and byte ranges.
 *
 * @param url - The sample's same-origin URL.
 * @returns The same sample under a URL of its own.
 */
export function keptUrl(url: string): string {
  return `${url}${url.includes("?") ? "&" : "?"}kept=1`;
}

/**
 * Whether `ranges` holds the time `seconds`.
 *
 * @param ranges - The element's seekable ranges.
 * @param seconds - The time to seek to.
 * @returns True when a seek there can be made now.
 */
function covers(ranges: SeekableRanges, seconds: number): boolean {
  for (let index = 0; index < ranges.length; index += 1) {
    if (seconds >= ranges.start(index) && seconds <= ranges.end(index)) return true;
  }
  return false;
}

/** A sample to play, and the title it previews. */
export interface SampleTarget {
  /**
   * Which title's control asked for it. A control shows itself as playing
   * only while the loaded sample carries its key.
   */
  key: string;
  /** The title's name. */
  title: string;
  /** Its authors, when known. */
  authors: string | null;
  /** Same-origin cover path (`cover_path`), when known. */
  coverPath: string | null;
  /** The audio to play first. */
  sample: FoundSample;
  /**
   * The storefront sample to try once when a held edition's sample cannot
   * be played; resolves to `null` when no store offers one.
   */
  fallback?: () => Promise<FoundSample | null>;
}

/** The engine's state, replaced (never mutated) on every change. */
export interface SampleState {
  /** `idle` with nothing loaded; `error` keeps the target and a message. */
  status: "idle" | "loading" | "playing" | "paused" | "error";
  /** What is loaded. */
  target: SampleTarget | null;
  /** Position in the sample, in milliseconds. */
  positionMs: number;
  /** The sample's length; `null` while unknown (it may still be cut). */
  durationMs: number | null;
  /** What went wrong, in words for the listener. */
  error: string | null;
}

/** Words shown when no sample could be played. */
export const SAMPLE_ERROR = "The sample could not be played.";

/** The state with nothing loaded. */
const IDLE: SampleState = {
  status: "idle",
  target: null,
  positionMs: 0,
  durationMs: null,
  error: null,
};

/**
 * A length in seconds as milliseconds, or `null` when the element does not
 * know it yet (a sample still being cut reports `Infinity`).
 *
 * @param seconds - The element's `duration`.
 * @returns Milliseconds, or `null`.
 */
function lengthMs(seconds: number): number | null {
  return Number.isFinite(seconds) && seconds > 0 ? seconds * 1000 : null;
}

/** The sample engine. One per page. */
export class SamplePlayer {
  /** Current state. */
  state: SampleState = IDLE;
  /** The page's facilities. */
  private readonly deps: SampleDeps;
  /** The audio element; made on the first sample. */
  private audio: SampleAudio | null = null;
  /** State listeners. */
  private readonly listeners = new Set<() => void>();
  /** The sample the element holds. */
  private current: FoundSample | null = null;
  /** True once the loaded target's store fallback was tried. */
  private fellBack = false;
  /**
   * The audio failed while it was playing what had already arrived (a
   * streamed sample whose connection dropped): the error is shown once
   * playback runs out, not while the listener still hears it.
   */
  private failedWhilePlaying = false;
  /** True while the playing element waits for more audio to arrive. */
  private starved = false;
  /**
   * True while the listener wants the sample playing: set by play and
   * resume, cleared by pause. A fallback loaded after a pause stays paused.
   */
  private wantPlay = false;
  /** Counts loads, so a fallback answered after a later choice is dropped. */
  private generation = 0;
  /**
   * The loaded sample's length in milliseconds as the kept copy reported
   * it, while the element knows none; `null` before that answer.
   */
  private probedMs: number | null = null;
  /** True once the loaded sample's length was asked for. */
  private probing = false;
  /**
   * Where to go once the kept copy is loaded, in milliseconds: set while
   * the element moves from the stream to the kept copy for a seek.
   */
  private pendingSeekMs: number | null = null;

  /**
   * @param deps - The page's facilities.
   */
  constructor(deps: SampleDeps) {
    this.deps = deps;
  }

  /**
   * Listens for state changes.
   *
   * @param listener - Called after each change.
   * @returns Stops listening.
   */
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  /**
   * Replaces part of the state and tells the listeners.
   *
   * @param patch - The fields to change.
   */
  private set(patch: Partial<SampleState>): void {
    this.state = { ...this.state, ...patch };
    for (const listener of this.listeners) listener();
  }

  /**
   * The audio element, made and wired on first use.
   *
   * @returns The element.
   */
  private element(): SampleAudio {
    if (this.audio) return this.audio;
    const audio = this.deps.audio();
    audio.addEventListener("loadedmetadata", () => this.onMetadata());
    audio.addEventListener("durationchange", () => this.onLength());
    audio.addEventListener("timeupdate", () => this.onTime());
    audio.addEventListener("playing", () => this.onPlaying());
    audio.addEventListener("pause", () => this.onPaused());
    audio.addEventListener("ended", () => this.onEnded());
    audio.addEventListener("error", () => void this.onError());
    audio.addEventListener("waiting", () => this.onWaiting());
    this.audio = audio;
    return audio;
  }

  /**
   * Plays `target` from its start, replacing any sample loaded before. The
   * book is paused first.
   *
   * @param target - The sample and the title it previews.
   */
  play(target: SampleTarget): void {
    this.generation += 1;
    this.fellBack = false;
    this.wantPlay = true;
    this.set({ ...IDLE, target });
    this.load(target.sample);
  }

  /**
   * Loads `sample` into the element and starts it, unless the listener
   * paused meanwhile (a fallback answered after a pause).
   *
   * @param sample - The audio to play.
   */
  private load(sample: FoundSample): void {
    const audio = this.element();
    this.current = sample;
    this.failedWhilePlaying = false;
    this.starved = false;
    this.probedMs = null;
    this.probing = false;
    this.pendingSeekMs = null;
    const play = this.wantPlay;
    this.set({
      status: play ? "loading" : "paused",
      positionMs: 0,
      durationMs: null,
      error: null,
    });
    audio.src = sample.url;
    if (!play) return;
    this.deps.pauseBook();
    this.start();
  }

  /** Asks the element to play, settling on paused when the browser refuses. */
  private start(): void {
    const audio = this.audio;
    if (!audio) return;
    const generation = this.generation;
    audio.play().catch(() => {
      // A source that cannot play raises `error` too, which is handled
      // there; a blocked autoplay leaves the sample paused.
      if (generation === this.generation && !audio.error && this.state.target) {
        this.set({ status: "paused" });
      }
    });
  }

  /** Carries on with the loaded sample; plays a failed one again. */
  resume(): void {
    const target = this.state.target;
    if (!target) return;
    if (this.state.status === "error") {
      this.play(target);
      return;
    }
    if (this.state.status === "playing") return;
    this.wantPlay = true;
    if (this.failedWhilePlaying) {
      // Paused after the source failed: the failed source cannot carry on,
      // so settle the failure now (the store's sample, or the error).
      this.failedWhilePlaying = false;
      void this.settleFailure();
      return;
    }
    this.deps.pauseBook();
    this.start();
  }

  /**
   * Pauses the sample. One still loading (or waiting for its store
   * fallback) stays loaded and does not start.
   */
  pause(): void {
    this.wantPlay = false;
    this.audio?.pause();
    if (this.state.status === "loading") this.set({ status: "paused" });
  }

  /** Pauses a playing sample; carries on with a paused one. */
  toggle(): void {
    if (this.state.status === "playing" || this.state.status === "loading") this.pause();
    else this.resume();
  }

  /**
   * Moves to a place in the sample.
   *
   * @param positionMs - Milliseconds from its start.
   */
  seek(positionMs: number): void {
    const audio = this.audio;
    const current = this.current;
    if (!audio || !current || !this.state.target) return;
    const length = this.state.durationMs;
    const clamped = Math.max(0, length === null ? positionMs : Math.min(positionMs, length));
    this.set({ positionMs: clamped });
    if (this.pendingSeekMs !== null) {
      // Still moving to the kept copy: it goes here once loaded.
      this.pendingSeekMs = clamped;
      return;
    }
    if (this.probedMs !== null && !covers(audio.seekable, clamped / 1000)) {
      // The stream cannot get there, and the daemon has kept the whole
      // sample: play on from the kept copy, which seeks anywhere.
      this.pendingSeekMs = clamped;
      audio.src = keptUrl(current.url);
      if (this.wantPlay) this.start();
      return;
    }
    audio.currentTime = clamped / 1000;
  }

  /**
   * Moves back or forward.
   *
   * @param deltaMs - Milliseconds to move; negative moves back.
   */
  skip(deltaMs: number): void {
    this.seek(this.state.positionMs + deltaMs);
  }

  /** Stops the sample and unloads it; the bar goes back to the book, if any. */
  stop(): void {
    this.generation += 1;
    this.current = null;
    this.wantPlay = false;
    const audio = this.audio;
    if (audio && this.state.target) {
      // Unloading fires `pause` (and may fire `error`); the state is idle
      // first, so neither handler changes it.
      this.state = IDLE;
      audio.pause();
      audio.removeAttribute("src");
      audio.load();
    }
    this.set(IDLE);
  }

  /**
   * The element learned (or changed) the sample's length. With none (the
   * sample is still being cut) the kept copy's length is asked for once.
   */
  private onLength(): void {
    const audio = this.audio;
    if (!this.state.target || !audio) return;
    const own = lengthMs(audio.duration);
    this.set({ durationMs: own ?? this.probedMs });
    if (own === null) this.probeLength();
  }

  /** The element loaded a source: after a move to the kept copy, it goes where the listener asked. */
  private onMetadata(): void {
    if (this.audio && this.pendingSeekMs !== null) {
      this.audio.currentTime = this.pendingSeekMs / 1000;
      this.pendingSeekMs = null;
    }
    this.onLength();
  }

  /** Asks once for the length of the sample loaded now. */
  private probeLength(): void {
    const sample = this.current;
    if (this.probing || !sample) return;
    this.probing = true;
    const generation = this.generation;
    this.deps
      .probeLength(keptUrl(sample.url))
      .catch(() => null)
      .then((seconds) => {
        // A later sample, or a fallback to the store's, owns the bar now.
        if (generation !== this.generation || sample !== this.current) return;
        const probed = seconds === null ? null : lengthMs(seconds);
        if (probed === null) return;
        this.probedMs = probed;
        if (this.state.durationMs === null) this.set({ durationMs: probed });
      });
  }

  /** The element moved on. */
  private onTime(): void {
    // Moving to the kept copy restarts the element at zero first; the
    // position the listener asked for stays shown meanwhile.
    if (!this.state.target || !this.audio || this.pendingSeekMs !== null) return;
    this.set({ positionMs: this.audio.currentTime * 1000 });
  }

  /** The element started playing. */
  private onPlaying(): void {
    if (!this.state.target) return;
    this.starved = false;
    this.set({ status: "playing", error: null });
  }

  /** The element paused. */
  private onPaused(): void {
    // Stopped by itself after a failure, not by the listener; a pause at
    // the end of the sample (it comes before `ended`) is no failure.
    if (this.failedWhilePlaying && this.wantPlay && this.state.target && !this.audio?.ended) {
      this.failedWhilePlaying = false;
      void this.settleFailure();
      return;
    }
    const status = this.state.status;
    if (status === "playing" || status === "loading") this.set({ status: "paused" });
  }

  /** The sample played to its end: it stays in the bar, paused. */
  private onEnded(): void {
    if (!this.state.target) return;
    // Everything that arrived was heard: an earlier connection error cut
    // nothing the listener noticed.
    this.failedWhilePlaying = false;
    this.set({ status: "paused" });
  }

  /** The element ran out of audio: after a failure, the failure is settled now. */
  private onWaiting(): void {
    this.starved = true;
    if (this.failedWhilePlaying && this.state.target) {
      this.failedWhilePlaying = false;
      void this.settleFailure();
    }
  }

  /**
   * The audio failed: a held edition's sample falls back once to a
   * store's; anything else settles on an error, which plays again when
   * resumed.
   */
  private async onError(): Promise<void> {
    const target = this.state.target;
    const failed = this.current;
    if (!target || !failed) return;
    if (this.state.status === "playing" && !this.starved) {
      // What arrived is still playing; settle the failure when it runs out.
      // Already out of audio, no further `waiting` comes: settle it now.
      this.failedWhilePlaying = true;
      return;
    }
    await this.settleFailure();
  }

  /**
   * Settles a failed load: a held edition's sample falls back once to a
   * store's, which starts unless the listener paused meanwhile; anything
   * else shows the error.
   */
  private async settleFailure(): Promise<void> {
    const target = this.state.target;
    const failed = this.current;
    if (!target || !failed) return;
    const generation = this.generation;
    if (failed.kind === "edition" && target.fallback && !this.fellBack) {
      this.fellBack = true;
      try {
        const store = await target.fallback();
        if (generation !== this.generation) return;
        if (store) {
          this.load(store);
          return;
        }
      } catch {
        // Settles on the error below.
      }
    }
    if (generation === this.generation) this.set({ status: "error", error: SAMPLE_ERROR });
  }
}
