// Taking content vectors (docs/adr/global-catalog.md#content-vectors).
//
// A vector is one row of D1 (migrations/0005_content.sql) until the fold
// (content-fold.ts) finds that another library heard the same. Nothing here
// is published.

import type { ClaimAnswer } from "./claim-intake.ts";
import { copyKey, type ContentVector } from "./content-vector.ts";
import { dayOf, marks, MAX_BOUND, runs } from "./intake.ts";

/**
 * Most keys whose vectors of one copy are kept. A key registered on an
 * earlier day takes the place of the youngest, as with edition claims.
 */
export const MAX_COPY_KEYS = 16;

/** Most vectors kept of one key: more books than a large library transcribes. */
export const MAX_KEY_VECTORS = 50_000;

/** Most files the copies behind one key's vectors may have in all. */
export const MAX_KEY_FILES = 1_000_000;

/** One row of content_vectors, as far as intake reads it. */
interface VectorRow {
  /** The copy. */
  readonly copy: string;
  /** The key that sent it. */
  readonly key_id: string;
  /** Its space. */
  readonly space: string;
  /** The vector's bytes; null for another key's, which is not read. */
  readonly vector: readonly number[] | null;
  /** 1 when only parts of the book were listened to. */
  readonly sampled: number;
  /** How much was listened to, in milliseconds. */
  readonly covered_ms: number;
  /** The day it was last stated. */
  readonly stated_day: number;
  /** The day the key registered; null when it is gone. */
  readonly registered_day: number | null;
}

/**
 * Whether a key's stored vector says what a new one does.
 *
 * @param row - The stored vector.
 * @param sent - The new one.
 * @returns True when nothing but the day would change.
 */
function unchanged(
  row: Pick<VectorRow, "vector" | "sampled" | "covered_ms">,
  sent: ContentVector,
): boolean {
  const held = Int8Array.from(row.vector ?? []);
  return (
    (row.sampled === 1) === sent.sampled &&
    row.covered_ms === sent.coveredMs &&
    held.length === sent.vector.length &&
    held.every((v, i) => v === sent.vector[i])
  );
}

/**
 * Records a key's vectors and answers each. The caps are read before the
 * write, so requests that arrive together can pass them by a batch each,
 * which costs a few rows and nothing else.
 *
 * @param db - The intake database.
 * @param keyId - The registered key that signed the vectors.
 * @param vectors - The validated vectors; of two of one copy and space the
 *   later one stays.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns One answer per vector, in order: `accepted` when it is recorded,
 *   `known` when enough libraries, none registered later, sent this copy's,
 *   and `later` when the catalog keeps as much of this key as of any.
 */
export async function answerVectors(
  db: D1Database,
  keyId: string,
  vectors: readonly ContentVector[],
  now: number,
): Promise<ClaimAnswer[]> {
  const today = dayOf(now);
  const copies = await Promise.all(vectors.map(({ files }) => copyKey(files)));
  // The day each key behind a copy registered; a key that is gone counts as
  // the youngest.
  const keys = new Map<string, Map<string, number>>();
  // This key's own rows, by copy and space.
  const own = new Map<
    string,
    Pick<VectorRow, "vector" | "sampled" | "covered_ms" | "stated_day">
  >();
  for (const run of runs([...new Set(copies)], MAX_BOUND - 1)) {
    const { results } = await db
      .prepare(
        `SELECT copy, v.key_id AS key_id, space, sampled, covered_ms, stated_day, registered_day,
                CASE WHEN v.key_id = ? THEN vector END AS vector
           FROM content_vectors AS v LEFT JOIN contributor_keys AS k ON k.key_id = v.key_id
          WHERE copy IN (${marks(run.length)})`,
      )
      .bind(keyId, ...run)
      .all<VectorRow>();
    for (const row of results) {
      const known = keys.get(row.copy) ?? new Map<string, number>();
      keys.set(row.copy, known.set(row.key_id, row.registered_day ?? Infinity));
      if (row.key_id === keyId) own.set(`${row.copy} ${row.space}`, row);
    }
  }
  const counted = await db
    .prepare(
      `SELECT COUNT(*) AS vectors, COALESCE(SUM(parts), 0) AS files,
              (SELECT registered_day FROM contributor_keys WHERE key_id = ?1) AS registered
         FROM content_vectors WHERE key_id = ?1`,
    )
    .bind(keyId)
    .first<{ vectors: number; files: number; registered: number | null }>();
  let held = counted?.vectors ?? 0;
  let files = counted?.files ?? 0;
  const registered = counted?.registered ?? Infinity;

  const writes: D1PreparedStatement[] = [];
  const answers = vectors.map((sent, i): ClaimAnswer => {
    const copy = copies[i] ?? "";
    const place = `${copy} ${sent.space}`;
    const before = own.get(place);
    if (before === undefined) {
      const known = keys.get(copy) ?? new Map<string, number>();
      const full = !known.has(keyId) && known.size >= MAX_COPY_KEYS;
      const [youngest] = full ? [...known].sort(([, a], [, b]) => (a < b ? 1 : -1)) : [];
      if (youngest !== undefined && youngest[1] <= registered) return "known";
      if (held >= MAX_KEY_VECTORS || files + sent.files.length > MAX_KEY_FILES) return "later";
      if (youngest !== undefined) {
        known.delete(youngest[0]);
        writes.push(
          db
            .prepare("DELETE FROM content_vectors WHERE copy = ? AND key_id = ?")
            .bind(copy, youngest[0]),
        );
      }
      held++;
      files += sent.files.length;
      keys.set(copy, known.set(keyId, registered));
      writes.push(
        db
          .prepare(
            `INSERT OR IGNORE INTO content_files (copy, part, parts, digest)
             SELECT ?1, key, ?2, value FROM json_each(?3)`,
          )
          .bind(copy, sent.files.length, JSON.stringify(sent.files)),
      );
    }
    const changed = before === undefined || !unchanged(before, sent);
    if (changed || before.stated_day !== today) {
      own.set(place, {
        vector: [...sent.vector],
        sampled: Number(sent.sampled),
        covered_ms: sent.coveredMs,
        stated_day: today,
      });
      writes.push(
        db
          .prepare(
            `INSERT OR REPLACE INTO content_vectors
               (copy, key_id, space, vector, sampled, covered_ms, parts, stated_day)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
          )
          .bind(
            copy,
            keyId,
            sent.space,
            sent.vector,
            Number(sent.sampled),
            sent.coveredMs,
            sent.files.length,
            today,
          ),
      );
    }
    // Stated again without a change, a vector weighs what it weighed.
    if (changed)
      writes.push(
        db
          .prepare(
            `INSERT INTO content_queue (copy, due_day, queued_day, version) VALUES (?1, 0, ?2, 0)
             ON CONFLICT (copy) DO UPDATE SET due_day = 0, queued_day = ?2, version = version + 1`,
          )
          .bind(copy, today),
      );
    return "accepted";
  });
  if (writes.length > 0) await db.batch(writes);
  return answers;
}
