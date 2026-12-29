import { describe, expect, it } from "vitest";
import {
  accountMailName,
  emailProblemWords,
  outcomeWords,
  recipientWords,
  type DeliveryOutcomeView,
  type DeliveryRecipientView,
  type DeliveryReportKind,
  type DeliveryState,
} from "@/lib/deliveries";

/**
 * A log row.
 *
 * @param state - What sending came to.
 * @param rest - What differs from a first, unexplained attempt.
 * @returns The row.
 */
function row(state: DeliveryState, rest: Partial<DeliveryOutcomeView> = {}): DeliveryOutcomeView {
  return { state, attempts: 1, reason: null, report: null, ...rest };
}

/**
 * A service's report.
 *
 * @param kind - What it said.
 * @param code - Its code.
 * @returns The report.
 */
function report(kind: DeliveryReportKind, code: string | null = null) {
  return { kind, code, at: "2026-12-26T10:00:00+00:00" };
}

describe("outcomeWords", () => {
  it("never claims delivery for a message a service only took", () => {
    const states: DeliveryState[] = ["pending", "accepted", "ambiguous", "failed", "dropped"];
    for (const state of states) {
      const words = outcomeWords(row(state));
      expect(`${words.label} ${words.detail ?? ""}`).not.toMatch(/deliver|arriv/i);
      expect(words.tone).not.toBe("good");
    }
    expect(outcomeWords(row("delivered")).label).toBe("Delivered");
  });

  it("goes by the service's later report", () => {
    expect(outcomeWords(row("accepted", { report: report("delivered") })).label).toBe("Delivered");
    expect(outcomeWords(row("accepted", { report: report("delayed") })).label).toBe("Delayed");
    const bounced = outcomeWords(row("accepted", { report: report("bounced", "5.1.1") }));
    expect(bounced).toEqual({
      label: "Returned",
      detail: "The address does not take mail (5.1.1)",
      tone: "bad",
    });
    expect(outcomeWords(row("accepted", { report: report("complaint") })).tone).toBe("bad");
  });

  it("shows a retry before the report on an earlier attempt", () => {
    for (const kind of ["delivered", "delayed", "bounced", "complaint"] as const) {
      const words = outcomeWords(row("pending", { reason: "unavailable", report: report(kind) }));
      expect(words).toEqual({ label: "Trying again", detail: "unavailable", tone: "plain" });
    }
  });

  it("tells a first wait from a retry", () => {
    expect(outcomeWords(row("pending", { attempts: 0 })).label).toBe("Waiting to be sent");
    expect(outcomeWords(row("pending", { reason: "unavailable" }))).toEqual({
      label: "Trying again",
      detail: "unavailable",
      tone: "plain",
    });
  });
});

describe("recipientWords", () => {
  it("names each recipient's own outcome", () => {
    const one = (rest: Partial<DeliveryRecipientView>) =>
      recipientWords({
        label: "o***@example.com",
        state: "accepted",
        code: null,
        report: null,
        ...rest,
      }).label;
    expect(one({})).toBe("Handed over");
    expect(one({ state: "delivered" })).toBe("Delivered");
    expect(one({ state: "ambiguous" })).toBe("Not certain");
    expect(one({ state: "deferred", code: "451" })).toBe("Put off (451)");
    expect(one({ state: "rejected", code: "550 5.1.1" })).toBe("Refused (550 5.1.1)");
    expect(one({ report: report("bounced") })).toBe("Returned");
  });
});

describe("account mail", () => {
  it("names the kinds and leaves an unknown one readable", () => {
    expect(accountMailName("invite")).toBe("Invitation");
    expect(accountMailName("later_kind")).toBe("later_kind");
  });

  it("says how to correct an address that fails", () => {
    expect(emailProblemWords("bounced")).toMatch(/another address/);
    expect(emailProblemWords("complaint")).toMatch(/spam/);
    expect(emailProblemWords(null)).toBeNull();
    expect(emailProblemWords(undefined)).toBeNull();
  });
});
