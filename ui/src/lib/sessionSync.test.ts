import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

/** Channels open in the running test, across its simulated tabs. */
const open: FakeChannel[] = [];

/** A `BroadcastChannel` that delivers at once, to every channel but itself. */
class FakeChannel extends EventTarget {
  readonly name: string;

  constructor(name: string) {
    super();
    this.name = name;
    open.push(this);
  }

  postMessage(data: unknown): void {
    for (const other of open) {
      if (other !== this && other.name === this.name) {
        other.dispatchEvent(new MessageEvent("message", { data }));
      }
    }
  }
}

/**
 * Loads fresh copies of the modules, as another tab would.
 *
 * @returns The tab's API helpers and session channel.
 */
async function tab() {
  vi.resetModules();
  return { api: await import("./api"), sync: await import("./sessionSync") };
}

beforeEach(() => {
  open.length = 0;
  vi.stubGlobal("BroadcastChannel", FakeChannel);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("session changes across tabs", () => {
  it("reach the other tabs and not the one that made them", async () => {
    vi.stubGlobal("fetch", async () => new Response("{}", { status: 200 }));
    const first = await tab();
    const second = await tab();
    const own = vi.fn();
    const heard: string[] = [];
    first.sync.onSessionChange(own);
    const stop = second.sync.onSessionChange((change) => heard.push(change));

    await first.api.signOut();
    await first.api.portalLogout();
    await first.api.startImpersonate(7);
    await first.api.stopImpersonate();
    expect(heard).toEqual(["identity", "identity", "identity", "identity"]);
    heard.length = 0;
    await first.api.elevate("");
    await first.api.passkeyElevateFinish({ challenge_id: "c", credential: {} });
    await first.api.endElevation();
    expect(heard).toEqual(["elevation", "elevation", "elevation"]);
    expect(own).not.toHaveBeenCalled();

    heard.length = 0;
    stop();
    first.sync.announceSessionChange("identity");
    expect(heard).toEqual([]);
  });

  it("are announced only once the library made them", async () => {
    vi.stubGlobal("fetch", async () => new Response("{}", { status: 503 }));
    const first = await tab();
    const second = await tab();
    const heard = vi.fn();
    second.sync.onSessionChange(heard);
    await expect(first.api.logout()).rejects.toThrow();
    await expect(first.api.portalLogout()).rejects.toThrow();
    await expect(first.api.startImpersonate(7)).rejects.toThrow();
    await expect(first.api.elevate("")).rejects.toThrow();
    expect(heard).not.toHaveBeenCalled();
  });

  it("are announced once, on the page load that follows single sign-on", async () => {
    const stored = new Map<string, string>();
    vi.stubGlobal("sessionStorage", {
      getItem: (key: string) => stored.get(key) ?? null,
      setItem: (key: string, value: string) => stored.set(key, value),
      removeItem: (key: string) => stored.delete(key),
    });
    const heard: string[] = [];
    const other = await tab();
    other.sync.onSessionChange((change) => heard.push(change));
    const leaving = await tab();
    leaving.sync.announceOnReturn("elevation");
    expect(heard).toEqual([]);
    const back = await tab();
    back.sync.announceReturn();
    back.sync.announceReturn();
    expect(heard).toEqual(["elevation"]);
  });

  it("ignores messages it does not know", async () => {
    const { sync } = await tab();
    const heard = vi.fn();
    sync.onSessionChange(heard);
    new FakeChannel("bookclerk.session").postMessage("something newer");
    expect(heard).not.toHaveBeenCalled();
  });

  it("does nothing in a browser without BroadcastChannel", async () => {
    vi.stubGlobal("BroadcastChannel", undefined);
    const { sync } = await tab();
    const stop = sync.onSessionChange(() => undefined);
    sync.announceSessionChange("identity");
    stop();
  });
});

describe("leaveIdentity", () => {
  it("ends the work of the identity that is gone, then lets new work start", async () => {
    const { api } = await tab();
    const order: string[] = [];
    api.beforeSignOut(
      async () => {
        order.push("ended");
      },
      () => order.push("released"),
    );
    await api.leaveIdentity();
    expect(order).toEqual(["ended", "ended", "released"]);
  });
});
