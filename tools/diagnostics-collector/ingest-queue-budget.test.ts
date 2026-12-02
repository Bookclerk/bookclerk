import assert from "node:assert/strict";
import { it } from "vitest";
import { acknowledge, admit, pending, queueCap, repairPage } from "./ingest-queue.ts";
import { createD1 } from "./test-support/d1.ts";

const DAY = 86_400_000;
const now = Date.UTC(2026, 11, 1);

/** New B2 object for a valid report; expiry tests can give it an old timestamp. */
function file(uploadTimestamp = now) {
  const id = crypto.randomUUID();
  return {
    fileName: `diagnostics/1.0.0/${id}.json`,
    fileId: id,
    uploadTimestamp,
    contentLength: 21,
  };
}

/** Observe actual D1 billing across statements without substituting a SQL fake. */
function metered(db: D1Database) {
  const writes: number[][] = [];
  const measured = {
    prepare: (sql: string) => db.prepare(sql),
    batch: async (statements: D1PreparedStatement[]) => {
      const results = await db.batch(statements);
      writes.push(results.map((result) => result.meta.rows_written));
      return results;
    },
  } as D1Database;
  return { db: measured, writes };
}

it("admits concurrently under the UTC cap and charges no writes on exhaustion or replay", async () => {
  const { db, writes } = metered(createD1());
  const files = Array.from({ length: 8 }, () => file());
  assert.equal(await admit(db, [files[0]!], now, 0), false);
  assert.deepEqual(writes.pop(), [0, 0, 0]);
  const admitted = await Promise.all(files.map((f) => admit(db, [f], now, 2)));
  assert.equal(admitted.filter(Boolean).length, 2);
  const billed = writes.splice(0).sort((a, b) => a[0]! - b[0]!);
  assert.deepEqual(billed, [...Array(6).fill([0, 0, 0]), [6, 1, 0], [6, 1, 0]]);
  assert.equal(await admit(db, [files[admitted.indexOf(true)]!], now, 2), true);
  assert.deepEqual(writes.pop(), [0, 0, 0]);
  assert.equal(await admit(db, [file()], now + DAY, 2), true);
  assert.equal(await admit(db, [file()], now, 2), false);
  assert.deepEqual(writes.pop(), [0, 0, 0]);
});

it("holds a partially repaired B2 page at its old cursor until every eligible upload is accounted for", async () => {
  const { db, writes } = metered(createD1());
  const env = { INGEST_SUBMIT_DAILY_ROWS: "0", INGEST_REPAIR_DAILY_ROWS: "2" };
  const files = [file(), file(), file()];
  const cursor = () =>
    db
      .prepare("SELECT value FROM sync_state WHERE key='ingest_reconcile_next'")
      .first<string>("value");
  const count = () => db.prepare("SELECT COUNT(*) AS n FROM ingest_queue").first<number>("n");
  await repairPage(db, files, now, env, "", "next-page");
  assert.equal(await count(), 2);
  assert.equal(await cursor(), null);
  await repairPage(db, files, now, env, "", "next-page");
  assert.equal(await count(), 2);
  assert.deepEqual(writes.pop(), [0, 0, 0, 0, 0]);
  await repairPage(db, files, now + DAY, env, "", "next-page");
  assert.equal(await count(), 3);
  assert.equal(await cursor(), "next-page");
  await repairPage(db, files, now + DAY, env, "", "next-page");
  assert.deepEqual(writes.pop(), [0, 0, 0, 0, 0]);
});

it("defers a whole acknowledgement on insufficient quota and drains old receipts within the prune limit", async () => {
  const { db, writes } = metered(createD1());
  const old = now - 181 * DAY;
  const files = [file(old), file(old), file(old), file(old)];
  await admit(db, files, now, 4);
  const first = await pending(db, now, 2);
  assert.equal(await acknowledge(db, first.through, now, 1), false);
  assert.deepEqual(writes.pop(), [0, 0, 0]);
  assert.equal((await pending(db, now, 4)).files.length, 4);
  assert.equal(await acknowledge(db, first.through, now, 2), true);
  assert.deepEqual(writes.pop(), [2, 1, 0]);
  assert.equal(await acknowledge(db, first.through, now, 2), true);
  assert.deepEqual(writes.pop(), [0, 0, 0]);
  const paused = await pending(db, now, 2);
  assert.equal(paused.capped, true);
  assert.equal(paused.files.length, 0);
  assert.equal(paused.more, true);
  const next = await pending(db, now + DAY, 2);
  assert.equal(next.capped, false);
  assert.equal(next.files.length, 2);
  assert.equal(await acknowledge(db, next.through, now, 2), false);
  assert.equal(await acknowledge(db, next.through, now + DAY, 2), true);
  const env = { INGEST_SUBMIT_DAILY_ROWS: "1", INGEST_REPAIR_DAILY_ROWS: "1" };
  assert.equal(queueCap(env, "prune"), 2);
  await repairPage(db, [], now + DAY, env, "", "");
  assert.deepEqual(writes.pop(), [0, 0, 2, 1, 0]);
  await repairPage(db, [], now + DAY, env, "", "");
  assert.deepEqual(writes.pop(), [0, 0, 0, 0, 0]);
  await repairPage(db, [], now + 2 * DAY, env, "", "");
  assert.equal(await db.prepare("SELECT COUNT(*) AS n FROM ingest_queue").first("n"), 0);
});
