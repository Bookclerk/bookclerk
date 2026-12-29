// A show's episodes file and the request for it: seed corpus replay, seeded
// mutation fuzzing, and changes compared with a list kept whole.
//
// The file is read back from the bucket and the request comes from anyone
// with a token (fuzzing ADR decision 6). What the parsers accept is held
// against checks that take the texts apart by hand; and after random rounds
// of changes a show's file must hold what a plain map of its episodes does.

import assert from "node:assert/strict";
import { gunzipSync, gzipSync } from "node:zlib";
import { describe, it } from "vitest";

import type { ChangedShow, PublishedEpisode } from "./feed-check.ts";
import {
  EPISODE_PAGE,
  episodesKey,
  episodesPage,
  MAX_SHOW_EPISODES,
  parseEpisodesRequest,
  parseShowEpisodes,
  publishEpisodes,
  readShowEpisodes,
  showEpisodesText,
  withChanges,
  type ShowEpisodes,
} from "./show-episodes.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  "\n",
  "\r\n",
  "{",
  "}",
  "null",
  "[]",
  "-1",
  "0",
  "1.5",
  '"at":1,',
  '"id":"00112233445566aa",',
  '{"id":"00112233445566aa","guid":""}\n',
  '"after":"",',
  '"limit":200',
  '"show":7,',
  "é",
];

/**
 * The value a text is as JSON.
 *
 * @param text - The text.
 * @returns The object, or undefined when it is none.
 */
