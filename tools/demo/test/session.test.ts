// The session object against a scripted VM: every way a session ends must
// sign the stores out while it still can, forget the visitor's sign-ins,
// destroy the VM and record the end once, and no late step (a slow boot, a
// late answer, a second end) may bring an ended session back.

import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, it, vi } from "vitest";
import type { Env } from "../src/env.ts";
import { STOREFRONTS } from "../src/lifecycle.ts";
import type { LiveStatus, SessionState } from "../src/live.ts";
import { CLOSE_TOO_MANY, LIVE_PATH, LIVE_SYNC, MAX_LIVE_SOCKETS } from "../src/live.ts";
import { VisitorSession } from "../src/session.ts";
import { createD1 } from "../test-support/d1.ts";

/** The VM behind a session, as a test scripts and reads it. */
type Vm = {
  /** Whether the runtime reports the VM running. */
  running: boolean;
  /** Answers by `METHOD path`; anything else answers 404. */
  routes: Record<string, () => Response | Promise<Response>>;
  /** What reached the VM, in order: `METHOD path`, "start" and "destroy". */
  log: string[];
  /** Requests that reached the VM, by the same key. */
  requests: Map<string, Request>;
  /** Variables the VM was started with. */
  envVars: Record<string, string>;
  /** Runs while the VM starts, before the start resolves. */
  onStart: () => Promise<void> | void;
  /** Destroys left to fail. */
  failDestroys: number;
  /** Last scheduled alarm in Unix milliseconds, if armed. */
  alarm: number | null;
  /** Container settings passed at start. */
  options?: ContainerStartupOptions;
};

// A real DurableObject constructor accepts only a runtime-owned context.
// Keep its state and bindings here so the scripted VM can drive the native API.
vi.mock("cloudflare:workers", async (original) => ({
  ...(await original<typeof import("cloudflare:workers")>()),
  DurableObject: class {
    /** The scripted object context. */
    readonly ctx: DurableObjectState;
    /** The Worker's bindings. */
    readonly env: Env;
    /**
     * @param ctx - Object context.
     * @param env - Bindings.
     */
    constructor(ctx: DurableObjectState, env: Env) {
      this.ctx = ctx;
      this.env = env;
    }
  },
}));

const ID = "f".repeat(64);
const ORIGIN = "https://demo.example.test";
const PORTAL = "a".repeat(64);
const STORE = "b".repeat(64);
const SECRETS = { portalSession: PORTAL, storeSession: STORE };
const REVOKE_AUDIBLE = "POST /api/portal/sources/audible/connections/acct-1/revoke";
const REVOKE_LIBRO = "POST /api/portal/sources/libro/connections/acct-2/revoke";

/** Answers of a VM whose visitor signed in to two stores, one of which refuses the sign-out. */
const TWO_STORES: Vm["routes"] = {
  "GET /api/portal/connections": () =>
    Response.json({
      connections: [
        { source: "audible", account_id: "acct-1" },
        { source: "libro", account_id: "acct-2" },
      ],
    }),
  [REVOKE_AUDIBLE]: () => Response.json({ ok: true }),
  [REVOKE_LIBRO]: () => new Response("", { status: 502 }),
};

/** Answers a baked image gives while a session starts. */
const BOOTS: Vm["routes"] = {
  "GET /health": () => new Response("ok"),
  "GET /api/config/plugin-instances": () =>
    Response.json({
      node_id: "node-1",
      instances: STOREFRONTS.map((id) => ({
        plugin_instance_id: `i-${id}`,
        alias: id,
        is_default: true,
        deployments: [{ node_id: "node-1", desired: "present", revision: 1 }],
      })),
    }),
  "POST /api/auth/bootstrap": () => new Response("", { status: 409 }),
  "GET /api/users": () => Response.json({ users: [{ id: 2, role: "owner", login_name: "demo" }] }),
  "POST /api/users/2/claim-ticket": () =>
    Response.json({ ok: true, claim_ticket: "1c7f3e2d-4d65-4a1f-8d2f-2c1f8c9b0e21" }),
  "GET /api/discover/status": () => Response.json({ subject: "user:2", ready: true }),
};

/**
 * Answers each redeemed ticket with the next session.
 *
 * @param values - Portal sessions, in order.
 * @returns The handler.
 */
