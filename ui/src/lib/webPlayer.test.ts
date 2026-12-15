import { describe, expect, it, vi } from "vitest";
import type { MediaSource, MediaSourceState } from "./mediaSession";
import { SamplePlayer, type SampleAudio, type SampleState } from "./samplePlayer";
import {
  coverArtwork,
  followBarInSession,
  playerName,
  stopSampleWhenBookStarts,
} from "./webPlayer";

describe("playerName", () => {
  it("names the browser", () => {
    expect(
      playerName("Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0"),
    ).toBe("Web (Firefox)");
    expect(
      playerName("Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36"),
    ).toBe("Web (Chrome)");
    expect(playerName("Mozilla/5.0 AppleWebKit/537.36 Chrome/140.0 Safari/537.36 Edg/140.0")).toBe(
      "Web (Edge)",
    );
    expect(playerName("Mozilla/5.0 AppleWebKit/537.36 Chrome/140.0 Safari/537.36 OPR/120.0")).toBe(
      "Web (Opera)",
    );
    expect(
      playerName("Mozilla/5.0 (Macintosh) AppleWebKit/605.1.15 Version/19.0 Safari/605.1.15"),
    ).toBe("Web (Safari)");
    expect(playerName("curl/8")).toBe("Web");
  });
});

describe("coverArtwork", () => {
  it("offers the two processed sizes of a cover", () => {
    expect(coverArtwork("/api/covers/abc")).toEqual([
      { src: "/api/covers/abc/128", sizes: "128x128" },
      { src: "/api/covers/abc/360", sizes: "360x360" },
    ]);
  });

  it("offers nothing without a usable cover", () => {
    expect(coverArtwork(null)).toEqual([]);
    expect(coverArtwork("https://elsewhere.example/c.jpg")).toEqual([]);
  });
});

describe("stopSampleWhenBookStarts", () => {
  it("stops the sample only when the book starts", () => {
    const book = { state: { status: "paused" as MediaSourceState["status"] } };
    const sample = { state: { target: {} as unknown } as SampleState, stop: vi.fn() };
    const listener = stopSampleWhenBookStarts(book, sample as never);
    book.state.status = "playing";
    listener();
    expect(sample.stop).toHaveBeenCalledTimes(1);
    // Still playing (a position tick before the pause lands): left alone.
    listener();
    expect(sample.stop).toHaveBeenCalledTimes(1);
  });

  it("leaves a sample started over a playing book", () => {
    const book = { state: { status: "playing" as MediaSourceState["status"] } };
    const sample = { state: { target: {} as unknown } as SampleState, stop: vi.fn() };
    const listener = stopSampleWhenBookStarts(book, sample as never);
    listener();
    book.state.status = "paused";
    listener();
    expect(sample.stop).not.toHaveBeenCalled();
  });
});

describe("followBarInSession", () => {
  it("binds the sample while it is loaded, then the book again", () => {
    const sample = new SamplePlayer({
      audio: () =>
        ({
          src: "",
          currentTime: 0,
          duration: Number.NaN,
          seekable: { length: 0, start: () => 0, end: () => 0 },
          error: null,
          ended: false,
          play: () => Promise.resolve(),
          pause: () => {},
          load: () => {},
          removeAttribute: () => {},
          addEventListener: () => {},
        }) as SampleAudio,
      pauseBook: () => {},
      probeLength: () => Promise.resolve(null),
    });
    const book = { state: { status: "idle", target: null, positionMs: 0, durationMs: null } };
    const bound: { source: unknown; title: string }[] = [];
    const unbinds: unknown[] = [];
    followBarInSession(book as unknown as MediaSource, sample, (source, describe) => {
      bound.push({ source, title: describe({ title: "T", artist: "", artwork: [] }).title });
      return () => unbinds.push(source);
    });
    expect(bound).toEqual([{ source: book, title: "T" }]);
    sample.play({
      key: "k",
      title: "T",
      authors: null,
      coverPath: null,
      sample: { url: "/api/samples/x", kind: "store" },
    });
    expect(bound.at(-1)).toEqual({ source: sample, title: "T (sample)" });
    expect(unbinds).toEqual([book]);
    sample.stop();
    expect(bound.at(-1)).toEqual({ source: book, title: "T" });
    expect(unbinds).toEqual([book, sample]);
  });
});
