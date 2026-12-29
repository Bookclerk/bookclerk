import { describe, expect, it } from "vitest";
import { ApiError } from "./api";
import type {
  Bookmark,
  ChapterSpan,
  PlaybackProgress,
  PlaybackReport,
  PlaybackSession,
} from "./playback";
import {
  Player,
  SKIP_MS,
  LANGUAGE_SWITCH_FAILED,
  SWITCH_WAIT_MS,
  SYNC_EVERY_MS,
  playbackErrorText,
  type AudioLike,
  type PlayTarget,
  type PlayerDeps,
} from "./player";

/**
 * An audio element the tests move by hand. Nothing happens on its own:
 * assigning `src` loads nothing, and metadata, time and errors arrive only
 * when a test calls {@link FakeAudio.ready}, {@link FakeAudio.at} or
 * {@link FakeAudio.emit}. `play()` and `pause()` send their events before
 * they return, where a browser sends them a moment later, so a test of an
 * order between those events and something else arranges it by hand.
 */
class FakeAudio implements AudioLike {
  /** The address last assigned; assigning it does not pause or load. */
  src = "";
  /** Seconds into the loaded file. */
  currentTime = 0;
  /** The loaded file's seconds; `NaN` until {@link FakeAudio.ready}. */
  duration = Number.NaN;
  /** True unless `play()` started it. */
  paused = true;
  /** The speed last assigned. */
  playbackRate = 1;
  /** The loudness last assigned; left out until a test gives it one. */
  volume?: number;
  /** What `play()` rejects with; `null` to start. */
  refuse: unknown = null;
  /** The listeners added, by event name. */
  private readonly listeners = new Map<string, (() => void)[]>();

  /**
   * Starts, sending `play` before returning, or rejects with
   * {@link FakeAudio.refuse}.
   *
   * @returns Settles at once.
   */
  play(): Promise<void> {
    if (this.refuse) return Promise.reject(this.refuse);
    this.paused = false;
    this.emit("play");
    return Promise.resolve();
  }

  /** Pauses, sending `pause` before returning; nothing when already paused. */
  pause(): void {
    if (this.paused) return;
    this.paused = true;
    this.emit("pause");
  }

  /**
   * Adds a listener.
   *
   * @param type - The event name.
   * @param listener - Called on each {@link FakeAudio.emit} of it.
   */
  addEventListener(type: string, listener: () => void): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }

  /**
   * Sends an event to its listeners, in the order they were added.
   *
   * @param type - The event name, such as `ended` or `error`.
   */
  emit(type: string): void {
    for (const listener of this.listeners.get(type) ?? []) listener();
  }

  /**
   * The loaded file's metadata arrives.
   *
   * @param seconds - The file's length.
   */
  ready(seconds: number): void {
    this.duration = seconds;
    this.emit("loadedmetadata");
  }

  /**
   * Playback reaches a place in the loaded file.
   *
   * @param seconds - The place.
   */
  at(seconds: number): void {
    this.currentTime = seconds;
    this.emit("timeupdate");
  }
}

/** The book every test plays unless it names another edition. */
const TARGET: PlayTarget = {
  editionId: "ed1",
  workId: "w1",
  title: "Piranesi",
  authors: "Susanna Clarke",
  coverPath: "/api/covers/abc",
};

/**
 * A progress row as the server answers a report with.
 *
 * @param positionMs - The stored position.
 * @param finished - True for a finished edition.
 * @returns The row.
 */
function progress(positionMs: number, finished = false): PlaybackProgress {
  return {
    edition_id: "ed1",
    work_id: "w1",
    position_ms: positionMs,
    duration_ms: null,
    is_finished: finished,
    started_at: "2026-11-19T10:00:00Z",
    finished_at: null,
    updated_at: "2026-11-19T10:00:00Z",
  };
}

/**
 * A session as the server opens one.
 *
 * @param id - The session id, which its track addresses carry.
 * @param positionMs - Where the server says to start.
 * @param tracks - How many files the edition has.
 * @param captioned - The indexes of the tracks that have captions.
 * @returns The session.
 */
function session(
  id: string,
  positionMs: number,
  tracks = 1,
  captioned: number[] = [],
): PlaybackSession {
  return {
    session_id: id,
    edition_id: "ed1",
    work_id: "w1",
    position_ms: positionMs,
    duration_ms: null,
    idle_secs: 86_400,
    tracks: Array.from({ length: tracks }, (_, index) => ({
      index,
      path: `/api/playback/sessions/${id}/tracks/${index}`,
      ...(captioned.includes(index)
        ? { captions: `/api/playback/sessions/${id}/tracks/${index}/captions` }
        : {}),
      content_type: "audio/mp4",
      bitrate_kbps: null,
      lossless: false,
    })),
  };
}

/**
 * A player over fakes, with what it sent.
 *
 * A hold is read when a request is made, not when the test sets it, and
 * delays the answer of every request made while it is set, after the
 * request is recorded. A failure is read and thrown when a request is
 * made, before the request is recorded or held, with two exceptions that
 * are read once the hold lets go: `failures.close` (the close is recorded
 * and held first) and `failures.syncLate` (the report is recorded and held
 * first). `failures.syncOnce` fails one report and clears itself.
 * `holds.wait` stands in for the timer a close waits on; without it the
 * timer has always run out. `holds.switchWait` stands in for the timer the
 * next book waits on for the close of the one before; without it that
 * timer never runs out.
 *
 * @param options - `tracks` and `lengths` (milliseconds per track) shape
 *   the edition; `startMs` is where the server says to start; `languages`
 *   are the readings its file holds, the first played when none is asked
 *   for; `chapters` are the edition's; `captioned` are the indexes of
 *   the tracks with captions, and `captionsOn` is the stored choice.
 * @returns The player, its fakes and the requests it made.
 */
