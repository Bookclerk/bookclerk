import { describe, expect, it } from "vitest";
import {
  calendarOf,
  comparedText,
  daysInYearTo,
  dayText,
  goalText,
  heardText,
  hourText,
  joinNames,
  monthText,
  patronName,
  peakHours,
  rankBoard,
  readStatsAddress,
  safeToDiscuss,
  whenText,
  writeStatsAddress,
  yearsGroups,
  type BoardRow,
  type EditionPlaces,
  type PatronPlace,
} from "./stats";

/** Milliseconds in a minute. */
const MIN = 60_000;

/** Milliseconds in an hour. */
const HOUR = 60 * MIN;

describe("the page's address", () => {
  it("reads and writes the tab, the days and the order, leaving defaults out", () => {
    const state = { tab: "you", period: "month", order: "time" } as const;
    expect(writeStatsAddress("", state)).toBe("?tab=you&period=month");
    expect(readStatsAddress("?tab=you&period=month")).toEqual(state);
    expect(readStatsAddress("?tab=nowhere&period=x&rank=y")).toEqual({
      tab: "everyone",
      period: "year",
      order: "time",
    });
    expect(
      writeStatsAddress("?tab=you&rank=run", { tab: "everyone", period: "year", order: "time" }),
    ).toBe("");
  });
});

describe("words", () => {
  it("tells lengths to the minute, and in whole hours from ten on", () => {
    expect(heardText(0)).toBe("0 min");
    expect(heardText(20_000)).toBe("Under 1 min");
    expect(heardText(45 * MIN)).toBe("45 min");
    expect(heardText(3 * HOUR)).toBe("3 h");
    expect(heardText(3 * HOUR + 25 * MIN)).toBe("3 h 25 min");
    expect(heardText(1204.4 * HOUR)).toBe("1,204 h");
  });

  it("tells when something happened no more exactly than it is known", () => {
    const now = new Date(2026, 0, 15, 12).getTime();
    const at = (ms: number) => new Date(now - ms).toISOString();
    expect(whenText(at(5 * MIN), now)).toBe("Just now");
    expect(whenText(at(50 * MIN), now)).toBe("45 minutes ago");
    expect(whenText(at(90 * MIN), now)).toBe("1 hour ago");
    // Only a day is known: it is that day everywhere.
    expect(whenText(at(90 * MIN), now, "2026-01-15")).toBe("Today");
    expect(whenText("2026-01-08T00:00:00Z", now, "2026-01-08")).toBe("January 8");
    expect(whenText("2026-01-14T00:00:00Z", now, "2026-01-14")).toBe("Yesterday");
    expect(whenText(at(HOUR), now, "2026-01-16")).toBe("January 16");
    expect(whenText(at(13 * HOUR), now)).toBe("Yesterday");
    expect(whenText(at(3 * 24 * HOUR), now)).toBe("Monday");
    expect(whenText(at(10 * 24 * HOUR), now)).toBe("January 5");
  });

  it("names days, months and hours", () => {
    expect(dayText("2026-07-16", "2026-12-01")).toBe("July 16");
    expect(dayText("2025-07-16", "2026-12-01")).toBe("July 16, 2025");
    expect(monthText("2026-07", "short")).toBe("Jul");
    expect(monthText("2026-07", "full")).toBe("July 2026");
    expect([0, 9, 12, 21].map(hourText)).toEqual(["12 AM", "9 AM", "12 PM", "9 PM"]);
  });

  it("compares with the stretch before, when there is one", () => {
    const text = (n: number) => String(n);
    expect(comparedText(5, 3, "year", text)).toBe("2 more than last year by now");
    expect(comparedText(3, 5, "week", text)).toBe("2 less than the week before");
    expect(comparedText(3, 3, "month", text)).toBe("As much as the 30 days before");
    expect(comparedText(3, null, "all", text)).toBe("");
    expect(comparedText(3, 0, "year", text)).toBe("");
  });

  it("tells how far a goal is and what a day takes", () => {
    expect(goalText({ kind: "books", target: 12, done: 11 }, "2026-12-01")).toMatchObject({
      headline: "11 of 12 books",
      rest: "1 book to go by December 31.",
    });
    expect(goalText({ kind: "hours", target: 100, done: 90 }, "2026-12-22").rest).toBe(
      "10 hours to go by December 31, or about 1 h a day.",
    );
    expect(goalText({ kind: "books", target: 2, done: 3 }, "2026-12-01")).toEqual({
      headline: "3 of 2 books",
      rest: "You reached your goal for the year.",
      share: 1,
    });
  });

  it("joins names, and never names somebody by their sign-in name", () => {
    expect(joinNames([])).toBe("");
    expect(joinNames(["Sam", "Kit"])).toBe("Sam and Kit");
    expect(joinNames(["A", "B", "C", "D"])).toBe("A, B and 2 more");
    expect(patronName({ user_id: 1, display_name: "Robin" }, 1)).toBe("You");
    expect(patronName({ user_id: 2, login_name: "sam" }, 1)).toBe("A patron");
  });
});