function object(text: string): Record<string, unknown> | undefined {
  try {
    const value: unknown = JSON.parse(text);
    return typeof value === "object" && value !== null && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Whether a value is a whole number of at least some size.
 *
 * @param v - The value.
 * @param least - The size.
 * @returns True when it is.
 */
function whole(v: unknown, least: number): boolean {
  return typeof v === "number" && v % 1 === 0 && v >= least && v <= Number.MAX_SAFE_INTEGER;
}

/**
 * Checks the file's parser on one text.
 *
 * @param text - The text.
 * @param label - Name for failures.
 */
function checkFile(text: string, label: string): void {
  const [first = "", ...rest] = text.split("\n");
  const head = object(first);
  const ends = rest.pop() === "";
  const ids = rest.map((line) => (line.startsWith('{"id":"') ? line.slice(7, 23) : ""));
  const headed =
    head !== undefined &&
    whole(head["show"], 1) &&
    whole(head["hour"], 0) &&
    ["undefined", "string"].includes(typeof head["title"]) &&
    typeof head["tags"] === "object" &&
    head["tags"] !== null &&
    !Array.isArray(head["tags"]);
  const parsed = parseShowEpisodes(text);
  if (parsed === undefined) {
    // A file whose lines are all whole episodes is never refused.
    const sound = rest.every((line, i) => {
      const { id, guid } = object(line) ?? {};
      return id === ids[i] && typeof guid === "string" && /^[0-9a-f]{16}$/.test(ids[i] ?? "");
    });
    const plain = rest.every((line) => /^\{"id":"[^"]*",(?:"at":\d{1,10},)?"/.test(line));
    assert.ok(!(ends && headed && sound && plain && new Set(ids).size === ids.length), label);
    return;
  }
  assert.ok(ends && headed, label);
  assert.equal(new Set(ids).size, parsed.lines.length, `${label}: each once`);
  assert.deepEqual(parseShowEpisodes(showEpisodesText(parsed)), parsed, `${label}: reads back`);
}

/**
 * Checks the request's parser on one body.
 *
 * @param text - The body.
 * @param label - Name for failures.
 */
function checkRequest(text: string, label: string): void {
  const value = object(text);
  const { show, after, limit = 50, ...others } = value ?? {};
  const good =
    value !== undefined &&
    Object.keys(others).length === 0 &&
    whole(show, 1) &&
    (after === undefined ||
      (typeof after === "string" &&
        after.length === 16 &&
        [...after].every((c) => "0123456789abcdef".includes(c)))) &&
    whole(limit, 1) &&
    (limit as number) <= 200;
  const parsed = parseEpisodesRequest(text);
  assert.equal(parsed !== undefined, good, label);
  if (parsed !== undefined) {
    assert.deepEqual([parsed.show, parsed.after, parsed.limit], [show, after, limit], label);
  }
}

/**
 * An episode.
 *
 * @param n - Its number, which its id is made of.
 * @param at - Its date.
 * @param notes - Its notes.
 * @returns The episode.
 */
function episode(n: number, at?: number, notes = ""): PublishedEpisode {
  return {
    id: n.toString(16).padStart(16, "0"),
    guid: `g${n}`,
    title: `Episode ${n}\n"{`,
    notes,
    ...(at === undefined ? {} : { at }),
    kind: "full",
    explicit: false,
  };
}

/** The episodes of what a file holds. */
const all = (held: ShowEpisodes | undefined): PublishedEpisode[] =>
  (held?.lines ?? []).map((line) => JSON.parse(line) as PublishedEpisode);

describe("show episodes fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("show_episodes")) checkFile(text, name);
    for (const [name, text] of seeds("episodes_request")) checkRequest(text, name);
    const two = parseShowEpisodes(seed("show_episodes", "two.jsonl"));
    assert.deepEqual([two?.show, two?.lines.length], [65, 2]);
    assert.equal(parseShowEpisodes(seed("show_episodes", "none.jsonl"))?.lines.length, 0);
    assert.deepEqual(parseEpisodesRequest(seed("episodes_request", "newest.json")), {
      show: 65,
      limit: EPISODE_PAGE.usual,
    });
  });

  it("survives seeded mutations", () => {
    const files = seeds("show_episodes");
    const requests = seeds("episodes_request");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [file, text] = choose(rand, files);
      checkFile(mutate(rand, text, FRAGMENTS), `${file} seed ${s}`);
      const [request, body] = choose(rand, requests);
      checkRequest(mutate(rand, body, FRAGMENTS), `${request} seed ${s}`);
    }
  });

  it("holds what a map of the episodes holds after any changes", () => {
    for (let s = 1; s <= 300; s++) {
      const rand = rng(s);
      const plain = new Map<string, PublishedEpisode>();
      let held: ShowEpisodes | undefined;
      for (let step = 0; step < 8; step++) {
        const replaced = rand() < 0.1;
        const removed = replaced ? [] : [...plain.keys()].filter(() => rand() < 0.1);
        const numbers = new Set(
          Array.from({ length: Math.floor(rand() * 8) }, () => Math.floor(rand() * 40)),
        );
        const episodes = [...numbers].map((n) =>
          episode(n, rand() < 0.2 ? undefined : 1 + Math.floor(rand() * 1e6), `step ${step}`),
        );
        const change: ChangedShow = {
          show: 5,
          episodes,
          removed,
          ...(replaced ? { replaced } : {}),
        };
        if (replaced) plain.clear();
        for (const id of removed) plain.delete(id);
        for (const e of episodes) plain.set(e.id, e);
        held = withChanges(held, change, step);
        const label = `seed ${s} step ${step}`;
        assert.deepEqual(withChanges(held, change, step), held, `${label}: twice is once`);
        const now = all(held);
        assert.equal(held === undefined, plain.size === 0, label);
        assert.deepEqual(new Map(now.map((e) => [e.id, e])), plain, label);
        assert.ok(
          now.every((e, i) => i === 0 || (now[i - 1]?.at ?? 0) >= (e.at ?? 0)),
          `${label}: newest first`,
        );
        if (held !== undefined) assert.ok(parseShowEpisodes(showEpisodesText(held)), label);
      }
    }
  });
});

