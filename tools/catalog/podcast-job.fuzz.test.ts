// What the weekly Podcast Index import reads from outside the Worker: the
// export's date, the start its job is posted and what the job asks of the
// catalog. Seed corpus replay and seeded mutation fuzzing.
//
// The date comes from a third party's server and the requests from a
// Container that runs over a third party's file, so all are untrusted
// (fuzzing ADR decision 6). Each parser must accept exactly what an
// independent reading accepts.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { podcastFileKey } from "./catalog-outbound.ts";
import { exportDay, isPodcastOutput, parsePodcastStart } from "./podcast-job.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Month names of an HTTP date. */
const MONTHS = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split(" ");

/** Day names, from the day the Unix epoch began on. */
const WEEKDAYS = "Thu Fri Sat Sun Mon Tue Wed".split(" ");

/**
 * A text's number when it is made of so many digits.
 *
 * @param text - The text.
 * @param length - Digits wanted.
 * @returns The number, or NaN.
 */
function digits(text: string | undefined, length: number): number {
  const fine = text?.length === length && text.split("").every((c) => c >= "0" && c <= "9");
  return fine ? Number(text) : NaN;
}

/**
 * Days from the epoch to a day, counted a year and a month at a time.
 *
 * @param year - The year, from 1970.
 * @param month - The month, from 0.
 * @param day - The day of the month.
 * @returns The days, or undefined when the month has no such day.
 */
