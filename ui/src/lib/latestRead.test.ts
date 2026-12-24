import { describe, expect, it } from "vitest";
import { coalesced, LatestRead } from "./latestRead";

describe("LatestRead", () => {
  it("applies reads that answer in the order they started", () => {
    const reads = new LatestRead();
    const first = reads.begin();
    const second = reads.begin();
    expect(reads.accept(first)).toBe(true);
    expect(reads.accept(second)).toBe(true);
  });

  it("drops an older read that answers after a newer one", () => {
    const reads = new LatestRead();
    const slow = reads.begin();
    const live = reads.begin();
    expect(reads.accept(live)).toBe(true);
    expect(reads.accept(slow)).toBe(false);
    // A read started after the newest applied one still applies.
    expect(reads.accept(reads.begin())).toBe(true);
  });

  it("applies each ticket at most once", () => {
    const reads = new LatestRead();
    const only = reads.begin();
    expect(reads.accept(only)).toBe(true);
    expect(reads.accept(only)).toBe(false);
  });
});

describe("coalesced", () => {
  /**
   * A read the test answers by hand.
   *
   * @returns The read, and one answer for each time it started.
   */
  function slowRead() {
    const answers: { ok: () => void; fail: () => void }[] = [];
    const read = () =>
      new Promise<void>((resolve, reject) => {
        answers.push({ ok: resolve, fail: () => reject(new Error("offline")) });
      });
    return { answers, read };
  }

  it("runs one read at a time and one more for all who asked meanwhile", async () => {
    const { answers, read } = slowRead();
    const refresh = coalesced(read);
    const first = refresh();
    const later = [refresh(), refresh(), refresh()];
    expect(answers).toHaveLength(1);
    answers[0].ok();
    await first;
    await Promise.resolve();
    expect(answers).toHaveLength(2);
    answers[1].ok();
    await Promise.all(later);
    expect(answers).toHaveLength(2);
    void refresh();
    expect(answers).toHaveLength(3);
  });

  it("does not start a second read between one and its follow-up", async () => {
    const { answers, read } = slowRead();
    const refresh = coalesced(read);
    const chained = refresh().then(() => refresh());
    const later = refresh();
    answers[0].ok();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(answers).toHaveLength(2);
    answers[1].ok();
    await Promise.all([chained, later]);
    expect(answers).toHaveLength(2);
  });

  it("reads again after a read that failed", async () => {
    const { answers, read } = slowRead();
    const refresh = coalesced(read);
    const first = refresh();
    const later = refresh();
    answers[0].fail();
    await expect(first).rejects.toThrow("offline");
    await Promise.resolve();
    expect(answers).toHaveLength(2);
    answers[1].ok();
    await expect(later).resolves.toBeUndefined();
  });
});
