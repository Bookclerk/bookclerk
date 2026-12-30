// Apple Podcasts numbers that libraries found when they looked a show up
// (docs/adr/global-catalog.md#apple-numbers).
//
// A plugin posts, signed (contributor.ts),
//
//     {"v": 1, "shows": [{"apple": 1200361736, "feed": "https://feeds.example/daily"}]}
//
// with the feed address Apple gave for the number and nothing else. A pair
// counts once two libraries have stated it. It then gives a listed show the
// number Podcast Index lacks; it never puts a show on the list. The body is
// untrusted input: parseAppleRequest turns it sans-IO into validated claims
// or a reason, and apple-claim.fuzz.test.ts replays and mutates its seed
// corpus against an independent reading.

import { MAX_ADDRESS } from "./podcast-export.ts";
import { openAddress } from "./feed-values.ts";
import { dayOf, keyWeights, marks, MAX_BOUND, runs, standing } from "./intake.ts";
import { feedSpelling } from "./podcast-records.ts";

/** Longest body accepted, in bytes. */
export const MAX_APPLE_BODY = 262_144;

/** Most shows in one request. */
export const MAX_APPLE_SHOWS = 100;

/** Highest number taken; Apple's have ten digits. */
export const MAX_APPLE = 999_999_999_999;

/** Most keys whose word about one number is kept; see claim-intake.ts MAX_SUBJECT_KEYS. */
export const MAX_APPLE_KEYS = 16;

/** Most claims kept of one key. */
export const MAX_KEY_APPLES = 50_000;

/** Days a claim is kept after it was last stated. */
export const APPLE_DAYS = 400;

/** Numbers weighed or listed at a time. */
const PAGE = 500;

/** Most pages weighed in one run, which keeps it under D1's 1,000 queries. */
const MAX_PAGES = 200;

/** What one library says of one number. */
export interface AppleClaim {
  /** The show's Apple Podcasts number. */
  readonly apple: number;
  /** Its feed's address as feedSpelling writes it. */
  readonly feed: string;
}

/** A body's claims, undefined for one refused by itself; or why the body was refused. */
export type AppleParse =
  | {
      /** Tells the outcomes apart. */
      readonly ok: true;
      /** One entry a show, in the body's order. */
      readonly claims: readonly (AppleClaim | undefined)[];
    }
  | {
      /** Tells the outcomes apart. */
      readonly ok: false;
      /** Why. */
      readonly reason: "too_long" | "json" | "shape" | "version" | "count";
    };

/**
 * Reads an object that has exactly some fields.
 *
 * @param value - Untrusted JSON value.
 * @param names - The fields.
 * @returns It, or undefined when it is no object or has other fields.
 */
function exactly(value: unknown, names: readonly string[]): Record<string, unknown> | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const keys = Object.keys(value);
  return keys.length === names.length && names.every((name) => Object.hasOwn(value, name))
    ? (value as Record<string, unknown>)
    : undefined;
}

/**
 * Reads one show.
 *
 * @param value - Untrusted JSON value.
 * @returns The claim, or undefined when a field is missing, of the wrong
 *   kind or one too many, or when the address is one person's.
 */
function readShow(value: unknown): AppleClaim | undefined {
  const { apple, feed } = exactly(value, ["apple", "feed"]) ?? {};
  if (typeof apple !== "number" || !Number.isInteger(apple)) return undefined;
  if (apple < 1 || apple > MAX_APPLE) return undefined;
  if (typeof feed !== "string" || feed.length > MAX_ADDRESS) return undefined;
  const spelling = feedSpelling(openAddress(feed) ?? "");
  return spelling === undefined ? undefined : { apple, feed: spelling };
}

/**
 * Parses a body.
 *
 * @param body - The request body as text.
 * @returns Its claims, or why it was refused as a whole.
 */
export function parseAppleRequest(body: string): AppleParse {
  if (body.length > MAX_APPLE_BODY) return { ok: false, reason: "too_long" };
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  const { v, shows } = exactly(value, ["v", "shows"]) ?? {};
  if (!Array.isArray(shows)) return { ok: false, reason: "shape" };
  if (v !== 1) return { ok: false, reason: "version" };
  if (shows.length === 0 || shows.length > MAX_APPLE_SHOWS) return { ok: false, reason: "count" };
  return { ok: true, claims: (shows as unknown[]).map(readShow) };
}

/** What the catalog answers to one claim, as claim-intake.ts ClaimAnswer. */
export type AppleAnswer = "accepted" | "known" | "later";

/**
 * Records a key's claims and answers each. The caps are read before the
 * write, so requests that arrive together can pass them by a batch each.
 *
 * @param db - The intake database.
 * @param keyId - The registered key that signed the claims.
 * @param claims - The validated claims; of two about one number the later stays.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns One answer per claim, in order.
 */
