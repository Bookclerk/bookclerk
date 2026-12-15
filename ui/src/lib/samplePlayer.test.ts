import { describe, expect, it, vi } from "vitest";
import {
  SAMPLE_ERROR,
  SamplePlayer,
  keptUrl,
  type SampleAudio,
  type SampleTarget,
} from "./samplePlayer";

// An audio element stand-in: events are fired by hand.
function fakeAudio() {
  const handlers = new Map<string, (() => void)[]>();
  const audio = {
    src: "",
    currentTime: 0,
    duration: Number.NaN,
    // What the element can seek to: [start, end] pairs in seconds.
    ranges: [] as [number, number][],
    get seekable() {
      const ranges = audio.ranges;
      return {
        length: ranges.length,
        start: (index: number) => ranges[index][0],
        end: (index: number) => ranges[index][1],
      };
    },
    error: null as unknown,
    ended: false,
    paused: true,
    playResult: Promise.resolve() as Promise<void>,
    play: vi.fn(() => audio.playResult),
    pause: vi.fn(),
    load: vi.fn(),
    removeAttribute: vi.fn((name: string) => {
      if (name === "src") audio.src = "";
    }),
    addEventListener: (type: string, listener: () => void) => {
      handlers.set(type, [...(handlers.get(type) ?? []), listener]);
    },
    fire: (type: string) => {
      for (const listener of handlers.get(type) ?? []) listener();
    },
  };
  return audio;
}

function setup(probe: (url: string) => Promise<number | null> = () => Promise.resolve(null)) {
  const audio = fakeAudio();
  const pauseBook = vi.fn();
  const probeLength = vi.fn(probe);
  const player = new SamplePlayer({
    audio: () => audio as unknown as SampleAudio,
    pauseBook,
    probeLength,
  });
  return { audio, pauseBook, player, probeLength };
}

