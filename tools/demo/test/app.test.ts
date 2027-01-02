// The demo Worker's request handling under Node: launch and admission,
// robots.txt, Turnstile, the route check in front of the container, cookie handling,
// the banner, sign-in limits and the sweep. The session class is replaced
// by a fake that records what the Worker asks of it.

import assert from "node:assert/strict";
import { beforeEach, describe, it } from "vitest";
import {
  type Deps,
  handle,
  resetEstimateCache,
  sweep,
  withBanner,
  withNoTransform,
} from "../src/app.ts";
import { CACHE_CONTROL, cacheClassOf } from "../src/cache-control.ts";
import type { Env, PortalHandoff, SessionApi } from "../src/env.ts";
import { finish, limitsFrom, MAX_SESSION_MINUTES, recordStartup } from "../src/limits.ts";
import type { LiveStatus } from "../src/live.ts";
import type { RunEvent } from "../src/usage.ts";
import { createD1 } from "../test-support/d1.ts";
import { SECURITY_HEADERS } from "../src/pages.ts";

const ORIGIN = "https://demo.example.test";

/**
 * A browser's cookies once it entered the app: the demo's own plus the
 * portal session `/_demo/enter` handed it.
 *
 * @param cookie - The demo's session cookie pair.
 * @returns Both pairs.
 */
function withPortal(cookie: string): string {
  return `${cookie}; bookclerk_portal_session=${"p".repeat(64)}`;
}

/** A fake session object: state machine plus a scripted container. */
class FakeStub implements SessionApi {
  /** Where the session is. */
  state: LiveStatus["state"] = "none";
  /** Arguments of open(). */
  opened: Parameters<SessionApi["open"]>[0] | null = null;
  /** Requests forwarded to the container. */
  forwarded: Request[] = [];
  /** Reasons end() was called with. */
  ended: string[] = [];
  /** Live status sockets the Worker asked to open. */
  live: Request[] = [];
  /** The container's next answer. */
  reply: (request: Request) => Response = () =>
    new Response("ok", { headers: { "Content-Type": "text/plain" } });

  /** @param p - Session id, hard stop, version and origin. */
  async open(p: Parameters<SessionApi["open"]>[0]): Promise<void> {
    this.opened = p;
    this.state = "starting";
  }

  /** @returns State, hard stop, seconds left (a fixed 600) and version. */
  async status(): Promise<LiveStatus> {
    return {
      state: this.state,
      endsAt: this.opened?.endsAt ?? 0,
      remaining: 600,
      version: this.opened?.version ?? "",
    };
  }

  /** Times the Worker asked for the portal session. */
  portalReads = 0;

  /** @returns A portal session and the hard stop once ready. */
  async portalSession(): Promise<PortalHandoff | null> {
    this.portalReads += 1;
    return this.state === "ready"
      ? { value: "p".repeat(64), endsAt: this.opened?.endsAt ?? 0 }
      : null;
  }

  /**
   * @param reason - Why the session ends.
   * @returns Zero sign-outs.
   */
  async end(reason: string): Promise<{ revoked: number; failed: number }> {
    this.ended.push(reason);
    this.state = "ended";
    return { revoked: 0, failed: 0 };
  }

  /**
   * @param request - Forwarded request.
   * @returns The scripted answer, or 503 when not ready.
   */
  async fetch(request: Request): Promise<Response> {
    if (new URL(request.url).pathname === "/_demo/live") {
      // Node has no WebSocketPair: stand in for the upgrade.
      this.live.push(request);
      return new Response("live", { status: 200, headers: { "X-Fake-Live": "1" } });
    }
    if (this.state !== "ready") {
      return Response.json({}, { status: 503, headers: { "X-Demo-State": this.state } });
    }
    this.forwarded.push(request);
    return this.reply(request);
  }
}

/**
 * A Durable Object id that carries its name, as `idFromName` gives one.
 *
 * @param name - Object name.
 * @returns The id.
 */
function fakeId(name: string): DurableObjectId {
  return { name, toString: () => name, equals: (other) => other.name === name };
}

/** The test env: the Worker's bindings plus the fake stubs by session id. */
type TestEnv = Env & { stubs: Map<string, FakeStub> };

/**
 * A Worker env with a D1 stand-in, fake sessions and Turnstile keys.
 *
 * @param vars - Extra vars.
 * @returns The env.
 */
function makeEnv(vars: Partial<Env> = {}): TestEnv {
  const stubs = new Map<string, FakeStub>();
  return {
    DB: createD1(),
    SESSIONS: {
      idFromName: fakeId,
      get: (id) => {
        const name = id.toString();
        let stub = stubs.get(name);
        if (!stub) {
          stub = new FakeStub();
          stubs.set(name, stub);
        }
        return stub;
      },
    },
    SESSION_KEY: "k".repeat(64),
    TURNSTILE_SITE_KEY: "0x4AAAAAAA-site",
    TURNSTILE_SECRET: "0x4AAAAAAA-secret",
    DEMO_VERSION: "abc1234",
    SITE_URL: "https://bookclerk.example.test",
    stubs,
    ...vars,
  };
}

/** Test deps: the Worker's, plus the Siteverify calls made and a clock to move. */
type TestDeps = Deps & {
  /** Siteverify calls, with their JSON bodies. */
  calls: Array<{ url: string; body: Record<string, unknown> }>;
  /** Moves the clock forward. */
  advance: (ms: number) => number;
};

/**
 * Deps whose Siteverify answers `success` for this host and action.
 *
 * @param overrides - Fields to change in the Siteverify answer.
 * @returns The deps.
 */
function makeDeps(overrides: object = {}): TestDeps {
  const calls: TestDeps["calls"] = [];
  let now = Date.UTC(2026, 9, 24, 12, 0, 0);
  return {
    calls,
    advance: (ms) => (now += ms),
    now: () => now,
    fetch: async (url, init) => {
      calls.push({ url, body: JSON.parse(String(init.body)) as Record<string, unknown> });
      return Response.json({
        success: true,
        hostname: "demo.example.test",
        action: "demo_start",
        ...overrides,
      });
    },
  };
}