function redeems(...values: string[]): () => Response {
  return () =>
    new Response("{}", {
      headers: { "Set-Cookie": `bookclerk_portal_session=${values.shift()}; Path=/; HttpOnly` },
    });
}

/**
 * A session object in a given state, with its row in D1.
 *
 * @param state - The state it is in; absent for an object never opened.
 * @param over - What its VM does.
 * @returns The object and everything a test reads back.
 */
async function session(state?: SessionState, over: Partial<Vm> = {}) {
  const vm: Vm = {
    running: state === "ready",
    routes: {},
    log: [],
    requests: new Map(),
    envVars: {},
    onStart: () => undefined,
    failDestroys: 0,
    alarm: null,
    ...over,
  };
  const now = Math.floor(Date.now() / 1000);
  const endsAt = now + 1800;
  const stored = new Map<string, unknown>();
  if (state !== undefined) {
    stored.set("meta", { id: ID, endsAt, state, version: "v1", origin: ORIGIN });
    if (state === "ready") stored.set("secrets", SECRETS);
  }
  /** Status messages and closes the visitor's one open page received. */
  const page: string[] = [];
  /** The open pages' sockets, oldest first. */
  const sockets: unknown[] = [
    {
      send: (text: string) => page.push((JSON.parse(text) as { state: string }).state),
      close: () => page.push("closed"),
    },
  ];
  const ctx = {
    vm,
    container: {
      images: { base: "prepared-image" },
      monitor: () => new Promise<void>(() => {}),
      start: (options: ContainerStartupOptions) => {
        vm.log.push("start");
        vm.options = options;
        vm.envVars = options.env ?? {};
        vm.running = true;
      },
      setInactivityTimeout: async () => vm.onStart(),
      getTcpPort: (port: number) => ({
        fetch: async (url: string, init: Request) => {
          assert.equal(port, 8787);
          assert.ok(vm.running);
          const request = new Request(url, init);
          const key = `${request.method} ${new URL(request.url).pathname}`;
          vm.log.push(key);
          vm.requests.set(key, request);
          return (await vm.routes[key]?.()) ?? new Response("not found", { status: 404 });
        },
      }),
      destroy: async () => {
        vm.log.push("destroy");
        if (vm.failDestroys > 0) {
          vm.failDestroys -= 1;
          throw new Error("platform hiccup");
        }
        vm.running = false;
      },
      /** Whether the scripted VM runs. */
      get running() {
        return vm.running;
      },
    },
    storage: {
      setAlarm: async (time: number) => {
        vm.alarm = time;
      },
      deleteAlarm: async () => {
        vm.alarm = null;
      },
      get: async (key: string) => structuredClone(stored.get(key)),
      put: async (key: string, value: unknown) => void stored.set(key, structuredClone(value)),
      delete: async (key: string) => stored.delete(key),
    },
    getWebSockets: () => [...sockets],
    acceptWebSocket: (ws: WebSocket) => {
      ws.accept();
      sockets.push(ws);
    },
  };
  const DB = createD1();
  await DB.prepare(
    "INSERT INTO sessions (id, ip_hash, started_at, ends_at, version, run_id) VALUES (?, ?, ?, ?, ?, ?)",
  )
    .bind(ID, "0".repeat(64), now, endsAt, "v1", crypto.randomUUID())
    .run();
  const demo = new VisitorSession(
    ctx as unknown as ConstructorParameters<typeof VisitorSession>[0],
    { DB } as Env,
  );
  return {
    demo,
    vm,
    stored,
    page,
    sockets,
    endsAt,
    DB,
    /** @returns The state the object keeps. */
    state: () => (stored.get("meta") as { state: SessionState } | undefined)?.state,
    /** @returns How D1 says the session ended; `reason` null while it runs. */
    ended: () =>
      DB.prepare(
        "SELECT end_reason AS reason, revoked, revoke_failed AS failed FROM sessions WHERE id = ?",
      )
        .bind(ID)
        .first(),
  };
}

/** What D1 holds for a session that has not ended. */
const RUNNING = { reason: null, revoked: 0, failed: 0 };

beforeEach(() => {
  // Failures the object survives are logged; keep them out of the test output.
  vi.spyOn(console, "error").mockImplementation(() => undefined);
});
afterEach(() => {
  vi.restoreAllMocks();
});

