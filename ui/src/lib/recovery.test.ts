import { afterEach, describe, expect, it, vi } from "vitest";
import { checkPasswordReset, listRecoveries } from "./api";
import { isCancelRecoveryPath } from "./routes";

/**
 * Answers requests in order with JSON bodies, standing in for the daemon,
 * and records the URLs asked for.
 *
 * @param bodies - One response body per request.
 * @returns The URLs, filled in as requests arrive.
 */
function answers(bodies: unknown[]): string[] {
  const urls: string[] = [];
  vi.stubGlobal("window", globalThis);
  vi.stubGlobal(
    "fetch",
    vi.fn((url: string) => {
      urls.push(url);
      const body = bodies[urls.length - 1];
      return Promise.resolve(
        new Response(JSON.stringify(body), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        }),
      );
    }),
  );
  return urls;
}

afterEach(() => {
  vi.unstubAllGlobals();
});

/**
 * A pending recovery as the library lists it.
 *
 * @param id - The recovering user's id.
 * @returns The list entry.
 */
function pending(id: number) {
  return {
    user_id: id,
    display_name: null,
    role: "member",
    email: `u${id}@example.com`,
    started_at: "2026-01-15T12:00:00Z",
    completes_at: null,
    actionable: true,
  };
}

describe("listRecoveries", () => {
  it("follows the pages until the last", async () => {
    const urls = answers([
      { recoveries: [pending(2)], next_after: 2 },
      { recoveries: [pending(5)], next_after: 5 },
      { recoveries: [], next_after: null },
    ]);
    const all = await listRecoveries();
    expect(all.map((r) => r.user_id)).toEqual([2, 5]);
    expect(urls).toEqual([
      "/api/users/recoveries",
      "/api/users/recoveries?after=2",
      "/api/users/recoveries?after=5",
    ]);
  });
});

describe("checkPasswordReset", () => {
  it("reads the recovery wait, and null when only an approval completes it", async () => {
    answers([
      { second_factor: "passkey", recovery_code: false, recovery_delay_days: 3 },
      { second_factor: "totp", recovery_code: true, recovery_delay_days: null },
    ]);
    expect((await checkPasswordReset("t")).recovery_delay_days).toBe(3);
    expect((await checkPasswordReset("t")).recovery_delay_days).toBeNull();
  });
});

describe("isCancelRecoveryPath", () => {
  it("matches the cancel page with or without a trailing slash", () => {
    expect(isCancelRecoveryPath("/cancel-recovery")).toBe(true);
    expect(isCancelRecoveryPath("/cancel-recovery/")).toBe(true);
    expect(isCancelRecoveryPath("/reset-password")).toBe(false);
  });
});