/**
 * Starts a session through the launch form.
 *
 * @returns The response and the
 *   `Cookie` header the browser would send next.
 */
async function startSession(
  env: TestEnv,
  deps: TestDeps,
  ip = "203.0.113.7",
): Promise<{ res: Response; cookie: string }> {
  const res = await handle(
    new Request(`${ORIGIN}/_demo/start`, {
      method: "POST",
      headers: {
        Origin: ORIGIN,
        "Content-Type": "application/x-www-form-urlencoded",
        "CF-Connecting-IP": ip,
      },
      body: "cf-turnstile-response=token123",
    }),
    env,
    deps,
  );
  const set = res.headers.getSetCookie()[0] ?? "";
  return { res, cookie: set.split(";")[0] ?? "" };
}

/**
 * The only fake stub, after one session started.
 *
 * @param env - Test env.
 * @returns The stub.
 */
function onlyStub(env: TestEnv): FakeStub {
  const stubs = [...env.stubs.values()];
  assert.equal(stubs.length, 1);
  return stubs[0]!;
}

beforeEach(() => resetEstimateCache());

/**
 * Asserts a response carries the demo's closed cross-origin headers and no
 * CORS grant.
 *
 * @param res - The response.
 * @param what - Names the response in a failure.
 */
function assertClosed(res: Response, what: string): void {
  for (const [name, value] of Object.entries(SECURITY_HEADERS))
    assert.equal(res.headers.get(name), value, `${what}: ${name}`);
  assert.equal(res.headers.get("Access-Control-Allow-Origin"), null, what);
  assert.equal(res.headers.get("Access-Control-Allow-Credentials"), null, what);
}

describe("session length", () => {
  it("keeps sessions within the length the collector records", () => {
    assert.equal(limitsFrom(makeEnv()).sessionSeconds, 30 * 60);
    assert.equal(limitsFrom(makeEnv({ SESSION_MINUTES: "420" })).sessionSeconds, 420 * 60);
    assert.equal(limitsFrom(makeEnv({ SESSION_MINUTES: "1440" })).sessionSeconds, 86_400);
    assert.equal(limitsFrom(makeEnv({ SESSION_MINUTES: "1441" })).sessionSeconds, 86_400);
    assert.equal(limitsFrom(makeEnv({ SESSION_MINUTES: "1500" })).sessionSeconds, 86_400);
    assert.equal(MAX_SESSION_MINUTES * 60, 86_400);
  });
});

describe("cross-origin headers", () => {
  it("close every Worker answer to other origins, even with a foreign Origin", async () => {
    const env = makeEnv();
    for (const [path, init] of [
      ["/robots.txt", {}],
      ["/_demo/health", {}],
      ["/", {}],
      ["/_demo/wait", {}],
      ["/_demo/nope", {}],
      ["/api/status", {}],
      ["/_demo/start", { method: "OPTIONS" }],
    ] as const) {
      const res = await handle(
        new Request(`${ORIGIN}${path}`, {
          ...init,
          headers: { Origin: "https://elsewhere.example" },
        }),
        env,
        makeDeps(),
      );
      assertClosed(res, `${init.method ?? "GET"} ${path} ${res.status}`);
    }
  });
});

describe("robots.txt", () => {
  it("blocks every crawler and refuses every content signal, without a session", async () => {
    const env = makeEnv();
    const res = await handle(new Request(`${ORIGIN}/robots.txt`), env, makeDeps());
    assert.equal(res.status, 200);
    assert.equal(res.headers.get("Content-Type"), "text/plain; charset=utf-8");
    assert.equal(res.headers.get("X-Content-Type-Options"), "nosniff");
    const body = await res.text();
    assert.match(
      body,
      /^User-agent: \*\nContent-Signal: search=no, ai-input=no, ai-train=no, use=immediate\nDisallow: \/$/m,
    );
    assert.equal(body.match(/^User-agent:/gim)?.length, 1, "exactly one user-agent group");
    assert.ok(body.startsWith("# As a condition of accessing this website"));
    assert.equal(env.stubs.size, 0, "no session is looked up or started");
  });

  it("is the Worker's own file even during a session", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    const { cookie } = await startSession(env, deps);
    const stub = onlyStub(env);
    stub.state = "ready";
    const res = await handle(
      new Request(`${ORIGIN}/robots.txt`, { headers: { Cookie: cookie } }),
      env,
      deps,
    );
    assert.match(await res.text(), /^Disallow: \/$/m);
    assert.equal(stub.forwarded.length, 0);

    const head = await handle(new Request(`${ORIGIN}/robots.txt`, { method: "HEAD" }), env, deps);
    assert.equal(head.status, 200);
    assert.equal(await head.text(), "");
  });
});

