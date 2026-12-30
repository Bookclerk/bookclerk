// What is remembered of podcast feeds, and the feed lists: seed corpus
// replay and seeded mutation fuzzing, and comparisons with a list of
// episodes that is kept whole.
//
// Both files are read back from the bucket, so both are untrusted (fuzzing
// ADR decision 6). What a parser accepts must write back to the same bytes,
// and it must accept what an independent check accepts. compareFeed
// remembers only a few hashes; over random edits of a feed it must report
// what a comparison of the whole lists reports.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  compareFeed,
  entriesOf,
  feedListText,
  feedStateText,
  parseFeedList,
  parseFeedState,
  type KnownEpisodes,
} from "./feed-state.ts";
import type { Feed, FeedEpisode } from "./podcast-feed.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  "\n",
  "\r\n",
  " ",
  "0",
  "-1",
  "1.5",
  '"',
  ",",
  "null",
  "{",
  "}",
  '"all":true,',
  '"episodes":"",',
  '"habit":{},',
  "00112233445566778899aabbccddeeff00112233",
  "7 https://a.example.com/\n",
  "ftp://",
  "é",
];

/**
 * Whether a value is a whole number from 0.
 *
 * @param v - The value.
 * @returns True when it is.
 */
function whole(v: unknown): boolean {
  return typeof v === "number" && v >= 0 && v % 1 === 0 && v <= Number.MAX_SAFE_INTEGER;
}

/**
 * The independent check of what is remembered of a hub.
 *
 * @param value - The value.
 * @returns True when it is well formed.
 */
function isPush(value: unknown): boolean {
  if (typeof value !== "object" || value === null) return false;
  const o = value as Record<string, unknown>;
  const { hub, topic } = o;
  if (![hub, topic].every((a) => typeof a === "string" && a.length <= 2048 && URL.canParse(a)))
    return false;
  const { protocol, hostname, username, password } = new URL(hub as string);
  const host = hostname.replace(/\.$/, "");
  const open =
    host.includes(".") && /[^\d.]/.test(host) && host[0] !== "[" && username + password === "";
  const inward =
    /\.(?:local|localhost|internal|intranet|lan|home|corp|private|test|invalid|example|onion|arpa)\.?$/;
  if (protocol !== "https:" || !open || inward.test(hostname)) return false;
  if ("until" in o && !whole(o["until"])) return false;
  return ["next", "tries", "missed"].every((name) => whole(o[name]));
}

/**
 * The independent check of one state line.
 *
 * @param text - The line.
 * @returns The show's number, or 0 when the line is malformed.
 */
function lineShow(text: string): number {
  let o: Record<string, unknown>;
  try {
    o = JSON.parse(text) as Record<string, unknown>;
    if (typeof o["feed"] !== "string") return 0;
    new URL(o["feed"]);
  } catch {
    return 0;
  }
  if (!["show", "next", "earliest", "failures"].every((name) => whole(o[name]))) return 0;
  for (const name of ["etag", "modified", "body", "tags"])
    if (name in o && !(typeof o[name] === "string" && o[name].length <= 256)) return 0;
  for (const name of ["announced", "found"]) if (name in o && !whole(o[name])) return 0;
  if ("push" in o && !isPush(o["push"])) return 0;
  if ("habit" in o) {
    const habit = o["habit"] as Record<string, unknown> | null;
    if (typeof habit !== "object" || habit === null) return 0;
    if (!whole(habit["gap"]) || !whole(habit["least"]) || typeof habit["ended"] !== "boolean")
      return 0;
    if ("newest" in habit && !whole(habit["newest"])) return 0;
  }
  if ("all" in o || "episodes" in o) {
    const { all, episodes } = o;
    if (typeof all !== "boolean" || typeof episodes !== "string") return 0;
    if (episodes.length % 40 !== 0 || episodes.length > 2000) return 0;
    if ([...episodes].some((c) => !"0123456789abcdef".includes(c))) return 0;
  }
  return o["show"] as number;
}

/**
 * Checks both parsers on one text.
 *
 * @param text - The text.
 * @param label - Name for failures.
 */
function check(text: string, label: string): void {
  const lines = text.split("\n");
  const ends = lines.pop() === "";
  const rising = (shows: number[]): boolean => shows.every((n, i) => n > (shows[i - 1] ?? 0));

  const states = parseFeedState(text);
  assert.equal(states !== undefined, text === "" || (ends && rising(lines.map(lineShow))), label);
  if (states !== undefined) {
    const again = feedStateText(states.values());
    assert.deepEqual(parseFeedState(again), states, `${label}: state reads back`);
  }

  const list = parseFeedList(text);
  if (list !== undefined) {
    assert.equal(feedListText(list), text, `${label}: list writes back`);
    for (const feed of list.values()) assert.match(new URL(feed).protocol, /^https?:$/, label);
  }
}

