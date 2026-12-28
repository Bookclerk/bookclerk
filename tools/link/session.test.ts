// Session rules: phases, single use, browser binding, finish codes and expiry.

import assert from "node:assert/strict";
import { env, runInDurableObject } from "cloudflare:test";
import { describe, it } from "vitest";

import type { Registration } from "./requests.ts";
import { LinkSession, MAX_WRONG_CODES, SESSION_TTL_MS, SessionBook } from "./session.ts";
import { MemoryStorage } from "./test-support/memory.ts";

/** A registration. */
const REGISTRATION: Registration = {
  provider: "hardcover",
  challenge: "A".repeat(42) + "E",
  scopes: ["read:catalog"],
  pickupKey: new Uint8Array([4, 1, 2]),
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

/**
 * Takes a new session to `ready` with the finish code hash `right`.
 *
 * @param book - The book.
 */
async function finishAtProvider(book: SessionBook): Promise<void> {
  await book.create("id", REGISTRATION, "secret-hash");
  assert.ok((await book.start("b")).ok);
  assert.ok((await book.claim("b")).ok);
  assert.equal(await book.deliver("sealed", "right"), true);
}

describe("SessionBook", () => {
  it("runs once, in the browser that started it", async () => {
    const { book, storage, clock } = fresh();
    const record = await book.create("id", REGISTRATION, "secret-hash");
    assert.equal(record.expiresAt, clock.now + SESSION_TTL_MS);
    assert.equal(storage.alarm, record.expiresAt);
    assert.equal((await book.peek())?.phase, "registered");
    assert.deepEqual(await book.claim("b"), { ok: false, reason: "browser" });
    assert.ok((await book.start("b")).ok);
    assert.deepEqual(await book.start("b"), { ok: false, reason: "used" });
    assert.deepEqual(await book.claim("other"), { ok: false, reason: "browser" });
    assert.equal(await book.deliver("early", "right"), false);
    const claimed = await book.claim("b");
    assert.ok(claimed.ok);
    if (claimed.ok) assert.deepEqual(claimed.session.registration.pickupKey, [4, 1, 2]);
    assert.deepEqual(await book.claim("b"), { ok: false, reason: "browser" });
  });

  it("gives the sealed code only for the finish code", async () => {
    const { book, storage } = fresh();
    await finishAtProvider(book);
    assert.deepEqual(await book.redeem("other-secret", "right"), { kind: "forbidden" });
    assert.deepEqual(await book.redeem("secret-hash", "wrong"), {
      kind: "wrong",
      left: MAX_WRONG_CODES - 1,
    });
    assert.deepEqual(await book.redeem("secret-hash", "right"), {
      kind: "ready",
      sealed: "sealed",
    });
    assert.equal(storage.values.size, 0);
    assert.deepEqual(await book.redeem("secret-hash", "right"), { kind: "gone" });
    assert.equal(await book.deliver("x", "right"), false);
  });

  it("counts no try before the person finished", async () => {
    const { book } = fresh();
    await book.create("id", REGISTRATION, "secret-hash");
    for (let i = 0; i <= MAX_WRONG_CODES; i++)
      assert.deepEqual(await book.redeem("secret-hash", "wrong"), { kind: "pending" });
    assert.equal((await book.peek())?.wrongCodes, 0);
  });

  it("ends after the last wrong code", async () => {
    const { book, storage } = fresh();
    await finishAtProvider(book);
    for (let left = MAX_WRONG_CODES - 1; left >= 0; left--)
      assert.deepEqual(await book.redeem("secret-hash", "wrong"), { kind: "wrong", left });
    assert.equal(storage.values.size, 0);
    assert.deepEqual(await book.redeem("secret-hash", "right"), { kind: "gone" });
  });

  it("refuses everything after expiry and the alarm clears it", async () => {
    const { book, storage, clock } = fresh();
    await finishAtProvider(book);
    clock.now += SESSION_TTL_MS;
    assert.equal(await book.peek(), undefined);
    assert.deepEqual(await book.start("b"), { ok: false, reason: "gone" });
    assert.deepEqual(await book.claim("b"), { ok: false, reason: "gone" });
    assert.deepEqual(await book.redeem("secret-hash", "right"), { kind: "gone" });
    await book.expire();
    assert.equal(storage.values.size, 0);
  });
});

describe("LinkSession", () => {
  it("keeps a session in a real Durable Object", async () => {
    const stub = env.SESSIONS.getByName("live");
    const created = await stub.create("live", REGISTRATION, "h");
    assert.equal((await stub.peek())?.id, "live");
    assert.ok((await stub.start("b")).ok);
    assert.ok((await stub.claim("b")).ok);
    assert.equal(await stub.deliver("sealed", "right"), true);
    assert.deepEqual(await stub.redeem("h", "right"), { kind: "ready", sealed: "sealed" });
    assert.equal(await stub.peek(), undefined);
    await stub.create("live", REGISTRATION, "h");
    assert.ok(created.expiresAt > Date.now());
    await stub.expire();
    assert.equal(await stub.peek(), undefined);
    await stub.create("live", REGISTRATION, "h");
    await runInDurableObject(stub, async (object: LinkSession) => {
      await object.alarm();
    });
    assert.equal(await stub.peek(), undefined);
  });

  it("counts wrong codes sent at once one by one", async () => {
    const stub = env.SESSIONS.getByName("parallel");
    await stub.create("parallel", REGISTRATION, "h");
    await stub.start("b");
    await stub.claim("b");
    await stub.deliver("sealed", "right");
    const answers = await Promise.all(
      Array.from({ length: 4 * MAX_WRONG_CODES }, (_, i) => stub.redeem("h", `guess-${i}`)),
    );
    assert.equal(answers.filter((answer) => answer.kind === "wrong").length, MAX_WRONG_CODES);
    assert.deepEqual(await stub.redeem("h", "right"), { kind: "gone" });
  });
});