describe("launch and admission", () => {
  it("shows the launch page with the Turnstile widget and a strict CSP", async () => {
    const res = await handle(
      new Request(`${ORIGIN}/`, { headers: { Accept: "text/html" } }),
      makeEnv(),
      makeDeps(),
    );
    assert.equal(res.status, 200);
    const html = await res.text();
    assert.match(html, /data-sitekey="0x4AAAAAAA-site"/);
    assert.match(html, /data-action="demo_start"/);
    const csp = res.headers.get("Content-Security-Policy") ?? "";
    assert.match(
      csp,
      /script-src 'self' https:\/\/challenges\.cloudflare\.com https:\/\/static\.cloudflareinsights\.com;/,
    );
    assert.match(csp, /connect-src 'self' https:\/\/cloudflareinsights\.com;/);
  });

  it("refuses to start when the Worker is not set up", async () => {
    const env = makeEnv({ TURNSTILE_SECRET: "" });
    const { res } = await startSession(env, makeDeps());
    assert.equal(res.status, 503);
    assert.equal(env.stubs.size, 0);
  });

  it("starts a session after Turnstile passes", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    const { res, cookie } = await startSession(env, deps);
    assert.equal(res.status, 303);
    assert.equal(res.headers.get("Location"), "/_demo/wait");
    const set = res.headers.getSetCookie()[0] ?? "";
    assert.match(
      set,
      /^__Host-demo=v2[.][A-Za-z0-9_-]{22}; Path=\/; HttpOnly; Secure; SameSite=Lax; Max-Age=1800$/,
    );
    assert.equal(deps.calls[0]!.body.response, "token123");
    assert.equal(deps.calls[0]!.body.remoteip, "203.0.113.7");
    const stub = onlyStub(env);
    assert.equal(stub.opened!.version, "abc1234");
    const row = await env.DB.prepare("SELECT ends_at - started_at AS len FROM sessions").first();
    assert.equal(row!.len, 1800);
    assert.ok(cookie.startsWith("__Host-demo="));
  });

  it("refuses a failed, foreign or replayed Turnstile answer", async () => {
    for (const bad of [{ success: false }, { hostname: "evil.test" }, { action: "other" }]) {
      const env = makeEnv();
      const { res } = await startSession(env, makeDeps(bad));
      assert.equal(res.status, 403, JSON.stringify(bad));
      assert.equal(env.stubs.size, 0);
    }
  });

  it("refuses a start posted from another site", async () => {
    const env = makeEnv();
    const res = await handle(
      new Request(`${ORIGIN}/_demo/start`, {
        method: "POST",
        headers: {
          Origin: "https://evil.test",
          "Content-Type": "application/x-www-form-urlencoded",
        },
        body: "cf-turnstile-response=t",
      }),
      env,
      makeDeps(),
    );
    assert.equal(res.status, 403);
  });

  it("sends one Discord alert per admitted session after the response, naming no visitor", async () => {
    const hook = "https://discord.com/api/webhooks/1/tok";
    const env = makeEnv({ DISCORD_WEBHOOK_URL: hook });
    const base = makeDeps();
    const posts: string[] = [];
    const later: Array<Promise<unknown>> = [];
    const deps: TestDeps = {
      ...base,
      fetch: async (url, init) => {
        if (url !== hook) return base.fetch(url, init);
        posts.push(String(init.body));
        return new Response(null, { status: 204 });
      },
      waitUntil: (work) => later.push(work),
    };
    const res = await handle(
      new Request(`${ORIGIN}/_demo/start`, {
        method: "POST",
        headers: {
          Origin: ORIGIN,
          "Content-Type": "application/x-www-form-urlencoded",
          "CF-Connecting-IP": "203.0.113.7",
          "Accept-Language": "pt-BR,pt;q=0.9,en;q=0.8",
        },
        body: "cf-turnstile-response=token123",
      }),
      env,
      deps,
    );
    assert.equal(res.status, 303);
    assert.equal(later.length, 1, "the alert waits for after the response");
    await Promise.all(later);
    assert.equal(posts.length, 1);
    const text = (JSON.parse(posts[0]!) as { content: string }).content;
    assert.match(text, /pt-BR/);
    assert.match(text, /Running now: 1 of 20/);
    assert.doesNotMatch(text, /203\.0\.113\.7/);
    // A second session counts toward the hour's alerts too.
    await startSession(env, deps, "198.51.100.1");
    await Promise.all(later);
    assert.equal(posts.length, 2);
    assert.match((JSON.parse(posts[1]!) as { content: string }).content, /Running now: 2 of 20/);
  });

  it("limits sessions per address per hour", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    for (let i = 0; i < 3; i++) assert.equal((await startSession(env, deps)).res.status, 303);
    const { res } = await startSession(env, deps);
    assert.equal(res.status, 429);
    assert.match(await res.text(), /several demos/);
    assert.equal((await startSession(env, deps, "198.51.100.1")).res.status, 303);
  });

  it("counts every address of an IPv6 /64 as one visitor", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    for (const host of ["1", "2", "a:b:c"])
      assert.equal((await startSession(env, deps, `2001:db8:1:2::${host}`)).res.status, 303);
    assert.equal((await startSession(env, deps, "2001:db8:1:2::3")).res.status, 429);
    assert.equal((await startSession(env, deps, "2001:db8:1:3::1")).res.status, 303);
  });

  it("reserves the final slot and charges its time exactly once", async () => {
    const env = makeEnv({ MAX_LIVE_SESSIONS: "1" });
    const requests = await Promise.all(
      [1, 2, 3].map((i) => startSession(env, makeDeps(), `198.51.100.${i}`)),
    );
    assert.deepEqual(
      requests.map(({ res }) => res.status).sort((a, b) => a - b),
      [303, 429, 429],
    );
    assert.equal(await env.DB.prepare("SELECT reserved FROM budget").first("reserved"), 1800);
    assert.equal(env.stubs.size, 1);
  });

  it("routes pre-migration cookies to their original namespace", async () => {
    const old = makeEnv();
    const env = makeEnv({ LEGACY_SESSIONS: old.SESSIONS });
    const deps = makeDeps();
    await handle(
      new Request(ORIGIN + "/_demo/session", {
        headers: { Cookie: "__Host-demo=" + "a".repeat(22) },
      }),
      env,
      deps,
    );
    assert.equal(old.stubs.size, 1);
    assert.equal(env.stubs.size, 0);
    await startSession(env, deps);
    assert.equal(env.stubs.size, 1);
    assert.equal(old.stubs.size, 1);
  });

  it("says the demo is busy at the live-session cap", async () => {
    const env = makeEnv({ MAX_LIVE_SESSIONS: "2" });
    const deps = makeDeps();
    await startSession(env, deps, "198.51.100.1");
    await startSession(env, deps, "198.51.100.2");
    const { res } = await startSession(env, deps, "198.51.100.3");
    assert.equal(res.status, 429);
    assert.match(await res.text(), /busy/);
  });

  it("admits no session when MAX_LIVE_SESSIONS is 0", async () => {
    const env = makeEnv({ MAX_LIVE_SESSIONS: "0" });
    const { res } = await startSession(env, makeDeps(), "198.51.100.1");
    assert.equal(res.status, 429);
    assert.match(await res.text(), /busy/);
    assert.equal(env.stubs.size, 0);
  });

  it("admits no session when DAILY_BUDGET_HOURS is 0", async () => {
    const env = makeEnv({ DAILY_BUDGET_HOURS: "0" });
    const { res } = await startSession(env, makeDeps(), "198.51.100.1");
    assert.equal(res.status, 429);
    assert.match(await res.text(), /limit for today/);
    assert.equal(env.stubs.size, 0);
  });

  it("stops at the daily budget and gives unused time back", async () => {
    const env = makeEnv({ DAILY_BUDGET_HOURS: "1", MAX_LIVE_SESSIONS: "9" });
    const deps = makeDeps();
    const first = await startSession(env, deps, "198.51.100.1");
    await startSession(env, deps, "198.51.100.2");
    const third = await startSession(env, deps, "198.51.100.3");
    assert.match(await third.res.text(), /limit for today/);
    // Ten minutes in, twenty come back: still short of a new half hour.
    deps.advance(600_000);
    const end = await handle(
      new Request(`${ORIGIN}/_demo/end`, {
        method: "POST",
        headers: { Origin: ORIGIN, Cookie: first.cookie },
      }),
      env,
      deps,
    );
    assert.equal(end.status, 303);
    const id = [...env.stubs.keys()][0]!;
    assert.equal(
      await finish(env.DB, {
        id,
        now: Math.floor(deps.now() / 1000),
        reason: "visitor",
        revoked: 0,
        failed: 0,
      }).then((row) => row !== null),
      true,
    );
    assert.equal((await startSession(env, deps, "198.51.100.4")).res.status, 429);
    // The second leaves at once: its whole half hour comes back.
    const second = [...env.stubs.keys()][1]!;
    assert.equal(
      await finish(env.DB, {
        id: second,
        now: Math.floor(deps.now() / 1000) - 600,
        reason: "visitor",
        revoked: 0,
        failed: 0,
      }).then((row) => row !== null),
      true,
    );
    assert.equal((await startSession(env, deps, "198.51.100.5")).res.status, 303);
  });
});

