/**
 * When to read a feed again.
 *
 * Every library that follows a show reads its feed itself, so each read has
 * to be worth the site's trouble: a show is read just before its next
 * episode is likely, more often around then, and less and less once it has
 * gone quiet.
 */

import type { Feed } from "./feed.ts";

/** One minute in milliseconds. */
const MINUTE = 60_000;

/** One hour in milliseconds. */
const HOUR = 60 * MINUTE;

/** One day in milliseconds. */
const DAY = 24 * HOUR;

/** The shortest wait. */
export const MIN_WAIT_MS = 15 * MINUTE;

/** The longest wait, for a show that has ended or gone quiet for long. */
export const MAX_WAIT_MS = 30 * DAY;

/** Longest wait a feed or its site can ask for beyond our own. */
const MAX_ASKED_MS = DAY;

/** Longest wait while a show is active, so a surprise episode shows up. */
const MAX_ACTIVE_MS = DAY;

/** The gap assumed for a show with too few dated episodes. */
const DEFAULT_GAP_MS = 7 * DAY;

/** How many of the newest episodes the habit is learned from. */
const LEARNED_FROM = 10;

/** Days in each unit a recurrence rule repeats by. */
const RULE_DAYS: Readonly<Record<string, number>> = {
  DAILY: 1,
  WEEKLY: 7,
  MONTHLY: 30,
  YEARLY: 365,
};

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
 * @param rule - The rule (`FREQ=WEEKLY;BYDAY=MO,TH`).
 * @returns Milliseconds; `undefined` for a rule that repeats by none of the
 *   units it knows.
 */
export function ruleGapMs(rule: string): number | undefined {
  const parts = new Map(
    rule
      .toUpperCase()
      .split(";")
      .map((part) => {
        const [name = "", value = ""] = part.split("=");
        return [name.trim(), value.trim()] as const;
      }),
  );
  const days = RULE_DAYS[parts.get("FREQ") ?? ""];
  if (days === undefined) return undefined;
  const interval = clamp(Number.parseInt(parts.get("INTERVAL") ?? "1", 10) || 1, 1, 366);
  const each = parts.get("BYDAY") ?? parts.get("BYMONTHDAY") ?? "";
  const times = each === "" ? 1 : clamp(each.split(",").length, 1, 31);
  return Math.max((days * DAY * interval) / times, HOUR);
}

/**
 * The usual time between a show's newest episodes.
 *
 * @param feed - The feed.
 * @returns The middle gap between the last ten; `undefined` when there are
 *   not two episodes at different times.
 */
export function learnedGapMs(feed: Feed): number | undefined {
  const dates = feed.episodes.slice(0, LEARNED_FROM).flatMap((e) => e.publishedMs ?? []);
  const gaps = dates
    .slice(1)
    .map((date, at) => (dates[at] as number) - date)
    .filter((gap) => gap >= MINUTE)
    .sort((a, b) => a - b);
  return gaps[Math.floor(gaps.length / 2)];
}

/** What the next read is planned from; kept between reads, since a feed that
 * has not changed is not read again. */
export interface Habit {
  /** When the newest episode came out (epoch milliseconds). */
  newestMs?: number;
  /** The usual time between two episodes, in milliseconds. */
  gapMs: number;
  /** The least wait the feed or its site asks for, in milliseconds. */
  leastMs: number;
  /** Whether the show has ended. */
  ended: boolean;
}

/**
 * A show's habit.
 *
 * @param feed - The feed as just read.
 * @param asked - The least wait the site asked for with its answer, in
 *   milliseconds; 0 when it asked for none.
 * @returns The habit.
 */
export function habitOf(feed: Feed, asked: number): Habit {
  const stated = feed.frequency === undefined ? undefined : ruleGapMs(feed.frequency.rule);
  const habit: Habit = {
    gapMs: Math.round(stated ?? learnedGapMs(feed) ?? DEFAULT_GAP_MS),
    leastMs: clamp(Math.max((feed.ttlMinutes ?? 0) * MINUTE, asked), MIN_WAIT_MS, MAX_ASKED_MS),
    ended: feed.ended,
  };
  const newest = feed.episodes.find((e) => e.publishedMs !== undefined)?.publishedMs;
  if (newest !== undefined) habit.newestMs = newest;
  return habit;
}

/**
 * How long to wait before the next read.
 *
 * @param habit - The show's habit.
 * @param now - The time, in milliseconds since 1970.
 * @returns Milliseconds, from {@link MIN_WAIT_MS} to {@link MAX_WAIT_MS}.
 */
export function nextCheckMs(habit: Habit, now: number): number {
  if (habit.ended) return MAX_WAIT_MS;
  const { gapMs: gap, leastMs: least, newestMs: newest } = habit;
  if (newest === undefined) return Math.max(least, MAX_ACTIVE_MS);
  const expected = Math.min(newest, now) + gap;
  const lead = clamp(gap / 10, MIN_WAIT_MS, DAY / 2);
  const near = clamp(gap / 50, MIN_WAIT_MS, 2 * HOUR);
  let wait: number;
  if (now < expected - lead) wait = clamp(expected - lead - now, near, MAX_ACTIVE_MS);
  else if (now <= expected + lead) wait = near;
  else wait = clamp((now - expected) / 4, near, MAX_WAIT_MS);
  return Math.round(Math.max(least, wait));
}
