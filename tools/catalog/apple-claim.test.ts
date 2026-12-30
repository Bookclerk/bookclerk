// Apple Podcasts numbers end to end: the route that takes them, what two
// libraries agree on, and the text the weekly import reads.

import assert from "node:assert/strict";
import { env as bindings } from "cloudflare:workers";
import { beforeEach, describe, it } from "vitest";

import {
  answerApple,
  APPLE_DAYS,
  appleNumbers,
  MAX_APPLE_KEYS,
  MAX_KEY_APPLES,
  settleApple,
  type AppleClaim,
} from "./apple-claim.ts";
import { APPLE_NUMBERS_KEY, CATALOG_ORIGIN, servePodcastFile } from "./catalog-outbound.ts";
import { KEY_HEADER, SIGNATURE_HEADER, signedText, TIME_HEADER } from "./contributor.ts";
import { registerKey } from "./intake.ts";
import { base64Url, sessionKeyId } from "./session.ts";
import { seed } from "./test-support/fuzz.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import worker, { APPLE_PATH, handle, PODCAST_CRON, type Deps, type Env } from "./worker.ts";
import { CONTEXT } from "./test-support/context.ts";

/** Fixed clock. */
const NOW = 1_796_800_000;

/** Seconds of a day. */
const DAY = 86_400;

const db = (bindings as unknown as { INTAKE: D1Database }).INTAKE;

/** The feed Apple gives for number 5. */
const FEED = "feeds.example.com/five";

/**
 * What a query answers.
 *
 * @param sql - The query.
 * @returns Its rows.
 */
async function rows(sql: string): Promise<Record<string, unknown>[]> {
  return (await db.prepare(sql).all<Record<string, unknown>>()).results;
}

/**
 * States pairs with one key.
 *
 * @param key - The key's name.
 * @param claims - The pairs.
 * @param now - When.
 * @returns The answers.
 */
function state(key: string, claims: readonly AppleClaim[], now = NOW): Promise<string[]> {
  return answerApple(db, key, claims, now);
}

/** All vested numbers as the import reads them. */
async function numbers(): Promise<string> {
  let text = "";
  for await (const lines of appleNumbers(db)) text += lines;
  return text;
}

beforeEach(async () => {
  const schema = (bindings as unknown as { INTAKE_SCHEMA: string }).INTAKE_SCHEMA;
  for (const { name } of await rows(
    "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite%'",
  ))
    await db.prepare(`DROP TABLE ${String(name)}`).run();
  await db.exec(schema.replaceAll(/--.*$/gm, "").replaceAll(/\s+/g, " ").replaceAll(";", ";\n"));
  for (const key of ["a", "b", "c", "d"]) await registerKey(db, key, `${key}-key`, NOW - 60 * DAY);
});

describe("Apple number intake", () => {
  it("keeps a number once two libraries give it the same feed", async () => {
    const claim = { apple: 5, feed: FEED };
    assert.deepEqual(await state("a", [claim]), ["accepted"]);
    assert.equal(await settleApple(db, NOW), 0);
    await state("b", [{ apple: 5, feed: "feeds.example.com/other" }]);
    assert.equal(await settleApple(db, NOW), 0);
    await state("b", [claim, { apple: 6, feed: FEED }]);
    assert.equal(await settleApple(db, NOW), 1);
    assert.equal(await settleApple(db, NOW), 0);
    assert.equal(await numbers(), `5 ${FEED}\n`);
    // A show that moved follows its libraries, and the number outlives their claims.
    for (const key of ["b", "c", "d"]) await state(key, [{ apple: 5, feed: "new.example/five" }]);
    assert.equal(await settleApple(db, NOW), 1);
    assert.equal(await settleApple(db, NOW + (APPLE_DAYS + 1) * DAY), 0);
    assert.deepEqual(await rows("SELECT * FROM apple_claims"), []);
    assert.equal(await numbers(), "5 new.example/five\n");
  });

  it("waits for the weight of new keys", async () => {
    for (const key of ["new1", "new2"]) {
      await registerKey(db, key, `${key}-key`, NOW);
      await state(key, [{ apple: 5, feed: FEED }]);
    }
    assert.equal(await settleApple(db, NOW), 0);
    assert.equal(await settleApple(db, NOW + 30 * DAY), 1);
  });

  it("weighs and lists more numbers than fit one page", async () => {
    await db
      .prepare(
        `WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1200)
         INSERT INTO apple_claims SELECT i, k.key_id, 'f.example/' || i, ?
           FROM n, (SELECT key_id FROM contributor_keys WHERE key_id IN ('a', 'b')) AS k`,
      )
      .bind(Math.floor(NOW / DAY))
      .run();
    assert.equal(await settleApple(db, NOW), 1200);
    assert.equal((await numbers()).split("\n").length, 1201);
  });

  it("holds what one key and one number may take", async () => {
    const claim = { apple: 5, feed: FEED };
    for (let i = 0; i < MAX_APPLE_KEYS; i++) {
      await registerKey(db, `k${i}`, `k${i}-key`, NOW - DAY);
      await state(`k${i}`, [claim]);
    }
    await registerKey(db, "late", "late-key", NOW);
    assert.deepEqual(await state("late", [claim]), ["known"]);
    // An older key takes the place of the youngest.
    assert.deepEqual(await state("a", [claim]), ["accepted"]);
    assert.equal((await rows("SELECT * FROM apple_claims")).length, MAX_APPLE_KEYS);
    await db
      .prepare(
        `WITH RECURSIVE n(i) AS (SELECT 100 UNION ALL SELECT i + 1 FROM n WHERE i < ?)
         INSERT INTO apple_claims SELECT i, 'c', 'f.example', 1 FROM n`,
      )
      .bind(MAX_KEY_APPLES + 99)
      .run();
    assert.deepEqual(await state("c", [{ apple: 9, feed: FEED }]), ["later"]);
    assert.deepEqual(await state("c", [{ apple: 100, feed: FEED }]), ["accepted"]);
  });
});