describe("a show's episodes", () => {
  const change = (over: Partial<ChangedShow>): string =>
    JSON.stringify({ show: 65, episodes: [], removed: [], ...over });

  it("are one file a show, deleted with the show", async () => {
    const objects = new Map<string, Uint8Array>();
    const bucket = memoryBucket(objects);
    const tags = { medium: "music" } as const;
    await publishEpisodes(
      bucket,
      [
        change({ title: "A show", episodes: [episode(1, 10)], tags }),
        ...[1, 2, 3, 4, 5].map((show) => change({ show, episodes: [episode(show)] })),
      ],
      7,
    );
    assert.equal(objects.size, 6);
    await publishEpisodes(bucket, [change({ episodes: [episode(2, 20)] })], 8);
    const key = episodesKey(65);
    assert.equal(key, "podcasts/episodes/01/65.jsonl.gz");
    assert.equal(
      gunzipSync(objects.get(key) ?? new Uint8Array())
        .toString()
        .split("\n")[0],
      '{"show":65,"hour":8,"title":"A show","tags":{"medium":"music"}}',
    );
    const held = await readShowEpisodes(bucket, 65);
    assert.deepEqual(
      all(held).map((e) => e.guid),
      ["g2", "g1"],
    );
    await publishEpisodes(bucket, [change({ tags: {} })], 9);
    assert.deepEqual((await readShowEpisodes(bucket, 65))?.tags, {});
    await publishEpisodes(bucket, [change({ replaced: true })], 10);
    assert.equal(await readShowEpisodes(bucket, 65), undefined);
  });

  it("name the episodes they held that a check takes for new", async () => {
    const bucket = memoryBucket(new Map());
    const first = [change({ episodes: [episode(1), episode(2), episode(3)] })];
    assert.deepEqual(await publishEpisodes(bucket, first, 7), first);
    const other = change({ show: 66, episodes: [episode(1)] });
    const again = change({
      episodes: [episode(4), episode(1, 50), episode(2)],
      changed: [episode(2).id],
    });
    const [named = "", same] = await publishEpisodes(bucket, [again, other], 8);
    assert.deepEqual(JSON.parse(named), {
      ...(JSON.parse(again) as ChangedShow),
      changed: [episode(2).id, episode(1).id],
    });
    assert.equal(same, other);
    // A replaced show's episodes all go, so none need be named.
    const replaced = change({ episodes: [episode(1)], replaced: true });
    assert.deepEqual(await publishEpisodes(bucket, [replaced], 9), [replaced]);
  });

  it("are never written over when the file cannot be read", async () => {
    const other = gzipSync(seed("show_episodes", "none.jsonl").replace("65", "66"));
    for (const bytes of [new Uint8Array(), new Uint8Array([1, 2, 3]), gzipSync("{}\n"), other]) {
      const objects = new Map([[episodesKey(65), new Uint8Array(bytes)]]);
      await assert.rejects(
        publishEpisodes(memoryBucket(objects), [change({ episodes: [episode(1)] })], 7),
        /malformed/,
      );
      assert.deepEqual(objects.get(episodesKey(65)), new Uint8Array(bytes));
    }
  });

  it("lose the oldest past the limit", () => {
    const episodes = Array.from({ length: MAX_SHOW_EPISODES + 1 }, (_, i) => episode(i, i + 1));
    const held = withChanges(undefined, { show: 1, episodes, removed: [] }, 1);
    assert.deepEqual([held?.lines.length, all(held).at(-1)?.guid], [MAX_SHOW_EPISODES, "g1"]);
    const long = [2, 1].map((n) => episode(n, n, "x".repeat(9 * 1024 * 1024)));
    const cut = withChanges(undefined, { show: 1, episodes: long, removed: [] }, 1);
    assert.equal(cut?.lines.length, 1);
  });

  it("are answered a page at a time", () => {
    const episodes = [5, 4, 3, 2, 1].map((n) => episode(n, n));
    const held = withChanges(undefined, { show: 1, episodes, removed: [] }, 1);
    assert.ok(held !== undefined);
    const page = (after?: number, limit = 2): [string[], boolean, number] => {
      const from = after === undefined ? {} : { after: episode(after).id };
      const { episodes: found, more, total } = episodesPage(held, { show: 1, limit, ...from });
      return [found.map((e) => e.guid), more, total];
    };
    assert.deepEqual(page(), [["g5", "g4"], true, 5]);
    assert.deepEqual(page(4), [["g3", "g2"], true, 5]);
    assert.deepEqual(page(2), [["g1"], false, 5]);
    assert.deepEqual(page(1), [[], false, 5]);
    assert.deepEqual(page(99), [[], false, 5]);
    assert.deepEqual(page(undefined, 5), [["g5", "g4", "g3", "g2", "g1"], false, 5]);
  });
});