function world(
  options: {
    tracks?: number;
    startMs?: number;
    lengths?: number[];
    languages?: string[];
    chapters?: ChapterSpan[];
    captioned?: number[];
    captionsOn?: boolean;
  } = {},
) {
  const audio = new FakeAudio();
  const clock = { now: 0 };
  const opened: string[] = [];
  // The language each open, manifest read and bookmark edit named.
  const asked: Record<"open" | "manifest" | "edit", (string | null)[]> = {
    open: [],
    manifest: [],
    edit: [],
  };
  const synced: { id: string; report: PlaybackReport }[] = [];
  const closed: { id: string; report: PlaybackReport; keepalive: boolean }[] = [];
  const finished: string[] = [];
  const saved: number[] = [];
  const volumes: number[] = [];
  const ended: string[] = [];
  // The captions paths read, the file each answers with, and the choices stored.
  const captions: { read: string[]; files: Record<string, string>; stored: boolean[] } = {
    read: [],
    files: {},
    stored: [],
  };
  const failures: {
    open?: unknown;
    sync?: unknown;
    syncOnce?: unknown;
    syncLate?: unknown;
    close?: unknown;
    manifest?: unknown;
    probe?: unknown;
    setProgress?: unknown;
    captions?: unknown;
  } = {};
  // Requests wait on these before they answer.
  const holds: {
    open?: Promise<void>;
    sync?: Promise<void>;
    close?: Promise<void>;
    manifest?: Promise<void>;
    wait?: Promise<void>;
    switchWait?: Promise<void>;
    add?: Promise<void>;
    edit?: Promise<void>;
    captions?: Promise<void>;
  } = {};
  // Holds the answers of `call` back until the returned function runs.
  const hold = (call: "add" | "edit"): (() => void) => {
    let release = () => {};
    holds[call] = new Promise<void>((resolve) => {
      release = resolve;
    });
    return release;
  };
  const bookmarks: Bookmark[] = [
    {
      id: "b1",
      edition_id: "ed1",
      position_ms: 5000,
      title: "",
      created_at: "2026-11-19T10:00:00Z",
    },
  ];
  const flags = { finishedNow: false };
  const deps: PlayerDeps = {
    audio: () => audio,
    manifest: async (editionId, language) => {
      if (failures.manifest) throw failures.manifest;
      asked.manifest.push(language ?? null);
      // What the server held when it was asked, however late the answer.
      const snapshot = [...bookmarks];
      await holds.manifest;
      return {
        edition_id: editionId,
        work_id: "w1",
        title: "Piranesi",
        playable: true,
        duration_ms: null,
        tracks: [],
        progress: null,
        bookmarks: snapshot,
        chapters: options.chapters ?? [],
      };
    },
    open: async (editionId, language) => {
      if (failures.open) throw failures.open;
      opened.push(editionId);
      asked.open.push(language ?? null);
      const id = `s${opened.length}`;
      await holds.open;
      const opened_ = session(id, options.startMs ?? 0, options.tracks ?? 1, options.captioned);
      const languages = options.languages ?? [];
      if (languages.length > 1) {
        opened_.languages = languages;
        opened_.language = language ?? languages[0];
        if (language && language !== languages[0]) {
          opened_.moved_from = { language: languages[0], position_ms: 90_000, mapped: false };
        }
      }
      return opened_;
    },
    sync: async (id, report) => {
      if (failures.syncOnce) {
        const failure = failures.syncOnce;
        failures.syncOnce = undefined;
        throw failure;
      }
      if (failures.sync) throw failures.sync;
      synced.push({ id, report });
      await holds.sync;
      if (failures.syncLate) throw failures.syncLate;
      return { progress: progress(report.position_ms), finished_now: flags.finishedNow };
    },
    close: async (id, report, keepalive) => {
      closed.push({ id, report, keepalive });
      await holds.close;
      if (failures.close) throw failures.close;
      return { progress: progress(report.position_ms), finished_now: false };
    },
    addBookmark: async (editionId, positionMs, title, language) => {
      const bookmark: Bookmark = {
        id: `b${positionMs}`,
        edition_id: editionId,
        position_ms: positionMs,
        language,
        title,
        created_at: "2026-11-19T10:00:00Z",
      };
      bookmarks.push(bookmark);
      await holds.add;
      return bookmark;
    },
    deleteBookmark: async () => undefined,
    setProgress: async (editionId) => {
      if (failures.setProgress) throw failures.setProgress;
      finished.push(editionId);
      return { progress: progress(0, true), finished_now: true };
    },
    probe: async (path) => {
      if (failures.probe) throw failures.probe;
      return (options.lengths ?? [])[Number(path.split("/").pop())] ?? 0;
    },
    now: () => clock.now,
    wait: (ms) =>
      ms === SWITCH_WAIT_MS
        ? (holds.switchWait ?? new Promise<void>(() => {}))
        : (holds.wait ?? Promise.resolve()),
    today: () => 1_000_000 + clock.now,
    ended: (target) => void ended.push(target.editionId),
    hasVolume: true,
    loadVolume: () => "0.5",
    saveVolume: (volume) => void volumes.push(volume),
    editBookmark: async (id, title, language) => {
      asked.edit.push(language);
      await holds.edit;
      const at = bookmarks.findIndex((bookmark) => bookmark.id === id);
      bookmarks[at] = { ...bookmarks[at], title };
      return bookmarks[at];
    },
    loadSpeed: () => "1.5",
    saveSpeed: (speed) => saved.push(speed),
    captions: async (path) => {
      if (failures.captions) throw failures.captions;
      captions.read.push(path);
      await holds.captions;
      return captions.files[path] ?? "WEBVTT\n";
    },
    loadCaptions: () =>
      options.captionsOn === undefined ? null : options.captionsOn ? "on" : "off",
    saveCaptions: (on) => void captions.stored.push(on),
  };
  const player = new Player(deps);
  return {
    player,
    audio,
    clock,
    opened,
    asked,
    bookmarks,
    synced,
    closed,
    finished,
    saved,
    volumes,
    ended,
    captions,
    failures,
    flags,
    holds,
    hold,
  };
}

