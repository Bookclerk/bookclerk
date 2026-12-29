import { describe, expect, it } from "vitest";
import {
  deliveryNote,
  duration,
  deliveryState,
  groupJobs,
  jobNote,
  jobProgress,
  jobTitle,
  openDeliveries,
  rowTime,
} from "./activity";
import type { EventDeliveryInfo, JobInfo } from "./api";

/** Midday, so an hour either way is the same day. */
const NOW = new Date(2026, 0, 15, 12, 0);

/**
 * A time before {@link NOW}.
 *
 * @param minutes - How long before.
 * @returns RFC 3339 time.
 */
function ago(minutes: number): string {
  return new Date(NOW.getTime() - minutes * 60_000).toISOString();
}

/**
 * A job, a running download unless said otherwise.
 *
 * @param more - What differs.
 * @returns The job.
 */
function job(more: Partial<JobInfo> = {}): JobInfo {
  return {
    id: "j",
    kind: "acquire",
    status: "running",
    detail: null,
    created_at: ago(5),
    title_id: "B01",
    book: { work_id: "w", title: "Dracula" },
    ...more,
  };
}

/** How a failed download is asked for again. */
const AGAIN: NonNullable<JobInfo["retry"]> = {
  action: "acquire",
  titles: ["B01"],
  force: false,
  pdf_only: false,
};

/**
 * A delivery, waiting unless said otherwise.
 *
 * @param more - What differs.
 * @returns The delivery.
 */
function delivery(more: Partial<EventDeliveryInfo> = {}): EventDeliveryInfo {
  return {
    id: "d",
    eventId: "e",
    pluginId: "discord",
    state: "pending",
    attemptCount: 0,
    leaseGeneration: 0,
    invocationSequence: 0,
    outcome: null,
    errorMessage: null,
    runAfter: ago(-10),
    updatedAt: ago(1),
    cancelRequested: false,
    resourceClass: "network",
    resumePending: false,
    hasCheckpoint: false,
    ...more,
  };
}

describe("duration", () => {
  it("uses the unit a person would", () => {
    expect(duration(0)).toBe("0 ms");
    expect(duration(849.6)).toBe("850 ms");
    expect(duration(3_240)).toBe("3.2 s");
    expect(duration(15_389)).toBe("15 s");
    expect(duration(89_000)).toBe("89 s");
    expect(duration(12 * 60_000)).toBe("12 min");
    expect(duration(3 * 3_600_000)).toBe("3 h");
  });

  it("never rounds up to a value the next unit would say", () => {
    expect(duration(999.7)).toBe("1 s");
    expect(duration(9_980)).toBe("10 s");
    expect(duration(89_700)).toBe("2 min");
  });
});

