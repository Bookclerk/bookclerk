// The latest dump's address: seed corpus replay and seeded mutation fuzzing.
//
// Open Library's redirect names the dump the schedule imports, so dumpDay is
// an untrusted-input boundary (fuzzing ADR decision 6). An accepted location
// is checked against an independent reading of it through the URL parser:
// the one archive.org file of one real day.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { dumpDay } from "./ol-schedule.ts";
import { mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = ["latest", "?", "#", "@", "/../", "\n", "http:", "works", "2026-13-01", "%2F"];

/**
 * Checks one location.
 *
 * @param location - The location.
 * @param label - Name for failure messages.
 * @returns The day read.
 */
function check(location: string, label: string): string | undefined {
  const day = dumpDay(location);
  if (day === undefined) return undefined;
  const url = new URL(location);
  assert.equal(url.href, location, `${label}: written plainly`);
  assert.equal(url.origin, "https://archive.org", `${label}: host`);
  const time = new Date(`${day}T00:00:00Z`);
  assert.equal(time.toISOString().slice(0, 10), day, `${label}: a real day`);
  const [, download, item, file, ...rest] = url.pathname.split("/");
  assert.deepEqual(
    [download, item, file, rest, url.search, url.hash],
    ["download", `ol_dump_${day}`, `ol_dump_editions_${day}.txt.gz`, [], "", ""],
    `${label}: file`,
  );
  return day;
}

describe("dumpDay fuzz", () => {
  it("replays the seed corpus", () => {
    const days = new Map(seeds("dump_location").map(([name, text]) => [name, check(text, name)]));
    assert.equal(days.get("archive.txt"), "2026-11-30");
    assert.equal(days.get("mixed-days.txt"), undefined);
    assert.equal(days.get("no-such-day.txt"), undefined);
    assert.equal(dumpDay(null), undefined);
  });

  it("survives seeded mutations", () => {
    const rand = rng(0x01d);
    const corpus = seeds("dump_location");
    for (let round = 0; round < 20_000; round++) {
      const [name, seed] = corpus[round % corpus.length] ?? ["", ""];
      check(mutate(rand, seed, FRAGMENTS), `${name} round ${round}`);
    }
  });
});
