// When a podcast's feed is checked again
// (docs/adr/global-catalog.md#feed-checks).
//
// Each check has to be worth the site's trouble and ours: a feed is read
// just before its next episode is likely, more often around then, and less
// and less once the show has gone quiet. A show whose publisher announces
// its episodes is hardly read without an announcement. Every time here is
// in whole seconds.

import type { Feed } from "./podcast-feed.ts";

/** One hour. */
const HOUR = 3600;

/** One day. */
const DAY = 24 * HOUR;

/** The shortest wait: checks run once an hour. */
export const MIN_WAIT = HOUR;

/** The longest wait, for a show that has ended or has been quiet for long. */
export const MAX_WAIT = 30 * DAY;

/** Longest wait a feed's own `ttl` can ask for. */
const MAX_TTL = 7 * DAY;

/** Longest wait while the next episode is not due, so a surprise one is found. */
const MAX_ACTIVE = DAY;

/** The gap assumed for a show with too few dated episodes. */
const DEFAULT_GAP = 7 * DAY;

/** How many of the newest episodes the usual gap is learned from. */
const LEARNED_FROM = 10;

/** How long an announcement that led to a new episode counts as proof that they work. */
const PROVEN_FOR = 90 * DAY;

/** Longest wait between checks of an active show whose announcements work, should one get lost. */
const MAX_PROVEN = 3 * DAY;

/** Days in each unit a recurrence rule repeats by. */
const RULE_DAYS: ReadonlyMap<string, number> = new Map([
  ["DAILY", 1],
  ["WEEKLY", 7],
  ["MONTHLY", 30],
  ["YEARLY", 365],
]);

/** What the next check is planned from; kept, since an unchanged feed is not read again. */
export interface Habit {
  /** When the newest episode came out, seconds since the Unix epoch, when known. */
  readonly newest?: number;
  /** The usual time between two episodes. */
  readonly gap: number;
  /** The least wait the feed asks for. */
  readonly least: number;
  /** Whether the show has ended. */
  readonly ended: boolean;
}

/**
 * A number held between two others.
 *
 * @param value - The number.
 * @param low - The least.
 * @param high - The most.
 * @returns It.
 */
function clamp(value: number, low: number, high: number): number {
  return Math.min(Math.max(value, low), high);
}

/**
 * The time between two episodes that a recurrence rule means.
 *
 * @param rule - The rule, such as `FREQ=WEEKLY;BYDAY=MO,TH`; untrusted.
 * @returns Seconds, at least an hour, or undefined for a rule that repeats
 *   by none of RULE_DAYS.
 */
export function ruleGap(rule: string): number | undefined {
  const parts = new Map(
    rule
      .toUpperCase()
      .split(";")
      .map((part): [string, string] => {
        const [name = "", value = ""] = part.split("=");
        return [name.trim(), value.trim()];
      }),
  );
  const days = RULE_DAYS.get(parts.get("FREQ") ?? "");
  if (days === undefined) return undefined;
  const interval = clamp(Number.parseInt(parts.get("INTERVAL") ?? "", 10) || 1, 1, 366);
  const each = parts.get("BYDAY") || parts.get("BYMONTHDAY") || "";
  const times = clamp(each.split(",").length, 1, 31);
  return Math.max(Math.round((days * DAY * interval) / times), HOUR);
}

/**
 * The usual time between a show's newest episodes.
 *
 * @param feed - The feed.
 * @returns The middle gap between the last LEARNED_FROM, or undefined when
 *   there are not two episodes at different times.
 */
export function learnedGap(feed: Feed): number | undefined {
  const dates = feed.episodes.slice(0, LEARNED_FROM).flatMap(({ at }) => at ?? []);
  const gaps = dates
    .slice(1)
    .map((date, i) => (dates[i] ?? date) - date)
    .filter((gap) => gap >= 60)
    .sort((a, b) => a - b);
  return gaps[Math.floor(gaps.length / 2)];
}

/**
 * A show's habit: the schedule its feed states, or else the one its newest
 * episodes show.
 *
 * @param feed - The feed as just read.
 * @returns The habit.
 */
export function habitOf(feed: Feed): Habit {
  const stated = feed.rule === undefined ? undefined : ruleGap(feed.rule);
  const newest = feed.episodes.find(({ at }) => at !== undefined)?.at;
  return {
    ...(newest === undefined ? {} : { newest }),
    gap: stated ?? learnedGap(feed) ?? DEFAULT_GAP,
    least: clamp((feed.ttl ?? 0) * 60, MIN_WAIT, MAX_TTL),
    ended: feed.ended,
  };
}

/**
 * How long to wait before the next check when no announcement comes.
 *
 * @param habit - The show's habit.
 * @param now - Current time, seconds since the Unix epoch.
 * @param announced - When an announcement last led to a new episode, if the
 *   newest one was announced.
 * @returns Seconds from MIN_WAIT to MAX_WAIT.
 */
export function nextWait(habit: Habit, now: number, announced?: number): number {
  if (habit.ended) return MAX_WAIT;
  const { gap, least, newest } = habit;
  // A date in the future is taken for now: some feeds list what is to come.
  const expected = Math.min(newest ?? now, now) + gap;
  const lead = clamp(gap / 10, MIN_WAIT, DAY / 2);
  const near = clamp(gap / 50, MIN_WAIT, 2 * HOUR);
  let wait: number;
  if (newest === undefined) wait = MAX_ACTIVE;
  else if (now < expected - lead) wait = clamp(expected - lead - now, near, MAX_ACTIVE);
  else if (now <= expected + lead) wait = near;
  else wait = clamp((now - expected) / 4, near, MAX_WAIT);
  if (announced !== undefined && now - announced < PROVEN_FOR)
    wait = Math.max(wait, clamp(gap, DAY, MAX_PROVEN));
  return Math.round(Math.max(least, wait));
}

/**
 * How long to wait after a check that failed.
 *
 * @param failures - Failed checks in a row, this one included.
 * @param habit - The show's habit, when its feed was ever read.
 * @param asked - Seconds the site asked to wait, 0 when it did not.
 * @returns Seconds from MIN_WAIT to MAX_WAIT, doubling with each failure.
 */
export function failedWait(failures: number, habit: Habit | undefined, asked: number): number {
  const wait = MIN_WAIT * 2 ** clamp(failures - 1, 0, 10);
  return Math.round(clamp(Math.max(wait, asked, habit?.least ?? 0), MIN_WAIT, MAX_WAIT));
}