const target: SampleTarget = {
  key: "piranesi",
  title: "Piranesi",
  authors: "Susanna Clarke",
  coverPath: null,
  sample: { url: "/api/library/editions/ed/sample", kind: "edition" },
};

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("SamplePlayer", () => {
  it("loads the sample, pauses the book and shows it playing", () => {
    const { audio, pauseBook, player } = setup();
    player.play(target);
    expect(pauseBook).toHaveBeenCalled();
    expect(audio.src).toBe(target.sample.url);
    expect(player.state).toMatchObject({ status: "loading", target });
    audio.fire("playing");
    expect(player.state.status).toBe("playing");
    audio.duration = 300;
    audio.fire("durationchange");
    audio.currentTime = 12;
    audio.fire("timeupdate");
    expect(player.state).toMatchObject({ durationMs: 300_000, positionMs: 12_000 });
  });

  it("keeps the length unknown while the sample is still being cut", () => {
    const { audio, player } = setup();
    player.play(target);
    audio.duration = Number.POSITIVE_INFINITY;
    audio.fire("loadedmetadata");
    expect(player.state.durationMs).toBeNull();
  });

  it("takes a streamed sample's length from its kept copy, asked for once", async () => {
    let answer: (seconds: number | null) => void = () => {};
    const { audio, player, probeLength } = setup(
      () => new Promise((resolve) => (answer = resolve)),
    );
    player.play(target);
    audio.duration = Number.POSITIVE_INFINITY;
    audio.fire("durationchange");
    audio.fire("loadedmetadata");
    expect(probeLength).toHaveBeenCalledTimes(1);
    expect(probeLength).toHaveBeenCalledWith(keptUrl(target.sample.url));
    answer(180);
    await flush();
    expect(player.state.durationMs).toBe(180_000);
    // Further length-less reports keep the kept copy's length.
    audio.fire("durationchange");
    expect(player.state.durationMs).toBe(180_000);
    expect(probeLength).toHaveBeenCalledTimes(1);
    // The position is plotted against it.
    audio.fire("playing");
    audio.currentTime = 42;
    audio.fire("timeupdate");
    expect(player.state.positionMs).toBe(42_000);
    // The element's own length, once it knows one, wins.
    audio.duration = 179.5;
    audio.fire("durationchange");
    expect(player.state.durationMs).toBe(179_500);
  });

  it("drops a length answered for a sample no longer loaded", async () => {
    let answer: (seconds: number | null) => void = () => {};
    const { audio, player } = setup(() => new Promise((resolve) => (answer = resolve)));
    player.play(target);
    audio.duration = Number.POSITIVE_INFINITY;
    audio.fire("loadedmetadata");
    player.stop();
    answer(180);
    await flush();
    expect(player.state.durationMs).toBeNull();
  });

  it("keeps the length unknown when the kept copy has none", async () => {
    const { audio, player } = setup(() => Promise.reject(new Error("offline")));
    player.play(target);
    audio.duration = Number.POSITIVE_INFINITY;
    audio.fire("loadedmetadata");
    await flush();
    expect(player.state.durationMs).toBeNull();
  });

  it("seeks within a stream the element can seek", async () => {
    const { audio, player } = setup(() => Promise.resolve(180));
    player.play(target);
    audio.duration = Number.POSITIVE_INFINITY;
    audio.ranges = [[0, Number.POSITIVE_INFINITY]];
    audio.fire("loadedmetadata");
    await flush();
    audio.fire("playing");
    player.seek(120_000);
    expect(audio.currentTime).toBe(120);
    expect(audio.src).toBe(target.sample.url);
    expect(player.state.positionMs).toBe(120_000);
  });

  it("moves to the kept copy for a seek the stream cannot make", async () => {
    const { audio, player } = setup(() => Promise.resolve(180));
    player.play(target);
    audio.duration = Number.POSITIVE_INFINITY;
    audio.ranges = [[0, 6]];
    audio.fire("loadedmetadata");
    await flush();
    audio.fire("playing");
    audio.currentTime = 3;
    player.seek(120_000);
    expect(audio.src).toBe(keptUrl(target.sample.url));
    expect(audio.play).toHaveBeenCalledTimes(2);
    expect(player.state.positionMs).toBe(120_000);
    // The new source starts at zero; the asked position stays shown, and a
    // second seek meanwhile replaces it.
    audio.currentTime = 0;
    audio.fire("timeupdate");
    expect(player.state.positionMs).toBe(120_000);
    player.seek(90_000);
    audio.duration = 180;
    audio.ranges = [[0, 180]];
    audio.fire("loadedmetadata");
    expect(audio.currentTime).toBe(90);
    expect(player.state.durationMs).toBe(180_000);
    audio.currentTime = 91;
    audio.fire("timeupdate");
    expect(player.state.positionMs).toBe(91_000);
    // From now on the kept copy seeks by itself.
    player.seek(10_000);
    expect(audio.currentTime).toBe(10);
  });

  it("moves to the kept copy paused when the listener paused", async () => {
    const { audio, player } = setup(() => Promise.resolve(180));
    player.play(target);
    audio.duration = Number.POSITIVE_INFINITY;
    audio.fire("loadedmetadata");
    await flush();
    player.pause();
    player.seek(60_000);
    expect(audio.src).toBe(keptUrl(target.sample.url));
    expect(audio.play).toHaveBeenCalledTimes(1);
  });

  it("keeps playing what arrived when a streamed sample's connection fails", () => {
    const { audio, player } = setup();
    player.play(target);
    audio.fire("playing");
    audio.error = { code: 2 };
    audio.fire("error");
    expect(player.state).toMatchObject({ status: "playing", error: null });
    // Running out of audio afterwards is the error.
    audio.fire("waiting");
    expect(player.state).toMatchObject({ status: "error", error: SAMPLE_ERROR });
  });

  it("forgets a failure heard to the end, and one the listener paused through", () => {
    const { audio, player } = setup();
    player.play(target);
    audio.fire("playing");
    audio.fire("error");
    // At the end the element pauses first, then ends.
    audio.ended = true;
    audio.fire("pause");
    audio.fire("ended");
    expect(player.state).toMatchObject({ status: "paused", error: null });
    audio.ended = false;
    audio.fire("waiting");
    expect(player.state.error).toBeNull();

    player.play(target);
    audio.fire("playing");
    audio.fire("error");
    player.pause();
    audio.fire("pause");
    expect(player.state).toMatchObject({ status: "paused", error: null });
  });

  it("shows the failure when playback stops by itself after it", () => {
    const { audio, player } = setup();
    player.play(target);
    audio.fire("playing");
    audio.fire("error");
    audio.fire("pause");
    expect(player.state).toMatchObject({ status: "error", error: SAMPLE_ERROR });
  });

  it("pauses, resumes and seeks within the sample", () => {
    const { audio, pauseBook, player } = setup();
    player.play(target);
    audio.fire("playing");
    audio.duration = 300;
    audio.fire("durationchange");
    player.toggle();
    expect(audio.pause).toHaveBeenCalled();
    audio.fire("pause");
    expect(player.state.status).toBe("paused");
    pauseBook.mockClear();
    player.toggle();
    expect(pauseBook).toHaveBeenCalled();
    expect(audio.play).toHaveBeenCalledTimes(2);
    player.seek(400_000);
    expect(audio.currentTime).toBe(300);
    player.skip(-1_000_000);
    expect(audio.currentTime).toBe(0);
  });

  it("stays in the bar, paused, once it ends", () => {
    const { audio, player } = setup();
    player.play(target);
    audio.fire("playing");
    audio.fire("ended");
    expect(player.state).toMatchObject({ status: "paused", target });
  });

  it("stops and unloads, and ignores the events unloading fires", () => {
    const { audio, player } = setup();
    player.play(target);
    audio.fire("playing");
    player.stop();
    expect(player.state).toMatchObject({ status: "idle", target: null });
    expect(audio.removeAttribute).toHaveBeenCalledWith("src");
    expect(audio.load).toHaveBeenCalled();
    audio.fire("pause");
    audio.fire("error");
    expect(player.state).toMatchObject({ status: "idle", target: null });
  });

  it("falls back once to the store's sample when the edition's fails", async () => {
    const { audio, player } = setup();
    const fallback = vi.fn(async () => ({ url: "/api/samples/tok", kind: "store" as const }));
    player.play({ ...target, fallback });
    audio.error = new Error("decode");
    audio.fire("error");
    await flush();
    expect(fallback).toHaveBeenCalledTimes(1);
    expect(audio.src).toBe("/api/samples/tok");
    expect(player.state.status).toBe("loading");
    audio.fire("error");
    await flush();
    expect(fallback).toHaveBeenCalledTimes(1);
    expect(player.state).toMatchObject({ status: "error", error: SAMPLE_ERROR });
  });

  it("falls back to the store's sample once a failed edition's audio runs out", async () => {
    const { audio, player } = setup();
    const fallback = vi.fn(async () => ({ url: "/api/samples/tok", kind: "store" as const }));
    player.play({ ...target, fallback });
    audio.fire("playing");
    audio.fire("error");
    await flush();
    expect(fallback).not.toHaveBeenCalled();
    expect(player.state.status).toBe("playing");
    audio.fire("waiting");
    await flush();
    expect(fallback).toHaveBeenCalledTimes(1);
    expect(audio.src).toBe("/api/samples/tok");
    expect(player.state.status).toBe("loading");
  });

  it("settles a failure at once when the audio had already run out", async () => {
    const { audio, player } = setup();
    const fallback = vi.fn(async () => ({ url: "/api/samples/tok", kind: "store" as const }));
    player.play({ ...target, fallback });
    audio.fire("playing");
    audio.fire("waiting");
    audio.fire("error");
    await flush();
    expect(fallback).toHaveBeenCalledTimes(1);
    expect(audio.src).toBe("/api/samples/tok");
  });

  it("settles a failure deferred before a pause when the listener resumes", async () => {
    const { audio, player } = setup();
    const fallback = vi.fn(async () => ({ url: "/api/samples/tok", kind: "store" as const }));
    player.play({ ...target, fallback });
    audio.fire("playing");
    audio.fire("error");
    player.toggle();
    audio.fire("pause");
    await flush();
    expect(player.state.status).toBe("paused");
    expect(fallback).not.toHaveBeenCalled();
    player.resume();
    await flush();
    expect(fallback).toHaveBeenCalledTimes(1);
    expect(audio.src).toBe("/api/samples/tok");
  });

  it("loads the fallback paused when the listener paused while it was asked for", async () => {
    const { audio, player } = setup();
    let answer: (value: { url: string; kind: "store" }) => void = () => {};
    const fallback = vi.fn(
      () => new Promise<{ url: string; kind: "store" }>((resolve) => (answer = resolve)),
    );
    player.play({ ...target, fallback });
    audio.fire("error");
    player.toggle();
    expect(player.state.status).toBe("paused");
    const plays = audio.play.mock.calls.length;
    answer({ url: "/api/samples/tok", kind: "store" });
    await flush();
    expect(audio.src).toBe("/api/samples/tok");
    expect(audio.play.mock.calls.length).toBe(plays);
    expect(player.state.status).toBe("paused");
    player.toggle();
    expect(audio.play.mock.calls.length).toBe(plays + 1);
  });

  it("plays a failed sample again from the edition when resumed", async () => {
    const { audio, player } = setup();
    player.play(target);
    audio.fire("error");
    await flush();
    expect(player.state.status).toBe("error");
    player.resume();
    expect(player.state.status).toBe("loading");
    expect(audio.src).toBe(target.sample.url);
  });

  it("drops a fallback answered after another sample started", async () => {
    const { audio, player } = setup();
    let answer: (value: null) => void = () => {};
    const fallback = vi.fn(() => new Promise<null>((resolve) => (answer = resolve)));
    player.play({ ...target, fallback });
    audio.fire("error");
    const other = {
      ...target,
      key: "other",
      sample: { url: "/api/samples/o", kind: "store" as const },
    };
    player.play(other);
    answer(null);
    await flush();
    expect(player.state).toMatchObject({ status: "loading", target: other });
  });

  it("settles on paused when the browser blocks playback", async () => {
    const { audio, player } = setup();
    audio.playResult = Promise.reject(new DOMException("blocked", "NotAllowedError"));
    player.play(target);
    await flush();
    expect(player.state.status).toBe("paused");
  });
});