describe("a running session", () => {
  /** Starts a session and marks it ready. */
  async function ready() {
    const env = makeEnv();
    const deps = makeDeps();
    const { cookie } = await startSession(env, deps);
    const stub = onlyStub(env);
    stub.state = "ready";
    return { env, deps, cookie, stub };
  }

  it("enters the app with the visitor's portal session", async () => {
    const { env, deps, cookie } = await ready();
    const res = await handle(
      new Request(`${ORIGIN}/_demo/enter`, { headers: { Cookie: cookie } }),
      env,
      deps,
    );
    assert.equal(res.status, 303);
    assert.equal(res.headers.get("Location"), "/");
    // It lasts as long as the demo's own cookie, so a mobile browser that
    // ends its process in the background does not drop it.
    const endsAt = onlyStub(env).opened!.endsAt;
    const maxAge = endsAt - Math.floor(deps.now() / 1000);
    assert.ok(maxAge > 0);
    assert.equal(
      res.headers.getSetCookie()[0],
      `bookclerk_portal_session=${"p".repeat(64)}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=${maxAge}`,
    );
  });

  it("gives a browser that lost the portal session it back instead of the sign-in page", async () => {
    const { env, deps, cookie, stub } = await ready();
    const res = await handle(
      new Request(`${ORIGIN}/api/auth/me`, { headers: { Cookie: cookie } }),
      env,
      deps,
    );
    assert.equal(res.status, 200);
    assert.equal(
      stub.forwarded[0]!.headers.get("Cookie"),
      `bookclerk_portal_session=${"p".repeat(64)}`,
    );
    const endsAt = stub.opened!.endsAt;
    assert.deepEqual(res.headers.getSetCookie(), [
      `bookclerk_portal_session=${"p".repeat(64)}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=${endsAt - Math.floor(deps.now() / 1000)}`,
    ]);
  });

  it("keeps the browser's own portal session and a cookie bookclerkd sets", async () => {
    const { env, deps, cookie, stub } = await ready();
    const own = await handle(
      new Request(`${ORIGIN}/api/auth/me`, {
        headers: { Cookie: `${cookie}; bookclerk_portal_session=${"q".repeat(64)}` },
      }),
      env,
      deps,
    );
    assert.equal(stub.portalReads, 0);
    assert.equal(
      stub.forwarded[0]!.headers.get("Cookie"),
      `bookclerk_portal_session=${"q".repeat(64)}`,
    );
    assert.deepEqual(own.headers.getSetCookie(), []);

    stub.reply = () =>
      new Response("{}", {
        headers: { "Set-Cookie": `bookclerk_portal_session=${"r".repeat(64)}; Path=/; Max-Age=60` },
      });
    const set = await handle(
      new Request(`${ORIGIN}/api/auth/me`, { headers: { Cookie: cookie } }),
      env,
      deps,
    );
    assert.deepEqual(set.headers.getSetCookie(), [
      `bookclerk_portal_session=${"r".repeat(64)}; Path=/; Max-Age=60; Secure`,
    ]);
  });

  it("refuses acquire without contacting the container", async () => {
    const { env, deps, cookie, stub } = await ready();
    const res = await handle(
      new Request(`${ORIGIN}/api/library/acquire`, {
        method: "POST",
        headers: { Cookie: cookie, Origin: ORIGIN, "Content-Type": "application/json" },
        body: "{}",
      }),
      env,
      deps,
    );
    assert.equal(res.status, 403);
    assert.equal(stub.forwarded.length, 0);
  });

  it("forwards allowed calls with their origin but without the Worker's cookie, auth or IP headers", async () => {
    const { env, deps, cookie, stub } = await ready();
    const res = await handle(
      new Request(`${ORIGIN}/api/library/scan`, {
        method: "POST",
        headers: {
          Cookie: `${cookie}; bookclerk_portal_session=${"p".repeat(64)}; __Secure-x=1`,
          Origin: ORIGIN,
          Authorization: "Bearer visitor-guess",
          Forwarded: "for=127.0.0.1",
          "X-Real-IP": "127.0.0.1",
          "Content-Type": "application/json",
        },
        body: "{}",
      }),
      env,
      deps,
    );
    assert.equal(res.status, 200);
    const sent = stub.forwarded[0];
    assert.equal(sent!.headers.get("Cookie"), `bookclerk_portal_session=${"p".repeat(64)}`);
    assert.equal(sent!.headers.get("Authorization"), null);
    assert.equal(sent!.headers.get("Origin"), ORIGIN);
    assert.equal(onlyStub(env).opened!.origin, ORIGIN);
    assert.equal(sent!.headers.get("Forwarded"), null);
    assert.equal(sent!.headers.get("X-Real-IP"), null);
    assertClosed(res, "proxied answer");
  });

  it("refuses cross-site writes the browser would carry cookies for", async () => {
    const { env, deps, cookie, stub } = await ready();
    const res = await handle(
      new Request(`${ORIGIN}/api/library/scan`, {
        method: "POST",
        headers: { Cookie: cookie },
        body: "{}",
      }),
      env,
      deps,
    );
    assert.equal(res.status, 403);
    assert.equal(stub.forwarded.length, 0);
  });

  it("makes container cookies Secure and drops ones naming the Worker's", async () => {
    const { env, deps, cookie, stub } = await ready();
    stub.reply = () => {
      const h = new Headers({ "Content-Type": "application/json" });
      h.append("Set-Cookie", "bookclerk_session=abc; Path=/; HttpOnly; Domain=evil.test");
      h.append("Set-Cookie", "__Host-demo=stolen; Path=/");
      return new Response("{}", { headers: h });
    };
    const res = await handle(
      new Request(`${ORIGIN}/api/status`, { headers: { Cookie: withPortal(cookie) } }),
      env,
      deps,
    );
    assert.deepEqual(res.headers.getSetCookie(), [
      "bookclerk_session=abc; Path=/; HttpOnly; Secure",
    ]);
  });

  it("adds the banner to the app's HTML", async () => {
    const { env, deps, cookie, stub } = await ready();
    stub.reply = () =>
      new Response("<html><head><title>Bookclerk</title></head><body></body></html>", {
        headers: { "Content-Type": "text/html; charset=utf-8" },
      });
    const res = await handle(
      new Request(`${ORIGIN}/library`, { headers: { Cookie: cookie, Accept: "text/html" } }),
      env,
      deps,
    );
    const html = await res.text();
    assert.match(
      html,
      /<script src="\/_demo\/live\.js" defer><\/script><script src="\/_demo\/banner\.js" defer><\/script><\/head>/,
    );
  });

  it("keeps Cloudflare from changing the app's HTML, and only its HTML", async () => {
    const { env, deps, cookie, stub } = await ready();
    stub.reply = (req) =>
      new URL(req.url).pathname === "/library"
        ? new Response("<html><head></head></html>", {
            headers: { "Content-Type": "text/html", "Cache-Control": "no-store" },
          })
        : Response.json({}, { headers: { "Cache-Control": "no-store" } });
    const page = await handle(
      new Request(`${ORIGIN}/library`, { headers: { Cookie: cookie, Accept: "text/html" } }),
      env,
      deps,
    );
    assert.equal(page.headers.get("Cache-Control"), "no-store, no-transform");
    const api = await handle(
      new Request(`${ORIGIN}/api/jobs`, { headers: { Cookie: cookie } }),
      env,
      deps,
    );
    assert.equal(api.headers.get("Cache-Control"), "no-store");
  });

  it("adds no-transform to Cache-Control once", () => {
    assert.equal(withNoTransform(null), "no-transform");
    assert.equal(withNoTransform("  "), "no-transform");
    assert.equal(withNoTransform("no-cache"), "no-cache, no-transform");
    assert.equal(withNoTransform("public, No-Transform"), "public, No-Transform");
    assert.equal(withNoTransform("no-transform,max-age=0"), "no-transform,max-age=0");
    assert.equal(withNoTransform("x-no-transform-y"), "x-no-transform-y, no-transform");
  });

  it("limits store sign-in attempts per session", async () => {
    const { env, deps, cookie, stub } = await ready();
    const attempt = () =>
      handle(
        new Request(`${ORIGIN}/api/portal/libro/login`, {
          method: "POST",
          headers: { Cookie: cookie, Origin: ORIGIN, "Content-Type": "application/json" },
          body: "{}",
        }),
        env,
        deps,
      );
    for (let i = 0; i < 5; i++) assert.equal((await attempt()).status, 200);
    assert.equal((await attempt()).status, 429);
    assert.equal(stub.forwarded.length, 5);
  });

  it("routes a store sign-in page's cookieless requests by its token", async () => {
    const { env, deps, cookie, stub } = await ready();
    const page = `/api/portal/sign-in/${"a1".repeat(16)}`;
    // The visitor's tab opens the page: a top-level navigation with cookies.
    const opened = await handle(
      new Request(`${ORIGIN}${page}`, { headers: { Cookie: cookie } }),
      env,
      deps,
    );
    assert.equal(opened.status, 200);
    assert.equal(opened.headers.get("Referrer-Policy"), "no-referrer");
    assert.equal(opened.headers.get("Cross-Origin-Embedder-Policy"), null);
    const [line = "", ...more] = opened.headers.getSetCookie();
    assert.deepEqual(more, []);
    assert.match(
      line,
      new RegExp(
        `^__Secure-demo-sign-in=[0-9a-f]{64}; Path=${page}; Max-Age=660; HttpOnly; Secure; SameSite=None$`,
      ),
    );
    const pageCookie = line.slice(0, line.indexOf(";"));
    // The page's form posts from a sandbox: `Origin: null`, no session
    // cookie, only the page's own.
    const posted = await handle(
      new Request(`${ORIGIN}${page}/ap/signin`, {
        method: "POST",
        headers: {
          Cookie: pageCookie,
          Origin: "null",
          "Content-Type": "application/x-www-form-urlencoded",
          "Sec-Fetch-Mode": "navigate",
          "Sec-Fetch-Dest": "document",
        },
        body: "email=a",
      }),
      env,
      deps,
    );
    assert.equal(posted.status, 200);
    assert.equal(stub.forwarded.length, 2);
    assert.equal(stub.forwarded[1]!.headers.get("Cookie"), null);
    assert.deepEqual(posted.headers.getSetCookie(), []);
    // Another token, and the same one once it has expired, reach nothing.
    const other = await handle(
      new Request(`${ORIGIN}/api/portal/sign-in/${"b2".repeat(16)}`, { method: "GET" }),
      env,
      deps,
    );
    assert.equal(other.status, 401);
    deps.advance(12 * 60 * 1000);
    const late = await handle(
      new Request(`${ORIGIN}${page}`, { headers: { Cookie: pageCookie } }),
      env,
      deps,
    );
    assert.equal(late.status, 401);
    assert.equal(stub.forwarded.length, 2);
  });

  it("does not open a sign-in page in a browser that did not start it", async () => {
    const { env, deps, cookie, stub } = await ready();
    const page = `/api/portal/sign-in/${"a1".repeat(16)}`;
    const opened = await handle(
      new Request(`${ORIGIN}${page}`, { headers: { Cookie: cookie } }),
      env,
      deps,
    );
    assert.equal(opened.status, 200);
    /** Loads the page as a browser without a demo session does. */
    const load = (headers: Record<string, string>, method = "GET", path = page) =>
      handle(new Request(`${ORIGIN}${path}`, { method, headers }), env, deps);
    // The link, sent to somebody else within the claim: the demo's front page.
    const navigation = {
      Accept: "text/html",
      "Sec-Fetch-Mode": "navigate",
      "Sec-Fetch-Dest": "document",
      "Sec-Fetch-Site": "none",
    };
    const followed = await load(navigation);
    assert.equal(followed.status, 303);
    assert.equal(followed.headers.get("Location"), "/");
    assert.deepEqual(followed.headers.getSetCookie(), []);
    // Nor in a frame, by a form post, without the browser's own headers, or
    // with the page cookie of another page or a made-up one.
    const wrong = `__Secure-demo-sign-in=${"0".repeat(64)}`;
    for (const res of [
      await load({ ...navigation, "Sec-Fetch-Dest": "iframe" }),
      await load({ "Sec-Fetch-Mode": "no-cors", "Sec-Fetch-Dest": "object" }),
      await load({ ...navigation, Origin: "https://evil.example" }, "POST", `${page}/ap/signin`),
      await load({}),
      await load({ ...navigation, Cookie: wrong }),
    ])
      assert.ok(res.status === 303 || res.status === 401, String(res.status));
    assert.equal(stub.forwarded.length, 1, "nothing reached the other visitor's copy");
    // A part of the opened page still loads where browsers withhold its cookie.
    const part = await load(
      { "Sec-Fetch-Mode": "no-cors", "Sec-Fetch-Dest": "image" },
      "GET",
      `${page}/logo.png`,
    );
    assert.equal(part.status, 200);
    assert.equal(stub.forwarded.length, 2);
  });

  it("sends a browser to the waiting page while the copy starts", async () => {
    const { env, deps, cookie, stub } = await ready();
    stub.state = "starting";
    const res = await handle(
      new Request(`${ORIGIN}/`, { headers: { Cookie: cookie, Accept: "text/html" } }),
      env,
      deps,
    );
    assert.equal(res.status, 303);
    assert.equal(res.headers.get("Location"), "/_demo/wait");
  });

  it("ends on Start over and clears the cookies", async () => {
    const { env, deps, cookie, stub } = await ready();
    const res = await handle(
      new Request(`${ORIGIN}/_demo/end`, {
        method: "POST",
        headers: { Cookie: cookie, Origin: ORIGIN },
      }),
      env,
      deps,
    );
    assert.equal(res.status, 303);
    assert.deepEqual(stub.ended, ["visitor"]);
    assert.ok(res.headers.getSetCookie().every((c) => c.includes("Max-Age=0")));
    const after = await handle(
      new Request(`${ORIGIN}/library`, { headers: { Cookie: cookie, Accept: "text/html" } }),
      env,
      deps,
    );
    assert.equal(after.status, 410);
    assert.ok(after.headers.getSetCookie().some((c) => c.startsWith("__Host-demo=;")));
    assert.match(await after.text(), /Your demo has ended/);
    assert.match(after.headers.get("Server-Timing") ?? "", /^session;dur=\d+$/);
  });

  it("keeps the session when bookclerkd itself answers 410", async () => {
    const { env, deps, cookie, stub } = await ready();
    stub.reply = () => Response.json({ error: "invite expired" }, { status: 410 });
    const res = await handle(
      new Request(`${ORIGIN}/invite`, { headers: { Cookie: withPortal(cookie) } }),
      env,
      deps,
    );
    assert.equal(res.status, 410);
    assert.deepEqual(res.headers.getSetCookie(), []);
  });

  it("ends the running session when the visitor starts again", async () => {
    const { env, deps, cookie, stub } = await ready();
    const again = await handle(
      new Request(`${ORIGIN}/_demo/start`, {
        method: "POST",
        headers: {
          Origin: ORIGIN,
          Cookie: cookie,
          "Content-Type": "application/x-www-form-urlencoded",
          "CF-Connecting-IP": "203.0.113.7",
        },
        body: "cf-turnstile-response=token123",
      }),
      env,
      deps,
    );
    assert.equal(again.status, 303);
    assert.deepEqual(stub.ended, ["restart"]);
    assert.equal(env.stubs.size, 2);
  });

  it("refuses an oversized launch form without reading all of it", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    let pulled = 0;
    const body = new ReadableStream({
      pull(controller) {
        pulled++;
        controller.enqueue(new Uint8Array(8192).fill(97));
        if (pulled > 1000) controller.close();
      },
    });
    // Node needs `duplex` for a streamed body; the Workers RequestInit type
    // does not list it, so the options are not a checked literal.
    const init = {
      method: "POST",
      headers: { Origin: ORIGIN, "Content-Type": "application/x-www-form-urlencoded" },
      body,
      duplex: "half",
    };
    const res = await handle(new Request(`${ORIGIN}/_demo/start`, init), env, deps);
    assert.equal(res.status, 403);
    assert.ok(pulled < 10, `read ${pulled} chunks`);
    assert.equal(deps.calls.length, 0);
  });

  it("streams HTML too big for the banner unchanged", async () => {
    const { env, deps, cookie, stub } = await ready();
    const big = "<html><head></head><body>" + "x".repeat(1024 * 1024 + 10) + "</body></html>";
    stub.reply = () =>
      new Response(big, {
        headers: { "Content-Type": "text/html", "Content-Length": String(big.length) },
      });
    const res = await handle(
      new Request(`${ORIGIN}/library`, { headers: { Cookie: cookie, Accept: "text/html" } }),
      env,
      deps,
    );
    assert.equal(res.headers.get("Content-Length"), null);
    assert.equal(await res.text(), big);
  });

  it("refuses Start over from another site", async () => {
    const { env, deps, cookie, stub } = await ready();
    const res = await handle(
      new Request(`${ORIGIN}/_demo/end`, {
        method: "POST",
        headers: { Cookie: cookie, Origin: "https://evil.test" },
      }),
      env,
      deps,
    );
    assert.equal(res.status, 403);
    assert.deepEqual(stub.ended, []);
  });
});