describe("jobTitle", () => {
  it("names the book in every state", () => {
    expect(jobTitle(job({ status: "pending" }))).toBe("Dracula");
    expect(jobTitle(job())).toBe("Downloading Dracula");
    expect(jobTitle(job({ status: "failed" }))).toBe("Dracula did not download");
    expect(jobTitle(job({ status: "succeeded" }))).toBe("Added Dracula");
    expect(jobTitle(job({ status: "cancelled" }))).toBe("Cancelled: Dracula");
  });

  it("falls back to the id asked for, then to every waiting book", () => {
    expect(jobTitle(job({ book: null }))).toBe("Downloading a book (B01)");
    expect(jobTitle(job({ book: null, title_id: null }))).toBe("Downloading every waiting book");
  });

  it("tells a copy and a PDF from a download", () => {
    expect(jobTitle(job({ convert: "mp3:128k" }))).toBe("Making a copy of Dracula as MP3");
    expect(jobTitle(job({ copies_only: true }))).toBe(
      "Copying Dracula to the destinations missing it",
    );
    expect(
      jobTitle(
        job({
          copies_only: true,
          book: null,
          title_id: null,
          status: "succeeded",
          progress: "filled=3 failed=0",
        }),
      ),
    ).toBe("Copied 3 books to the destinations missing them");
    expect(jobTitle(job({ pdf_only: true, status: "succeeded" }))).toBe(
      "Downloaded the PDF of Dracula",
    );
  });

  it("says what a fill that ended came to", () => {
    const ended = (progress: string | null, more: Partial<JobInfo> = {}) =>
      jobTitle(job({ copies_only: true, status: "succeeded", progress, ...more }));
    const all = { book: null, title_id: null };
    expect(ended("filled=1 failed=0")).toBe("Copied Dracula to the destinations missing it");
    expect(ended("filled=0 failed=0")).toBe("Found no copy of Dracula to make");
    expect(ended("filled=1 failed=0", all)).toBe("Copied 1 book to the destinations missing it");
    expect(ended("filled=0 failed=0", all)).toBe("Found no book to copy");
    expect(ended(null, all)).toBe("Copied stored books to the destinations missing them");
    const kits = { ...all, account: "kit" };
    expect(ended("filled=0 failed=0", kits)).toBe(
      "Found no book to copy from the store account kit",
    );
    expect(ended("filled=2 failed=0", kits)).toBe(
      "Copied 2 books from the store account kit to the destinations missing them",
    );
    expect(ended(null, { ...kits, status: "running" })).toBe(
      "Copying stored books from the store account kit to the destinations missing them",
    );
  });

  it("says what a download that ended came to", () => {
    const ended = (progress: string, more: Partial<JobInfo> = {}) =>
      jobTitle(job({ status: "succeeded", progress, ...more }));
    const all = { book: null, title_id: null };
    expect(ended("acquired=1 matched=0 failed=0")).toBe("Added Dracula");
    expect(ended("acquired=0 matched=1 failed=0")).toBe("Added Dracula");
    expect(ended("acquired=0 matched=0 failed=1")).toBe("Dracula did not download");
    expect(ended("acquired=0 failed=1 (on a host)")).toBe("Dracula did not download");
    expect(ended("nothing to acquire")).toBe("Nothing to download for Dracula");
    expect(ended("nothing to acquire", all)).toBe("No book was waiting");
    expect(ended("acquired=3 matched=0 failed=2", all)).toBe("Downloaded 3 of 5 books");
    expect(ended("acquired=0 matched=0 failed=2", all)).toBe("2 books did not download");
    expect(ended("acquired=4 matched=0 failed=0", all)).toBe("Downloaded every waiting book");
  });

  it("names a scan's account, an app, and a kind it does not know", () => {
    const other = { title_id: null, book: null };
    expect(jobTitle(job({ ...other, kind: "scan" }))).toBe("Checking the stores for new books");
    expect(jobTitle(job({ ...other, kind: "scan", account: "robin", status: "failed" }))).toBe(
      "Checking the store account robin failed",
    );
    expect(jobTitle(job({ ...other, kind: "integration_scan", plugin: "libro" }))).toBe(
      "Reading the books in Libro.fm",
    );
    expect(jobTitle(job({ ...other, kind: "cache_sweep" }))).toBe("Clearing out old pictures");
    expect(jobTitle(job({ ...other, kind: "edition_match" }))).toBe("Looking up book details");
    expect(jobTitle(job({ ...other, kind: "brand_new", status: "failed" }))).toBe(
      "The job brand_new failed",
    );
    expect(jobTitle(job({ kind: "branch_request" }))).toBe("Getting Dracula from a branch");
    expect(jobTitle(job({ kind: "chapter_align" }))).toBe("Lining up the chapters of Dracula");
  });
});

describe("jobProgress", () => {
  it("reads counts and percentages, and nothing else", () => {
    expect(jobProgress(job({ progress: "62%" }))).toBe(0.62);
    // The third of four is being fetched: two are done.
    expect(jobProgress(job({ progress: "3/4 acquiring Dracula" }))).toBe(0.5);
    expect(jobProgress(job({ progress: "10 of 40 titles" }))).toBe(0.25);
    expect(jobProgress(job({ progress: "1/0 acquiring" }))).toBeNull();
    expect(jobProgress(job({ progress: "copying" }))).toBeNull();
    expect(jobProgress(job())).toBeNull();
  });
});

