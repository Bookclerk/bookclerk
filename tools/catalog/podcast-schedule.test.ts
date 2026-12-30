// When a podcast's feed is checked again.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import type { Feed } from "./podcast-feed.ts";
import {
  failedWait,
  habitOf,
  learnedGap,
  MAX_WAIT,
  MIN_WAIT,
  nextWait,
  ruleGap,
  type Habit,
} from "./podcast-schedule.ts";

/** One hour and one day, in seconds. */
const [HOUR, DAY] = [3600, 86_400];

/** The time in these tests. */
const NOW = 1_798_500_000;

/**
 * A feed with episodes some days before NOW.
 *
 * @param days - Each episode's age, newest first; undefined for one without a date.
 * @param over - What else the feed says.
 * @returns The feed.
 */
function feed(days: (number | undefined)[], over: Partial<Feed> = {}): Feed {
  return {
    title: "Show",
    ended: false,
    links: {},
    tags: {},
    episodes: days.map((ago, i) => ({
      guid: String(i),
      title: "",
      notes: "",
      written: "",
      kind: "full",
      explicit: false,
      ...(ago === undefined ? {} : { at: NOW - ago * DAY }),
    })),
    ...over,
  };
}

/** A weekly show whose newest episode is some days old. */
const weekly = (days: number): Habit => ({
  newest: NOW - days * DAY,
  gap: 7 * DAY,
  least: MIN_WAIT,
  ended: false,
});

describe("a show's habit", () => {
  it("reads recurrence rules", () => {
    assert.equal(ruleGap("FREQ=DAILY"), DAY);
    assert.equal(ruleGap("freq=weekly;interval=2"), 14 * DAY);
    assert.equal(ruleGap("FREQ=WEEKLY;BYDAY=MO,TH"), 3.5 * DAY);
    assert.equal(ruleGap("FREQ=MONTHLY;BYMONTHDAY=1,15"), 15 * DAY);
    assert.equal(ruleGap("FREQ=YEARLY;INTERVAL=junk"), 365 * DAY);
    assert.equal(ruleGap("FREQ=SECONDLY"), undefined);
    assert.equal(ruleGap(""), undefined);
  });

  it("learns the usual gap, which one long pause does not change", () => {
    assert.equal(learnedGap(feed([1, 8, 15, 90, 97])), 7 * DAY);
    assert.equal(learnedGap(feed([1])), undefined);
    assert.equal(learnedGap(feed([3, 3, 3])), undefined);
    assert.equal(learnedGap(feed([undefined, 1, undefined, 3])), 2 * DAY);
  });

  it("goes by the stated schedule before the learned one", () => {
    assert.equal(habitOf(feed([1, 8], { rule: "FREQ=DAILY" })).gap, DAY);
    assert.equal(habitOf(feed([1, 8], { rule: "whenever" })).gap, 7 * DAY);
    assert.deepEqual(habitOf(feed([], { ttl: 180 })), {
      gap: 7 * DAY,
      least: 3 * HOUR,
      ended: false,
    });
    assert.equal(habitOf(feed([], { ttl: 999_999 })).least, 7 * DAY);
  });
});

describe("the next check", () => {
  it("comes often around the expected time, and less and less after it", () => {
    assert.equal(nextWait(weekly(1), NOW), DAY);
    assert.equal(nextWait(weekly(6), NOW), 12 * HOUR);
    assert.equal(nextWait(weekly(7), NOW), 2 * HOUR);
    assert.equal(nextWait(weekly(11), NOW), DAY);
    assert.equal(nextWait(weekly(47), NOW), 10 * DAY);
    assert.equal(nextWait(weekly(4000), NOW), MAX_WAIT);
  });

  it("comes once a month for a show that has ended, and daily without dates", () => {
    assert.equal(nextWait({ ...weekly(7), ended: true }, NOW), MAX_WAIT);
    assert.equal(nextWait({ gap: DAY, least: MIN_WAIT, ended: false }, NOW), DAY);
  });

  it("never comes sooner than the feed asks", () => {
    assert.equal(nextWait({ ...weekly(7), least: 5 * HOUR }, NOW), 5 * HOUR);
  });

  it("takes a date to come for now", () => {
    assert.equal(nextWait(weekly(-100), NOW), DAY);
  });

  it("comes every one to three days while announcements work", () => {
    assert.equal(nextWait(weekly(7), NOW, NOW - DAY), 3 * DAY);
    assert.equal(nextWait({ ...weekly(1), gap: DAY }, NOW, NOW - DAY), DAY);
    assert.equal(nextWait(weekly(47), NOW, NOW - DAY), 10 * DAY);
    assert.equal(nextWait(weekly(7), NOW, NOW - 100 * DAY), 2 * HOUR);
  });

  it("backs off from a feed that fails, for as long as its site asks", () => {
    assert.equal(failedWait(1, undefined, 0), MIN_WAIT);
    assert.equal(failedWait(4, undefined, 0), 8 * HOUR);
    assert.equal(failedWait(1, undefined, 2 * DAY), 2 * DAY);
    assert.equal(failedWait(1, { ...weekly(1), least: DAY }, 0), DAY);
    assert.equal(failedWait(500, undefined, 0), MAX_WAIT);
  });
});
