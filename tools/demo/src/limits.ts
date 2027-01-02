// Admission and bookkeeping in the demo's D1 database (migrations/): how
// many sessions run at once, the daily visitor-hour budget, per-address
// rates, and store sign-in attempts. D1 serializes the admission batch so
// simultaneous requests cannot reserve the same slot or visitor-seconds.

import type { Env } from "./env.ts";

/** Admission limits, read from the Worker's vars. */
export type Limits = {
  /** Sessions that may run at once. */
  maxLive: number;
  /** Visitor-seconds per UTC day. */
  dailyBudgetSeconds: number;
  /** Hard length of one session. */
  sessionSeconds: number;
  /** New sessions per address per UTC hour. */
  sessionsPerHour: number;
  /** Store sign-in attempts per session. */
  signinsPerSession: number;
  /** Store sign-in attempts per address per UTC day. */
  signinsPerDay: number;
};

/**
 * Longest session `SESSION_MINUTES` may set, in minutes: one day. The
 * diagnostics collector refuses run events longer than this (its
 * `MAX_RUN_SECONDS`), so a longer session would go unrecorded.
 */
export const MAX_SESSION_MINUTES = 24 * 60;

export const DEFAULT_LIMITS: Limits = Object.freeze({
  maxLive: 20,
  dailyBudgetSeconds: 40 * 3600,
  sessionSeconds: 30 * 60,
  sessionsPerHour: 3,
  signinsPerSession: 5,
  signinsPerDay: 10,
});

/**
 * Reads one non-negative integer var, falling back to a default.
 *
 * @param raw - Var value (a string from wrangler.toml or `--var`).
 * @param fallback - Default.
 * @returns The value when it is a safe integer of 0 or more; otherwise the
 *   default.
 */
function nonNegative(raw: unknown, fallback: number): number {
  const n = typeof raw === "string" && /^[0-9]{1,9}$/.test(raw) ? Number(raw) : NaN;
  return Number.isSafeInteger(n) ? n : fallback;
}

/**
 * Reads one positive integer var, falling back to a default.
 *
 * @param raw - Var value (a string from wrangler.toml or `--var`).
 * @param fallback - Default.
 * @returns The value when it is a positive safe integer; otherwise the default.
 */
function positive(raw: unknown, fallback: number): number {
  const n = nonNegative(raw, fallback);
  return n > 0 ? n : fallback;
}

/**
 * Builds the limits from the Worker's env.
 *
 * @param env - Worker env (`MAX_LIVE_SESSIONS`,
 *   `DAILY_BUDGET_HOURS`, `SESSION_MINUTES`, `SESSIONS_PER_HOUR`,
 *   `SIGNINS_PER_SESSION`, `SIGNINS_PER_DAY`).
 * @returns Limits, with defaults for missing or malformed vars;
 *   `SESSION_MINUTES` is capped at {@link MAX_SESSION_MINUTES}. A
 *   `MAX_LIVE_SESSIONS` or `DAILY_BUDGET_HOURS` of 0 is kept, not replaced
 *   by the default, and closes the demo to new sessions.
 */
export function limitsFrom(env: Env): Limits {
  const d = DEFAULT_LIMITS;
  return {
    maxLive: nonNegative(env.MAX_LIVE_SESSIONS, d.maxLive),
    dailyBudgetSeconds: nonNegative(env.DAILY_BUDGET_HOURS, d.dailyBudgetSeconds / 3600) * 3600,
    sessionSeconds:
      Math.min(positive(env.SESSION_MINUTES, d.sessionSeconds / 60), MAX_SESSION_MINUTES) * 60,
    sessionsPerHour: positive(env.SESSIONS_PER_HOUR, d.sessionsPerHour),
    signinsPerSession: positive(env.SIGNINS_PER_SESSION, d.signinsPerSession),
    signinsPerDay: positive(env.SIGNINS_PER_DAY, d.signinsPerDay),
  };
}

/**
 * The UTC day of a Unix time, as `YYYY-MM-DD`.
 *
 * @param seconds - Unix seconds.
 * @returns The day.
 */
