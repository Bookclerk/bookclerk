import { afterEach, describe, expect, it, vi } from "vitest";
import {
  BEFORE_SIGN_OUT_WAIT_MS,
  beforeSignOut,
  signOut,
  startImpersonate,
  stopImpersonate,
} from "./api";
import { lookupGeneration } from "./lookupCache";

/** Removers of the work the running test registered. */
const registered: (() => void)[] = [];

/**
 * Registers work with {@link beforeSignOut} that is removed when the test
 * ends, however it ends: work left behind would run in the next test.
 *
 * @param task - The work.
 * @returns Removes the work now.
 */
function register(task: () => Promise<void>): () => void {
  const remove = beforeSignOut(task);
  registered.push(remove);
  return remove;
}

afterEach(() => {
  for (const remove of registered.splice(0)) remove();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("signOut", () => {
  it("falls back to the user session's sign-out only when refused", async () => {
    const order: string[] = [];
    let refusal: () => Response = () => new Response("", { status: 401 });
    vi.stubGlobal("fetch", async (url: string) => {
      order.push(url);
      return url === "/api/auth/logout" ? refusal() : new Response("{}", { status: 200 });
    });
    await signOut();
    expect(order).toEqual(["/api/auth/logout", "/api/portal/logout"]);
    order.length = 0;
    refusal = () => Response.json({ error: "session_check_unavailable" }, { status: 503 });
    await signOut();
    expect(order).toEqual(["/api/auth/logout", "/api/portal/logout"]);

    // Neither a proxy's error nor a lost connection says the operator
    // session is over: the page must not claim a sign-out.
    order.length = 0;
    refusal = () => new Response("Bad Gateway", { status: 502 });
    await expect(signOut()).rejects.toThrow("Bad Gateway");
    refusal = () => {
      throw new TypeError("Failed to fetch");
    };
    await expect(signOut()).rejects.toThrow("Failed to fetch");
    expect(order).toEqual(["/api/auth/logout", "/api/auth/logout"]);
  });

  it("finishes registered work before the session is revoked", async () => {
    const order: string[] = [];
    vi.stubGlobal("fetch", async (url: string) => {
      order.push(url);
      return new Response("{}", { status: 200 });
    });
    const remove = register(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
      order.push("closed");
    });
    const failing = register(async () => {
      throw new Error("offline");
    });
    await signOut();
    // Twice: the second pass ends what started while the first was out.
    expect(order).toEqual(["closed", "closed", "/api/auth/logout"]);

    remove();
    failing();
    order.length = 0;
    await signOut();
    expect(order).toEqual(["/api/auth/logout"]);
  });

  it("signs out past work that throws or never answers", async () => {
    vi.useFakeTimers();
    const order: string[] = [];
    vi.stubGlobal("fetch", async (url: string) => {
      order.push(url);
      return new Response("{}", { status: 200 });
    });
    register(() => {
      throw new Error("broken before it began");
    });
    register(() => new Promise<void>(() => {}));
    const done = signOut();
    await vi.advanceTimersByTimeAsync(BEFORE_SIGN_OUT_WAIT_MS - 1);
    expect(order).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    await done;
    expect(order).toEqual(["/api/auth/logout"]);
  });

  it("ends what started during a wait that ran out, before the identity changes", async () => {
    vi.useFakeTimers();
    const order: string[] = [];
    vi.stubGlobal("fetch", async (url: string) => {
      order.push(url);
      return new Response("{}", { status: 200 });
    });
    let runs = 0;
    register(() => {
      runs += 1;
      order.push(`closing ${runs}`);
      // The first close never answers; the second finds what started since.
      return runs === 1 ? new Promise<void>(() => {}) : Promise.resolve();
    });
    const done = signOut();
    await vi.advanceTimersByTimeAsync(BEFORE_SIGN_OUT_WAIT_MS);
    await done;
    expect(order).toEqual(["closing 1", "closing 2", "/api/auth/logout"]);
  });

  it("ends what started during a wait that did not run out, and waits for it", async () => {
    const order: string[] = [];
    vi.stubGlobal("fetch", async (url: string) => {
      order.push(url);
      return new Response("{}", { status: 200 });
    });
    let runs = 0;
    register(async () => {
      runs += 1;
      const run = runs;
      await new Promise((resolve) => setTimeout(resolve, 0));
      order.push(`closed ${run}`);
    });
    await signOut();
    expect(order).toEqual(["closed 1", "closed 2", "/api/auth/logout"]);
  });

  it("runs the after callback once the identity request answered or failed", async () => {
    const order: string[] = [];
    let fail = false;
    vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
      order.push(`${init.method} ${url}`);
      return new Response("{}", { status: fail ? 500 : 200 });
    });
    const removers = [
      beforeSignOut(
        async () => {
          order.push("held");
        },
        () => {
          throw new Error("broken");
        },
      ),
      beforeSignOut(
        async () => {},
        () => order.push("released"),
      ),
    ];
    registered.push(...removers);
    await startImpersonate(7);
    expect(order).toEqual(["held", "held", "POST /api/auth/impersonate", "released"]);
    order.length = 0;
    fail = true;
    await expect(stopImpersonate()).rejects.toThrow();
    expect(order).toEqual(["held", "held", "DELETE /api/auth/impersonate", "released"]);
    for (const remove of removers) remove();
    order.length = 0;
    fail = false;
    await startImpersonate(7);
    expect(order).toEqual(["POST /api/auth/impersonate"]);
  });

  it("finishes registered work before impersonation starts or stops", async () => {
    const order: string[] = [];
    vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
      order.push(`${init.method} ${url}`);
      return new Response("{}", { status: 200 });
    });
    const remove = register(async () => {
      order.push("closed");
    });
    await startImpersonate(7);
    await stopImpersonate();
    expect(order).toEqual([
      "closed",
      "closed",
      "POST /api/auth/impersonate",
      "closed",
      "closed",
      "DELETE /api/auth/impersonate",
    ]);
    remove();
  });

  it("leaves nothing of one identity to the next when impersonation starts or stops", async () => {
    const asked: number[] = [];
    vi.stubGlobal("fetch", async () => {
      asked.push(lookupGeneration());
      return new Response("{}", { status: 200 });
    });
    for (const change of [() => startImpersonate(7), stopImpersonate]) {
      const before = lookupGeneration();
      await change();
      const during = asked.pop();
      // What waited before the request, and what was asked for during it.
      expect(during).not.toBe(before);
      expect(lookupGeneration()).not.toBe(during);
    }
  });
});