describe("sweep", () => {
  it("ends sessions past their hard stop and closes their rows", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    await startSession(env, deps);
    deps.advance(1800_000 + 121_000);
    assert.equal(await sweep(env, deps), 1);
    assert.deepEqual(onlyStub(env).ended, ["sweep"]);
    const row = await env.DB.prepare("SELECT end_reason FROM sessions").first();
    assert.equal(row!.end_reason, "sweep");
    assert.equal(await sweep(env, deps), 0);
  });

  it("keeps a session live while its object fails to end, then gives up", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    await startSession(env, deps);
    const stub = onlyStub(env);
    stub.end = async () => {
      throw new Error("object unavailable");
    };
    const live = () => env.DB.prepare("SELECT ended_at, revoke_failed FROM sessions").first();
    deps.advance(1800_000 + 121_000);
    assert.equal(await sweep(env, deps), 1);
    assert.equal((await live())!.ended_at, null);
    deps.advance(1800_000);
    assert.equal(await sweep(env, deps), 1);
    assert.equal((await live())!.ended_at, null);
    deps.advance(1800_000);
    assert.equal(await sweep(env, deps), 1);
    const row = await live();
    assert.notEqual(row!.ended_at, null);
    assert.equal(row!.revoke_failed, 1);
    assert.equal(await sweep(env, deps), 0);
  });
});

