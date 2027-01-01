/** Admission for opted-in API clients and ordinary ephemeral sessions. */
import assert from "node:assert/strict";
import { it } from "vitest";
import { importSecret, verifyToken } from "./access.ts";
import { SearchCapacity } from "./capacity.ts";
import { parseSessionRequest, sessionKeyId } from "./session.ts";
import { seeds } from "./test-support/fuzz.ts";
import { emptyIntake } from "./test-support/intake-db.ts";
import { handle, SESSION_PATH, type Env, type Deps } from "./worker.ts";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";

it("applies only verified opt-in capacity and never outlives a grant", async () => {
  const now = 1796800000;
  const db = await emptyIntake();
  const secret = "x".repeat(40);
  const limiter = { limit: async () => ({ success: true }) };
  const env: Env = {
    INTAKE: db,
    B2_BUCKET: "bookclerk-catalog",
    B2_KEY_ID: "k",
    B2_APPLICATION_KEY: "x",
    TOKEN_SECRET: secret,
    LIMIT_BASIC: limiter,
    LIMIT_CONTRIBUTOR: limiter,
    LIMIT_STEWARD: limiter,
  };
  const deps: Deps = {
    now: () => now,
    bucket: memoryBucket(),
    readBlock: async () => new Uint8Array(),
    readRange: memoryRanges(),
  };
  const signed = new Map(seeds("session_request")).get("signed.json")!;
  const parsed = parseSessionRequest(signed);
  assert.ok(parsed.ok);
  const id = await sessionKeyId(parsed.request.publicKey);
  const sign = async (mode: string) => {
    const request = new Request("https://api.bookclerk.app" + SESSION_PATH, {
      method: "POST",
      headers: { "content-type": "application/json", "x-catalog-capacity": mode },
      body: signed,
    });
    const response = await handle(request, env, deps);
    assert.equal(response.status, 200);
    const { token, tier, expires_in } = (await response.json()) as {
      token: string;
      tier: string;
      expires_in: number;
    };
    const verified = await verifyToken(await importSecret(secret), "Bearer " + token, now);
    assert.deepEqual(verified, { key: id, tier, expires: now + expires_in });
    return [tier, expires_in];
  };
  assert.deepEqual(await sign("registered"), ["basic", 3600]);
  await db
    .prepare("INSERT INTO catalog_capacity VALUES (?, 'steward', ?)")
    .bind(id, now + 121)
    .run();
  assert.deepEqual(await sign("steward"), ["basic", 3600]);
  assert.deepEqual(await sign("registered"), ["steward", 121]);
  await db.prepare("UPDATE catalog_capacity SET expires = ?").bind(now).run();
  assert.deepEqual(await sign("registered"), ["basic", 3600]);
});

it("limits only the requesting key and releases slots exactly once", () => {
  const capacity = new SearchCapacity();
  for (const [tier, count] of [
    ["basic", 3],
    ["contributor", 6],
    ["steward", 12],
  ] as const) {
    const token = { key: tier, tier, expires: 3600 };
    const next = () => new Request("https://catalog.invalid/");
    const requests = Array.from({ length: count }, next);
    for (const request of requests) assert.ok(capacity.enter(request, token));
    assert.ok(!capacity.enter(next(), token));
    assert.ok(capacity.enter(next(), { ...token, key: tier + "-other" }));
    capacity.leave(requests[0]!);
    capacity.leave(requests[0]!);
    assert.ok(capacity.enter(next(), token));
    assert.ok(!capacity.enter(next(), token));
  }
});