describe("the Apple numbers route", () => {
  /** Bindings of a test Worker. */
  const env = {
    INTAKE: db,
    LIMIT_CONTRIBUTOR: { limit: async () => ({ success: true }) },
  } as unknown as Env;
  const deps = { now: () => NOW } as unknown as Deps;

  /**
   * Posts a body signed by a new key pair.
   *
   * @param body - The body.
   * @param registered - Whether the key is registered.
   * @returns The Worker's response.
   */
  async function post(body: string, registered = true): Promise<Response> {
    const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, [
      "sign",
      "verify",
    ])) as CryptoKeyPair;
    const raw = new Uint8Array(
      (await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer,
    );
    const key = base64Url(raw);
    if (registered) await registerKey(db, await sessionKeyId(raw), key, NOW);
    const url = `https://api.bookclerk.app${APPLE_PATH}`;
    const bytes = new TextEncoder().encode(body);
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
    const text = new TextEncoder().encode(signedText(url, { key, at: NOW }, digest));
    const signature = new Uint8Array(await crypto.subtle.sign("Ed25519", pair.privateKey, text));
    const headers = {
      "content-type": "application/json",
      [KEY_HEADER]: key,
      [TIME_HEADER]: String(NOW),
      [SIGNATURE_HEADER]: base64Url(signature),
    };
    return handle(new Request(url, { method: "POST", headers, body: bytes }), env, deps);
  }

  it("answers each show in its place, and only registered keys", async () => {
    const response = await post(seed("apple_request", "mixed.json"));
    assert.equal(response.status, 200);
    const { answers } = (await response.json()) as { answers: string[] };
    assert.deepEqual(answers, [...Array<string>(6).fill("refused"), "accepted", "refused"]);
    assert.deepEqual(
      (await rows("SELECT apple, feed FROM apple_claims")).map((row) => ({ ...row })),
      [{ apple: 6, feed: "feeds.example.com/ok" }],
    );
    assert.equal((await post(seed("apple_request", "two.json"), false)).status, 403);
    const bad = await post("{}");
    assert.equal(bad.status, 400);
    assert.deepEqual(await bad.json(), { error: "shape" });
  });

  it("gives the import's Container the vested numbers", async () => {
    for (const key of ["a", "b"]) await state(key, [{ apple: 5, feed: FEED }]);
    let checks = 0;
    const PODCAST_IMPORT = { getByName: () => ({ check: async () => void checks++ }) };
    const run = { cron: PODCAST_CRON, scheduledTime: NOW * 1000 } as ScheduledController;
    const on = { INTAKE: db, PODCAST_IMPORT, SCHEDULED_IMPORTS: "podcast-index" };
    await worker.scheduled(run, on as unknown as Env, CONTEXT);
    const ask = async (key: string, from?: D1Database, method = "GET"): Promise<Response> =>
      servePodcastFile(
        new Request(`${CATALOG_ORIGIN}/${key}`, { method }),
        memoryBucket(new Map()),
        from,
      );
    assert.equal(await (await ask(APPLE_NUMBERS_KEY, db)).text(), `5 ${FEED}\n`);
    assert.equal(await (await ask(APPLE_NUMBERS_KEY)).text(), "");
    assert.equal((await ask(APPLE_NUMBERS_KEY, db, "POST")).status, 404);
    assert.equal((await ask("podcasts/apple.txt/x", db)).status, 404);
    // A database that fails costs the numbers, not the import.
    const broken = { prepare: () => assert.fail("no database") };
    await worker.scheduled(run, { ...on, INTAKE: broken } as unknown as Env, CONTEXT);
    assert.equal(checks, 2);
  });
});