describe("ending a session", () => {
  it("signs the stores out, then forgets the sign-ins and destroys the VM", async () => {
    const s = await session("ready", { routes: TWO_STORES });
    assert.deepEqual(await s.demo.end("visitor"), { revoked: 1, failed: 1 });

    assert.equal(s.vm.log[0], "GET /api/portal/connections");
    assert.deepEqual(s.vm.log.slice(1, 3).sort(), [REVOKE_AUDIBLE, REVOKE_LIBRO]);
    assert.deepEqual(s.vm.log.slice(3), ["destroy"]);
    // The Worker's own session signs out: the browser's may have ended.
    for (const request of s.vm.requests.values())
      assert.equal(request.headers.get("Cookie"), `bookclerk_portal_session=${STORE}`);
    assert.equal(s.vm.requests.get(REVOKE_AUDIBLE)?.headers.get("Origin"), ORIGIN);

    assert.equal(s.vm.running, false);
    assert.equal(s.stored.has("secrets"), false);
    assert.equal(s.state(), "ended");
    assert.deepEqual(s.page, ["ending", "closed", "ended", "closed"]);
    assert.deepEqual(await s.ended(), { reason: "visitor", revoked: 1, failed: 1 });
    assert.equal(await s.demo.portalSession(), null);
  });

  it("uses the browser's session when the object kept no other", async () => {
    const s = await session("ready", { routes: TWO_STORES });
    s.stored.set("secrets", { portalSession: PORTAL });
    await s.demo.end("visitor");
    assert.equal(
      s.vm.requests.get(REVOKE_AUDIBLE)?.headers.get("Cookie"),
      `bookclerk_portal_session=${PORTAL}`,
    );
  });

  it("ends once, and keeps the first reason", async () => {
    const s = await session("ready");
    let second: { revoked: number; failed: number } | undefined;
    s.vm.routes = {
      ...TWO_STORES,
      [REVOKE_AUDIBLE]: async () => {
        // The sweep finds the session while the visitor's end signs it out.
        second = await s.demo.end("sweep");
        return Response.json({ ok: true });
      },
    };
    assert.deepEqual(await s.demo.end("visitor"), { revoked: 1, failed: 1 });
    assert.deepEqual(second, { revoked: 0, failed: 0 });
    assert.equal(s.vm.log.filter((entry) => entry === "destroy").length, 1);

    s.vm.log.length = 0;
    assert.deepEqual(await s.demo.end("time"), { revoked: 0, failed: 0 });
    assert.deepEqual(s.vm.log, []);
    assert.deepEqual(await s.ended(), { reason: "visitor", revoked: 1, failed: 1 });
  });

  it("does nothing for an object that never opened a session", async () => {
    const s = await session();
    assert.deepEqual(await s.demo.end("sweep"), { revoked: 0, failed: 0 });
    assert.deepEqual(s.vm.log, []);
    assert.deepEqual(await s.ended(), RUNNING);
  });

  it("starts no new VM to sign out of the stores", async () => {
    const s = await session("ready", { running: false, routes: TWO_STORES });
    assert.deepEqual(await s.demo.end("visitor"), { revoked: 0, failed: 0 });
    assert.deepEqual(s.vm.log, [], "a stopped VM needs no container calls");
    assert.equal(s.stored.has("secrets"), false);
    assert.deepEqual(await s.ended(), { reason: "visitor", revoked: 0, failed: 0 });
  });

  it("still destroys the VM when bookclerkd does not answer the sign-out", async () => {
    const s = await session("ready", {
      routes: {
        "GET /api/portal/connections": () => {
          throw new Error("connection lost");
        },
      },
    });
    assert.deepEqual(await s.demo.end("visitor"), { revoked: 0, failed: 1 });
    assert.equal(s.vm.running, false);
    assert.equal(s.stored.has("secrets"), false);
    assert.deepEqual(await s.ended(), { reason: "visitor", revoked: 0, failed: 1 });
  });

  it("ends at the hard stop and after ten idle minutes", async () => {
    const hard = await session("ready", { routes: TWO_STORES });
    hard.stored.set("meta", { ...(hard.stored.get("meta") as object), endsAt: 0 });
    await hard.demo.alarm();
    assert.deepEqual(await hard.ended(), { reason: "time", revoked: 1, failed: 1 });
    const idle = await session("ready", { routes: TWO_STORES });
    const active = Date.now();
    idle.stored.set("lastActivity", active);
    await idle.demo.alarm();
    assert.equal(idle.vm.alarm, active + 600_000);
    idle.stored.set("lastActivity", active - 600_000);
    await idle.demo.status();
    await idle.demo.alarm();
    assert.deepEqual(await idle.ended(), { reason: "idle", revoked: 1, failed: 1 });
    assert.equal(idle.vm.running, false);
  });

  it("arms an inherited session once without moving the hard deadline", async () => {
    const s = await session("ready");
    const stop = Math.floor(Date.now() / 1000) + 120;
    s.stored.set("meta", { ...(s.stored.get("meta") as object), endsAt: stop });
    await s.demo.alarm();
    assert.equal(s.vm.alarm, stop * 1000);
    assert.ok(s.stored.has("lastActivity"));
    assert.equal(s.vm.running, true);
    await s.demo.fetch(new Request(ORIGIN + "/api/status"));
    await s.demo.alarm();
    assert.equal(s.vm.alarm, stop * 1000);
  });

  it("cleans up interrupted startup without launching a second copy", async () => {
    const s = await session("starting", { running: true });
    s.stored.set("bootStarted", true);
    await s.demo.alarm();
    assert.deepEqual(s.vm.log, ["destroy"]);
    assert.equal(s.vm.running, false);
    assert.equal(s.vm.alarm, null);
  });

  it("tries again to destroy a VM that would not go, for about an hour", async () => {
    const s = await session("ready", { failDestroys: Number.POSITIVE_INFINITY });
    await s.demo.end("visitor");
    // The session is over for the visitor whatever the platform does.
    assert.equal(s.state(), "ended");
    assert.equal(s.stored.has("secrets"), false);
    assert.equal(s.stored.get("retry"), 1);
    assert.ok(s.vm.alarm && s.vm.alarm > Date.now() + 55_000);
    for (let i = 1; i < 60; i += 1) await s.demo.alarm();
    assert.equal(s.vm.log.filter((entry) => entry === "destroy").length, 60);

    const late = await session("ready", { failDestroys: 1 });
    await late.demo.end("visitor");
    await late.demo.alarm();
    assert.equal(late.vm.running, false);
    assert.equal(late.vm.alarm, null);
    assert.equal(late.stored.has("retry"), false);
  });
});