describe("live usage reports", () => {
  it("reports a run's start and its stop under one random run ID", async () => {
    const events: RunEvent[] = [];
    const env = makeEnv({
      USAGE: {
        record: async (event) => {
          events.push(event);
          return true;
        },
      },
    });
    const deps = makeDeps();
    await startSession(env, deps);
    deps.advance(1800_000 + 121_000);
    assert.equal(await sweep(env, deps), 1);
    assert.deepEqual(
      events.map((e) => e.kind),
      ["start", "stop"],
    );
    const [start, stop] = events;
    assert.match(
      start!.run_id,
      /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
    );
    assert.equal(stop!.run_id, start!.run_id);
    const row = await env.DB.prepare("SELECT id, run_id FROM sessions").first();
    assert.equal(row!.run_id, start!.run_id);
    assert.notEqual(row!.id, start!.run_id, "the run ID is not the session id");
    assert.equal(start!.ends_at - start!.started_at, 1800);
    assert.equal(stop?.kind === "stop" ? stop.reason : null, "sweep");
  });

  it("starts the demo even when the collector fails", async () => {
    const env = makeEnv({
      USAGE: {
        record: async () => {
          throw new Error("collector down");
        },
      },
    });
    const { res } = await startSession(env, makeDeps());
    assert.equal(res.status, 303);
  });
});