export function utcDay(seconds: number): string {
  return new Date(seconds * 1000).toISOString().slice(0, 10);
}

/**
 * Bumps a per-address counter and returns the new count.
 *
 * @param db - Database.
 * @param ipHash - Address HMAC (for the `alert` counter, the fixed key
 *   {@link ALERT_KEY}, which names no address).
 * @param kind - Counter.
 * @param windowStart - Window start in Unix seconds.
 * @returns The count after this bump.
 */
async function bump(
  db: D1Database,
  ipHash: string,
  kind: "session" | "signin" | "alert",
  windowStart: number,
): Promise<number> {
  const row = await db
    .prepare(
      `INSERT INTO rate (ip_hash, kind, window_start, count) VALUES (?, ?, ?, 1)
       ON CONFLICT (ip_hash, kind, window_start) DO UPDATE SET count = count + 1
       RETURNING count`,
    )
    .bind(ipHash, kind, windowStart)
    .first();
  return Number(row?.count ?? Infinity);
}

/**
 * Admits a new session, or says why not.
 *
 * Checks, in order: the address's hourly session rate (counted even when
 * refused, so hammering the button does not help), the number of live
 * sessions, and the day's budget, which the session reserves in full.
 *
 * @param db - Database.
 * @param s - The
 *   session id, address HMAC, current Unix seconds and image version.
 * @param limits - Limits.
 * @returns The hard stop in Unix seconds, the run ID and how many
 *   sessions run now (this one included), or the refusal.
 */
export async function admit(
  db: D1Database,
  s: { id: string; ipHash: string; now: number; version: string },
  limits: Limits,
): Promise<
  | { ok: true; endsAt: number; runId: string; live: number }
  | { ok: false; reason: "rate" | "busy" | "budget" }
> {
  const hour = s.now - (s.now % 3600);
  if ((await bump(db, s.ipHash, "session", hour)) > limits.sessionsPerHour) {
    return { ok: false, reason: "rate" };
  }
  const endsAt = s.now + limits.sessionSeconds;
  const day = utcDay(s.now);
  const runId = crypto.randomUUID();
  // Count, conditionally insert and charge only the inserted run in one
  // transaction. Durable Object scheduling has no per-application VM cap.
  const live = "SELECT COUNT(*) AS n FROM sessions WHERE ended_at IS NULL AND ends_at > ?";
  const [count, inserted] = await db.batch<{ n?: number; id?: string }>([
    db.prepare(live).bind(s.now),
    db
      .prepare(
        `INSERT INTO sessions (id, ip_hash, started_at, ends_at, version, run_id)
      SELECT ?, ?, ?, ?, ?, ? WHERE (${live}) < ?
      AND COALESCE((SELECT reserved FROM budget WHERE day = ?), 0) + ? <= ?
      RETURNING id`,
      )
      .bind(
        s.id,
        s.ipHash,
        s.now,
        endsAt,
        s.version,
        runId,
        s.now,
        limits.maxLive,
        day,
        limits.sessionSeconds,
        limits.dailyBudgetSeconds,
      ),
    db
      .prepare(
        `INSERT INTO budget (day, reserved)
      SELECT ?, ? WHERE EXISTS (SELECT 1 FROM sessions WHERE id = ? AND run_id = ?)
      ON CONFLICT(day) DO UPDATE SET reserved = reserved + excluded.reserved`,
      )
      .bind(day, limits.sessionSeconds, s.id, runId),
  ]);
  const running = Number(count?.results[0]?.n ?? Infinity);
  if (!inserted?.results.length)
    return { ok: false, reason: running >= limits.maxLive ? "busy" : "budget" };
  return { ok: true, endsAt, runId, live: running + 1 };
}

/**
 * The `rate` table's key for the hourly Discord alert counter. It is not an
 * address HMAC (those are 64 hex digits), so it never meets one.
 */
export const ALERT_KEY = "discord-alerts";

