import { describe, expect, it } from "vitest";
import type { PortalConnection, PortalConnectionPermission, PortalPersonalSync } from "./api";
import { withEditsSince, type ConnectionEdit } from "./connectionEdits";

/**
 * A connection for the tests.
 *
 * @param account - The store account id.
 * @returns The connection, with no pace and no store sync.
 */
function connection(account: string): PortalConnection {
  return { plugin_key: "audible", account_id: account } as PortalConnection;
}

/** The store sync switched off. */
const off: PortalPersonalSync = {
  enabled: false,
  reads: ["position"],
  writes: ["position"],
  pulled_at: null,
  pushed_at: null,
  last_error: null,
};

/** A store-sync change on account `a`, numbered 3. */
const syncOff: ConnectionEdit = {
  seq: 3,
  plugin_key: "audible",
  account_id: "a",
  patch: { personal_sync: off },
};

describe("withEditsSince", () => {
  it("keeps a refreshed list and lays later changes over it", () => {
    const refreshed = [connection("b")];
    expect(withEditsSince(refreshed, [syncOff], 2)).toEqual(refreshed);
    const both = [connection("a"), connection("b")];
    const out = withEditsSince(both, [syncOff], 2);
    expect(out[0]).toHaveProperty("personal_sync", off);
    expect(out[1]).toBe(both[1]);
  });

  it("keeps both answers when two permissions are answered at once", () => {
    const asked = (permission: string) =>
      ({ permission, answer: "asked" }) as PortalConnectionPermission;
    const list = [{ ...connection("a"), permissions: [asked("one"), asked("two")] }];
    const allow = (seq: number, permission: string): ConnectionEdit => ({
      ...syncOff,
      seq,
      patch: { permission: { ...asked(permission), answer: "allowed" } },
    });
    const out = withEditsSince(list, [allow(1, "one"), allow(2, "two")], 0);
    expect(out[0]?.permissions.map((one) => one.answer)).toEqual(["allowed", "allowed"]);
  });

  it("leaves changes the read already saw", () => {
    const list = [connection("a")];
    expect(withEditsSince(list, [syncOff], 3)).toBe(list);
  });
});