/**
 * Lets resolved promises run.
 *
 * @returns Settles on the next timer turn, after every pending microtask.
 */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("Player", () => {
  it("starts idle at the stored speed", () => {
    const { player } = world();
    expect(player.state.status).toBe("idle");
    expect(player.state.speed).toBe(1.5);
  });

  it("opens a session and plays from where the listener left off", async () => {
    const w = world({ startMs: 90_000 });
    const seen: string[] = [];
    const stop = w.player.subscribe(() => seen.push(w.player.state.status));
    await w.player.play(TARGET);
    expect(w.player.state.status).toBe("loading");
    expect(w.audio.src).toBe("/api/playback/sessions/s1/tracks/0");
    w.audio.ready(3600);
    expect(w.audio.currentTime).toBe(90);
    expect(w.audio.playbackRate).toBe(1.5);
    expect(w.player.state.status).toBe("playing");
    expect(w.player.state.durationMs).toBe(3_600_000);
    await settle();
    expect(w.player.state.bookmarks.map((bookmark) => bookmark.id)).toEqual(["b1"]);
    expect(seen).toContain("loading");
    stop();
    const before = seen.length;
    w.audio.at(91);
    expect(seen.length).toBe(before);
  });

  it("switches language with a new session that keeps a paused book paused", async () => {
    const w = world({ startMs: 90_000, languages: ["en", "es"] });
    await w.player.play(TARGET);
    w.audio.ready(3600);
    await settle();
    expect(w.player.state.languages).toEqual(["en", "es"]);
    expect(w.player.state.language).toBe("en");
    expect(w.asked.manifest).toEqual(["en"]);
    w.player.pause();
    await settle();
    w.player.setSleep(30);
    const sleepAt = w.player.state.sleepAt;
    await w.player.setLanguage("es");
    expect(w.player.state.sleepAt).toBe(sleepAt);
    expect(w.closed.map((close) => close.id)).toContain("s1");
    expect(w.asked.open).toEqual([null, "es"]);
    w.audio.ready(3600);
    await settle();
    expect(w.player.state.language).toBe("es");
    expect(w.player.state.status).toBe("paused");
    expect(w.player.state.movedFrom).toBe("en");
    expect(w.asked.manifest).toEqual(["en", "es"]);
    // A language the book does not hold, or the one playing, changes nothing.
    await w.player.setLanguage("fr");
    await w.player.setLanguage("es");
    expect(w.asked.open).toEqual([null, "es"]);
    // A new book starts without the pick, or the sleep timer.
    await w.player.play({ ...TARGET, editionId: "ed2" });
    expect(w.asked.open).toEqual([null, "es", null]);
    expect(w.player.state.sleepAt).toBeNull();
  });

  it("stays in its language when the close before a switch fails", async () => {
    const w = world({ startMs: 90_000, languages: ["en", "es"] });
    await w.player.play(TARGET);
    w.audio.ready(3600);
    await settle();
    w.player.pause();
    await settle();
    // A seek the server has not heard of yet; only the close carries it.
    w.player.seek(120_000);
    w.player.setSleep(30);
    const sleepAt = w.player.state.sleepAt;
    w.failures.close = new Error("offline");
    await w.player.setLanguage("es");
    expect(w.asked.open).toEqual([null]);
    expect(w.player.state.status).toBe("error");
    expect(w.player.state.error).toBe(LANGUAGE_SWITCH_FAILED);
    // The book shows as it was: English, at the listener's place.
    expect(w.player.state.language).toBe("en");
    expect(w.player.state.languages).toEqual(["en", "es"]);
    expect(w.player.state.positionMs).toBe(120_000);
    expect(w.player.state.durationMs).toBe(3_600_000);
    // Play goes on in English, from the place the listener chose, and
    // the sleep timer keeps its deadline.
    w.failures.close = undefined;
    await w.player.play(TARGET);
    expect(w.asked.open).toEqual([null, "en"]);
    expect(w.player.state.sleepAt).toBe(sleepAt);
    w.audio.ready(3600);
    expect(w.audio.currentTime).toBe(120);
  });

  it("makes a play of the same book wait for a change of language", async () => {
    const w = world({ startMs: 90_000, languages: ["en", "es"] });
    await w.player.play(TARGET);
    w.audio.ready(3600);
    await settle();
    w.player.setSleep(30);
    const sleepAt = w.player.state.sleepAt;
    let release = () => {};
    w.holds.close = new Promise<void>((resolve) => {
      release = resolve;
    });
    const switching = w.player.setLanguage("es");
    // Chosen again from the shelf while the English close is out.
    const again = w.player.play(TARGET);
    await settle();
    expect(w.asked.open).toEqual([null]);
    release();
    await Promise.all([switching, again]);
    await settle();
    // Spanish opens once, after the close stored the English place.
    expect(w.asked.open).toEqual([null, "es"]);
    expect(w.player.state.sleepAt).toBe(sleepAt);
  });

  it("stays in its language when a play of the same book outlasts a failed switch", async () => {
    const w = world({ startMs: 90_000, languages: ["en", "es"] });
    await w.player.play(TARGET);
    w.audio.ready(3600);
    await settle();
    w.player.seek(120_000);
    let fail = () => {};
    w.holds.close = new Promise<void>((resolve) => {
      fail = () => {
        w.failures.close = new Error("offline");
        resolve();
      };
    });
    const switching = w.player.setLanguage("es");
    const again = w.player.play(TARGET);
    await settle();
    fail();
    await Promise.all([switching, again]);
    await settle();
    expect(w.asked.open).toEqual([null]);
    expect(w.player.state.error).toBe(LANGUAGE_SWITCH_FAILED);
    expect(w.player.state.language).toBe("en");
    expect(w.player.state.positionMs).toBe(120_000);
  });

  it("keeps bookmark edits made while a failed switch was waiting", async () => {
    const w = world({ startMs: 90_000, languages: ["en", "es"] });
    await w.player.play(TARGET);
    w.audio.ready(3600);
    await settle();
    expect(w.player.state.bookmarks.map((bookmark) => bookmark.id)).toEqual(["b1"]);
    let fail = () => {};
    w.holds.close = new Promise<void>((resolve) => {
      fail = () => {
        w.failures.close = new Error("offline");
        resolve();
      };
    });
    const switching = w.player.setLanguage("es");
    await settle();
    // The bookmarks stay on show while the close is out, and edits land.
    expect(w.player.state.bookmarks.map((bookmark) => bookmark.id)).toEqual(["b1"]);
    await w.player.removeBookmark("b1");
    expect(w.player.state.bookmarks).toEqual([]);
    fail();
    await switching;
    await settle();
    expect(w.player.state.error).toBe(LANGUAGE_SWITCH_FAILED);
    // The failed switch does not bring the removed bookmark back.
    expect(w.player.state.bookmarks).toEqual([]);
  });

  it("does not switch language on a close that never answers", async () => {
    const w = world({ startMs: 90_000, languages: ["en", "es"] });
    await w.player.play(TARGET);
    w.audio.ready(3600);
    await settle();
    w.holds.close = new Promise<void>(() => {});
    w.holds.switchWait = Promise.resolve();
    await w.player.setLanguage("es");
    expect(w.asked.open).toEqual([null]);
    expect(w.player.state.error).toBe(LANGUAGE_SWITCH_FAILED);
  });

  it("reports the position every fifteen seconds and when paused", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.clock.now = 1000;
    w.audio.at(1);
    w.clock.now = 2000;
    w.audio.at(2);
    expect(w.synced).toHaveLength(0);
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.synced).toHaveLength(1);
    expect(w.synced[0]).toEqual({
      id: "s1",
      report: { position_ms: 15_000, listened_ms: 4000, duration_ms: 600_000 },
    });
    w.clock.now += 1000;
    w.audio.at(16);
    w.player.pause();
    await settle();
    expect(w.player.state.status).toBe("paused");
    expect(w.synced).toHaveLength(2);
    expect(w.synced[1].report).toMatchObject({ position_ms: 16_000, listened_ms: 1000 });
  });

  it("does not count a suspended tab as listening", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.clock.now = 3_600_000;
    w.audio.at(5);
    await settle();
    expect(w.synced[0].report.listened_ms).toBe(2000);
  });

  it("resumes the loaded edition instead of opening it again", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.player.toggle();
    expect(w.player.state.status).toBe("paused");
    await w.player.play(TARGET);
    expect(w.opened).toHaveLength(1);
    expect(w.player.state.status).toBe("playing");
    w.player.toggle();
    expect(w.audio.paused).toBe(true);
  });

  it("seeks and skips inside the runtime", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(100);
    w.player.seek(40_000);
    expect(w.audio.currentTime).toBe(40);
    w.player.skip(SKIP_MS);
    expect(w.audio.currentTime).toBe(70);
    w.player.skip(SKIP_MS * 4);
    expect(w.player.state.positionMs).toBe(100_000);
    w.player.skip(-SKIP_MS * 9);
    expect(w.audio.currentTime).toBe(0);
  });

  it("keeps a seek made before the file is ready", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.player.seek(12_000);
    expect(w.player.state.positionMs).toBe(12_000);
    w.audio.ready(100);
    expect(w.audio.currentTime).toBe(12);
  });

  it("plays several files as one timeline", async () => {
    const w = world({ tracks: 3, startMs: 70_000, lengths: [60_000, 60_000, 30_000] });
    await w.player.play(TARGET);
    expect(w.player.state.durationMs).toBe(150_000);
    expect(w.audio.src).toBe("/api/playback/sessions/s1/tracks/1");
    w.audio.ready(60);
    expect(w.audio.currentTime).toBe(10);
    w.audio.at(20);
    expect(w.player.state.positionMs).toBe(80_000);

    w.audio.emit("ended");
    expect(w.audio.src).toBe("/api/playback/sessions/s1/tracks/2");
    w.audio.ready(30);
    expect(w.audio.currentTime).toBe(0);
    expect(w.player.state.status).toBe("playing");

    w.player.seek(5000);
    expect(w.audio.src).toBe("/api/playback/sessions/s1/tracks/0");
    w.audio.ready(60);
    expect(w.audio.currentTime).toBe(5);
  });

  it("stops at the end and reports it", async () => {
    const w = world();
    w.flags.finishedNow = true;
    await w.player.play(TARGET);
    w.audio.ready(100);
    w.audio.at(100);
    w.audio.paused = true;
    w.audio.emit("ended");
    await settle();
    expect(w.player.state.status).toBe("paused");
    expect(w.player.state.positionMs).toBe(100_000);
    expect(w.player.state.finished).toBe(true);
    expect(w.synced.at(-1)?.report.position_ms).toBe(100_000);
  });

  it("opens a new session to listen again to a book played to its end", async () => {
    const w = world();
    w.flags.finishedNow = true;
    await w.player.play(TARGET);
    w.audio.ready(100);
    w.audio.at(100);
    w.audio.paused = true;
    w.audio.emit("ended");
    await settle();
    w.player.resume();
    await settle();
    // The session that finished the book is closed before the next opens.
    expect(w.closed.map((c) => c.id)).toEqual(["s1"]);
    expect(w.opened).toEqual(["ed1", "ed1"]);
    expect(w.audio.src).toBe("/api/playback/sessions/s2/tracks/0");
    expect(w.player.state.finished).toBe(false);
    expect(w.player.state.positionMs).toBe(0);
  });

  it("pauses when the sleep timer runs out", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(6000);
    expect(w.player.sleepRemainingMs()).toBeNull();
    w.player.setSleep(15);
    w.clock.now = 60_000;
    expect(w.player.sleepRemainingMs()).toBe(14 * 60_000);
    w.audio.at(60);
    expect(w.player.state.status).toBe("playing");
    w.clock.now = 15 * 60_000;
    w.audio.at(900);
    expect(w.player.state.status).toBe("paused");
    expect(w.player.state.sleepAt).toBeNull();
    w.player.setSleep(5);
    w.player.setSleep(null);
    expect(w.player.state.sleepAt).toBeNull();
  });

  describe("with three chapters of a minute", () => {
    const chapters = [0, 1, 2].map((n) => ({
      title: `Chapter ${n + 1}`,
      start_ms: n * 60_000,
      // The server does not know where the last one ends.
      end_ms: Math.min(n + 1, 2) * 60_000,
      depth: 0,
    }));

    /**
     * Such a book, playing at its start.
     *
     * @returns The world it plays in.
     */
    async function playing() {
      const w = world({ chapters });
      await w.player.play(TARGET);
      w.audio.ready(180);
      await settle();
      return w;
    }

    it("sleeps at the end of the chapter chosen", async () => {
      const w = await playing();
      w.player.setSleepAfterChapters(2);
      expect(w.player.state.sleepChapter).toBe(1);
      w.audio.at(30);
      // An hour and a half of clock time per hour of book, at this speed.
      expect(w.player.sleepRemainingMs()).toBe(60_000);
      w.audio.at(119);
      expect(w.player.state.status).toBe("playing");
      w.audio.at(120);
      expect(w.player.state.status).toBe("paused");
      expect(w.player.state.sleepChapter).toBeNull();
      expect(w.player.state.earlier[0]).toMatchObject({ positionMs: 120_000, because: "sleep" });
    });

    it("keeps the chapters to hear within the ones left", async () => {
      const w = await playing();
      w.player.setSleepAfterChapters(9);
      expect(w.player.state.sleepChapter).toBe(2);
      w.audio.at(90);
      expect(w.player.sleepRemainingMs()).toBe(60_000);
      w.player.setSleepAfterChapters(0);
      expect(w.player.state.sleepChapter).toBe(1);
      w.player.setSleep(5);
      expect(w.player.state.sleepChapter).toBeNull();
    });

    it("turns the timer off when the listener passes its chapter", async () => {
      const w = await playing();
      w.player.setSleepAfterChapters(1);
      w.player.jump(130_000, "chapter");
      expect(w.player.state.sleepChapter).toBeNull();
      expect(w.player.state.status).toBe("playing");
    });
  });

  it("counts only chapters with something to hear for the sleep timer", async () => {
    const chapters = [
      { title: "Chapter 1", start_ms: 0, end_ms: 60_000, depth: 0 },
      { title: "Part 2", start_ms: 60_000, end_ms: 60_000, depth: 0 },
      { title: "Chapter 2", start_ms: 60_000, end_ms: 120_000, depth: 1 },
    ];
    const w = world({ chapters });
    await w.player.play(TARGET);
    w.audio.ready(120);
    await settle();
    w.player.setSleepAfterChapters(2);
    expect(w.player.state.sleepChapter).toBe(2);
    w.player.setSleepAfterChapters(1);
    expect(w.player.state.sleepChapter).toBe(0);
  });

  it("has no chapter to sleep after in a book without any", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(100);
    w.player.setSleepAfterChapters(1);
    expect(w.player.sleepRemainingMs()).toBeNull();
  });

  it("goes back to where a jump left from", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.audio.at(40);
    w.player.jump(300_000, "chapter");
    expect(w.player.state.positionMs).toBe(300_000);
    expect(w.player.state.jumpedFrom).toBe(40_000);
    w.player.goBack();
    expect(w.player.state.positionMs).toBe(40_000);
    expect(w.player.state.jumpedFrom).toBeNull();
    // With nothing to go back to, nothing moves.
    w.player.goBack();
    expect(w.player.state.positionMs).toBe(40_000);
    expect(w.player.state.earlier).toEqual([
      { positionMs: 40_000, at: 1_000_000, because: "chapter" },
    ]);
  });

  it("remembers where a drag along the timeline began, not each step", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.audio.at(40);
    for (const to of [50_000, 90_000, 200_000]) w.player.jump(to, "timeline");
    expect(w.player.state.jumpedFrom).toBe(40_000);
    w.clock.now += 10_000;
    w.player.jump(500_000, "timeline");
    expect(w.player.state.jumpedFrom).toBe(200_000);
    expect(w.player.state.earlier).toHaveLength(2);
  });

  it("says a book ended by itself, but not one the sleep timer waited for", async () => {
    for (const sleeps of [false, true]) {
      const w = world();
      await w.player.play(TARGET);
      w.audio.ready(100);
      if (sleeps) w.player.setSleep(30);
      w.audio.at(100);
      w.audio.paused = true;
      w.audio.emit("ended");
      await settle();
      expect(w.ended).toEqual(sleeps ? [] : ["ed1"]);
      expect(w.player.state.sleepAt).toBeNull();
    }
  });

  it("does not go on from an end the listener moved to", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(100);
    w.player.jump(99_600, "timeline");
    w.audio.emit("ended");
    await settle();
    expect(w.ended).toEqual([]);
  });

  it("goes on after a move to the end that was taken back", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(100);
    w.player.jump(100_000, "timeline");
    w.player.goBack();
    w.audio.emit("ended");
    await settle();
    expect(w.ended).toEqual(["ed1"]);
  });

  it("leaves the end to a book the listener asked for that is still read", async () => {
    for (const dropped of [false, true]) {
      const w = world();
      await w.player.play(TARGET);
      w.audio.ready(100);
      const latest = w.player.claim();
      if (dropped) w.player.drop(latest);
      w.audio.emit("ended");
      await settle();
      expect(w.ended).toEqual(dropped ? ["ed1"] : []);
    }
  });

  it("goes on once what was asked for while the book ended comes to nothing", async () => {
    for (const [outcome, ended] of [
      ["nothing", ["ed1"]],
      ["sample", []],
      ["replaced", []],
      ["resumed", []],
    ] as const) {
      const w = world();
      await w.player.play(TARGET);
      w.audio.ready(100);
      const latest = w.player.claim();
      w.audio.emit("ended");
      await settle();
      expect(w.ended).toEqual([]);
      if (outcome === "replaced") w.player.drop(w.player.claim());
      if (outcome === "resumed") w.player.resume();
      w.player.drop(latest, outcome === "sample");
      // A second drop has nothing left to go on from.
      w.player.drop(latest);
      expect(w.ended).toEqual(ended);
    }
  });

  it("counts playing or moving in the ended book as the listener's latest choice", async () => {
    for (const press of ["resume", "seek"] as const) {
      const w = world();
      await w.player.play(TARGET);
      w.audio.ready(100);
      w.audio.at(100);
      w.audio.paused = true;
      w.audio.emit("ended");
      await settle();
      const latest = w.player.claim();
      if (press === "resume") w.player.resume();
      else w.player.seek(50_000);
      expect(latest()).toBe(false);
    }
  });

  it("does not go on over what was pressed while the last report was out", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(100);
    let answer = () => {};
    w.holds.sync = new Promise((resolve) => (answer = resolve));
    w.audio.emit("ended");
    await settle();
    // As a sample does.
    w.player.drop(w.player.claim());
    answer();
    await settle();
    expect(w.ended).toEqual([]);
  });

  it("stays asleep when the timer fires as a track or the book ends", async () => {
    const chapters = [
      { title: "One", start_ms: 0, end_ms: 60_000, depth: 0 },
      { title: "Two", start_ms: 60_000, end_ms: 120_000, depth: 0 },
    ];
    const w = world({ chapters, tracks: 2, lengths: [60_000, 60_000] });
    await w.player.play(TARGET);
    w.audio.ready(60);
    await settle();
    w.player.setSleepAfterChapters(1);
    w.audio.at(60);
    w.audio.emit("ended");
    w.audio.ready(60);
    await settle();
    expect(w.player.state.status).toBe("paused");
    expect(w.audio.paused).toBe(true);
    w.player.resume();
    await settle();
    w.player.setSleepAfterChapters(1);
    w.audio.at(60);
    w.audio.emit("ended");
    await settle();
    expect(w.player.state.status).toBe("paused");
    expect(w.ended).toEqual([]);
  });

  it("keeps a chapter sleep timer as time in a language with other chapters", async () => {
    const chapters = [{ title: "One", start_ms: 0, end_ms: 90_000, depth: 0 }];
    const options: Parameters<typeof world>[0] = { chapters, languages: ["en", "fr"] };
    const w = world(options);
    await w.player.play(TARGET);
    w.audio.ready(90);
    await settle();
    w.player.setSleepAfterChapters(1);
    options.chapters = [];
    await w.player.setLanguage("fr");
    await settle();
    expect(w.player.state.sleepChapter).toBeNull();
    // 90 seconds of book at 1.5 times.
    expect(w.player.sleepRemainingMs()).toBe(60_000);
  });

  it("puts a bookmark into the book it was made in", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(100);
    await settle();
    const shown = w.player.state.bookmarks;
    await w.player.addBookmark("The door", 7000, "ed0");
    expect(w.player.state.bookmarks).toEqual(shown);
  });

  it("changes loudness, remembers it and applies it to the element", async () => {
    const w = world();
    w.audio.volume = 1;
    await w.player.play(TARGET);
    expect(w.audio.volume).toBe(0.5);
    w.player.setVolume(1.4);
    expect(w.audio.volume).toBe(1);
    w.player.setVolume(0.25);
    expect(w.volumes).toEqual([1, 0.25]);
    await w.player.stop();
    expect(w.player.state.volume).toBe(0.25);
  });

  it("marks the place it is given and changes a note", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    await settle();
    w.audio.at(90);
    await w.player.addBookmark("The door", 60_000);
    await w.player.editBookmark("b60000", "The blue door");
    expect(w.player.state.bookmarks.map((b) => [b.position_ms, b.title])).toEqual([
      [5000, ""],
      [60_000, "The blue door"],
    ]);
  });

  it("sends the language that plays with a bookmark", async () => {
    const w = world({ languages: ["en", "es"] });
    await w.player.play(TARGET);
    w.audio.ready(600);
    await settle();
    await w.player.addBookmark("La puerta", 60_000);
    await w.player.addBookmark("Elsewhere", 7000, "ed0");
    await w.player.editBookmark("b60000", "La puerta azul");
    expect(w.bookmarks.map((mark) => mark.language)).toEqual([undefined, "en", null]);
    expect(w.asked.edit).toEqual(["en"]);
  });

  it("shows a bookmark at its place in the language that plays by then", async () => {
    const w = world({ languages: ["en", "es"] });
    await w.player.play(TARGET);
    w.audio.ready(600);
    await settle();
    // Both answers arrive after the change of language; the list the
    // server then gives has the place in Spanish.
    const adding = w.hold("add");
    const added = w.player.addBookmark("The door", 60_000);
    await w.player.setLanguage("es");
    w.audio.ready(600);
    await settle();
    expect(w.player.state.language).toBe("es");
    const reads = w.asked.manifest.length;
    adding();
    await added;
    expect(w.asked.manifest.slice(reads)).toEqual(["es"]);
    expect(w.bookmarks[1].language).toBe("en");

    const editing = w.hold("edit");
    const edited = w.player.editBookmark("b60000", "The blue door");
    await w.player.setLanguage("en");
    w.audio.ready(600);
    await settle();
    const before = w.asked.manifest.length;
    editing();
    await edited;
    expect(w.asked.edit).toEqual(["es"]);
    expect(w.asked.manifest.slice(before)).toEqual(["en"]);

    // A note begun in the other language names it when it is saved.
    await w.player.addBookmark("La puerta", 9000, "ed1", "es");
    expect(w.bookmarks[2].language).toBe("es");
  });

  it("changes speed, remembers it and applies it to the element", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(100);
    w.player.setSpeed(2.11);
    expect(w.player.state.speed).toBe(2.1);
    expect(w.audio.playbackRate).toBe(2.1);
    expect(w.saved).toEqual([2.1]);
  });

  it("opens a new session when the server ended this one", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.failures.sync = new ApiError(409, "session_ended", { code: "session_ended" });
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.opened).toHaveLength(2);
    expect(w.audio.src).toBe("/api/playback/sessions/s2/tracks/0");
    w.audio.ready(600);
    expect(w.audio.currentTime).toBe(15);
    expect(w.player.state.status).toBe("playing");
  });

  it("keeps playing through a report that fails for another reason", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.failures.sync = new ApiError(503, "unavailable", { code: "unavailable" });
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.opened).toHaveLength(1);
    expect(w.player.state.status).toBe("playing");
    w.failures.sync = undefined;
    w.clock.now = SYNC_EVERY_MS * 2;
    w.audio.at(30);
    await settle();
    expect(w.synced.at(-1)?.report.listened_ms).toBe(4000);
  });

  it("retries a failed stream once, then says so", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.audio.at(30);
    w.audio.emit("error");
    await settle();
    expect(w.opened).toHaveLength(2);
    w.audio.emit("error");
    await settle();
    expect(w.opened).toHaveLength(2);
    expect(w.player.state.status).toBe("error");
    expect(w.player.state.error).toBe("This book could not be played.");
  });

  it("gives a stream that failed long after the last retry another session", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.audio.emit("error");
    await settle();
    w.audio.ready(600);
    w.clock.now = 120_000;
    w.audio.emit("error");
    await settle();
    expect(w.opened).toHaveLength(3);
    expect(w.player.state.status).not.toBe("error");
  });

  it("says why a book cannot start", async () => {
    const w = world();
    w.failures.open = new ApiError(404, "not_playable", { code: "not_playable" });
    await w.player.play(TARGET);
    expect(w.player.state.status).toBe("error");
    expect(w.player.state.error).toBe("This book cannot be played from this server.");
    expect(w.player.state.target).toEqual(TARGET);
    w.failures.open = undefined;
    w.player.resume();
    await settle();
    expect(w.opened).toHaveLength(1);
  });

  it("stays paused with a hint when the browser blocks playback", async () => {
    const w = world();
    w.audio.refuse = new DOMException("blocked", "NotAllowedError");
    await w.player.play(TARGET);
    w.audio.ready(600);
    await settle();
    expect(w.player.state.status).toBe("paused");
    expect(w.player.state.error).toBe("The browser blocked playback. Press play again.");
    w.audio.refuse = new DOMException("interrupted", "AbortError");
    w.player.resume();
    await settle();
    expect(w.player.state.error).toBeNull();
  });

  it("adds and removes bookmarks in timeline order", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    await settle();
    w.audio.at(2);
    await w.player.addBookmark("the hall");
    expect(w.player.state.bookmarks.map((bookmark) => bookmark.position_ms)).toEqual([2000, 5000]);
    await w.player.removeBookmark("b1");
    expect(w.player.state.bookmarks.map((bookmark) => bookmark.id)).toEqual(["b2000"]);
  });

  it("closes the session with a last report when stopped", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.clock.now = 1000;
    w.audio.at(42);
    w.failures.close = new Error("offline");
    await w.player.stop(true);
    expect(w.closed).toEqual([
      {
        id: "s1",
        report: { position_ms: 42_000, listened_ms: 1000, duration_ms: 600_000 },
        keepalive: true,
      },
    ]);
    expect(w.player.state.status).toBe("idle");
    expect(w.audio.src).toBe("");
    await w.player.stop();
    expect(w.closed).toHaveLength(1);
  });

  it("closes what played before when another book starts", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    await w.player.play({ ...TARGET, editionId: "ed2" });
    expect(w.closed.map((close) => close.id)).toEqual(["s1"]);
    expect(w.opened).toEqual(["ed1", "ed2"]);
    expect(w.player.state.target?.editionId).toBe("ed2");
  });

  it("drops a session that answers after the listener moved on", async () => {
    const w = world();
    let release = () => {};
    w.holds.open = new Promise<void>((resolve) => {
      release = resolve;
    });
    const first = w.player.play(TARGET);
    await settle();
    expect(w.opened).toEqual(["ed1"]);
    const second = w.player.play({ ...TARGET, editionId: "ed2" });
    release();
    await Promise.all([first, second]);
    await settle();
    expect(w.player.state.target?.editionId).toBe("ed2");
    expect(w.closed.map((close) => close.id)).toEqual(["s1"]);
  });

  it("opens nothing for a request another replaced at once", async () => {
    const w = world();
    const first = w.player.play(TARGET);
    const second = w.player.play({ ...TARGET, editionId: "ed2" });
    await Promise.all([first, second]);
    expect(w.opened).toEqual(["ed2"]);
    expect(w.closed).toEqual([]);
  });

  it("starts nothing between retiring and being readmitted", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    let release = () => {};
    w.holds.close = new Promise<void>((resolve) => {
      release = resolve;
    });
    const retired = w.player.retire();
    // Chosen while the close for the identity being left is still out.
    await w.player.play({ ...TARGET, editionId: "ed2" });
    await settle();
    expect(w.player.state.status).toBe("idle");
    release();
    await retired;
    await w.player.play({ ...TARGET, editionId: "ed2" });
    expect(w.opened).toEqual(["ed1"]);
    // A request still reading when the identity has changed is dropped.
    const latest = w.player.claim();
    w.player.readmit();
    expect(latest()).toBe(false);
    await w.player.play({ ...TARGET, editionId: "ed2" });
    expect(w.opened).toEqual(["ed1", "ed2"]);
  });

  it("lets the latest of several requests win over a slow close", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    let release = () => {};
    w.holds.close = new Promise<void>((resolve) => {
      release = resolve;
    });
    const second = w.player.play({ ...TARGET, editionId: "ed2" });
    const third = w.player.play({ ...TARGET, editionId: "ed3" });
    await settle();
    expect(w.player.state.target?.editionId).toBe("ed3");
    expect(w.audio.src).toBe("/api/playback/sessions/s2/tracks/0");
    w.player.seek(30_000);
    release();
    await Promise.all([second, third]);
    await settle();
    expect(w.opened).toEqual(["ed1", "ed3"]);
    expect(w.player.state.target?.editionId).toBe("ed3");
    // The seek made while the first book's close was pending is kept.
    w.audio.ready(600);
    expect(w.audio.currentTime).toBe(30);
    expect(w.player.state.status).toBe("playing");
  });

  it("stays loaded and paused when paused before the file is ready", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.player.toggle();
    expect(w.player.state.status).toBe("paused");
    w.audio.ready(600);
    expect(w.audio.paused).toBe(true);
    expect(w.player.state.status).toBe("paused");
    w.player.toggle();
    expect(w.audio.paused).toBe(false);
    expect(w.player.state.status).toBe("playing");
  });

  it("plays when resumed before the file is ready", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.player.toggle();
    w.player.toggle();
    expect(w.player.state.status).toBe("loading");
    w.audio.ready(600);
    expect(w.player.state.status).toBe("playing");
  });

  it("does not start a book paused while its session opened", async () => {
    const w = world();
    const playing = w.player.play(TARGET);
    w.player.toggle();
    await playing;
    expect(w.player.state.status).toBe("paused");
    w.audio.ready(600);
    expect(w.audio.paused).toBe(true);
    w.player.toggle();
    expect(w.player.state.status).toBe("playing");
  });

  it("follows a report in flight with the place the listener paused at", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    let release = () => {};
    w.holds.sync = new Promise<void>((resolve) => {
      release = resolve;
    });
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.synced).toHaveLength(1);
    w.clock.now += 1000;
    w.audio.at(16);
    w.player.pause();
    await settle();
    expect(w.synced).toHaveLength(1);
    release();
    await settle();
    expect(w.synced).toHaveLength(2);
    expect(w.synced[1].report.position_ms).toBe(16_000);
  });

  it("does not send listened time twice when stopped during a report", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.holds.sync = new Promise<void>(() => {});
    w.clock.now = 1000;
    w.audio.at(1);
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.synced[0].report.listened_ms).toBe(3000);
    w.clock.now += 1000;
    w.audio.at(16);
    await w.player.stop();
    expect(w.closed[0].report).toMatchObject({ position_ms: 16_000, listened_ms: 1000 });
  });

  it("stops the audio when a session that ended cannot be replaced", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.failures.sync = new ApiError(409, "session_ended", { code: "session_ended" });
    w.failures.open = new ApiError(503, "storage", { code: "storage" });
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.player.state.status).toBe("error");
    expect(w.audio.paused).toBe(true);
    expect(w.audio.src).toBe("");
    // Pressing play asks for the book again.
    w.failures.open = undefined;
    w.failures.sync = undefined;
    w.player.toggle();
    await settle();
    expect(w.opened).toEqual(["ed1", "ed1"]);
    expect(w.player.state.status).toBe("loading");
  });

  it("ignores the answer to a report from the book before", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    let release = () => {};
    w.holds.sync = new Promise<void>((resolve) => {
      release = resolve;
    });
    w.flags.finishedNow = true;
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.synced).toHaveLength(1);
    w.holds.sync = undefined;
    await w.player.play({ ...TARGET, editionId: "ed2" });
    w.audio.ready(600);
    w.clock.now += 1000;
    w.audio.at(1);
    release();
    await settle();
    expect(w.player.state.finished).toBe(false);
    w.flags.finishedNow = false;
    w.player.pause();
    await settle();
    expect(w.synced.at(-1)).toMatchObject({ id: "s2", report: { listened_ms: 1000 } });
  });

  it("keeps a report still in flight for one book out of the next book's close", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.holds.sync = new Promise<void>(() => {});
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.synced).toHaveLength(1);
    await w.player.play({ ...TARGET, editionId: "ed2" });
    w.audio.ready(600);
    w.clock.now += 1000;
    w.audio.at(1);
    await w.player.stop();
    expect(w.closed.at(-1)).toMatchObject({ id: "s2", report: { listened_ms: 1000 } });
  });

  it("does not hold a book's reports behind one still out for the book before", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.holds.sync = new Promise<void>(() => {});
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.synced.map((sent) => sent.id)).toEqual(["s1"]);
    w.holds.sync = undefined;
    await w.player.play({ ...TARGET, editionId: "ed2" });
    w.audio.ready(600);
    w.clock.now += SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.synced.map((sent) => sent.id)).toEqual(["s1", "s2"]);
  });

  it("sends a pause the ended session refused to the session that replaces it", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.clock.now = 5000;
    w.audio.at(5);
    w.failures.syncOnce = new ApiError(409, "session_ended", { code: "session_ended" });
    w.player.pause();
    await settle();
    expect(w.opened).toEqual(["ed1", "ed1"]);
    expect(w.player.state.status).toBe("paused");
    expect(w.synced).toEqual([
      { id: "s2", report: expect.objectContaining({ position_ms: 5000, listened_ms: 2000 }) },
    ]);
  });

  it("opens one replacement when the report and the stream both fail", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    let release = () => {};
    w.holds.open = new Promise<void>((resolve) => {
      release = resolve;
    });
    w.failures.syncOnce = new ApiError(409, "session_ended", { code: "session_ended" });
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    w.audio.emit("error");
    await settle();
    release();
    await settle();
    expect(w.opened).toEqual(["ed1", "ed1"]);
    expect(w.audio.src).toBe("/api/playback/sessions/s2/tracks/0");
    expect(w.closed).toEqual([]);
  });

  it("keeps a seek made while a replacement session opens", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    let release = () => {};
    w.holds.open = new Promise<void>((resolve) => {
      release = resolve;
    });
    w.failures.syncOnce = new ApiError(409, "session_ended", { code: "session_ended" });
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    w.player.seek(120_000);
    release();
    await settle();
    w.audio.ready(600);
    expect(w.audio.currentTime).toBe(120);
    expect(w.player.state.positionMs).toBe(120_000);
  });

  it("gives up a stream that fails twice, and play opens a new session", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.audio.at(15);
    w.audio.emit("error");
    await settle();
    expect(w.opened).toEqual(["ed1", "ed1"]);
    // The replacement fails before its metadata arrives.
    w.audio.emit("error");
    await settle();
    expect(w.player.state.status).toBe("error");
    expect(w.player.state.target).toEqual(TARGET);
    expect(w.audio.src).toBe("");
    expect(w.closed.map((sent) => sent.id)).toEqual(["s2"]);
    w.player.toggle();
    await settle();
    expect(w.opened).toEqual(["ed1", "ed1", "ed1"]);
    expect(w.audio.src).toBe("/api/playback/sessions/s3/tracks/0");
    // The server still says the start; the listener was fifteen seconds in.
    w.audio.ready(600);
    expect(w.audio.currentTime).toBe(15);
  });

  it("goes on from the listener's place when the new session cannot open at first", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.audio.at(15);
    w.audio.emit("error");
    await settle();
    w.audio.emit("error");
    await settle();
    w.failures.open = new ApiError(503, "storage", { code: "storage" });
    w.player.toggle();
    await settle();
    expect(w.player.state.status).toBe("error");
    w.failures.open = undefined;
    w.player.toggle();
    await settle();
    w.audio.ready(600);
    expect(w.audio.currentTime).toBe(15);
  });

  it("lets a stream that fails again while its replacement opens share that replacement", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    let release = () => {};
    w.holds.open = new Promise<void>((resolve) => {
      release = resolve;
    });
    w.audio.at(15);
    w.audio.emit("error");
    await settle();
    w.audio.emit("error");
    await settle();
    expect(w.player.state.status).not.toBe("error");
    release();
    await settle();
    expect(w.opened).toEqual(["ed1", "ed1"]);
    expect(w.audio.src).toBe("/api/playback/sessions/s2/tracks/0");
    expect(w.closed).toEqual([]);
  });

  it("waits for a report on its way before closing, and carries its time when it fails", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    let release = () => {};
    w.holds.sync = new Promise<void>((resolve) => {
      release = resolve;
    });
    w.holds.wait = new Promise<void>(() => {});
    w.clock.now = 1000;
    w.audio.at(1);
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.synced[0].report.listened_ms).toBe(3000);
    w.clock.now += 1000;
    w.audio.at(16);
    const stopping = w.player.stop();
    await settle();
    expect(w.closed).toEqual([]);
    w.failures.syncLate = new Error("the connection dropped");
    release();
    await stopping;
    expect(w.closed[0].report).toMatchObject({ position_ms: 16_000, listened_ms: 4000 });
  });

  it("leaves the time of a report the server took out of the close that waited for it", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    let release = () => {};
    w.holds.sync = new Promise<void>((resolve) => {
      release = resolve;
    });
    w.holds.wait = new Promise<void>(() => {});
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    w.clock.now += 1000;
    w.audio.at(16);
    const stopping = w.player.stop();
    await settle();
    expect(w.closed).toEqual([]);
    release();
    await stopping;
    expect(w.closed[0].report).toMatchObject({ position_ms: 16_000, listened_ms: 1000 });
  });

  it("waits for a close already on its way when stopped again", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    let release = () => {};
    w.holds.sync = new Promise<void>((resolve) => {
      release = resolve;
    });
    w.holds.wait = new Promise<void>(() => {});
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    void w.player.stop();
    // What a sign-out asks for: nothing is loaded, but the close is not out yet.
    let done = false;
    const again = w.player.stop().then(() => {
      done = true;
    });
    await settle();
    expect(done).toBe(false);
    expect(w.closed).toEqual([]);
    release();
    await again;
    expect(w.closed.map((sent) => sent.id)).toEqual(["s1"]);
  });

  it("sends a close that was waiting at once when the page goes away", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.holds.sync = new Promise<void>(() => {});
    w.holds.wait = new Promise<void>(() => {});
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    void w.player.stop();
    await settle();
    expect(w.closed).toEqual([]);
    await w.player.stop(true);
    expect(w.closed).toHaveLength(1);
    expect(w.closed[0]).toMatchObject({ id: "s1", keepalive: true });
  });

  it("does not send a page that is going away waiting for a report", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.holds.sync = new Promise<void>(() => {});
    w.holds.wait = new Promise<void>(() => {});
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    await w.player.stop(true);
    expect(w.closed).toHaveLength(1);
    expect(w.closed[0].keepalive).toBe(true);
  });

  it("does not count time twice when a replaced session's report is answered late", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    let release = () => {};
    w.holds.sync = new Promise<void>((resolve) => {
      release = resolve;
    });
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.synced).toHaveLength(1);
    w.audio.emit("error");
    await settle();
    expect(w.audio.src).toBe("/api/playback/sessions/s2/tracks/0");
    w.audio.ready(600);
    w.holds.sync = undefined;
    release();
    await settle();
    w.clock.now += 1000;
    w.audio.at(16);
    w.player.pause();
    await settle();
    expect(w.synced.at(-1)).toMatchObject({ id: "s2", report: { listened_ms: 1000 } });
  });

  it("pauses and resumes while a seek into another track loads", async () => {
    const w = world({ tracks: 2, lengths: [60_000, 60_000] });
    await w.player.play(TARGET);
    w.audio.ready(60);
    expect(w.player.state.status).toBe("playing");
    w.player.seek(90_000);
    // A browser pauses the element for the new source without an event.
    w.audio.paused = true;
    expect(w.player.state.status).toBe("loading");
    w.player.toggle();
    expect(w.player.state.status).toBe("paused");
    w.audio.ready(60);
    expect(w.audio.paused).toBe(true);
    w.player.toggle();
    expect(w.audio.paused).toBe(false);
    expect(w.player.state.status).toBe("playing");
    expect(w.audio.currentTime).toBe(30);
  });

  it("stays paused through a seek into another track after the browser paused it", async () => {
    const w = world({ tracks: 2, lengths: [60_000, 60_000] });
    await w.player.play(TARGET);
    w.audio.ready(60);
    expect(w.player.state.status).toBe("playing");
    // Not through the player: an interruption the browser reports.
    w.audio.pause();
    expect(w.player.state.status).toBe("paused");
    w.player.seek(90_000);
    w.audio.ready(60);
    expect(w.audio.paused).toBe(true);
    expect(w.player.state.status).toBe("paused");
    expect(w.audio.currentTime).toBe(30);
  });

  it("keeps a bookmark added before the list of bookmarks arrives", async () => {
    const w = world();
    let release = () => {};
    w.holds.manifest = new Promise<void>((resolve) => {
      release = resolve;
    });
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.audio.at(9);
    await w.player.addBookmark("the door");
    w.holds.manifest = undefined;
    release();
    await settle();
    expect(w.player.state.bookmarks.map((bookmark) => bookmark.id)).toEqual(["b1", "b9000"]);
  });

  it("reads the bookmarks again for as long as the listener keeps adding them", async () => {
    const w = world();
    let release = () => {};
    const gate = () => {
      w.holds.manifest = new Promise<void>((resolve) => {
        release = resolve;
      });
    };
    gate();
    await w.player.play(TARGET);
    w.audio.ready(600);
    for (const second of [9, 10, 11]) {
      w.audio.at(second);
      await w.player.addBookmark("");
      const answer = release;
      if (second === 11) w.holds.manifest = undefined;
      else gate();
      answer();
      await settle();
    }
    expect(w.player.state.bookmarks.map((bookmark) => bookmark.id)).toEqual([
      "b1",
      "b9000",
      "b10000",
      "b11000",
    ]);
  });

  it("closes a session whose tracks cannot be read", async () => {
    const w = world({ tracks: 2, lengths: [60_000, 60_000] });
    w.failures.probe = new Error("unreachable");
    await w.player.play(TARGET);
    expect(w.player.state.status).toBe("error");
    expect(w.closed.map((sent) => sent.id)).toEqual(["s1"]);
  });

  it("tells a caller that reads before it plays whether its choice still stands", async () => {
    const w = world();
    const first = w.player.claim();
    expect(first()).toBe(true);
    // A later choice replaces it, whichever read finishes first.
    const second = w.player.claim();
    expect(first()).toBe(false);
    expect(second()).toBe(true);
    await w.player.play(TARGET);
    expect(second()).toBe(false);
    const third = w.player.claim();
    await w.player.stop();
    expect(third()).toBe(false);
  });

  it("drops a pending choice when the listener goes back to the loaded book", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.player.pause();
    const other = w.player.claim();
    // Asking for the loaded book only resumes it, and is still the later choice.
    await w.player.play(TARGET);
    expect(w.opened).toEqual(["ed1"]);
    expect(other()).toBe(false);
  });

  it("lets a choice still being read stand when the loaded book's session fails", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    const choice = w.player.claim();
    w.audio.emit("error");
    await settle();
    w.audio.emit("error");
    await settle();
    expect(w.player.state.status).toBe("error");
    expect(choice()).toBe(true);
  });

  it("sends a report the ended session refused to a session a failed stream already opened", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    let release = () => {};
    w.holds.sync = new Promise<void>((resolve) => {
      release = resolve;
    });
    w.clock.now = SYNC_EVERY_MS;
    w.audio.at(15);
    await settle();
    expect(w.synced.map((sent) => sent.id)).toEqual(["s1"]);
    w.audio.emit("error");
    await settle();
    expect(w.opened).toEqual(["ed1", "ed1"]);
    w.holds.sync = undefined;
    w.failures.syncLate = new ApiError(409, "session_ended", { code: "session_ended" });
    release();
    await settle();
    w.failures.syncLate = undefined;
    await settle();
    expect(w.opened).toEqual(["ed1", "ed1"]);
    expect(w.synced.at(-1)).toMatchObject({ id: "s2", report: { position_ms: 15_000 } });
  });

  it("starts the next book when the close of the one before never answers", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.holds.close = new Promise<void>(() => {});
    w.holds.switchWait = Promise.resolve();
    await w.player.play({ ...TARGET, editionId: "ed2" });
    expect(w.closed.map((sent) => sent.id)).toEqual(["s1"]);
    expect(w.opened).toEqual(["ed1", "ed2"]);
    expect(w.audio.src).toBe("/api/playback/sessions/s2/tracks/0");
  });

  it("opens a new session to go on from a place sought back to after the end", async () => {
    const w = world();
    w.flags.finishedNow = true;
    await w.player.play(TARGET);
    w.audio.ready(100);
    w.audio.at(100);
    w.audio.paused = true;
    w.audio.emit("ended");
    await settle();
    w.player.seek(40_000);
    w.player.resume();
    await settle();
    expect(w.closed.map((sent) => sent.id)).toEqual(["s1"]);
    expect(w.opened).toEqual(["ed1", "ed1"]);
    w.audio.ready(100);
    expect(w.audio.currentTime).toBe(40);
    // An ordinary pause and seek in the new session keeps it.
    w.player.pause();
    w.player.seek(20_000);
    w.player.resume();
    await settle();
    expect(w.opened).toEqual(["ed1", "ed1"]);
  });

  it("keeps the book and says so when it cannot be marked finished", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    w.failures.setProgress = new ApiError(503, "storage", { code: "storage" });
    await expect(w.player.markFinished()).rejects.toBeInstanceOf(ApiError);
    expect(w.player.state.status).toBe("error");
    expect(w.player.state.target).toEqual(TARGET);
    expect(w.player.state.error).toContain("could not be marked finished");
    // The action is still there to press again.
    w.failures.setProgress = undefined;
    await w.player.markFinished();
    expect(w.finished).toEqual(["ed1"]);
    expect(w.player.state.status).toBe("idle");
  });

  it("marks the book finished and unloads it", async () => {
    const w = world();
    await w.player.play(TARGET);
    w.audio.ready(600);
    void w.player.markFinished();
    await w.player.settled();
    expect(w.finished).toEqual(["ed1"]);
    expect(w.closed).toHaveLength(1);
    expect(w.player.state.status).toBe("idle");
  });

  it("shows the captions of the track it plays when the listener wants them", async () => {
    const w = world({ startMs: 11_000, captioned: [0], captionsOn: true });
    const path = "/api/playback/sessions/s1/tracks/0/captions";
    w.captions.files[path] =
      "WEBVTT\n\n00:00:10.000 --> 00:00:12.000\nIt was a truth\nwidely known\n\n" +
      "00:00:20.000 --> 00:00:22.000\nthat a man\n";
    expect(w.player.state.captionsOn).toBe(true);
    await w.player.play(TARGET);
    expect(w.player.state.captioned).toBe(true);
    expect(w.captions.read).toEqual([path]);
    // Read before the track is found: nothing shows until its place is known.
    await settle();
    expect(w.player.state.caption).toBeNull();
    w.audio.ready(3600);
    expect(w.player.state.caption).toEqual(["It was a truth", "widely known"]);
    const shown = w.player.state.caption;
    w.audio.at(11.5);
    expect(w.player.state.caption).toBe(shown);
    w.audio.at(15);
    expect(w.player.state.caption).toBeNull();
    w.player.seek(21_000);
    expect(w.player.state.caption).toEqual(["that a man"]);
    w.player.setCaptions(false);
    expect(w.player.state.caption).toBeNull();
    expect(w.player.state.captionsOn).toBe(false);
    w.audio.at(21.5);
    expect(w.player.state.caption).toBeNull();
    w.player.setCaptions(false);
    expect(w.captions.stored).toEqual([false]);
    // Turned on again while the track plays: read anew, shown when it answers.
    w.player.setCaptions(true);
    expect(w.captions.read).toEqual([path, path]);
    await settle();
    expect(w.player.state.caption).toEqual(["that a man"]);
    expect(w.captions.stored).toEqual([false, true]);
    await w.player.stop();
    expect(w.player.state.caption).toBeNull();
    expect(w.player.state.captioned).toBe(false);
    expect(w.player.state.captionsOn).toBe(true);
  });

  it("reads no captions until the listener wants them, and only where a track has them", async () => {
    const w = world({ tracks: 2, lengths: [60_000, 60_000], captioned: [1] });
    w.captions.files["/api/playback/sessions/s1/tracks/1/captions"] =
      "WEBVTT\n\n00:00:00.000 --> 00:00:30.000\nsecond track\n";
    expect(w.player.state.captionsOn).toBe(false);
    await w.player.play(TARGET);
    w.audio.ready(60);
    expect(w.player.state.captioned).toBe(true);
    w.player.setCaptions(true);
    await settle();
    // The first track has none.
    expect(w.captions.read).toEqual([]);
    expect(w.player.state.caption).toBeNull();
    w.player.seek(65_000);
    w.audio.ready(60);
    await settle();
    expect(w.captions.read).toEqual(["/api/playback/sessions/s1/tracks/1/captions"]);
    expect(w.player.state.caption).toEqual(["second track"]);
    // Back in the first track, the second one's captions are put away.
    w.player.seek(5000);
    expect(w.player.state.caption).toBeNull();
    w.audio.ready(60);
    w.audio.at(6);
    expect(w.player.state.caption).toBeNull();
  });

  it("plays on without captions that cannot be read or answer late", async () => {
    const w = world({ captioned: [0], captionsOn: true });
    w.failures.captions = new ApiError(404, "no_captions", { code: "no_captions" });
    await w.player.play(TARGET);
    w.audio.ready(3600);
    await settle();
    expect(w.player.state.status).toBe("playing");
    expect(w.player.state.caption).toBeNull();
    expect(w.player.state.error).toBeNull();
    // An answer for captions the listener has since turned off is dropped.
    w.failures.captions = undefined;
    w.captions.files["/api/playback/sessions/s1/tracks/0/captions"] =
      "WEBVTT\n\n00:00:00.000 --> 00:10:00.000\nlate\n";
    let release = () => {};
    w.holds.captions = new Promise<void>((resolve) => {
      release = resolve;
    });
    w.player.setCaptions(false);
    w.player.setCaptions(true);
    w.player.setCaptions(false);
    release();
    await settle();
    w.audio.at(5);
    expect(w.player.state.caption).toBeNull();
  });

  it("ignores controls with nothing loaded", async () => {
    const w = world();
    w.player.seek(5000);
    w.player.resume();
    w.player.pause();
    await w.player.addBookmark("");
    await w.player.markFinished();
    w.player.setCaptions(true);
    expect(w.captions.read).toEqual([]);
    w.audio.emit("timeupdate");
    expect(w.player.state.status).toBe("idle");
    expect(w.opened).toHaveLength(0);
  });
});

describe("playbackErrorText", () => {
  it("has words for each refusal", () => {
    const text = (status: number, code?: string) =>
      playbackErrorText(new ApiError(status, code ?? "x", { code }));
    expect(text(403)).toBe("Sign in as a library user to listen.");
    expect(text(404, "unknown_session")).toBe("This book is no longer in your library.");
    expect(text(421, "misdirected")).toContain("another server");
    expect(text(503, "unavailable")).toContain("storage");
    expect(text(500)).toBe("This book could not be played.");
  });
});