/**
 * An episode.
 *
 * @param n - Its number; a higher one is newer.
 * @param text - Its notes.
 * @returns The episode.
 */
function episode(n: number, text = `notes ${n}`): FeedEpisode {
  return {
    guid: `g${n}`,
    title: `Episode ${n}`,
    at: 1_700_000_000 + n * 86_400,
    kind: "full",
    explicit: false,
    notes: text,
    written: text,
  };
}

/**
 * A feed of some episodes.
 *
 * @param episodes - The episodes, newest first.
 * @returns The feed.
 */
function feedOf(episodes: readonly FeedEpisode[]): Feed {
  return { title: "Show", ended: false, links: {}, tags: {}, episodes };
}

/**
 * What a comparison says, by the episodes' own ids.
 *
 * @param before - What is remembered.
 * @param episodes - The feed's episodes.
 * @param cut - Whether the document was cut short.
 * @returns The titles that are new and changed, how many were removed, and what to remember.
 */
async function compared(
  before: KnownEpisodes | undefined,
  episodes: readonly FeedEpisode[],
  cut = false,
): Promise<{
  added: string[];
  changed: string[];
  removed: number;
  replaced: boolean;
  known: KnownEpisodes;
}> {
  const { added, changed, removed, replaced, known } = await compareFeed(
    before,
    feedOf(episodes),
    cut,
  );
  return {
    added: added.map((e) => e.episode.guid),
    changed: changed.map((e) => e.episode.guid),
    removed: removed.length,
    replaced,
    known,
  };
}

/** Episodes from one number down to another. */
const range = (from: number, to: number): FeedEpisode[] =>
  Array.from({ length: from - to + 1 }, (_, i) => episode(from - i));

describe("feed state fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("feed_state")) check(text, name);
    const text = seed("feed_state", "two_shows.txt");
    assert.equal(feedStateText(parseFeedState(text)?.values() ?? []), text);
    assert.equal(parseFeedList(seed("feed_state", "list.txt"))?.size, 2);
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("feed_state");
    for (let s = 1; s <= 6000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });

  it("sees an episode become video, and remembers any other as before that was read", async () => {
    const { known } = await compared(undefined, [episode(1)]);
    assert.equal(known.episodes, "711430f6164e9380665aacaf2f12665aacaf2f12");
    const after = await compared(known, [{ ...episode(1), video: true }]);
    assert.deepEqual(after.changed, ["g1"]);
    assert.deepEqual((await compared(after.known, [{ ...episode(1), video: true }])).changed, []);
  });

  it("finds what a comparison of whole lists finds", async () => {
    for (let s = 1; s <= 300; s++) {
      const rand = rng(s);
      let list = range(10 + Math.floor(rand() * 80), 1);
      let next = 1000;
      let { known } = await compared(undefined, list);
      for (let step = 0; step < 6; step++) {
        const before = list;
        // Edits among the newest 30, all of which are remembered.
        list = [...list];
        for (let n = Math.floor(rand() * 4); n > 0; n--) {
          const at = Math.floor(rand() * Math.min(list.length - 1, 30));
          const held = list[at];
          if (held === undefined) continue;
          const op = rand();
          if (op < 0.4) list.unshift(episode(next++));
          else if (op < 0.7) list.splice(at, 1);
          else list[at] = { ...held, notes: `edit ${next}`, written: `edit ${next++}` };
        }
        const label = `seed ${s} step ${step}`;
        const found = await compared(known, list);
        const old = new Map(before.map((e) => [e.guid, e.written]));
        const ids = new Set(list.map((e) => e.guid));
        const guids = (episodes: FeedEpisode[]): string[] => episodes.map((e) => e.guid);
        assert.deepEqual(found.added, guids(list.filter((e) => !old.has(e.guid))), label);
        assert.deepEqual(
          found.changed,
          guids(list.filter((e) => old.has(e.guid) && old.get(e.guid) !== e.written)),
          label,
        );
        assert.equal(found.removed, before.filter((e) => !ids.has(e.guid)).length, label);
        ({ known } = found);
      }
    }
  });
});

