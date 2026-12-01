/** The durable diagnostics ingest queue. Sequence numbers order admissions even after backfill. */
import type { Env } from "./env.ts";
import { reportIdOf } from "./dashboard/report-ids.ts";

/** Maximum downloads in a pull, leaving subrequest headroom for authorization and triage lookups. */
export const PENDING_BATCH = 25;

/** Receipt and object identity for an accepted report. */
export type QueuedFile = {
  fileName: string;
  fileId: string;
  uploadTimestamp: number;
  contentLength: number;
};

/** Quotas for uploads, repair, and transitions out of pending/retained state. */
type Lane = "submit" | "repair" | "ack" | "prune";

/** Per-day limits count reports. Zero explicitly disables a lane. */
export function queueCap(env: Env, lane: Lane): number {
  const cap = (value: string | undefined, fallback: number) => {
    const n = Number(value);
    return value?.trim() && Number.isSafeInteger(n) && n >= 0 && n <= Number.MAX_SAFE_INTEGER / 2
      ? n
      : fallback;
  };
  const submit = cap(env.INGEST_SUBMIT_DAILY_ROWS, 2000);
  const repair = cap(env.INGEST_REPAIR_DAILY_ROWS, 500);
  if (lane === "submit") return submit;
  if (lane === "repair") return repair;
  return submit + repair;
}

/** Bindings ?2..4 name the UTC day, maximum reports and lane. An old
 * request delayed across midnight cannot reopen yesterday's allowance. */
const REMAINING = `(SELECT CASE WHEN day > ?2 THEN 0 WHEN day = ?2
  THEN MAX(0, ?3 - used) ELSE ?3 END FROM ingest_daily WHERE lane = ?4)`;

/** Eligible records on this page. The caller can retry the same list once
 * quota returns, even when half the page was already queued. */
const MISSING = `FROM json_each(?1) AS row
  WHERE NOT EXISTS (SELECT 1 FROM ingest_queue WHERE object_key = row.value ->> 0)
    AND NOT EXISTS (SELECT 1 FROM report_access WHERE report_id = row.value ->> 4 AND deleted_at IS NOT NULL)`;

/** Charge the immediately preceding statement inside the same atomic D1
 * batch. An empty operation, retry or exhausted request leaves the ledger alone. */
function charge(db: D1Database, day: number, lane: Lane): D1PreparedStatement {
  return db
    .prepare(
      `UPDATE ingest_daily SET day = ?1,
    used = (CASE WHEN day = ?1 THEN used ELSE 0 END) + changes()
    WHERE lane = ?2 AND changes() > 0`,
    )
    .bind(day, lane);
}

/** Attach admission and its UTC-day charge to the caller's transaction. */
function admission(db: D1Database, files: QueuedFile[], day: number, cap: number, lane: Lane) {
  const input = JSON.stringify(
    files.map((f) => [
      f.fileName,
      f.fileId,
      f.uploadTimestamp,
      f.contentLength,
      reportIdOf(f.fileName),
    ]),
  );
  const insert = db
    .prepare(
      `INSERT INTO ingest_queue(object_key,file_id,uploaded_at,content_length)
    SELECT row.value ->> 0, row.value ->> 1, row.value ->> 2, row.value ->> 3
    ${MISSING} ORDER BY row.key LIMIT ${REMAINING}
    ON CONFLICT(object_key) DO NOTHING`,
    )
    .bind(input, day, cap, lane);
  return { input, statements: [insert, charge(db, day, lane)] };
}

/** Read the slots still available without mutating the ledger. */
export async function remainingQuota(
  db: D1Database,
  now: number,
  cap: number,
  lane: Lane,
): Promise<number> {
  const day = Math.floor(now / 86_400_000);
  const row = await db
    .prepare(`SELECT ${REMAINING} AS slots`)
    .bind(null, day, cap, lane)
    .first<number>("slots");
  return Number(row);
}

