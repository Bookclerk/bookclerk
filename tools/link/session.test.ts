// Session rules: phases, single use, browser binding, polling and expiry.

import assert from "node:assert/strict";
import { env, runInDurableObject } from "cloudflare:test";
import { describe, it } from "vitest";

import type { Registration } from "./requests.ts";
import { LinkSession, POLL_INTERVAL_MS, SESSION_TTL_MS, SessionBook } from "./session.ts";
import { MemoryStorage } from "./test-support/memory.ts";

/** A redirect registration. */
const REDIRECT: Registration = {
  provider: "hardcover",
  challenge: "A".repeat(42) + "E",
  scopes: ["read:catalog"],
  mode: {
    kind: "redirect",
    returnUrl: "https://lib.example/api/portal/sign-in/0123456789abcdef0123456789abcdef",
  },
};

/** A pickup registration. */
const PICKUP: Registration = {
  ...REDIRECT,
  mode: { kind: "pickup", pickupKey: new Uint8Array([4, 1, 2]) },
};

/**
 * A book over fresh storage with a settable clock.
 *
 * @returns The book, its storage and the clock.
 */
function fresh(): { book: SessionBook; storage: MemoryStorage; clock: { now: number } } {
  const storage = new MemoryStorage();
  const clock = { now: 1_000_000 };
  return { book: new SessionBook(storage, () => clock.now), storage, clock };
}

describe("SessionBook", () => {
  it("relays a redirect session once, to the browser that started it", async () => {
    const { book, storage, clock } = fresh();
    const record = await book.create("id", REDIRECT, "");
    assert.equal(record.expiresAt, clock.now + SESSION_TTL_MS);
    assert.equal(storage.alarm, record.expiresAt);
    assert.equal((await book.peek())?.phase, "registered");
    assert.deepEqual(await book.claim("b"), { ok: false, reason: "browser" });
    assert.ok((await book.start("b")).ok);
    assert.deepEqual(await book.start("b"), { ok: false, reason: "used" });
    assert.deepEqual(await book.claim("other"), { ok: false, reason: "browser" });
    const claimed = await book.claim("b");
    assert.ok(claimed.ok);
    assert.equal(storage.values.size, 0);
    assert.deepEqual(await book.claim("b"), { ok: false, reason: "gone" });
    assert.equal(await book.deliver("x"), false);
  });

  it("holds a pickup code until the library fetches it", async () => {
    const { book, clock } = fresh();
    await book.create("id", PICKUP, "secret-hash");
    assert.deepEqual(await book.poll("wrong"), { kind: "forbidden" });
    assert.deepEqual(await book.poll("secret-hash"), { kind: "pending" });
    assert.deepEqual(await book.poll("secret-hash"), { kind: "too_soon" });
    assert.ok((await book.start("b")).ok);
    assert.equal(await book.deliver("x"), false);
    const claimed = await book.claim("b");
    assert.ok(claimed.ok);
    if (claimed.ok)
      assert.deepEqual(claimed.session.registration.mode, { kind: "pickup", pickupKey: [4, 1, 2] });
    assert.equal(await book.deliver("sealed"), true);
    clock.now += POLL_INTERVAL_MS;
    assert.deepEqual(await book.poll("secret-hash"), { kind: "ready", sealed: "sealed" });
    assert.deepEqual(await book.poll("secret-hash"), { kind: "gone" });
  });

  it("refuses everything after expiry and the alarm clears it", async () => {
    const { book, storage, clock } = fresh();
    await book.create("id", PICKUP, "h");
    clock.now += SESSION_TTL_MS;
    assert.equal(await book.peek(), undefined);
    assert.deepEqual(await book.start("b"), { ok: false, reason: "gone" });
    assert.deepEqual(await book.claim("b"), { ok: false, reason: "gone" });
    assert.deepEqual(await book.poll("h"), { kind: "gone" });
    await book.expire();
    assert.equal(storage.values.size, 0);
  });

  it("does not answer pickup polls for a redirect session", async () => {
    const { book } = fresh();
    await book.create("id", REDIRECT, "");
    assert.deepEqual(await book.poll(""), { kind: "gone" });
  });
});

describe("LinkSession", () => {
  it("keeps a session in a real Durable Object", async () => {
    const stub = env.SESSIONS.getByName("live");
    const created = await stub.create("live", PICKUP, "h");
    assert.equal((await stub.peek())?.id, "live");
    assert.ok((await stub.start("b")).ok);
    assert.ok((await stub.claim("b")).ok);
    assert.equal(await stub.deliver("sealed"), true);
    assert.deepEqual(await stub.poll("h"), { kind: "ready", sealed: "sealed" });
    assert.equal(await stub.peek(), undefined);
    await stub.create("live", PICKUP, "h");
    assert.ok(created.expiresAt > Date.now());
    await runInDurableObject(stub, async (object: LinkSession) => {
      await object.alarm();
    });
    assert.equal(await stub.peek(), undefined);
  });
});