function count(year: number, month: number, day: number): number | undefined {
  const leap = (y: number): boolean => (y % 4 === 0 && y % 100 !== 0) || y % 400 === 0;
  const lengths = [31, leap(year) ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
  if (Number.isNaN(year) || !(day >= 1 && day <= (lengths[month] ?? 0))) return undefined;
  let days = day - 1;
  for (let m = 0; m < month; m++) days += lengths[m] ?? 0;
  for (let y = 1970; y < year; y++) days += leap(y) ? 366 : 365;
  return days;
}

/**
 * Reads an HTTP date by hand.
 *
 * @param text - The header.
 * @returns Its day, or undefined; "before 1970" for a date this does not count.
 */
function dateOracle(text: string): string | undefined {
  const [weekday = "", day, name = "", year, time = "", zone, ...more] = text.split(" ");
  const month = MONTHS.indexOf(name);
  const [h, m, s, ...rest] = time.split(":").map((part) => digits(part, 2));
  if (more.length > 0 || rest.length > 0 || zone !== "GMT" || month < 0) return undefined;
  if (!((h ?? NaN) < 24 && (m ?? NaN) < 60 && (s ?? NaN) < 60)) return undefined;
  const y = digits(year, 4);
  const d = digits(day, 2);
  if (y < 1970) return "before 1970";
  const days = count(y, month, d);
  if (days === undefined || weekday !== `${WEEKDAYS[days % 7]},`) return undefined;
  return `${year}-${String(month + 1).padStart(2, "0")}-${day}`;
}

/**
 * Checks an export's date.
 *
 * @param text - The header.
 * @param label - Name for failures.
 */
function checkDate(text: string, label: string): void {
  const expected = dateOracle(text);
  const found = exportDay(text);
  if (expected === "before 1970") assert.ok(found === undefined || found < "1970", label);
  else assert.equal(found, expected, label);
}

/**
 * Checks a start body.
 *
 * @param text - The body.
 * @param label - Name for failures.
 */
function checkStart(text: string, label: string): void {
  let expected: string | undefined;
  try {
    const value = JSON.parse(text) as unknown;
    const [entry, ...more] = Object.entries(value ?? {});
    const day =
      Array.isArray(value) || more.length > 0 || entry?.[0] !== "generation" ? "" : entry[1];
    const parts = typeof day === "string" ? day.split("-") : [];
    const [y, m, d] = [digits(parts[0], 4), digits(parts[1], 2), digits(parts[2], 2)];
    // A century of 400 years has the same days as any other, for years before 1970.
    if (parts.length === 3 && count(y + 2000, m - 1, d) !== undefined) expected = String(day);
  } catch {
    // Not JSON.
  }
  assert.equal(parsePodcastStart(text)?.generation, expected, label);
}

/**
 * Reads a job's request by hand.
 *
 * @param url - The URL.
 * @returns The key it may have, or undefined.
 */
function keyOracle(url: string): string | undefined {
  const parts = url.split("/");
  const [scheme, empty, host, folder, file = "", ...more] = parts;
  if (scheme !== "http:" || empty !== "" || host !== "catalog.internal") return undefined;
  if (folder !== "podcasts" || more.length > 0) return undefined;
  if (file === "manifest.json") return "podcasts/manifest.json";
  if (file.length !== 26 || !file.startsWith("state-") || !file.endsWith(".txt")) return undefined;
  const hex = file.slice(6, 22).split("");
  return hex.every((c) => "0123456789abcdef".includes(c)) ? `podcasts/${file}` : undefined;
}

/** Each target: its corpus, its check and fragments the mutator splices in. */
const TARGETS: readonly [string, (text: string, label: string) => void, string[]][] = [
  [
    "export_date",
    checkDate,
    [
      "Sat, ",
      "Feb",
      "29",
      "30",
      "31",
      "00",
      "24:",
      ":60",
      " GMT",
      " +0100",
      "2027",
      "1969",
      " ",
      "\n",
    ],
  ],
  [
    "podcast_start",
    checkStart,
    ['"', "{", "}", "[", "]", "-02-29", "-13-", "2028", "0000", "null", "1", ',"x":1', "T00:00"],
  ],
  [
    "podcast_catalog_file",
    (url, label) => {
      assert.equal(podcastFileKey("GET", url), keyOracle(url), label);
      assert.equal(podcastFileKey("POST", url), undefined, label);
    },
    [
      "/",
      "../",
      "%2e",
      "?x",
      "#x",
      "podcasts/",
      "f-05-",
      "state-",
      ".txt",
      "manifest.json",
      "@",
      "\n",
    ],
  ],
];

describe("podcast import inputs fuzz", () => {
  for (const [target, check, fragments] of TARGETS) {
    it(`replays ${target}'s seed corpus and survives seeded mutations`, () => {
      const corpus = seeds(target);
      for (const [name, text] of corpus) check(text, name);
      for (let s = 1; s <= 10_000; s++) {
        const rand = rng(s);
        const [name, text] = choose(rand, corpus);
        const mutated = mutate(rand, text, fragments);
        check(mutated, `${name} seed ${s}: ${JSON.stringify(mutated)}`);
      }
    });
  }

  it("accepts what the seeds hold", () => {
    assert.equal(exportDay("Sat, 26 Dec 2026 23:27:01 GMT"), "2026-12-26");
    assert.equal(exportDay(null), undefined);
    assert.deepEqual(parsePodcastStart('{"generation":"2026-12-26"}'), {
      generation: "2026-12-26",
    });
    for (const [, url] of seeds("podcast_catalog_file"))
      assert.ok(podcastFileKey("GET", url) !== undefined);
  });

  it("serves only what the job makes for the object", () => {
    const hash = "0123456789abcdef";
    for (const key of [
      "podcasts/manifest.json",
      `podcasts/state-${hash}.txt`,
      `podcasts/f-05-${hash}.txt`,
      `podcasts/r-0a1-${hash}.parquet`,
      "changes/texts-000.jsonl",
      "changes/texts-count.txt",
      "changes/removed.txt",
    ])
      assert.ok(isPodcastOutput(key), key);
    for (const key of [
      "",
      "changes/expired.txt",
      "changes/texts-0000.jsonl",
      "../export.db",
      `podcasts/../f-05-${hash}.txt`,
    ])
      assert.ok(!isPodcastOutput(key), key);
  });
});