describe("a VM that stops on its own", () => {
  it("ends the session as stopped and forgets the sign-ins", async () => {
    const s = await session("ready", { running: false });
    await s.demo.onStop();
    assert.equal(s.state(), "ended");
    assert.equal(s.stored.has("secrets"), false);
    assert.deepEqual(s.page, ["ended", "closed"]);
    assert.deepEqual(await s.ended(), { reason: "stopped", revoked: 0, failed: 0 });
    assert.deepEqual(s.vm.log, [], "no new VM starts");
  });

  it("does not overwrite how a session ended", async () => {
    const s = await session("ready", { routes: TWO_STORES });
    await s.demo.end("visitor");
    await s.demo.onStop();
    assert.equal((await s.ended())?.reason, "visitor");
  });

  it("counts a runtime error as a stop only once the VM is gone", async () => {
    const s = await session("ready");
    await s.demo.onError(new Error("blip"));
    assert.equal(s.state(), "ready");
    assert.deepEqual(s.stored.get("secrets"), SECRETS);
    s.vm.running = false;
    await s.demo.onError(new Error("gone"));
    assert.equal(s.state(), "ended");
    assert.equal(s.stored.has("secrets"), false);

    // While it starts, boot reports the failure itself.
    const starting = await session("starting", { running: false });
    await starting.demo.onError(new Error("no instance"));
    assert.equal(starting.state(), "starting");
  });
});