describe("shapes", () => {
  it("finds the three hours heard most in, across midnight", () => {
    const hours = Array.from({ length: 24 }, () => 0);
    expect(peakHours(hours)).toBeNull();
    hours[23] = 5;
    hours[0] = 5;
    hours[1] = 5;
    hours[12] = 4;
    expect(peakHours(hours)).toBe(23);
    expect(peakHours(Array.from({ length: 24 }, () => 1))).toBeNull();
  });

  it("lays weeks out from Monday and ends them today", () => {
    // 2026-01-15 is a Thursday.
    const { weeks, months } = calendarOf(
      [
        { day: "2026-01-15", listened_ms: 2 * HOUR },
        { day: "2026-01-05", listened_ms: 10 * MIN },
      ],
      "2026-01-15",
      3,
    );
    expect(weeks.map((week) => week.length)).toEqual([7, 7, 4]);
    expect(weeks[0]?.[0]?.day).toBe("2025-12-29");
    expect(weeks[1]?.[0]).toEqual({ day: "2026-01-05", listened_ms: 10 * MIN, level: 1 });
    expect(weeks[2]?.at(-1)?.level).toBe(4);
    expect(months).toEqual([{ week: 0, month: "2026-01" }]);
  });

  it("counts the days of the last twelve months", () => {
    const heard = ["2025-01-14", "2025-01-15", "2025-01-16", "2025-07-01", "2026-01-15"].map(
      (day) => ({ day, listened_ms: MIN }),
    );
    // Seconds are not a day with a book.
    heard.push({ day: "2025-08-01", listened_ms: 5_000 });
    expect(daysInYearTo(heard, "2026-01-15")).toBe(3);
  });

  it("keeps empty decades as gaps, and groups a long stretch by more years", () => {
    const decade = (year: number, works = 1) => ({ decade: year, works });
    expect(yearsGroups([])).toEqual([]);
    expect(yearsGroups([decade(1990, 2), decade(2010)])).toEqual([
      { from: 1990, to: 1999, works: 2 },
      { from: 2000, to: 2009, works: 0 },
      { from: 2010, to: 2019, works: 1 },
    ]);
    const long = yearsGroups([decade(1810), decade(1890, 3), decade(2020, 2)]);
    expect(long).toHaveLength(12);
    expect(long[0]).toEqual({ from: 1800, to: 1819, works: 1 });
    expect(long.at(-1)).toEqual({ from: 2020, to: 2039, works: 2 });
    expect(long.reduce((sum, { works }) => sum + works, 0)).toBe(6);
  });

  it("ranks by the order chosen, ties sharing a place", () => {
    const row = (user_id: number, finished: number): BoardRow => ({
      user_id,
      finished,
      listened_ms: user_id * HOUR,
      longest_run: 0,
      new_authors: 0,
    });
    const board = [row(1, 0), row(2, 3), row(3, 3), row(4, 1), row(5, 0)];
    expect(rankBoard(board, "finished", 1).map(({ user_id, rank }) => [user_id, rank])).toEqual([
      [2, 1],
      [3, 1],
      [4, 3],
      [1, 4],
    ]);
    expect(rankBoard(board, "time", 1)[0]).toMatchObject({ user_id: 5, text: "5 h" });
  });
});

describe("what is safe to discuss", () => {
  // A place `into` the chapter after the last one heard whole; a chapter is 100 long.
  const at = (heard: number | null, finished = false, into = 50): PatronPlace => ({
    finished,
    comparable: heard !== null,
    chapter: null,
    chapters_heard: heard,
    position_ms: heard === null ? null : heard * 100 + into,
  });
  const places = (you: PatronPlace, safe: number | null, others: [string, PatronPlace][]) =>
    ({
      chapters: 20,
      you,
      safe_chapters: safe,
      patrons: others.map(([display_name, place]) => ({ patron: { display_name }, place })),
    }) satisfies EditionPlaces;
  const say = (value: EditionPlaces) => safeToDiscuss(value, (p) => p.display_name ?? "");

  it("tells how far everybody is, and who is further on", () => {
    expect(
      say(
        places(at(10), 4, [
          ["Sam", at(4)],
          ["Kit", at(null, true)],
        ]),
      ),
    ).toEqual(["With everyone: chapters 1 to 4", "With Kit: all you have heard"]);
    expect(say(places(at(10), 0, [["Sam", at(0)]]))).toEqual(["With everyone: nothing yet"]);
  });

  it("says once that everybody is further on", () => {
    expect(say(places(at(3), 3, [["Sam", at(9)]]))).toEqual(["All you have heard is safe"]);
    expect(
      say(
        places(at(3), 3, [
          ["Sam", at(9)],
          ["Kit", at(3)],
        ]),
      ),
    ).toEqual(["All you have heard, with everyone"]);
  });

  it("goes by the exact place within a chapter", () => {
    expect(say(places(at(10, false, 90), 10, [["Sam", at(10, false, 5)]]))).toEqual([
      "With everyone: chapters 1 to 10",
    ]);
  });

  it("promises nothing for somebody whose place is unknown", () => {
    expect(
      say(
        places(at(3), 3, [
          ["Sam", at(9)],
          ["Kit", at(null)],
        ]),
      ),
    ).toEqual(["All you have heard, with Sam", "Not known how far Kit is"]);
    expect(
      say(
        places(at(3), 2, [
          ["Sam", at(2)],
          ["Kit", at(null)],
        ]),
      ),
    ).toEqual(["With Sam: chapters 1 to 2", "Not known how far Kit is"]);
  });

  it("says nothing when places do not compare", () => {
    expect(say(places(at(null), null, [["Sam", at(null)]]))).toEqual([]);
  });
});
