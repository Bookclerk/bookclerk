// Taking edition claims (docs/adr/global-catalog.md#edition-claims).
//
// A claim is one row of D1 (migrations/0004_claims.sql) until the fold
// (claim-fold.ts) finds that another library states the same. Nothing here
// is published.

import { claimSubject, statementJson, type EditionClaim } from "./edition-claim.ts";
import { dayOf, marks, MAX_BOUND, runs } from "./intake.ts";

/**
 * Most keys whose claims about one edition are kept. Two are enough to
 * publish a fact; more let the majority hold against a few that lie. A key
 * registered on an earlier day takes the place of the youngest, so new keys
 * cannot keep an edition from those with more weight.
 */
export const MAX_SUBJECT_KEYS = 16;

/** Most stores whose word about one edition is kept of one key. */
export const MAX_KEY_SOURCES = 4;

/** Most claims kept of one key: more editions than a large library holds. */
export const MAX_KEY_CLAIMS = 50_000;

/**
 * What the catalog answers to one claim:
 *
 * - `accepted`: the claim is recorded.
 * - `known`: enough libraries, none registered later, have stated this
 *   edition.
 * - `later`: this key has as many claims, in all or about this edition, as
 *   the catalog keeps of one.
 */
export type ClaimAnswer = "accepted" | "known" | "later";

/** One row of edition_claims, as far as intake reads it. */
interface ClaimRow {
  /** What the claim is about. */
  readonly subject: string;
  /** The key that made it. */
  readonly key_id: string;
  /** The package it was read through. */
  readonly source: string;
  /** The claim's JSON; null for another key's, which is not read. */
  readonly statement: string | null;
  /** The day it was last stated. */
  readonly stated_day: number;
  /** The day the key registered; null when it is gone. */
  readonly registered_day: number | null;
}

/**
 * Records a key's claims and answers each. The caps are read before the
 * write, so requests that arrive together can pass them by a batch each,
 * which costs a few rows and nothing else.
 *
 * @param db - The intake database.
 * @param keyId - The registered key that signed the claims.
 * @param claims - The validated claims; of two about one edition and
 *   source the later one stays.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns One answer per claim, in order.
 */
export async function answerClaims(
  db: D1Database,
  keyId: string,
  claims: readonly EditionClaim[],
  now: number,
): Promise<ClaimAnswer[]> {
  const today = dayOf(now);
  // The day each key behind a subject registered; a key that is gone counts
  // as the youngest.
  const keys = new Map<string, Map<string, number>>();
  // This key's own rows, by subject and source.
  const own = new Map<string, Map<string, Pick<ClaimRow, "statement" | "stated_day">>>();
  const mine = (subject: string): Map<string, Pick<ClaimRow, "statement" | "stated_day">> => {
    let sources = own.get(subject);
    if (sources === undefined) own.set(subject, (sources = new Map()));
    return sources;
  };
  for (const run of runs([...new Set(claims.map(claimSubject))], MAX_BOUND - 1)) {
    const { results } = await db
      .prepare(
        `SELECT subject, c.key_id AS key_id, source, stated_day, registered_day,
                CASE WHEN c.key_id = ? THEN statement END AS statement
           FROM edition_claims AS c LEFT JOIN contributor_keys AS k ON k.key_id = c.key_id
          WHERE subject IN (${marks(run.length)})`,
      )
      .bind(keyId, ...run)
      .all<ClaimRow>();
    for (const row of results) {
      const known = keys.get(row.subject) ?? new Map<string, number>();
      keys.set(row.subject, known.set(row.key_id, row.registered_day ?? Infinity));
      if (row.key_id === keyId) mine(row.subject).set(row.source, row);
    }
  }
  const counted = await db
    .prepare(
      `SELECT (SELECT COUNT(*) FROM edition_claims WHERE key_id = ?1) AS claims,
              (SELECT registered_day FROM contributor_keys WHERE key_id = ?1) AS registered`,
    )
    .bind(keyId)
    .first<{ claims: number; registered: number | null }>();
  let held = counted?.claims ?? 0;
  const registered = counted?.registered ?? Infinity;

  const writes: D1PreparedStatement[] = [];
  const answers = claims.map((claim): ClaimAnswer => {
    const subject = claimSubject(claim);
    const sources = mine(subject);
    const statement = statementJson(claim);
    const before = sources.get(claim.source);
    if (before === undefined) {
      const known = keys.get(subject) ?? new Map<string, number>();
      const full = !known.has(keyId) && known.size >= MAX_SUBJECT_KEYS;
      const [youngest] = full ? [...known].sort(([, a], [, b]) => (a < b ? 1 : -1)) : [];
      if (youngest !== undefined && youngest[1] <= registered) return "known";
      if (held >= MAX_KEY_CLAIMS || sources.size >= MAX_KEY_SOURCES) return "later";
      if (youngest !== undefined) {
        known.delete(youngest[0]);
        writes.push(
          db
            .prepare("DELETE FROM edition_claims WHERE subject = ? AND key_id = ?")
            .bind(subject, youngest[0]),
        );
      }
      held++;
      keys.set(subject, known.set(keyId, registered));
    }
    const changed = before?.statement !== statement;
    if (changed || before.stated_day !== today) {
      sources.set(claim.source, { statement, stated_day: today });
      writes.push(
        db
          .prepare(
            `INSERT OR REPLACE INTO edition_claims (subject, key_id, source, statement, stated_day)
             VALUES (?, ?, ?, ?, ?)`,
          )
          .bind(subject, keyId, claim.source, statement, today),
      );
    }
    // Stated again without a change, a claim weighs what it weighed.
    if (changed)
      writes.push(
        db
          .prepare(
            `INSERT INTO claim_queue (subject, due_day, queued_day, version) VALUES (?1, 0, ?2, 0)
             ON CONFLICT (subject) DO UPDATE SET due_day = 0, queued_day = ?2, version = version + 1`,
          )
          .bind(subject, today),
      );
    return "accepted";
  });
  if (writes.length > 0) await db.batch(writes);
  return answers;
}