describe("starting a session", () => {
  it("schedules the start and the hard stop once", async () => {
    const s = await session();
    const params = { id: ID, endsAt: s.endsAt, version: "v1", origin: ORIGIN };
    await s.demo.open(params);
    const alarm = s.vm.alarm;
    await s.demo.open({ ...params, endsAt: s.endsAt + 3600 });
    assert.ok(alarm && alarm <= Date.now());
    assert.equal(s.vm.alarm, alarm);
    assert.equal((await s.demo.status()).endsAt, s.endsAt);
  });

  it("keeps the visitor's sessions and not the operator token", async () => {
    const s = await session("starting", {
      routes: { ...BOOTS, "POST /api/portal/redeem": redeems(PORTAL, STORE) },
    });
    await s.demo.alarm();
    assert.equal(s.vm.options?.instance, "basic");
    assert.equal(s.vm.options?.image, "prepared-image");
    assert.equal(s.vm.options?.enableInternet, true);
    assert.ok(s.vm.alarm && s.vm.alarm <= Date.now() + 600_000);
    assert.equal(s.state(), "ready");
    assert.deepEqual(s.stored.get("secrets"), SECRETS);
    const token = s.vm.envVars.BOOKCLERK_OPERATOR_TOKEN;
    assert.match(token ?? "", /^[0-9a-f]{64}$/);
    assert.notEqual(s.vm.envVars.BOOKCLERK_AUTH_PASSWORD, token);
    assert.equal(s.vm.envVars.BOOKCLERK_INTEGRATIONS_PUBLIC_ORIGIN, ORIGIN);
    const kept = JSON.stringify([...s.stored]);
    assert.ok(!kept.includes(token!), "the operator token was stored");
  });

  it("records how long the start took, and is ready even when it cannot", async () => {
    for (const broken of [false, true]) {
      const s = await session(undefined, {
        routes: { ...BOOTS, "POST /api/portal/redeem": redeems(PORTAL, STORE) },
      });
      await s.demo.open({ id: ID, endsAt: s.endsAt, version: "v1", origin: ORIGIN });
      if (broken) await s.DB.prepare("ALTER TABLE sessions DROP COLUMN startup_seconds").run();
      await s.demo.boot();
      assert.equal(s.state(), "ready");
      assert.equal(s.vm.running, true);
      assert.equal((await s.ended())?.reason, null);
      if (broken) continue;
      const row = await s.DB.prepare("SELECT startup_seconds AS seconds FROM sessions").first();
      assert.equal(typeof row?.seconds, "number");
    }
  });

  // The visitor presses Start over (or the hard stop fires) at each step.
  for (const [step, key] of [
    ["the VM starts", null],
    ["bookclerkd comes up", "GET /health"],
    ["the visitor is signed in", "POST /api/portal/redeem"],
    ["the shelves are built", "GET /api/discover/status"],
  ] as const) {
    it(`stays ended when it ends while ${step}`, async () => {
      const s = await session("starting", {
        routes: { ...BOOTS, "POST /api/portal/redeem": redeems(PORTAL, STORE, PORTAL, STORE) },
      });
      let ended = false;
      const endNow = async () => {
        if (ended) return;
        ended = true;
        await s.demo.end("visitor");
        // The end came before the platform had the VM: it comes up anyway.
        s.vm.running = true;
      };
      if (key === null) {
        s.vm.onStart = endNow;
      } else {
        const answer = s.vm.routes[key]!;
        s.vm.routes = {
          ...s.vm.routes,
          [key]: async () => {
            await endNow();
            return answer();
          },
        };
      }
      await s.demo.boot();
      assert.equal(ended, true);
      assert.equal(s.state(), "ended");
      assert.equal(s.stored.has("secrets"), false);
      assert.equal(s.vm.running, false, "the VM outlived its session");
      assert.equal((await s.ended())?.reason, "visitor");
    });
  }

  it("fails, and leaves no VM, when bookclerkd refuses the sign-in", async () => {
    const s = await session("starting", {
      routes: { ...BOOTS, "POST /api/auth/bootstrap": () => new Response("", { status: 500 }) },
    });
    await s.demo.boot();
    assert.equal(s.state(), "failed");
    assert.equal(s.stored.has("secrets"), false);
    assert.equal(s.vm.running, false);
    assert.deepEqual(await s.ended(), { reason: "failed", revoked: 0, failed: 0 });
  });

  it("stays ended when the start fails after the visitor left", async () => {
    const s = await session("starting");
    s.vm.onStart = async () => {
      await s.demo.end("visitor");
      throw new Error("no capacity");
    };
    await s.demo.boot();
    assert.equal(s.state(), "ended");
    assert.equal((await s.ended())?.reason, "visitor");
    assert.equal(s.vm.running, false);
  });

  it("does not start a VM for a session that is over", async () => {
    for (const state of ["ready", "ending", "ended", "failed"] as const) {
      const s = await session(state, { running: false });
      await s.demo.boot();
      assert.deepEqual(s.vm.log, [], state);
      assert.equal(s.state(), state);
    }
  });
});

