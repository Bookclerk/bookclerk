import { describe, expect, it } from "vitest";
import {
  SPEEDS,
  shareOf,
  spreadMarkers,
  timelineStretch,
  chapterAt,
  formatClock,
  formatRemaining,
  locate,
  nearestSpeed,
  nextChapterStart,
  previousChapterStart,
  speedLabel,
  trackStarts,
} from "./playerTimeline";

describe("trackStarts", () => {
  it("starts each track where the one before ends", () => {
    expect(trackStarts([1000, 2500, 400])).toEqual([0, 1000, 3500]);
    expect(trackStarts([])).toEqual([]);
  });

  it("counts a nonsense length as nothing", () => {
    expect(trackStarts([1000, -5, 300])).toEqual([0, 1000, 1000]);
  });
});

describe("locate", () => {
  const tracks = [1000, 2000, 3000];

  it("finds the track a position falls in", () => {
    expect(locate(tracks, 0)).toEqual({ index: 0, offsetMs: 0 });
    expect(locate(tracks, 999)).toEqual({ index: 0, offsetMs: 999 });
    expect(locate(tracks, 1000)).toEqual({ index: 1, offsetMs: 0 });
    expect(locate(tracks, 4200)).toEqual({ index: 2, offsetMs: 1200 });
  });

  it("clamps to the start and the end", () => {
    expect(locate(tracks, -40)).toEqual({ index: 0, offsetMs: 0 });
    expect(locate(tracks, 99_000)).toEqual({ index: 2, offsetMs: 3000 });
  });

  it("treats one file of unknown length as the whole timeline", () => {
    expect(locate([Number.POSITIVE_INFINITY], 75_000)).toEqual({ index: 0, offsetMs: 75_000 });
  });

  it("answers the start for no tracks", () => {
    expect(locate([], 500)).toEqual({ index: 0, offsetMs: 0 });
  });
});

describe("formatClock", () => {
  it("shows hours only when there are some", () => {
    expect(formatClock(0)).toBe("0:00");
    expect(formatClock(123_000)).toBe("2:03");
    expect(formatClock(3_723_000)).toBe("1:02:03");
  });

  it("reads nonsense as zero", () => {
    expect(formatClock(-1)).toBe("0:00");
    expect(formatClock(Number.NaN)).toBe("0:00");
  });
});

describe("formatRemaining", () => {
  it("divides what is left by the speed", () => {
    expect(formatRemaining(3_600_000, 1)).toBe("1 h 0 min");
    expect(formatRemaining(3_600_000, 2)).toBe("30 min");
    expect(formatRemaining(17_520_000, 1)).toBe("4 h 52 min");
  });

  it("says so under a minute", () => {
    expect(formatRemaining(40_000, 1)).toBe("less than a minute");
    expect(formatRemaining(-5, 1)).toBe("less than a minute");
  });
});

describe("speeds", () => {
  it("snaps a stored value to an offered speed", () => {
    expect(nearestSpeed("1.24")).toBe(1.25);
    expect(nearestSpeed(9)).toBe(3);
    expect(nearestSpeed(0.1)).toBe(0.5);
    for (const speed of SPEEDS) expect(nearestSpeed(speed)).toBe(speed);
  });

  it("falls back to normal speed", () => {
    expect(nearestSpeed(null)).toBe(1);
    expect(nearestSpeed("fast")).toBe(1);
    expect(nearestSpeed(-2)).toBe(1);
  });

  it("labels a speed without trailing zeros", () => {
    expect(speedLabel(1)).toBe("1×");
    expect(speedLabel(1.2)).toBe("1.2×");
    expect(speedLabel(1.75)).toBe("1.75×");
  });
});

