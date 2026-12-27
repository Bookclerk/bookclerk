// Taking edition claims (docs/adr/global-catalog.md#edition-claims).
//
// A claim is one row of D1 (migrations/0004_claims.sql) until the fold
// (claim-fold.ts) finds that another library states the same. Nothing here
// is published.

import { claimSubject, statementJson, type EditionClaim } from "./edition-claim.ts";
import { dayOf, marks, runs } from "./intake.ts";

/**
 * Most keys whose claims about one edition are kept. Two are enough to
 * publish a fact; more let the majority hold against a few that lie.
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
 * - `known`: enough other libraries have stated this edition.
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
  /** The claim's JSON. */
  readonly statement: string;
  /** The day it was last stated. */
  readonly stated_day: number;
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
  const keys = new Map<string, Set<string>>();
  // This key's own rows, by subject and source.
  const own = new Map<string, Map<string, Pick<ClaimRow, "statement" | "stated_day">>>();
  const mine = (subject: string): Map<string, Pick<ClaimRow, "statement" | "stated_day">> => {
    let sources = own.get(subject);
    if (sources === undefined) own.set(subject, (sources = new Map()));
    return sources;
  };
  for (const run of runs([...new Set(claims.map(claimSubject))])) {
    const { results } = await db
      .prepare(
        `SELECT subject, key_id, source, statement, stated_day FROM edition_claims
          WHERE subject IN (${marks(run.length)})`,
      )
      .bind(...run)
      .all<ClaimRow>();
    for (const row of results) {
      const known = keys.get(row.subject);
      if (known === undefined) keys.set(row.subject, new Set([row.key_id]));
      else known.add(row.key_id);
      if (row.key_id === keyId) mine(row.subject).set(row.source, row);
    }
  }
  const counted = await db
    .prepare("SELECT COUNT(*) AS claims FROM edition_claims WHERE key_id = ?")
    .bind(keyId)
    .first<{ claims: number }>();
  let held = counted?.claims ?? 0;

  const writes: D1PreparedStatement[] = [];
  const answers = claims.map((claim): ClaimAnswer => {
    const subject = claimSubject(claim);
    const sources = mine(subject);
    const statement = statementJson(claim);
    const before = sources.get(claim.source);
    if (before === undefined) {
      const known = keys.get(subject) ?? new Set<string>();
      if (!known.has(keyId) && known.size >= MAX_SUBJECT_KEYS) return "known";
      if (held >= MAX_KEY_CLAIMS || sources.size >= MAX_KEY_SOURCES) return "later";
      held++;
      keys.set(subject, known.add(keyId));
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
