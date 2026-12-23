import { describe, expect, it } from "vitest";
import type { AcquireStatus, MediaKind } from "@/lib/api";
import type { PlaybackProgress } from "@/lib/playback";
import { listeningByWork, workFormats, workSeries, workStatus } from "@/lib/workStatus";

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

/**
 * A progress row.
 *
 * @param work_id - Its work.
 * @param over - Fields to change.
 * @returns The row.
 */
function progress(work_id: string | null, over: Partial<PlaybackProgress> = {}): PlaybackProgress {
  return {
    edition_id: `edition-${work_id}`,
    work_id,
    position_ms: 60_000,
    duration_ms: 3_600_000,
    is_finished: false,
    started_at: "2026-01-01T00:00:00Z",
    finished_at: null,
    updated_at: "2026-01-02T00:00:00Z",
    ...over,
  };
}

describe("workStatus", () => {
  it.each([
    ["not_acquired", "Not acquired", "bad"],
    ["error", "Did not download", "bad"],
    ["queued", "Queued", "quiet"],
    ["downloading", "Downloading", "quiet"],
  ] as const)("says %s before anything about listening", (status, label, tone) => {
    expect(workStatus(row(status), { is_finished: true }, LISTENER)).toEqual({ label, tone });
  });

  it("says where the listener is in a book that is here", () => {
    const here = row("acquired");
    const label = (listening?: Parameters<typeof workStatus>[1], speed = 1) =>
      workStatus(here, listening, { personal: true, speed }).label;
    expect(label()).toBe("Not started");
    expect(label({ is_finished: true })).toBe("Finished");
    expect(label({ is_finished: false, position_ms: 1000 })).toBe("Started");
    const half = { is_finished: false, position_ms: 3_600_000, duration_ms: 7_200_000 };
    expect(label(half)).toBe("1 h 0 min left");
    expect(label(half, 2)).toBe("30 min left");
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

describe("listeningByWork", () => {
  it("keeps the newest row of each work and skips rows without one", () => {
    const map = listeningByWork([
      progress("a", { position_ms: 5 }),
      progress("a", { position_ms: 9 }),
      progress("b", { is_finished: true, duration_ms: null }),
      progress(null),
    ]);
    expect([...map]).toEqual([
      ["a", { is_finished: false, position_ms: 5, duration_ms: 3_600_000 }],
      ["b", { is_finished: true }],
    ]);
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