/**
 * Counts one Discord alert in the current UTC hour (src/alerts.ts caps
 * them per hour). The row is pruned with the other rate rows.
 *
 * @param db - Database.
 * @param now - Current Unix seconds.
 * @returns The hour's count, this alert included.
 */
export async function countAlert(db: D1Database, now: number): Promise<number> {
  return bump(db, ALERT_KEY, "alert", now - (now % 3600));
}

/**
 * Counts one store sign-in attempt, or refuses it.
 *
 * @param db - Database.
 * @param s - Session id, address
 *   HMAC and current Unix seconds.
 * @param limits - Limits.
 * @returns True when the attempt is within both the
 *   session's and the address's daily allowance.
 */
export async function countSignin(
  db: D1Database,
  s: { id: string; ipHash: string; now: number },
  limits: Limits,
): Promise<boolean> {
  const row = await db
    .prepare(
      `UPDATE sessions SET signins = signins + 1
       WHERE id = ? AND ended_at IS NULL AND signins < ? RETURNING signins`,
    )
    .bind(s.id, limits.signinsPerSession)
    .first();
  if (!row) return false;
  const day = s.now - (s.now % 86400);
  return (await bump(db, s.ipHash, "signin", day)) <= limits.signinsPerDay;
}

/**
 * Records a session's end and returns its unused time to the day's budget.
 *
 * @param db - Database.
 * @param e - Session id, current Unix seconds, why it ended, and how many store
 *   accounts were signed out and failed to sign out.
 * @returns The ended run's row (`run_id`, `started_at`, `ends_at`,
 *   `version`) when this call ended the session; null when it had already
 *   ended or does not exist.
 */
export async function finish(
  db: D1Database,
  e: { id: string; now: number; reason: string; revoked: number; failed: number },
): Promise<Record<string, unknown> | null> {
  const row = await db
    .prepare(
      `UPDATE sessions SET ended_at = ?, end_reason = ?, revoked = ?, revoke_failed = ?
       WHERE id = ? AND ended_at IS NULL RETURNING started_at, ends_at, run_id, version`,
    )
    .bind(e.now, e.reason, e.revoked, e.failed, e.id)
    .first();
  if (!row) return null;
  const unused = Math.max(0, Number(row.ends_at) - e.now);
  if (unused > 0) {
    await db
      .prepare("UPDATE budget SET reserved = MAX(0, reserved - ?) WHERE day = ?")
      .bind(unused, utcDay(Number(row.started_at)))
      .run();
  }
  return row;
}

/** Most recent starts the estimate looks at. */
const STARTUP_SAMPLE = 25;

/** Fewest recorded starts before the pages show an estimate. */
const STARTUP_MIN_SAMPLES = 3;

/** How far back the estimate looks: older starts ran an older image. */
const STARTUP_WINDOW_SECONDS = 7 * 86400;

/** Longest start worth recording; anything longer timed out in practice. */
const STARTUP_MAX_SECONDS = 600;

/**
 * Records how long a session took to start.
 *
 * @param db - Database.
 * @param s - Session id and the seconds from Start to ready.
 * @returns The run's row (`run_id`, `started_at`, `ends_at`, `version`,
 *   `startup_seconds`) when this call recorded it; null when the time was
 *   out of range or already recorded.
 */
export async function recordStartup(
  db: D1Database,
  s: { id: string; seconds: number },
): Promise<Record<string, unknown> | null> {
  if (!Number.isFinite(s.seconds) || s.seconds < 0 || s.seconds > STARTUP_MAX_SECONDS) return null;
  return db
    .prepare(
      `UPDATE sessions SET startup_seconds = ? WHERE id = ? AND startup_seconds IS NULL
       RETURNING run_id, started_at, ends_at, version, startup_seconds`,
    )
    .bind(Math.round(s.seconds), s.id)
    .first();
}

/**
 * How long a start usually takes: the median of the last
 * {@link STARTUP_SAMPLE} recorded starts within a week, rounded up to five
 * seconds. The median keeps the slow first start after a deploy (Cloudflare
 * pulling the new image) from moving the estimate.
 *
 * @param db - Database.
 * @param now - Current Unix seconds.
 * @returns Seconds, or null with fewer than {@link STARTUP_MIN_SAMPLES} starts.
 */