describe("jobNote", () => {
  it("says why a job failed even when it had progress", () => {
    const failed = job({
      status: "failed",
      progress: "1/1 acquiring Dracula",
      detail: "1/1 acquiring Dracula",
      error: "Audible stopped answering",
      attempt_count: 3,
      max_attempts: 3,
      finished_at: ago(5),
    });
    expect(jobNote(failed, NOW)).toMatch(/^Audible stopped answering · try 3 of 3 · /);
    expect(jobNote(job({ status: "failed" }), NOW)).toBe("No reason given");
  });

  it("says why a job waits for another try", () => {
    expect(
      jobNote(
        job({ status: "pending", error: "rate limited", attempt_count: 1, max_attempts: 3 }),
        NOW,
      ),
    ).toBe("rate limited · try 1 of 3");
    expect(jobNote(job({ status: "pending" }), NOW)).toMatch(/^Asked for /);
  });

  it("says what a running job is at", () => {
    expect(jobNote(job({ progress: "62%", attempt_count: 1 }), NOW)).toBe("62% · try 1");
    expect(jobNote(job(), NOW)).toBe("Started");
  });
});

describe("rowTime", () => {
  it("adds the day only when it is not today", () => {
    expect(rowTime(ago(60), NOW)).not.toMatch(/2026/);
    expect(rowTime(ago(3000), NOW)).toMatch(/2026/);
    expect(rowTime(null, NOW)).toBe("");
    expect(rowTime("nonsense", NOW)).toBe("");
  });
});

describe("groupJobs", () => {
  const jobs = [
    job({ id: "late", status: "pending" }),
    job({ id: "next", status: "pending" }),
    job({ id: "run" }),
    job({ id: "bad", status: "failed", finished_at: ago(3), retry: AGAIN }),
    job({
      id: "repeated",
      status: "failed",
      superseded: true,
      retry: AGAIN,
      finished_at: ago(4),
    }),
    job({ id: "sweep", kind: "cache_sweep", status: "succeeded", finished_at: ago(6) }),
    job({ id: "old", status: "succeeded", finished_at: ago(3000) }),
  ];
  const ids = (list: JobInfo[]) => list.map(({ id }) => id);

  it("puts each job in one part, the next waiting one first", () => {
    const groups = groupJobs(jobs, NOW, false);
    expect(ids(groups.needsYou)).toEqual(["bad"]);
    expect(ids(groups.running)).toEqual(["run"]);
    expect(ids(groups.waiting)).toEqual(["next", "late"]);
    expect(ids(groups.today)).toEqual(["repeated"]);
    expect(ids(groups.earlier)).toEqual(["old"]);
    expect(groups.hiddenUpkeep).toBe(1);
  });

  it("lists upkeep when asked, and always when it failed", () => {
    const groups = groupJobs(jobs, NOW, true);
    expect(ids(groups.today)).toEqual(["repeated", "sweep"]);
    expect(groups.hiddenUpkeep).toBe(0);
    // Nobody can repeat it from here, so it waits for nobody.
    const failed = groupJobs(
      [job({ kind: "cache_sweep", status: "failed", finished_at: ago(1) })],
      NOW,
      false,
    );
    expect(failed.needsYou).toEqual([]);
    expect(failed.today).toHaveLength(1);
  });
});

describe("deliveries", () => {
  it("lists the unfinished ones, what needs someone first", () => {
    const rows = [
      delivery({ id: "wait" }),
      delivery({ id: "run", state: "running" }),
      delivery({ id: "done", state: "acked" }),
      delivery({ id: "paused", hasCheckpoint: true }),
      delivery({ id: "dead", state: "dead_letter" }),
    ];
    expect(openDeliveries(rows).map(({ row, state }) => [row.id, state])).toEqual([
      ["dead", "stopped"],
      ["paused", "paused"],
      ["run", "running"],
      ["wait", "waiting"],
    ]);
    expect(deliveryState(delivery({ state: "acked" }))).toBeNull();
  });

  it("says where each stands", () => {
    const dead = delivery({ attemptCount: 5, errorMessage: "refused" });
    expect(deliveryNote(dead, "stopped", NOW)).toBe("Stopped after 5 tries: refused");
    expect(deliveryNote(delivery({ attemptCount: 1 }), "stopped", NOW)).toBe("Stopped after 1 try");
    expect(deliveryNote(delivery(), "paused", NOW)).toBe("Paused part way");
    expect(deliveryNote(delivery({ attemptCount: 2 }), "running", NOW)).toBe("Running, try 2");
    expect(deliveryNote(delivery({ cancelRequested: true }), "running", NOW)).toBe("Stopping");
    expect(deliveryNote(delivery(), "waiting", NOW)).toBe("Waiting");
    expect(deliveryNote(dead, "waiting", NOW)).toMatch(/^Tries again .*, after 5 tries: refused$/);
  });
});
