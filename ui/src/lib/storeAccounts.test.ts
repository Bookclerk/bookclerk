import { describe, expect, it } from "vitest";
import { accountCheckedLine, accountStoreName, isSignedOut } from "./storeAccounts";

describe("accountCheckedLine", () => {
  const now = new Date(2026, 11, 23, 16, 0);

  it("says when the account was read and what it holds", () => {
    const today = new Date(2026, 11, 23, 15, 2).toISOString();
    const line = accountCheckedLine({ enabled: true, checked_at: today, title_count: 9 }, now);
    expect(line).toMatch(/^Checked today at .*02.*, 9 books$/);
    const before = new Date(2026, 11, 20, 15, 2).toISOString();
    const older = accountCheckedLine({ enabled: true, checked_at: before, title_count: 1 }, now);
    expect(older).toMatch(/^Checked .*20.*, 1 book$/);
    expect(older).not.toContain("today");
  });

  it("says so before the first read", () => {
    expect(accountCheckedLine({ enabled: true, title_count: 0 }, now)).toBe(
      "Not checked yet, 0 books",
    );
  });
});

describe("accountStoreName", () => {
  it("takes the store's own name, else the best known one", () => {
    const stores = [{ id: "echo", name: "Echo Books" }];
    expect(accountStoreName({ source: "echo" }, stores)).toBe("Echo Books");
    expect(accountStoreName({ source: "libro" }, stores)).toBe("Libro.fm");
  });
});

describe("isSignedOut", () => {
  it("is every state but active", () => {
    expect(isSignedOut({ connection_status: "active" })).toBe(false);
    expect(isSignedOut({ connection_status: "revoked" })).toBe(true);
  });
});