export async function answerApple(
  db: D1Database,
  keyId: string,
  claims: readonly AppleClaim[],
  now: number,
): Promise<AppleAnswer[]> {
  const today = dayOf(now);
  /** By number, the day each key behind it registered; one that is gone counts as the youngest. */
  const keys = new Map<number, Map<string, number>>();
  for (const run of runs([...new Set(claims.map(({ apple }) => apple))])) {
    const { results } = await db
      .prepare(
        `SELECT apple, c.key_id AS key_id, registered_day
           FROM apple_claims AS c LEFT JOIN contributor_keys AS k ON k.key_id = c.key_id
          WHERE apple IN (${marks(run.length)})`,
      )
      .bind(...run)
      .all<{ apple: number; key_id: string; registered_day: number | null }>();
    for (const row of results) {
      const known = keys.get(row.apple) ?? new Map<string, number>();
      keys.set(row.apple, known.set(row.key_id, row.registered_day ?? Infinity));
    }
  }
  const counted = await db
    .prepare(
      `SELECT (SELECT COUNT(*) FROM apple_claims WHERE key_id = ?1) AS claims,
              (SELECT registered_day FROM contributor_keys WHERE key_id = ?1) AS registered`,
    )
    .bind(keyId)
    .first<{ claims: number; registered: number | null }>();
  let held = counted?.claims ?? 0;
  const registered = counted?.registered ?? Infinity;
  const writes: D1PreparedStatement[] = [];
  const answers = claims.map(({ apple, feed }): AppleAnswer => {
    const known = keys.get(apple) ?? new Map<string, number>();
    if (!known.has(keyId)) {
      const full = known.size >= MAX_APPLE_KEYS;
      const [youngest] = full ? [...known].sort(([, a], [, b]) => (a < b ? 1 : -1)) : [];
      if (youngest !== undefined && youngest[1] <= registered) return "known";
      if (held >= MAX_KEY_APPLES) return "later";
      if (youngest !== undefined) {
        known.delete(youngest[0]);
        writes.push(
          db
            .prepare("DELETE FROM apple_claims WHERE apple = ? AND key_id = ?")
            .bind(apple, youngest[0]),
        );
      }
      held++;
      keys.set(apple, known.set(keyId, registered));
    }
    writes.push(
      db
        .prepare(
          "INSERT OR REPLACE INTO apple_claims (apple, key_id, feed, stated_day) VALUES (?, ?, ?, ?)",
        )
        .bind(apple, keyId, feed, today),
    );
    return "accepted";
  });
  if (writes.length > 0) await db.batch(writes);
  return answers;
}

/**
 * Keeps the numbers that vested: a feed that two keys or more state for a
 * number and whose weights add up to one. Of two such feeds that of the most
 * keys is kept. Claims past their time are deleted; a number stays.
 *
 * @param db - The intake database.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns How many numbers are new or have another feed.
 */
export async function settleApple(db: D1Database, now: number): Promise<number> {
  const today = dayOf(now);
  await db
    .prepare("DELETE FROM apple_claims WHERE stated_day < ?")
    .bind(today - APPLE_DAYS)
    .run();
  const trust = new Map<string, number>();
  let settled = 0;
  let after = 0;
  for (let page = 0; page < MAX_PAGES; page++) {
    const { results } = await db
      .prepare(
        `SELECT c.apple AS apple, key_id, c.feed AS feed, n.feed AS live
           FROM apple_claims AS c LEFT JOIN apple_numbers AS n ON n.apple = c.apple
          WHERE c.apple IN (SELECT apple FROM apple_claims WHERE apple > ?1
                             GROUP BY apple HAVING COUNT(*) >= 2 ORDER BY apple LIMIT ${PAGE})
          ORDER BY c.apple`,
      )
      .bind(after)
      .all<{ apple: number; key_id: string; feed: string; live: string | null }>();
    const last = results.at(-1);
    if (last === undefined) break;
    after = last.apple;
    const weights = await keyWeights(db, new Set(results.map((row) => row.key_id)), today, trust);
    const byNumber = new Map<number, typeof results>();
    for (const row of results) {
      const own = byNumber.get(row.apple);
      if (own === undefined) byNumber.set(row.apple, [row]);
      else own.push(row);
    }
    const writes: D1PreparedStatement[] = [];
    for (const [apple, rows] of byNumber) {
      const { vested } = standing(
        rows.map(({ feed, key_id }) => ({ digest: feed, keyId: key_id })),
        () => false,
        (key) => weights.get(key) ?? 0,
        (key) => trust.get(key) === 0,
      );
      const keysOf = (feed: string): number => rows.filter((row) => row.feed === feed).length;
      const [feed] = vested.flat().sort((a, b) => keysOf(b) - keysOf(a) || (a < b ? -1 : 1));
      if (feed === undefined || feed === rows[0]?.live) continue;
      writes.push(
        db
          .prepare("INSERT OR REPLACE INTO apple_numbers (apple, feed) VALUES (?, ?)")
          .bind(apple, feed),
      );
    }
    for (const run of runs(writes, MAX_BOUND)) await db.batch(run);
    settled += writes.length;
  }
  return settled;
}

/**
 * The numbers that vested, as the weekly import reads them.
 *
 * @param db - The intake database.
 * @yields Lines of `<number> <feed>`, a page at a time, by rising number.
 */
export async function* appleNumbers(db: D1Database): AsyncGenerator<string> {
  let after = 0;
  for (;;) {
    const { results } = await db
      .prepare(`SELECT apple, feed FROM apple_numbers WHERE apple > ? ORDER BY apple LIMIT 5000`)
      .bind(after)
      .all<AppleClaim>();
    const last = results.at(-1);
    if (last === undefined) return;
    after = last.apple;
    yield results.map(({ apple, feed }) => `${apple} ${feed}\n`).join("");
  }
}

/**
 * Reads those lines back.
 *
 * @param text - Untrusted text.
 * @returns The number of each feed, the lowest of several; or undefined
 *   when a line is malformed.
 */
export function parseAppleNumbers(text: string): Map<string, number> | undefined {
  if (text !== "" && !text.endsWith("\n")) return undefined;
  const out = new Map<string, number>();
  for (const line of text.split("\n").slice(0, -1)) {
    const [, digits = "", feed = ""] = /^([1-9]\d{0,11}) ([!-~]{1,2048})$/.exec(line) ?? [];
    if (feed === "") return undefined;
    const apple = Number(digits);
    out.set(feed, Math.min(apple, out.get(feed) ?? apple));
  }
  return out;
}