describe("withBanner", () => {
  it("inserts before </head>, or at the start without one", () => {
    assert.match(
      withBanner("<HEAD></HEAD >x"),
      /^<HEAD><link[^>]+>(<script[^>]+><\/script>){2}<\/HEAD >x$/,
    );
    assert.match(withBanner("plain"), /^<link[^>]+>(<script[^>]+><\/script>){2}plain$/);
  });
});

describe("live status", () => {
  /**
   * The upgrade request a page on this origin sends.
   *
   * @param headers - Headers to add or replace.
   * @returns The request.
   */
  const upgrade = (headers: Record<string, string>): Request =>
    new Request(`${ORIGIN}/_demo/live`, {
      headers: { Upgrade: "websocket", Origin: ORIGIN, ...headers },
    });

  it("hands a page's socket to its session object, without the browser's headers", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    const { cookie } = await startSession(env, deps);
    const res = await handle(upgrade({ Cookie: cookie, "X-Extra": "1" }), env, deps);
    assert.equal(res.headers.get("X-Fake-Live"), "1");
    const sent = onlyStub(env).live[0]!;
    assert.equal(new URL(sent.url).pathname, "/_demo/live");
    assert.equal(sent.headers.get("Upgrade"), "websocket");
    assert.equal(sent.headers.get("Cookie"), null);
    assert.equal(sent.headers.get("X-Extra"), null);
  });

  it("refuses plain requests, other sites and browsers without a session", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    const { cookie } = await startSession(env, deps);
    const plain = await handle(
      new Request(`${ORIGIN}/_demo/live`, { headers: { Cookie: cookie } }),
      env,
      deps,
    );
    assert.equal(plain.status, 426);
    const foreign = await handle(
      upgrade({ Cookie: cookie, Origin: "https://evil.example.test" }),
      env,
      deps,
    );
    assert.equal(foreign.status, 403);
    const noOrigin = new Request(`${ORIGIN}/_demo/live`, {
      headers: { Upgrade: "websocket", Cookie: cookie },
    });
    assert.equal((await handle(noOrigin, env, deps)).status, 403);
    assert.equal((await handle(upgrade({}), env, deps)).status, 401);
    assert.equal(onlyStub(env).live.length, 0);
  });

  it("reports the seconds left by the server's count", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    const { cookie } = await startSession(env, deps);
    const res = await handle(
      new Request(`${ORIGIN}/_demo/session`, { headers: { Cookie: cookie } }),
      env,
      deps,
    );
    const body = (await res.json()) as Record<string, unknown>;
    assert.equal(body.state, "starting");
    assert.equal(body.remaining, 600);
    assert.equal(body.siteUrl, "https://bookclerk.example.test");
    const none = await handle(new Request(`${ORIGIN}/_demo/session`), env, deps);
    assert.deepEqual(await none.json(), {
      state: "none",
      endsAt: 0,
      remaining: 0,
      version: "",
      siteUrl: "https://bookclerk.example.test",
    });
  });
});

