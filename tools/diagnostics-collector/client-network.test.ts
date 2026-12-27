// The sender limits (client-network.ts): which network an address counts
// against, and /submit and /checkin refusing a flood before anything is
// stored.
import assert from "node:assert/strict";
import { afterEach, describe, it, vi } from "vitest";

import { BURST_SHARE, clientNetwork } from "./client-network.ts";
import type { Env, RateLimiter } from "./env.ts";
import { createD1 } from "./test-support/d1.ts";
import worker from "./worker.ts";
// Read by Vite when it transforms this test.
import WRANGLER_TOML from "./wrangler.toml?raw";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

/**
 * A stand-in for a rate-limiting binding within one period.
 *
 * @param max - Requests allowed per key.
 * @returns The binding and the keys it was asked for.
 */
function limiter(max: number): RateLimiter & { keys: string[] } {
  const keys: string[] = [];
  return {
    keys,
    limit: ({ key }) => {
      keys.push(key);
      return Promise.resolve({ success: keys.filter((k) => k === key).length <= max });
    },
  };
}

/**
 * Sends one request to the collector.
 *
 * @param env - Bindings.
 * @param path - `/submit` or `/checkin`.
 * @param address - The client's address.
 * @param body - The body, as JSON.
 * @param userAgent - The client's `User-Agent`.
 * @returns The status.
 */
async function post(
  env: Env,
  path: string,
  address: string,
  body: unknown,
  userAgent = "bookclerk",
): Promise<number> {
  const background: Promise<unknown>[] = [];
  const response = await worker.fetch(
    new Request(`https://collector.test${path}`, {
      method: "POST",
      headers: { "CF-Connecting-IP": address, "User-Agent": userAgent },
      body: JSON.stringify(body),
    }),
    env,
    { waitUntil: (p) => void background.push(p) },
  );
  await Promise.all(background);
  return response.status;
}

describe("clientNetwork", () => {
  it("keeps an IPv4 address and shortens an IPv6 one to its /48", () => {
    for (const [address, network] of [
      ["203.0.113.7", "203.0.113.7"],
      ["::ffff:203.0.113.7", "203.0.113.7"],
      ["2001:db8:1:2:3:4:5:6", "2001:db8:1::/48"],
      ["2001:0DB8:0001:ffff::1", "2001:db8:1::/48"],
      ["2001:db8::1", "2001:db8:0::/48"],
      ["::1", "0:0:0::/48"],
      ["1::", "1:0:0::/48"],
      [null, "unknown"],
      ["", "unknown"],
      [":::", "unknown"],
      ["2001:db8::1]/x", "unknown"],
      ["example.com", "unknown"],
    ] as const)
      assert.equal(clientNetwork(address), network, String(address));
  });
});