describe("forwarding a visitor's request", () => {
  /** @returns A request for the visitor's library. */
  const request = () => new Request(`${ORIGIN}/api/library/works`);

  it("forwards while the session runs", async () => {
    const s = await session("ready", {
      routes: { "GET /api/library/works": () => Response.json({ works: [] }) },
    });
    const answer = await s.demo.fetch(request());
    assert.equal(answer.status, 200);
    assert.deepEqual(await answer.json(), { works: [] });
  });

  it("answers 503 with the state, and starts no VM, when it does not", async () => {
    for (const state of [undefined, "starting", "ending", "ended", "failed"] as const) {
      const s = await session(state, { running: false });
      const answer = await s.demo.fetch(request());
      assert.equal(answer.status, 503);
      assert.equal(answer.headers.get("X-Demo-State"), state ?? "none");
      assert.deepEqual(s.vm.log, []);
    }
  });

  it("ends a session whose VM is gone instead of starting an empty one", async () => {
    const s = await session("ready", { running: false });
    const answer = await s.demo.fetch(request());
    assert.equal(answer.status, 503);
    assert.equal(answer.headers.get("X-Demo-State"), "ended");
    assert.deepEqual(s.vm.log, []);
    assert.equal(s.stored.has("secrets"), false);
    assert.equal((await s.ended())?.reason, "stopped");
  });

  it("follows the session an answer sets, unless the demo ended meanwhile", async () => {
    const next = "c".repeat(64);
    const routes = { ...TWO_STORES, "GET /api/library/works": redeems(next) };
    const s = await session("ready", { routes });
    await s.demo.fetch(request());
    assert.deepEqual(s.stored.get("secrets"), { portalSession: next, storeSession: STORE });

    const late = await session("ready", { routes: TWO_STORES });
    late.vm.routes = {
      ...TWO_STORES,
      "GET /api/library/works": async () => {
        await late.demo.end("visitor");
        return redeems(next)();
      },
    };
    await late.demo.fetch(request());
    assert.equal(late.stored.has("secrets"), false, "a late answer restored the sign-in");
  });
});

describe("handing the visitor their portal session", () => {
  /** An ended Owner session, and a sign-in that gives a new one. */
  const expired = (fresh: string): Vm["routes"] => ({
    "GET /api/auth/me": () => new Response("", { status: 401 }),
    "POST /api/auth/password": redeems(fresh),
  });

  it("replaces an ended one once for requests sent together", async () => {
    const fresh = "d".repeat(64);
    const s = await session("ready", { routes: expired(fresh) });
    const got = await Promise.all([s.demo.portalSession(), s.demo.portalSession()]);
    assert.deepEqual(got, [
      { value: fresh, endsAt: s.endsAt },
      { value: fresh, endsAt: s.endsAt },
    ]);
    assert.deepEqual(s.vm.log, ["GET /api/auth/me", "POST /api/auth/password"]);
    assert.deepEqual(s.stored.get("secrets"), { portalSession: fresh, storeSession: STORE });
  });

  it("hands out nothing when the demo ends while it checks", async () => {
    const s = await session("ready");
    s.vm.routes = {
      ...TWO_STORES,
      ...expired("d".repeat(64)),
      "GET /api/auth/me": async () => {
        await s.demo.end("visitor");
        return new Response("", { status: 401 });
      },
    };
    assert.equal(await s.demo.portalSession(), null);
    assert.equal(s.stored.has("secrets"), false);
  });

  it("hands out the kept one when bookclerkd does not answer the check", async () => {
    const s = await session("ready", {
      routes: {
        "GET /api/auth/me": () => {
          throw new Error("connection reset");
        },
      },
    });
    assert.deepEqual(await s.demo.portalSession(), { value: PORTAL, endsAt: s.endsAt });
    assert.deepEqual(s.stored.get("secrets"), SECRETS);
  });

  it("prefers a session the browser got while it checked", async () => {
    const newer = { portalSession: "c".repeat(64), storeSession: STORE };
    const s = await session("ready");
    s.vm.routes = {
      ...expired("d".repeat(64)),
      "GET /api/auth/me": () => {
        s.stored.set("secrets", newer);
        return new Response("", { status: 401 });
      },
    };
    assert.equal((await s.demo.portalSession())?.value, newer.portalSession);
    assert.deepEqual(s.stored.get("secrets"), newer);
  });

  it("does not start a VM to check it", async () => {
    const s = await session("ready", { running: false });
    assert.deepEqual(await s.demo.portalSession(), { value: PORTAL, endsAt: s.endsAt });
    assert.deepEqual(s.vm.log, []);
  });
});