describe("startup estimate", () => {
  /**
   * Records `n` finished starts of `seconds` each.
   *
   * @param env - Test env.
   * @param deps - Test deps.
   * @param seconds - Each start's length.
   */
  async function starts(env: TestEnv, deps: TestDeps, seconds: number[]): Promise<void> {
    for (const [i, s] of seconds.entries()) {
      const { cookie } = await startSession(env, deps, `198.51.100.${i + 1}`);
      assert.ok(cookie);
      const id = [...env.stubs.keys()].at(-1)!;
      await recordStartup(env.DB, { id, seconds: s });
    }
  }

  it("shows how long a start usually takes once a few are recorded", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    const page = async (): Promise<string> =>
      (
        await handle(new Request(`${ORIGIN}/`, { headers: { Accept: "text/html" } }), env, deps)
      ).text();
    await starts(env, deps, [12, 40]);
    assert.doesNotMatch(await page(), /Usually ready/);
    await starts(env, deps, [14]);
    // Still the cached answer for a minute.
    assert.doesNotMatch(await page(), /Usually ready/);
    deps.advance(61_000);
    // Median of 12, 14 and 40, rounded up to five seconds.
    assert.match(await page(), /Usually ready in about 15 seconds/);
  });

  it("tells the waiting page too", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    await starts(env, deps, [100, 130, 125]);
    const { cookie } = await startSession(env, deps, "198.51.100.99");
    const html = await (
      await handle(new Request(`${ORIGIN}/_demo/wait`, { headers: { Cookie: cookie } }), env, deps)
    ).text();
    assert.match(html, /This usually takes about 2 minutes\./);
    assert.match(
      html,
      /<script src="\/_demo\/live\.js" defer><\/script><script src="\/_demo\/wait\.js" defer><\/script>/,
    );
  });
});

describe("cache classes", () => {
  /** The Worker's sources besides the table, by path. */
  const SOURCES: Readonly<Record<string, string>> = import.meta.glob<string>(
    ["../src/*.ts", "!../src/cache-control.ts"],
    { query: "?raw", import: "default", eager: true },
  );

  it("gives every answer the Worker makes itself a class from the table", async () => {
    const env = makeEnv();
    const deps = makeDeps();
    const answers: [string, Response][] = [
      ["robots.txt", await handle(new Request(`${ORIGIN}/robots.txt`), env, deps)],
      ["health", await handle(new Request(`${ORIGIN}/_demo/health`), env, deps)],
      [
        "launch page",
        await handle(new Request(`${ORIGIN}/`, { headers: { Accept: "text/html" } }), env, deps),
      ],
      ["unconfigured start", (await startSession(makeEnv({ TURNSTILE_SECRET: "" }), deps)).res],
    ];
    const { res: started, cookie } = await startSession(env, deps);
    answers.push(["start", started]);
    const browser = { Cookie: cookie, Accept: "text/html" };
    answers.push([
      "waiting page redirect",
      await handle(new Request(`${ORIGIN}/library`, { headers: browser }), env, deps),
    ]);
    answers.push([
      "waiting page",
      await handle(new Request(`${ORIGIN}/_demo/wait`, { headers: browser }), env, deps),
    ]);
    answers.push([
      "session",
      await handle(
        new Request(`${ORIGIN}/_demo/session`, { headers: { Cookie: cookie } }),
        env,
        deps,
      ),
    ]);
    answers.push([
      "unknown Worker path",
      await handle(new Request(`${ORIGIN}/_demo/nowhere`, { headers: browser }), env, deps),
    ]);
    const end = new Request(`${ORIGIN}/_demo/end`, {
      method: "POST",
      headers: { Cookie: cookie, Origin: ORIGIN },
    });
    answers.push(["start over", await handle(end, env, deps)]);
    answers.push([
      "ended page",
      await handle(new Request(`${ORIGIN}/library`, { headers: browser }), env, deps),
    ]);
    for (const [what, res] of answers) {
      const value = res.headers.get("Cache-Control");
      const expected = what === "robots.txt" ? "hour" : "noStore";
      assert.equal(cacheClassOf(value), expected, `${what} (${res.status}): ${value}`);
      // The literal policy too, so a change to the table itself fails here.
      assert.equal(value, expected === "hour" ? "public, max-age=3600" : "no-store", what);
    }
  });

  it("names each class and nothing else", () => {
    for (const [name, value] of Object.entries(CACHE_CONTROL)) {
      assert.equal(cacheClassOf(value), name);
    }
    assert.equal(cacheClassOf(null), null);
    assert.equal(cacheClassOf("private, max-age=60"), null);
  });

  it("the Worker sets Cache-Control only from the table", () => {
    assert.ok(Object.keys(SOURCES).length > 5);
    let assignments = 0;
    for (const [path, source] of Object.entries(SOURCES)) {
      // Every assignment, in any casing, takes a table value, or bookclerkd's
      // own header with no-transform added.
      for (const [line, value] of source.matchAll(/["']cache-control["']\s*[:,]\s*([^\n]+)/gi)) {
        assignments += 1;
        assert.match(
          value ?? "",
          /^(?:CACHE_CONTROL\.\w+|withNoTransform\(headers\.get\()/,
          `${path}: ${line}`,
        );
      }
      assert.doesNotMatch(
        source,
        /["'][^"'\n]*\b(?:no-store|no-cache|must-revalidate|s-maxage|immutable)\b/i,
        path,
      );
    }
    assert.ok(assignments >= 5);
  });
});
