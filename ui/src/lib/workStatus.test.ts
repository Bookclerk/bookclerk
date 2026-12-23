import { describe, expect, it } from "vitest";
import type { AcquireStatus, MediaKind } from "@/lib/api";
import { workFormats, workSeries, workStatus } from "@/lib/workStatus";

/** A viewer who listens, at normal speed. */
const LISTENER = { personal: true, speed: 1 };

/**
 * A row in one acquire state.
 *
 * @param acquire_status - The state.
 * @param media_kinds - Its formats.
 * @returns The fields the state line reads.
 */
function row(acquire_status: AcquireStatus, media_kinds: MediaKind[] = ["audio"]) {
  return { acquire_status, media_kinds };
}

describe("workStatus", () => {
  it.each([
    ["not_acquired", "Not acquired", "bad"],
    ["error", "Did not download", "bad"],
    ["queued", "Queued", "quiet"],
    ["downloading", "Downloading", "quiet"],
  ] as const)("says %s before anything about listening", (status, label, tone) => {
    expect(workStatus(row(status), { is_finished: true, is_started: true }, LISTENER)).toEqual({
      label,
      tone,
    });
  });

  it("says where the listener is in a book that is here", () => {
    const here = row("acquired");
    const label = (listening?: Parameters<typeof workStatus>[1], speed = 1) =>
      workStatus(here, listening, { personal: true, speed }).label;
    expect(label()).toBe("Not started");
    expect(label({ is_finished: true, is_started: true })).toBe("Finished");
    expect(label({ is_finished: false, is_started: true, position_ms: 1000 })).toBe("Started");
    // Audiobookshelf can tell the share of a book without a place in it.
    expect(label({ is_finished: false, is_started: true })).toBe("Started");
    expect(label({ is_finished: false, is_started: false })).toBe("Not started");
    const half = {
      is_finished: false,
      is_started: true,
      position_ms: 3_600_000,
      duration_ms: 7_200_000,
    };
    expect(label(half)).toBe("1 h 0 min left");
    expect(label(half, 2)).toBe("30 min left");
    // Back at its first second.
    expect(label({ ...half, is_finished: true, position_ms: 0 })).toBe("2 h 0 min left");
    // Started again after finishing it.
    expect(label({ ...half, is_finished: true })).toBe("1 h 0 min left");
  });

  it("only says a book is here to someone who does not listen, or for a book to read", () => {
    expect(workStatus(row("acquired"), undefined, { personal: false, speed: 1 }).label).toBe(
      "Acquired",
    );
    expect(workStatus(row("acquired", ["ebook"]), undefined, LISTENER).label).toBe("Acquired");
  });
});

describe("row text", () => {
  it("names formats and the place in a series", () => {
    expect(workFormats({ kind: "book", media_kinds: ["audio", "ebook"] })).toBe("Audio, Ebook");
    expect(workFormats({ kind: "podcast", media_kinds: ["audio"] })).toBe("Podcast, Audio");
    expect(workSeries({ series: "Earthsea", series_position: "1.5" })).toBe("Earthsea #1.5");
    expect(workSeries({ series: "Earthsea", series_position: null })).toBe("Earthsea");
    expect(workSeries({ series: null, series_position: null })).toBeNull();
  });
});
