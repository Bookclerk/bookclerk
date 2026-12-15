import { describe, expect, it } from "vitest";
import { ApiError } from "./api";
import { linkRedeemOutcome, parseLinkCallback } from "./linkedLibraries";

describe("linkRedeemOutcome", () => {
  it("treats no answer as lost, retryable and of unknown outcome", () => {
    expect(linkRedeemOutcome(new TypeError("offline"), false)).toEqual({
      lost: true,
      retry: true,
      unknown: true,
    });
  });

  it("treats the daemon's 504 deadline as no answer on the first try", () => {
    const timedOut = new ApiError(504, "x", { code: "timeout" });
    expect(linkRedeemOutcome(timedOut, false)).toEqual({
      lost: true,
      retry: true,
      unknown: true,
    });
  });

  it("calls a refusal after a lost try an unknown outcome", () => {
    const used = new ApiError(400, "x", { code: "refused" });
    expect(linkRedeemOutcome(used, true)).toEqual({ lost: false, retry: false, unknown: true });
    expect(linkRedeemOutcome(used, false)).toEqual({ lost: false, retry: false, unknown: false });
  });

  it("retries a session check the library could not make", () => {
    const busy = new ApiError(503, "x", { code: "session_check_unavailable" });
    expect(linkRedeemOutcome(busy, true)).toEqual({ lost: false, retry: true, unknown: true });
    expect(linkRedeemOutcome(busy, false)).toEqual({ lost: false, retry: true, unknown: false });
  });
});

describe("parseLinkCallback", () => {
  it("refuses a query without a state", () => {
    expect(parseLinkCallback("?code=abc")).toBeNull();
  });
});
