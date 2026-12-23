import { describe, expect, it } from "vitest";
import type { PortalConnection } from "@/lib/api";
import { activeConnections, connectedLine, signInEnded, type StoreSignIn } from "@/lib/storeSignIn";

/**
 * A connection of `source`, active unless told otherwise.
 *
 * @param source - The store's id.
 * @param account_id - The store account.
 * @param connection_status - Its status.
 * @returns The connection, with only the fields the module reads.
 */
function connection(source: string, account_id: string, connection_status = "active") {
  return {
    source,
    plugin_key: `test:${source}`,
    account_id,
    connection_status,
  } as PortalConnection;
}

/**
 * An Audible sign-in started after read 3.
 *
 * @param before - The connections there were then.
 * @returns The sign-in.
 */
function started(before: PortalConnection[]): StoreSignIn {
  return {
    sourceId: "audible",
    name: "Audible",
    url: "/api/portal/sign-in/abc",
    before: activeConnections(before, "audible"),
    startedAt: 3,
  };
}

describe("signInEnded", () => {
  const first = connection("audible", "a1");

  it("waits while the library lists the sign-in as open", () => {
    const read = { connections: [first], signing_in: ["audible"] };
    expect(signInEnded(started([first]), read, 4)).toBeNull();
  });

  it("reports an account connected in the tab of an earlier try", () => {
    const read = { connections: [first], signing_in: ["audible"] };
    expect(signInEnded(started([]), read, 4)).toBe(connectedLine("Audible"));
  });

  it("ignores a read that started before the sign-in", () => {
    const read = { connections: [], signing_in: [] };
    expect(signInEnded(started([]), read, 3)).toBeNull();
  });

  it("reports a new account, beside others and after a revoke", () => {
    const second = { connections: [first, connection("audible", "a2")], signing_in: [] };
    expect(signInEnded(started([first]), second, 4)).toBe(connectedLine("Audible"));
    const back = { connections: [first], signing_in: ["libro"] };
    const revoked = connection("audible", "a1", "revoked");
    expect(signInEnded(started([revoked]), back, 4)).toBe(connectedLine("Audible"));
  });

  it("says when nothing was added", () => {
    const same = { connections: [first], signing_in: [] };
    expect(signInEnded(started([first]), same, 4)).toContain("No new account was added");
    const other = { connections: [connection("libro", "l1")], signing_in: [] };
    expect(signInEnded(started([]), other, 4)).toContain("without connecting an account");
  });
});