export async function startupEstimate(db: D1Database, now: number): Promise<number | null> {
  const { results } = await db
    .prepare(
      `SELECT startup_seconds FROM sessions WHERE startup_seconds IS NOT NULL AND started_at > ?
       ORDER BY started_at DESC LIMIT ?`,
    )
    .bind(now - STARTUP_WINDOW_SECONDS, STARTUP_SAMPLE)
    .all();
  const seconds = results
    .map((r) => Number(r.startup_seconds))
    .filter(Number.isFinite)
    .sort((a, b) => a - b);
  if (seconds.length < STARTUP_MIN_SAMPLES) return null;
  const mid = Math.floor(seconds.length / 2);
  const median =
    seconds.length % 2 === 1
      ? (seconds[mid] ?? 0)
      : ((seconds[mid - 1] ?? 0) + (seconds[mid] ?? 0)) / 2;
  return Math.max(5, Math.ceil(median / 5) * 5);
}

/**
 * Sessions still marked live well after their hard stop, for the sweep.
 *
 * @param db - Database.
 * @param now - Current Unix seconds.
 * @param graceSeconds - How far past the hard stop a session must be.
 * @param max - Most sessions to return.
 * @returns Session ids and
 *   their hard stops (Unix seconds), oldest first.
 */
export async function overdue(
  db: D1Database,
  now: number,
  graceSeconds: number,
  max: number,
): Promise<Array<{ id: string; endsAt: number }>> {
  const { results } = await db
    .prepare(
      "SELECT id, ends_at FROM sessions WHERE ended_at IS NULL AND ends_at < ? ORDER BY ends_at LIMIT ?",
    )
    .bind(now - graceSeconds, max)
    .all();
  return results.map((r) => ({ id: String(r.id), endsAt: Number(r.ends_at) }));
}

/**
 * Records that a session opened a sign-in page. The first session wins, so
 * a later request with another cookie cannot take the page over.
 *
 * @param db - Database.
 * @param p - SHA-256 of the page's token (hex), the session id and the
 *   Unix seconds after which the claim no longer routes.
 */
export async function claimSignInPage(
  db: D1Database,
  p: { tokenHash: string; id: string; expiresAt: number },
): Promise<void> {
  await db
    .prepare(
      `INSERT INTO sign_in_pages (token_hash, session_id, expires_at) VALUES (?, ?, ?)
       ON CONFLICT (token_hash) DO NOTHING`,
    )
    .bind(p.tokenHash, p.id, p.expiresAt)
    .run();
}

/**
 * The session a sign-in page belongs to, while its row lasts.
 *
 * @param db - Database.
 * @param tokenHash - SHA-256 of the page's token (hex).
 * @param now - Current Unix seconds.
 * @returns The session id, or null for an unknown or expired page.
 */
export async function signInPageSession(
  db: D1Database,
  tokenHash: string,
  now: number,
): Promise<string | null> {
  const row = await db
    .prepare("SELECT session_id FROM sign_in_pages WHERE token_hash = ? AND expires_at > ?")
    .bind(tokenHash, now)
    .first<{ session_id: string }>();
  return row?.session_id ?? null;
}

/**
 * Deletes rate rows older than two days, sessions older than 30 days and
 * sign-in pages that have expired.
 *
 * @param db - Database.
 * @param now - Current Unix seconds.
 */
export async function prune(db: D1Database, now: number): Promise<void> {
  await db.batch([
    db.prepare("DELETE FROM rate WHERE window_start < ?").bind(now - 2 * 86400),
    db
      .prepare("DELETE FROM sessions WHERE started_at < ? AND ended_at IS NOT NULL")
      .bind(now - 30 * 86400),
    db.prepare("DELETE FROM budget WHERE day < ?").bind(utcDay(now - 30 * 86400)),
    db.prepare("DELETE FROM sign_in_pages WHERE expires_at <= ?").bind(now),
  ]);
}