/** Return true only after all supplied records are queued or already accounted for. */
export async function admit(
  db: D1Database,
  files: QueuedFile[],
  now: number,
  cap: number,
): Promise<boolean> {
  const { input, statements } = admission(db, files, Math.floor(now / 86_400_000), cap, "submit");
  const result = await db.batch<{ missing: number }>([
    ...statements,
    db.prepare(`SELECT EXISTS(SELECT 1 ${MISSING}) AS missing`).bind(input),
  ]);
  return result[2]?.results[0]?.missing === 0;
}

/** Admit the part of a B2 page that fits today's separate repair allowance.
 * Advance the bucket cursor only when every eligible item on that page is
 * accounted for. Limit acknowledged-receipt expiry independently of backlog. */
export async function repairPage(
  db: D1Database,
  files: QueuedFile[],
  now: number,
  env: Env,
  start: string,
  next: string,
): Promise<void> {
  const day = Math.floor(now / 86_400_000);
  const { input, statements } = admission(db, files, day, queueCap(env, "repair"), "repair");
  await db.batch([
    ...statements,
    db
      .prepare(
        `DELETE FROM ingest_queue WHERE sequence IN (SELECT sequence FROM ingest_queue
      WHERE done = 1 AND uploaded_at < ?1 ORDER BY uploaded_at LIMIT MIN(1000, ${REMAINING}))`,
      )
      .bind(now - 180 * 86_400_000, day, queueCap(env, "prune"), "prune"),
    charge(db, day, "prune"),
    db
      .prepare(
        `INSERT INTO sync_state(key,value) SELECT 'ingest_reconcile_next', ?2
      WHERE ?2 <> ?3 AND NOT EXISTS (SELECT 1 ${MISSING})
      ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE sync_state.value = ?3`,
      )
      .bind(input, next, start),
  ]);
}

/** Return the next bounded batch and a receipt covering only its members. */
export async function pending(db: D1Database, now: number, cap: number) {
  const limit = Math.min(PENDING_BATCH, await remainingQuota(db, now, cap, "ack"));
  const rows = await db
    .prepare(
      "SELECT sequence,object_key AS fileName,file_id AS fileId,uploaded_at AS uploadTimestamp,content_length AS contentLength FROM ingest_queue WHERE done = 0 ORDER BY sequence LIMIT ?",
    )
    .bind(limit + 1)
    .all<QueuedFile & { sequence: number }>();
  const files = rows.results.slice(0, limit);
  const oldest = await db
    .prepare("SELECT MIN(uploaded_at) FROM ingest_queue WHERE done = 0")
    .first<number>("MIN(uploaded_at)");
  return {
    files: files.map((f) => ({ ...f, action: "upload" })),
    through: files.at(-1)?.sequence ?? 0,
    more: rows.results.length > limit,
    capped: limit === 0 && rows.results.length > 0,
    age: oldest === null ? 0 : Math.max(0, Date.now() - oldest),
  };
}

/** Acknowledge only a delivered prefix. The whole valid batch has to fit:
 * a 429 leaves every pending member available when the quota next opens. */
export async function acknowledge(
  db: D1Database,
  through: number,
  now: number,
  cap: number,
): Promise<boolean> {
  const day = Math.floor(now / 86_400_000);
  const targets = `WITH page AS MATERIALIZED (
    SELECT sequence FROM ingest_queue WHERE done = 0
    UNION ALL SELECT sequence FROM ingest_queue WHERE sequence = ?1 AND done = 1
    ORDER BY sequence LIMIT ${PENDING_BATCH}
  ), targets AS MATERIALIZED (SELECT q.sequence FROM ingest_queue q JOIN page USING(sequence)
    WHERE q.done = 0 AND q.sequence <= ?1 AND EXISTS (SELECT 1 FROM page WHERE sequence = ?1))`;
  const results = await db.batch<{ pending: number }>([
    db
      .prepare(
        `${targets} UPDATE ingest_queue SET done = 1 WHERE sequence IN (SELECT sequence FROM targets)
      AND (SELECT COUNT(*) FROM targets) <= ${REMAINING}`,
      )
      .bind(through, day, cap, "ack"),
    charge(db, day, "ack"),
    db.prepare(`${targets} SELECT EXISTS(SELECT 1 FROM targets) AS pending`).bind(through),
  ]);
  return results[2]?.results[0]?.pending === 0;
}
