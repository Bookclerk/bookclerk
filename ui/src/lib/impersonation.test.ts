import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  impersonationOverNotice,
  oneTabAtATime,
  STOP_BEFORE_END_MS,
  watchImpersonation,
} from "./impersonation";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("watchImpersonation", () => {
  it("calls once, before the impersonation ends", () => {
    const onEnding = vi.fn();
    const watch = watchImpersonation(60, onEnding);
    vi.advanceTimersByTime(60_000 - STOP_BEFORE_END_MS - 1);
    expect(onEnding).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(onEnding).toHaveBeenCalledOnce();
    expect(watch.over()).toBe(false);
    vi.advanceTimersByTime(STOP_BEFORE_END_MS);
    expect(onEnding).toHaveBeenCalledOnce();
    expect(watch.over()).toBe(true);
  });

  it("notices at once after the computer slept past the end", () => {
    const onEnding = vi.fn();
    watchImpersonation(600, onEnding);
    vi.setSystemTime(Date.now() + 1_200_000);
    vi.advanceTimersByTime(1_000);
    expect(onEnding).toHaveBeenCalledOnce();
  });

  it("stays quiet once stopped", () => {
    const onEnding = vi.fn();
    watchImpersonation(20, onEnding).stop();
    vi.advanceTimersByTime(60_000);
    expect(onEnding).not.toHaveBeenCalled();
  });
});

describe("impersonationOverNotice", () => {
  it("names the person, or their number without a name", () => {
    expect(impersonationOverNotice({ user_id: 7, display_name: "Sam" })).toContain(
      "impersonating Sam.",
    );
    expect(impersonationOverNotice({ user_id: 7, display_name: " " })).toContain("user #7.");
  });
});

describe("oneTabAtATime", () => {
  it("runs the work under a lock where the browser has them", async () => {
    const request = vi.fn((_name: string, work: () => Promise<string>) => work());
    vi.stubGlobal("navigator", { locks: { request } });
    await expect(oneTabAtATime(() => Promise.resolve("done"))).resolves.toBe("done");
    expect(request).toHaveBeenCalledOnce();
  });

  it("runs the work directly where it has none", async () => {
    vi.stubGlobal("navigator", {});
    await expect(oneTabAtATime(() => Promise.resolve("done"))).resolves.toBe("done");
  });
});