describe("chapters", () => {
  // A part holding two chapters, then a second part.
  const chapters = [
    { start_ms: 0, end_ms: 0 },
    { start_ms: 0, end_ms: 600_000 },
    { start_ms: 600_000, end_ms: 1_800_000 },
    { start_ms: 1_800_000, end_ms: 3_600_000 },
  ];

  it("finds the innermost chapter playing", () => {
    expect(chapterAt(chapters, 0)).toBe(1);
    expect(chapterAt(chapters, 599_999)).toBe(1);
    expect(chapterAt(chapters, 600_000)).toBe(2);
    expect(chapterAt(chapters, 9_999_999)).toBe(3);
    expect(chapterAt([], 5)).toBe(-1);
    expect(chapterAt([{ start_ms: 10, end_ms: 20 }], 5)).toBe(-1);
  });

  it("goes back to this chapter's start, or the one before near it", () => {
    expect(previousChapterStart(chapters, 700_000)).toBe(600_000);
    expect(previousChapterStart(chapters, 601_000)).toBe(0);
    expect(previousChapterStart(chapters, 1_000)).toBe(0);
    expect(previousChapterStart([], 50_000)).toBe(0);
  });

  it("goes forward to the next start, or nowhere in the last", () => {
    expect(nextChapterStart(chapters, 0)).toBe(600_000);
    expect(nextChapterStart(chapters, 700_000)).toBe(1_800_000);
    expect(nextChapterStart(chapters, 1_800_000)).toBeNull();
  });
});

describe("timelineStretch", () => {
  const chapters = [
    { start_ms: 1000, end_ms: 5000 },
    { start_ms: 5000, end_ms: 5000 },
  ];

  it("is the chapter being heard, the last one ending with the book", () => {
    expect(timelineStretch("chapter", chapters, 2000, 9000)).toEqual({
      startMs: 1000,
      endMs: 5000,
      chapter: 0,
    });
    expect(timelineStretch("chapter", chapters, 6000, 9000)).toEqual({
      startMs: 5000,
      endMs: 9000,
      chapter: 1,
    });
  });

  it("is the whole book when asked, before the first chapter and without any", () => {
    const whole = { startMs: 0, endMs: 9000, chapter: null };
    expect(timelineStretch("book", chapters, 2000, 9000)).toEqual(whole);
    expect(timelineStretch("chapter", chapters, 500, 9000)).toEqual(whole);
    expect(timelineStretch("chapter", [], 500, 9000)).toEqual(whole);
    // The last chapter has no known end yet.
    expect(timelineStretch("chapter", chapters, 6000, null).chapter).toBeNull();
  });

  it("places a position on a stretch", () => {
    const stretch = timelineStretch("chapter", chapters, 2000, 9000);
    expect(shareOf(stretch, 2000)).toBe(0.25);
    expect(shareOf(stretch, 0)).toBe(0);
    expect(shareOf(stretch, 8000)).toBe(1);
    expect(shareOf({ startMs: 0, endMs: 0, chapter: null }, 10)).toBe(0);
  });
});

describe("spreadMarkers", () => {
  it("leaves markers with room where they belong", () => {
    expect(spreadMarkers([0.2, 0.6], 0.1)).toEqual([0.2, 0.6]);
    expect(spreadMarkers([], 0.1)).toEqual([]);
  });

  it("moves close ones apart, in order and on the line", () => {
    for (const shares of [[0, 0, 0.05], [0.98, 1, 1], [0.5, 0.5, 0.5], Array(40).fill(0.3)]) {
      const placed = spreadMarkers(shares, 0.1);
      const room = Math.min(0.1, 1 / shares.length);
      expect(placed[0]).toBeGreaterThanOrEqual(room / 2 - 1e-9);
      expect(placed.at(-1)).toBeLessThanOrEqual(1 - room / 2 + 1e-9);
      for (let index = 1; index < placed.length; index += 1) {
        expect(placed[index] - placed[index - 1]).toBeGreaterThanOrEqual(room - 1e-9);
      }
    }
  });

  it("keeps the ends free when asked", () => {
    const placed = spreadMarkers([0, 0.5, 1], 0.1, { before: 0.05, after: 0.1 });
    expect(placed[0]).toBeCloseTo(0.1);
    expect(placed[1]).toBe(0.5);
    expect(placed[2]).toBeCloseTo(0.85);
    const full = spreadMarkers(Array(40).fill(1), 0.1, { before: 0.1, after: 0.1 });
    expect(full[0]).toBeGreaterThanOrEqual(0.1);
    expect(full.at(-1)).toBeLessThanOrEqual(0.9);
  });
});
