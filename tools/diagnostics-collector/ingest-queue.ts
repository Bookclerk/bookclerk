/** The durable diagnostics ingest queue. Sequence numbers order admissions even after backfill. */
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

/** Idempotent admission shared by submit and the B2 reconciliation sweep. */
export function enqueue(db: D1Database, files: QueuedFile[]): D1PreparedStatement {
  const rows = files.map((f) => [
    f.fileName,
    f.fileId,
    f.uploadTimestamp,
    f.contentLength,
    reportIdOf(f.fileName),
  ]);
  return db
    .prepare(
      `
    INSERT INTO ingest_queue(object_key,file_id,uploaded_at,content_length)
    SELECT row.value ->> 0, row.value ->> 1, row.value ->> 2, row.value ->> 3
    FROM json_each(?) AS row
    WHERE NOT EXISTS (SELECT 1 FROM ingest_queue WHERE object_key = row.value ->> 0)
      AND NOT EXISTS (SELECT 1 FROM report_access WHERE report_id = row.value ->> 4 AND deleted_at IS NOT NULL)
    ON CONFLICT(object_key) DO NOTHING`,
    )
    .bind(JSON.stringify(rows));
}

/** Return the next bounded batch and a receipt covering only its members. */
export async function pending(db: D1Database, limit: number) {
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
    age: oldest === null ? 0 : Math.max(0, Date.now() - oldest),
  };
}

/** Acknowledge only sequences already delivered, tolerating a repeated acknowledgement. */
export async function acknowledge(db: D1Database, through: number): Promise<void> {
  await db
    .prepare(
      `WITH page AS MATERIALIZED (
        SELECT sequence FROM ingest_queue WHERE done = 0
        UNION ALL
        SELECT sequence FROM ingest_queue WHERE sequence = ?1 AND done = 1
        ORDER BY sequence LIMIT ?2
      )
      UPDATE ingest_queue SET done = 1 WHERE done = 0
        AND sequence IN (SELECT sequence FROM page WHERE sequence <= ?1)
        AND EXISTS (SELECT 1 FROM page WHERE sequence = ?1)`,
    )
    .bind(through, PENDING_BATCH)
    .run();
}