describe("a page's live status socket", () => {
  /** What a page received: each status' state, or its socket's close code. */
  type Received = (LiveStatus["state"] | number)[];

  /**
   * Opens the socket as the Worker's live route does.
   *
   * @param s - The session.
   * @returns What the page receives.
   */
  async function open(s: Awaited<ReturnType<typeof session>>): Promise<Received> {
    const answer = await s.demo.fetch(
      new Request(`${ORIGIN}${LIVE_PATH}`, { headers: { Upgrade: "websocket" } }),
    );
    assert.equal(answer.status, 101);
    const received: Received = [];
    const ws = answer.webSocket!;
    ws.addEventListener("message", (event) => {
      received.push((JSON.parse(event.data as string) as LiveStatus).state);
    });
    ws.addEventListener("close", (event) => received.push(event.code));
    ws.accept();
    return received;
  }

  /** A socket that only records what is done to it. */
  const recorder = (log: unknown[], broken = false) => ({
    readyState: WebSocket.OPEN,
    send: (text: string) => log.push((JSON.parse(text) as LiveStatus).state),
    close: (code: number) => {
      if (broken) throw new Error("already closing");
      log.push(code);
    },
  });

  it("tells the page the status at once and at each change, then closes", async () => {
    const s = await session("starting");
    const received = await open(s);
    await vi.waitFor(() => assert.deepEqual(received, ["starting"]));
    await s.demo.setState("ready");
    await vi.waitFor(() => assert.deepEqual(received, ["starting", "ready"]));
    await s.demo.setState("ended");
    await vi.waitFor(() => assert.deepEqual(received, ["starting", "ready", "ended", 1000]));
    assert.deepEqual(s.vm.log, [], "a page started or woke the VM");
  });

  it("closes at once when the session is over", async () => {
    const received = await open(await session("ended"));
    await vi.waitFor(() => assert.deepEqual(received, ["ended", 1000]));
  });

  it("closes the oldest pages beyond the limit", async () => {
    const s = await session("ready");
    const logs = Array.from({ length: MAX_LIVE_SOCKETS + 1 }, (): unknown[] => []);
    // The very oldest is already closing, which must not stop the rest.
    s.sockets.splice(0, 1, ...logs.map((log, i) => recorder(log, i === 0)));
    const received = await open(s);
    await vi.waitFor(() => assert.deepEqual(received, ["ready"]));
    assert.deepEqual(logs, [[], [CLOSE_TOO_MANY], ...logs.slice(2).map(() => [])]);
  });

  it("answers only a request for the status", async () => {
    for (const [state, answer] of [
      ["ready", ["ready"]],
      ["ended", ["ended", 1000]],
    ] as const) {
      const s = await session(state);
      const log: unknown[] = [];
      const ws = recorder(log) as unknown as WebSocket;
      for (const other of ["", "SYNC", "{}", new ArrayBuffer(4)]) {
        await s.demo.webSocketMessage(ws, other);
      }
      assert.deepEqual(log, []);
      await s.demo.webSocketMessage(ws, LIVE_SYNC);
      assert.deepEqual(log, answer);
    }
  });

  it("answers a page's close with a code it may send", async () => {
    const s = await session("ready");
    const log: unknown[] = [];
    for (const code of [1000, 1006, 4001]) {
      await s.demo.webSocketClose(recorder(log) as unknown as WebSocket, code);
    }
    assert.deepEqual(log, [1000, 1000, 4001]);
    await s.demo.webSocketClose(recorder(log, true) as unknown as WebSocket, 1000);
  });
});