describe("sender limits", () => {
  const report = { version: "0.9.0", os: "linux", trigger: "cli_error", events: [] };

  it("refuses a second report from one network before storing it, and takes another's", async () => {
    let uploads = 0;
    vi.stubGlobal("fetch", (input: RequestInfo | URL) => {
      const url = String(input);
      if (url === "https://b2.test/upload") uploads++;
      return Promise.resolve(
        Response.json({
          apiUrl: "https://b2.test",
          authorizationToken: "auth",
          uploadUrl: "https://b2.test/upload",
          fileId: `f${uploads}`,
        }),
      );
    });
    const SUBMIT_LIMIT = limiter(1);
    const env: Env = {
      DASHBOARD_DB: createD1(),
      B2_KEY_ID: "id",
      B2_APPLICATION_KEY: "test-key",
      B2_BUCKET_ID: "bucket",
      SUBMIT_LIMIT,
    };
    // A body that is refused anyway does not use up the sender's turn.
    assert.equal(await post(env, "/submit", "2001:db8:1::1", {}), 400);
    const secret = `Bearer ${"a".repeat(20)}`;
    assert.equal(await post(env, "/submit", "2001:db8:1::1", report, secret), 400);
    assert.deepEqual(SUBMIT_LIMIT.keys, []);
    assert.equal(await post(env, "/submit", "2001:db8:1::1", report), 201);
    assert.equal(await post(env, "/submit", "2001:db8:1:9::2", report), 429);
    assert.equal(uploads, 1);
    assert.equal(await post(env, "/submit", "203.0.113.7", report), 201);
    assert.equal(uploads, 2);
    // A binding that fails does not lose reports.
    env.SUBMIT_LIMIT = { limit: () => Promise.reject(new Error("down")) };
    vi.spyOn(console, "error").mockReturnValue();
    assert.equal(await post(env, "/submit", "203.0.113.7", report), 201);
  });

  it("stores nothing while the quota cannot be read", async () => {
    const fetched = vi.fn();
    vi.stubGlobal("fetch", fetched);
    vi.spyOn(console, "error").mockReturnValue();
    const env: Env = {
      DASHBOARD_DB: {
        prepare: () => {
          throw new Error("down");
        },
      } as unknown as D1Database,
      B2_KEY_ID: "id",
      B2_APPLICATION_KEY: "test-key",
      B2_BUCKET_ID: "bucket",
    };
    assert.equal(await post(env, "/submit", "203.0.113.7", report), 503);
    assert.equal(fetched.mock.calls.length, 0);
  });

  it("takes a short run of reports only while the day's burst share lasts", async () => {
    vi.stubGlobal("fetch", () =>
      Promise.resolve(
        Response.json({
          apiUrl: "https://b2.test",
          authorizationToken: "auth",
          uploadUrl: "https://b2.test/upload",
          fileId: "f",
        }),
      ),
    );
    const env: Env = {
      DASHBOARD_DB: createD1(),
      B2_KEY_ID: "id",
      B2_APPLICATION_KEY: "test-key",
      B2_BUCKET_ID: "bucket",
      INGEST_SUBMIT_DAILY_ROWS: "8",
      SUBMIT_LIMIT: limiter(5),
      SUBMIT_STEADY_LIMIT: limiter(1),
    };
    const statuses = [];
    for (let i = 0; i < 4; i++) statuses.push(await post(env, "/submit", "203.0.113.7", report));
    // A quarter of 8 goes to whoever comes first; then one a minute.
    assert.deepEqual(statuses, [201, 201, 429, 429]);
    assert.equal(await post(env, "/submit", "203.0.113.8", report), 201);
  });

  it("refuses check-ins past the limit from one network", async () => {
    const env: Env = { DASHBOARD_DB: createD1(), CHECKIN_LIMIT: limiter(1) };
    const checkin = {
      install_id: "3f2a9c4e-7b1d-4e8a-9c0f-1a2b3c4d5e6f",
      version: "0.9.0",
      os: "linux",
      arch: "x86_64",
      kind: "daemon",
    };
    assert.equal(await post(env, "/checkin", "203.0.113.7", checkin), 204);
    assert.equal(await post(env, "/checkin", "203.0.113.7", checkin), 429);
    assert.equal(await post(env, "/checkin", "203.0.113.8", checkin), 204);
  });

  it("leaves one network short of a whole day's quota", () => {
    const limits = Object.fromEntries(
      [
        ...WRANGLER_TOML.matchAll(
          /name = "(\w+)"\nnamespace_id = "\d+"\nsimple = \{ limit = (\d+), period = 60 \}/g,
        ),
      ].map(([, name, limit]) => [name, Number(limit)]),
    );
    const cap = (name: string) =>
      Number(new RegExp(`^${name} = "(\\d+)"$`, "m").exec(WRANGLER_TOML)?.[1]);
    const day = 24 * 60;
    const quota = cap("INGEST_SUBMIT_DAILY_ROWS");
    assert.ok(limits["SUBMIT_STEADY_LIMIT"]! * day + quota * BURST_SHARE < quota);
    assert.ok(limits["SUBMIT_LIMIT"]! > limits["SUBMIT_STEADY_LIMIT"]!);
    assert.ok(limits["CHECKIN_LIMIT"]! * day < cap("CHECKIN_DAILY_ROWS"));
  });
});