describe("compareFeed", () => {
  it("takes every episode for new the first time, and none the second", async () => {
    const first = await compared(undefined, range(200, 1));
    assert.equal(first.added.length, 200);
    assert.deepEqual([entriesOf(first.known).length, first.known.all], [50, false]);
    const { added, changed, removed } = await compared(first.known, range(200, 1));
    assert.deepEqual([added, changed, removed], [[], [], 0]);
  });

  it("leaves old episodes that were never remembered alone", async () => {
    const { known } = await compared(undefined, range(200, 20));
    assert.deepEqual((await compared(known, range(201, 1))).added, ["g201"]);
    // In a short feed every episode is remembered, so an old one is new.
    const short = await compared(undefined, range(30, 2));
    assert.deepEqual((await compared(short.known, range(30, 1))).added, ["g1"]);
  });

  it("does not take the end of a feed that lists only the newest for removals", async () => {
    const { known } = await compared(undefined, range(20, 11));
    const next = await compared(known, range(23, 14));
    assert.deepEqual([next.added, next.removed], [["g23", "g22", "g21"], 0]);
    // More episodes than the feed lists came out between two checks.
    const later = await compared(next.known, range(60, 51));
    assert.deepEqual([later.added.length, later.removed, later.replaced], [10, 0, false]);
  });

  it("removes nothing when the document was cut short", async () => {
    const { known } = await compared(undefined, range(30, 1));
    const { removed } = await compared(known, [episode(30), episode(5)], true);
    assert.equal(removed, 0);
    assert.equal((await compared(known, [episode(30), episode(5)])).removed, 24);
  });

  it("keeps a show's episodes when a cut document reaches none of them", async () => {
    for (const oldest of [1, 40]) {
      const { known } = await compared(undefined, range(80, oldest));
      const found = await compared(known, range(82, 81), true);
      assert.deepEqual([found.added, found.removed, found.replaced], [["g82", "g81"], 0, false]);
      assert.equal(entriesOf(found.known).length, Math.min(50, 80 - oldest + 3));
      // Read whole again, it says nothing new, and what went meanwhile.
      const whole = range(82, oldest).filter(({ guid }) => guid !== "g79");
      const later = await compared(found.known, whole);
      assert.deepEqual([later.added, later.removed, later.replaced], [[], 1, false]);
    }
    const { known } = await compared(undefined, range(80, 1));
    const nothing = await compared(known, [], true);
    assert.deepEqual(entriesOf(nothing.known), entriesOf(known));
  });

  it("keeps the id of an episode the feed gives another", async () => {
    const { known } = await compared(undefined, range(60, 1));
    const renamed = range(60, 1).map((e) => ({ ...e, guid: `new ${e.guid}` }));
    const found = await compared(known, [{ ...episode(61), guid: "new g61" }, ...renamed]);
    assert.deepEqual([found.added, found.changed, found.removed], [["new g61"], [], 0]);
    assert.deepEqual(
      entriesOf(found.known)
        .slice(1)
        .map((e) => e.id),
      entriesOf(known)
        .slice(0, 49)
        .map((e) => e.id),
    );
  });

  it("replaces the episodes of a feed that lists none it had", async () => {
    const { known } = await compared(undefined, range(60, 1));
    const found = await compared(known, range(500, 400));
    assert.deepEqual([found.replaced, found.added.length], [true, 101]);
  });

  it("takes a changed tag for a change, but not an address signed anew", async () => {
    const tagged = (page: string, name: string): FeedEpisode => ({
      ...episode(2),
      tags: { people: [{ name, role: "host", group: "cast" }], chapters: page },
    });
    const { known } = await compared(undefined, [
      tagged("https://a.example/c?sig=1", "Ana"),
      episode(1),
    ]);
    const signed = tagged("https://a.example/c?sig=2", "Ana");
    assert.deepEqual((await compared(known, [signed, episode(1)])).changed, []);
    const renamed = tagged("https://a.example/c?sig=1", "Bo");
    assert.deepEqual((await compared(known, [renamed, episode(1)])).changed, ["g2"]);
  });

  it("asks for a change of its own, not of the lines the show repeats", async () => {
    const { known } = await compared(undefined, [episode(2), episode(1)]);
    const sponsor = { ...episode(2), written: "notes 2\nnew sponsor" };
    assert.deepEqual((await compared(known, [sponsor, episode(1)])).changed, []);
    const crossed = { ...episode(2), notes: "" };
    assert.deepEqual((await compared(known, [crossed, episode(1)])).changed, []);
    const edited = episode(2, "other notes");
    assert.deepEqual((await compared(known, [edited, episode(1)])).changed, ["g2"]);
  });
});
