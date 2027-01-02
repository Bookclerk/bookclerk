// The search over podcast episodes from end to end, in Node: rows as the
// hourly runs leave them, the daily job that builds a month's set, the
// object's steps that publish it, and searches over it beside older sets.

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { gzipSync } from "node:zlib";
import { afterAll, beforeAll, beforeEach, describe, it, vi } from "vitest";
import { NetworkError } from "@backblaze-labs/b2-sdk";

import { CATALOG_ORIGIN, serveFound } from "./catalog-outbound.ts";
import {
  embedPiece,
  episodeKey,
  episodeOf,
  foundOrder,
  showKey,
  showRow,
  type EmbeddedEpisode,
  type ShowText,
  type TextVectorsService,
} from "./episode-embed.ts";
import {
  episodeTick,
  isEpisodeOutput,
  lateMonths,
  MADE_KEY,
  monthBuilt,
  monthsBuilt,
  parseEpisodeStart,
  publishedSets,
  setsDue,
  type EpisodeState,
} from "./episode-job.ts";
import {
  nearPodcasts,
  searchEpisodes,
  searchPodcasts,
  SetCache,
  showVector,
  type FoundEpisodes,
} from "./episode-search.ts";
import { buildEpisodeSet, visibleAbout } from "./episode-set-build.ts";
import {
  ALIKE_SET,
  EPISODE_SETS_KEY,
  episodeSetsBytes,
  GoneKeys,
  MAX_SETS,
  parseEpisodeSets,
  readSetFile,
  SET_PIECE,
  setPiecePath,
  setPieces,
  SHOWS_SET,
  versioned,
  withSets,
  writeGone,
  type EpisodeSet,
  type EpisodeSets,
  type SetFile,
} from "./episode-sets.ts";
import type { PodcastDeps } from "./podcast-job.ts";
import { searchPodcastPage } from "./podcast-reads.ts";
import { episodeSteps } from "./scripts/episode-steps.ts";
import { jobServer, runScript } from "./scripts/job-server.ts";
import { AboutShows, knownShows, legacyRecounts } from "./show-about.ts";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";
import { rowBytes } from "./search-files.ts";
import { vectorOf } from "./test-support/search-set.ts";
import { quantize } from "./vector-files.ts";

/** What made the test's vectors. */
const MADE = { model: "bookclerk-a8m-1", revision: "0123456789abcdef0123456789abcdef" };

/** The bucket's objects. */
const objects = new Map<string, Uint8Array>();
const bucket = memoryBucket(objects);

/** An episode of the test. */
interface TestEpisode extends Partial<Omit<EmbeddedEpisode, "vector" | "key">> {
  /** Its vector, by dimension. */
  readonly near?: Readonly<Record<number, number>>;
}

/**
 * An episode's id.
 *
 * @param n - Its number.
 * @returns 16 hex digits.
 */
function idOf(n: number): string {
  return n.toString(16).padStart(16, "0");
}

/**
 * A row as embedPiece writes it.
 *
 * @param show - The show's number.
 * @param n - The episode's number.
 * @param over - What it is about.
 * @returns A line of JSON.
 */
function row(show: number, n: number, { near = { 9: 1 }, ...over }: TestEpisode = {}): string {
  const { vector } = quantize([...vectorOf(near)]);
  return JSON.stringify({
    key: episodeKey(show, idOf(n)),
    title: `Episode ${n}`,
    show: `Show ${show}`,
    at: 1_798_000_000 + n,
    notes: "",
    ...over,
    vector: Buffer.from(vector.buffer).toString("base64"),
  } satisfies EmbeddedEpisode);
}

/**
 * A file of rows.
 *
 * @param rows - The rows.
 * @param gone - The keys whose rows so far are gone.
 * @param made - What made the vectors.
 * @returns Its text.
 */
function found(rows: readonly string[], gone: readonly string[] = [], made = MADE): string {
  return [JSON.stringify({ ...(rows.length > 0 ? made : {}), gone }), ...rows, ""].join("\n");
}

/** Rows about nothing in particular. */
const FILLER = Array.from({ length: 60 }, (_, i) =>
  row(900 + (i % 7), i, { near: { [8 + (i % 8)]: 1, [8 + ((i * 3 + 1) % 8)]: 0.5 } }),
);

/**
 * Builds a set and puts it live after the others.
 *
 * @param name - The set's name.
 * @param texts - Its files of rows.
 * @param generation - The build's generation.
 * @param abouts - What the episodes' sets say of the shows.
 * @returns The set.
 */
async function publish(
  name: string,
  texts: readonly string[],
  generation = "g1",
  abouts: readonly string[] = [],
): Promise<EpisodeSet> {
  const parts = new Map<SetFile, Uint8Array[]>();
  const set = await buildEpisodeSet(
    name,
    generation,
    async function* () {
      yield* texts;
    },
    (file, bytes) => void parts.set(file, [...(parts.get(file) ?? []), bytes]),
    async function* () {
      yield* abouts;
    },
  );
  assert.ok(set !== undefined);
  for (const [file, own] of parts) {
    const bytes = new Uint8Array(Buffer.concat(own));
    if (bytes.length > 0) objects.set(setPiecePath(set, file, 0), bytes);
  }
  const { sets } = withSets(await publishedSets(bucket), [set]);
  objects.set(EPISODE_SETS_KEY, episodeSetsBytes(sets));
  return set;
}

/**
 * Searches what is live.
 *
 * @param text - The search.
 * @param near - Its vector, by dimension; none searches by words alone.
 * @param limit - Most episodes wanted.
 * @returns What was found.
 */
async function find(
  text: string,
  near?: Readonly<Record<number, number>>,
  limit = 10,
): Promise<FoundEpisodes> {
  const sets = (await publishedSets(bucket))?.sets ?? [];
  const vector = near && { revision: MADE.revision, vector: vectorOf(near) };
  return searchEpisodes(
    text,
    limit,
    Promise.resolve(vector),
    sets,
    memoryRanges(objects),
    new SetCache(),
  );
}

beforeEach(() => objects.clear());

describe("the private podcast page deadline", () => {
  const vector = Promise.resolve({ revision: MADE.revision, vector: vectorOf({ 0: 1 }) });
  const query = { text: "Lighthouse", limit: 10 };
  it("coalesces nearby lexical rows within the extra block allowance without changing a result", async () => {
    const set = await publish("seed-00", [
      found(
        Array.from({ length: 500 }, (_, i) =>
          row(1, i, { title: i % 8 === 0 ? "Lighthouse " + i : "Other " + i }),
        ),
      ),
    ]);
    const source = memoryRanges(objects);
    const sizes: number[] = [];
    const read = (path: string, offset: number, length: number) => {
      if (path.includes("/works-")) sizes.push(length);
      return source(path, offset, length);
    };
    const words = Promise.resolve(undefined);
    const expected = await searchEpisodes(query.text, 10, words, [set], read, new SetCache());
    const baseline = sizes.splice(0);
    const result = await searchPodcastPage(
      query,
      "episode",
      words,
      [set],
      read,
      new SetCache(),
      Date.now() + 17_000,
    );
    assert.deepEqual(result, expected);
    assert.ok(sizes.length < baseline.length);
    const gap = sizes.reduce((a, b) => a + b, 0) - baseline.reduce((a, b) => a + b, 0);
    assert.ok(gap > 0 && gap <= 64 * 1024);
    assert.ok(sizes.every((n) => n <= 16 * 1024));
  });
  it("uses available words on transient storage failure, while broken index data remains an error", async () => {
    const set = await publish("seed-00", [found([...FILLER, row(1, 1, { title: "Lighthouse" })])]);
    const source = memoryRanges(objects);
    const attempt = (error: Error, text = query.text) =>
      searchPodcastPage(
        { ...query, text },
        "episode",
        vector,
        [set],
        async (path, off, len) => {
          if (path.includes("/centers-")) throw error;
          return source(path, off, len);
        },
        new SetCache(),
        Date.now() + 17_000,
      );
    const fallback = await attempt(new NetworkError("connection lost"));
    assert.ok(
      fallback && !fallback.meaning && "episodes" in fallback && fallback.episodes[0]?.show === 1,
    );
    await assert.rejects(attempt(new NetworkError("no connection"), "absent"), /no connection/);
    await assert.rejects(attempt(new Error("bad index")), /bad index/);
  });
  for (const kind of ["episode", "show"] as const) {
    it(
      "prepares a complete " +
        kind +
        " menu while cold centers are outstanding, reusing the dictionary",
      async () => {
        const shows = kind === "show";
        const rows = Array.from({ length: 16 }, (_, i) =>
          row(1 + i, shows ? 0 : 1, { title: i === 0 ? "Lighthouse" : "Lighthouse keeper " + i }),
        );
        const main = await publish(shows ? SHOWS_SET : "seed-00", [found([...rows, ...FILLER])]);
        const sets = [main];
        if (!shows) sets.push(await publish("2026-12", [found([], [episodeKey(2, idOf(1))])]));
        const source = memoryRanges(objects);
        const calls: string[] = [];
        vi.useFakeTimers();
        try {
          let finished = false;
          const pending = searchPodcastPage(
            query,
            kind,
            vector,
            sets,
            async (path, off, len) => {
              calls.push(path + ":" + off + ":" + len);
              if (path.includes("/centers-"))
                await new Promise((resolve) => setTimeout(resolve, 21_000));
              return source(path, off, len);
            },
            new SetCache(),
            Date.now() + 17_000,
          ).then((result) => {
            finished = true;
            return result;
          });
          await vi.advanceTimersByTimeAsync(15_499);
          assert.equal(finished, false);
          assert.ok(calls.some((call) => call.includes("/works-")));
          assert.ok(calls.some((call) => call.includes("/postings-")));
          assert.equal(new Set(calls).size, calls.length);
          await vi.advanceTimersByTimeAsync(1);
          assert.equal(finished, true);
          const result = await pending;
          assert.ok(result && !result.meaning);
          const menu = "episodes" in result ? result.episodes : result.podcasts;
          assert.equal(menu.length, 10);
          assert.equal(menu[0]?.show, 1);
          if (!shows) assert.ok(!menu.some((row) => row.show === 2));
          const issued = calls.length;
          await vi.advanceTimersByTimeAsync(6_000);
          assert.equal(calls.length, issued);
          assert.equal(vi.getTimerCount(), 0);
        } finally {
          vi.useRealTimers();
        }
      },
    );
  }
  it("retains the full hybrid order when a slow cluster arrives on time", async () => {
    const set = await publish("seed-00", [
      found([
        ...FILLER,
        row(1, 1, { title: "Lighthouse" }),
        row(2, 1, { title: "A beam of light", near: { 0: 1 } }),
      ]),
    ]);
    const source = memoryRanges(objects);
    const expected = await searchEpisodes(query.text, 10, vector, [set], source, new SetCache());
    assert.ok(expected.meaning && expected.episodes.some((x) => x.show === 2));
    vi.useFakeTimers();
    try {
      const pending = searchPodcastPage(
        query,
        "episode",
        vector,
        [set],
        async (path, off, len) => {
          if (path.includes("/centers-"))
            await new Promise((resolve) => setTimeout(resolve, 14_999));
          return source(path, off, len);
        },
        new SetCache(),
        Date.now() + 17_000,
      );
      await vi.advanceTimersByTimeAsync(15_000);
      assert.deepEqual(await pending, expected);
      assert.equal(vi.getTimerCount(), 0);
    } finally {
      vi.useRealTimers();
    }
  });
  it("keeps a semantic-only result eligible until the deadline and stops when no path completes", async () => {
    const set = await publish("seed-00", [
      found([...FILLER, row(2, 1, { title: "A beam of light", near: { 0: 1 } })]),
    ]);
    const source = memoryRanges(objects);
    vi.useFakeTimers();
    try {
      for (const delay of [16_500, 18_000]) {
        let finished = false;
        const pending = searchPodcastPage(
          query,
          "episode",
          vector,
          [set],
          async (path, off, len) => {
            if (path.includes("/centers-"))
              await new Promise((resolve) => setTimeout(resolve, delay));
            return source(path, off, len);
          },
          new SetCache(),
          Date.now() + 17_000,
        ).then((value) => {
          finished = true;
          return value;
        });
        await vi.advanceTimersByTimeAsync(16_000);
        assert.equal(finished, false);
        await vi.advanceTimersByTimeAsync(1_000);
        assert.equal(finished, true);
        const result = await pending;
        if (delay < 17_000)
          assert.ok(
            result?.meaning && "episodes" in result && result.episodes.some((x) => x.show === 2),
          );
        else assert.equal(result, undefined);
        await vi.advanceTimersByTimeAsync(2_000);
      }
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("a search over episodes", () => {
  it("shares the short-page cluster budget across all sets and preserves larger pages", async () => {
    const sets: EpisodeSet[] = [];
    for (let i = 0; i < 20; i++)
      sets.push(await publish("seed-" + String(i).padStart(2, "0"), [found([row(i + 1, 1)])]));
    for (const limit of [10, 20]) {
      let reads = 0;
      const result = await searchEpisodes(
        "unlisted",
        limit,
        Promise.resolve({ revision: MADE.revision, vector: vectorOf({ 9: 1 }) }),
        sets,
        (path, offset, length) => {
          if (path.includes("/works-")) reads++;
          return memoryRanges(objects)(path, offset, length);
        },
        new SetCache(),
      );
      assert.ok(result.meaning);
      assert.equal(reads, limit === 10 ? 12 : 20);
    }
  });

  it("weighs the episodes of all sets together", async () => {
    await publish("seed-00", [
      found([...FILLER, row(1, 1, { title: "Lighthouse grief", near: { 0: 1 } })]),
    ]);
    await publish("2026-12", [
      found([
        row(2, 1, { title: "Keepers", notes: "A lighthouse by the sea.", near: { 0: 1, 1: 1 } }),
        row(3, 1, { title: "Taxes", near: { 12: 1 } }),
      ]),
    ]);
    const got = await find("lighthouse", { 0: 1 });
    assert.equal(got.meaning, true);
    assert.deepEqual(
      got.episodes
        .slice(0, 2)
        .map(({ show, id, title, podcast, at }) => [show, id, title, podcast, at]),
      [
        [1, idOf(1), "Lighthouse grief", "Show 1", 1_798_000_001],
        [2, idOf(1), "Keepers", "Show 2", 1_798_000_001],
      ],
    );
    const words = await find("lighthouse");
    assert.equal(words.meaning, false);
    assert.deepEqual(new Set(words.episodes.map(({ show }) => show)), new Set([1, 2]));
    assert.equal((await find("lighthouse", { 0: 1 }, 1)).episodes.length, 1);
    assert.deepEqual((await find("zebra")).episodes, []);
  });

  it("leaves out what a newer set says is gone or changed", async () => {
    const old = [1, 2, 3].map((n) => row(1, n, { title: `Whales ${n}` }));
    await publish("seed-00", [found([...FILLER, ...old, row(2, 1, { title: "Whales too" })])]);
    assert.equal((await find("whales")).episodes.length, 4);
    // 1 was removed, 2 has another title now, and all of show 2 went.
    await publish("2026-11", [
      found(
        [row(1, 2, { title: "Dolphins" })],
        [episodeKey(1, idOf(1)), episodeKey(1, idOf(2)), episodeKey(2, "")],
      ),
    ]);
    assert.deepEqual(
      (await find("whales")).episodes.map(({ id }) => id),
      [idOf(3)],
    );
    assert.deepEqual(
      (await find("dolphins")).episodes.map(({ show, id }) => [show, id]),
      [[1, idOf(2)]],
    );
    // A month later it is back: its newest row counts.
    await publish("2026-12", [found([row(2, 1, { title: "Whales again" })])]);
    assert.deepEqual(
      new Set((await find("whales")).episodes.map(({ title }) => title)),
      new Set(["Whales 3", "Whales again"]),
    );
  });

  it("leaves out what a newer set without episodes says is gone", async () => {
    await publish("seed-00", [
      found([...FILLER, row(1, 1, { title: "Whales" }), row(2, 1, { title: "Whales too" })]),
    ]);
    await publish("2026-11", [found([row(3, 1, { title: "Whales" })])]);
    // The month's one episode went, and one of the seed's.
    await publish("2026-11", [
      found([row(3, 1, { title: "Whales" })]),
      found([], [episodeKey(1, idOf(1)), episodeKey(3, idOf(1))]),
    ]);
    await publish("2026-12", [found([row(4, 1, { title: "Whales" })])]);
    for (const near of [undefined, { 9: 1 }])
      assert.deepEqual(
        new Set(
          (await find("whales", near)).episodes
            .filter(({ show }) => show < 900)
            .map(({ show }) => show),
        ),
        new Set([2, 4]),
      );
  });

  it("reads on when the best matches are gone", async () => {
    const many = Array.from({ length: 300 }, (_, i) => row(1, i, { title: "Whales" }));
    // Shorter texts weigh more, so all of show 1 comes first.
    const last = row(2, 1, { title: "Whales and much else besides, told slowly" });
    await publish("seed-00", [found([...FILLER, ...many, last])]);
    await publish("2026-12", [found([row(3, 1, { title: "Taxes" })], [episodeKey(1, "")])]);
    for (const near of [undefined, { 0: 1 }]) {
      const { episodes } = await find("whales", near, 1);
      assert.deepEqual(
        episodes.map(({ show }) => show),
        [2],
      );
    }
    // The same four adjacent rows are fetched in one contiguous range.
    let reads = 0,
      bytes = 0;
    const [first] = (await publishedSets(bucket))?.sets ?? [];
    await searchEpisodes(
      "whales",
      1,
      Promise.resolve(undefined),
      [first as EpisodeSet],
      (path, offset, length) => {
        if (path.includes("/works-")) {
          reads++;
          bytes += length;
        }
        return memoryRanges(objects)(path, offset, length);
      },
      new SetCache(),
    );
    assert.equal(reads, 1);
    assert.ok(first);
    assert.equal(bytes, 4 * rowBytes(first.search.dims));
  });

  it("finds the shows nearest to a vector, past a damaged row, or says it compared none", async () => {
    const shows = [
      row(1, 0, { title: "Whale Hour", near: { 1: 1 } }),
      row(2, 0, { title: "Tea Hour", near: { 1: 1, 2: 0.3 } }),
    ];
    const set = await publish(SHOWS_SET, [found([...shows, ...FILLER])]);
    const read = memoryRanges(objects);
    /** The nearest, with what the bucket answers changed. */
    const near = (most: number, change: (path: string, bytes: Uint8Array) => Uint8Array) =>
      nearPodcasts(
        { revision: MADE.revision, vector: vectorOf({ 1: 1 }) },
        most,
        set,
        async (path, offset, length) =>
          change(path, Uint8Array.from(await read(path, offset, length))),
        new SetCache(),
      );
    const both = await near(5, (_, bytes) => bytes);
    assert.deepEqual(
      both?.map(({ show }) => show),
      [1, 2],
    );
    const damaged = await near(1, (_, bytes) => {
      const at = Buffer.from(bytes).indexOf("Whale Hour");
      // The title's length is 20 bytes into a row, its text after the vector.
      return at < 0 ? bytes : bytes.with(at - (32 + set.search.dims) + 20, 255);
    });
    assert.deepEqual(damaged, both.slice(1));
    // Without centers nothing was compared, which is not the same as nothing alike.
    const none = await near(5, (path, bytes) =>
      path.includes("centers") ? bytes.fill(255) : bytes,
    );
    assert.equal(none, undefined);
  });

  it("puts the show titled as the search first, however common its words", async () => {
    const notes = `Money and trade, ${"told at length, ".repeat(60)}`;
    const shows = [
      // More hold the word than a set lists.
      ...Array.from({ length: 1200 }, (_, i) =>
        row(100 + i, 0, { title: `Business ${i}`, near: { 1: 1, [8 + (i % 8)]: 0.2 } }),
      ),
      row(1, 0, { title: "The Business", notes, near: { 5: 1 } }),
    ];
    const set = await publish(SHOWS_SET, [found([...shows, ...FILLER])]);
    const first = async (text: string, near?: Readonly<Record<number, number>>) => {
      const { podcasts } = await searchPodcasts(
        text,
        3,
        Promise.resolve(near && { revision: MADE.revision, vector: vectorOf(near) }),
        set,
        memoryRanges(objects),
        new SetCache(),
      );
      return podcasts[0];
    };
    for (const near of [undefined, { 1: 1 }])
      for (const text of ["The Business", "business", " the BUSINESS! "])
        assert.deepEqual(await first(text, near), { show: 1, title: "The Business", score: 1 });
    assert.notEqual((await first("a business hour", { 1: 1 }))?.show, 1);
    // Of the episodes only the best ones' titles are compared, and this one is none.
    await publish("seed-00", [found([...shows, ...FILLER])]);
    assert.notEqual((await find("business", { 1: 1 })).episodes[0]?.show, 1);
    // Named with its article it is, since no other holds the word.
    const [named] = (await find("The Business", { 1: 1 })).episodes;
    assert.deepEqual([named?.show, named?.score], [1, 1]);
  });

  it("lets three shows of one title lead, the one spelled as the search first", async () => {
    const shows = [
      ...[1, 2, 3, 4].map((n) => row(n, 0, { title: "Crime", near: { 5: 1 } })),
      row(5, 0, { title: "The Crime", notes: "Told slowly. ".repeat(20), near: { 6: 1 } }),
      row(6, 0, { title: "Criminal cases", notes: "Crime, told weekly.", near: { 1: 1 } }),
      row(7, 0, { title: "Crimes", near: { 6: 1 } }),
    ];
    const set = await publish(SHOWS_SET, [found([...shows, ...FILLER])]);
    const search = async (text: string) =>
      (
        await searchPodcasts(
          text,
          7,
          Promise.resolve({ revision: MADE.revision, vector: vectorOf({ 1: 1 }) }),
          set,
          memoryRanges(objects),
          new SetCache(),
        )
      ).podcasts;
    const crime = await search("crime");
    assert.deepEqual(
      crime.slice(0, 4).map(({ title, score }) => [title, score === 1]),
      [
        ["Crime", true],
        ["Crime", true],
        ["Crime", true],
        ["Crime", false],
      ],
    );
    assert.deepEqual(new Set(crime.map(({ show }) => show)), new Set([1, 2, 3, 4, 5, 6, 7]));
    assert.equal((await search("The crime"))[0]?.title, "The Crime");
    // However few are wanted, and by words alone.
    const { podcasts } = await searchPodcasts(
      "the crime",
      1,
      Promise.resolve(undefined),
      set,
      memoryRanges(objects),
      new SetCache(),
    );
    assert.deepEqual(
      podcasts.map(({ show }) => show),
      [5],
    );
    assert.equal((await search("crimes"))[0]?.title, "Crimes");
  });

  it("weighs other shows as before when dozens share the title", async () => {
    const notes = "Told slowly. ".repeat(40);
    const same = Array.from({ length: 40 }, (_, i) => row(100 + i, 0, { title: "Crime", notes }));
    const better = row(1, 0, { title: "Crime, crime, crime" });
    const set = await publish(SHOWS_SET, [found([...same, better, ...FILLER])]);
    const { podcasts } = await searchPodcasts(
      "crime",
      5,
      Promise.resolve(undefined),
      set,
      memoryRanges(objects),
      new SetCache(),
    );
    assert.deepEqual(
      podcasts.map(({ title, score }) => [title, score === 1]),
      [
        ["Crime", true],
        ["Crime", true],
        ["Crime", true],
        ["Crime, crime, crime", false],
        ["Crime", false],
      ],
    );
  });

  it("lets no episode that is gone take the place of one with the same title", async () => {
    const old = [1, 2, 3].map((n) => row(1, n, { title: "Crime", near: { 1: 1 } }));
    const live = row(2, 1, {
      title: "Crime",
      notes: "Told slowly. ".repeat(20),
      near: { 1: 1, 2: 1 },
    });
    const other = row(3, 1, { title: "Crime and others", near: { 1: 1 } });
    await publish("seed-00", [found([...FILLER, ...old, live, other])]);
    await publish("2026-12", [found([row(4, 1, { title: "Taxes" })], [episodeKey(1, "")])]);
    const [first] = (await find("crime", { 1: 1 })).episodes;
    assert.deepEqual([first?.show, first?.score], [2, 1]);
  });

  it("tells a long title from one that starts like it", async () => {
    // The row holds 160 bytes of it, up to "news".
    const start = `${"whale ".repeat(26)}news`;
    const long = row(1, 1, { title: `${start} extra`, near: { 5: 1 } });
    const other = row(2, 1, { title: "Whale news", near: { 1: 1 } });
    await publish("seed-00", [found([...FILLER, long, other])]);
    const [whole] = (await find(`${start} extra`, { 1: 1 })).episodes;
    assert.deepEqual([whole?.show, whole?.score], [1, 1]);
    assert.ok((await find(start, { 1: 1 })).episodes.every(({ score }) => score < 1));
  });

  it("answers no episode twice", async () => {
    await publish("seed-00", [found([...FILLER, row(1, 1, { title: "Whales" })])]);
    await publish("2026-12", [found([row(1, 1, { title: "Whales" })])]);
    assert.equal(
      (await find("whales", { 9: 1 }, 50)).episodes.filter((e) => e.show === 1).length,
      1,
    );
  });

  it("compares a set another model made by words only", async () => {
    await publish("seed-00", [
      found([...FILLER, row(1, 1, { title: "Old whales", near: { 0: 1 } })], [], {
        ...MADE,
        revision: "f".repeat(32),
      }),
    ]);
    await publish("2026-12", [
      found([row(2, 1, { title: "Orcas", near: { 0: 1 } }), ...FILLER.slice(0, 20)]),
    ]);
    const got = await find("whales", { 0: 1 });
    assert.equal(got.meaning, true);
    const scores = new Map(got.episodes.map(({ show, score }) => [show, score]));
    // A third of a score is meaning, which the old set has none of.
    const alone = (await find("whales")).episodes[0]?.score ?? 0;
    assert.ok(Math.abs((scores.get(1) ?? 0) - 0.65 * alone) < 0.002);
    assert.ok(scores.has(2));
  });

  it("cuts long titles, and has a date or none", async () => {
    const long = "é".repeat(300);
    await publish("seed-00", [
      found([
        row(1, 1, { title: `whales ${long}`, show: long }),
        JSON.stringify({
          ...(JSON.parse(row(1, 2, { title: "whales" })) as object),
          at: undefined,
        }),
      ]),
    ]);
    const [first, second] = (await find("whales")).episodes.toSorted((a, b) =>
      a.id.localeCompare(b.id),
    );
    assert.ok(first !== undefined && second !== undefined);
    assert.equal(first.at, 1_798_000_001);
    assert.match(first.title, /^whales é{70,}$/);
    assert.match(first.podcast, /^é{20,}\ufffd?$/);
    assert.ok(!("at" in second));
  });

  it("reads a set's centers and gone keys once, and again after a failure", async () => {
    await publish("seed-00", [found([...FILLER, row(1, 1, { title: "Whales" })])]);
    const sets = (await publishedSets(bucket))?.sets ?? [];
    const cache = new SetCache();
    let failing = true;
    let reads = 0;
    const read: ReturnType<typeof memoryRanges> = async (path, offset, length) => {
      if (path.includes("/centers-")) {
        reads++;
        if (failing) throw new Error("no answer");
      }
      return memoryRanges(objects)(path, offset, length);
    };
    const lexical = await searchEpisodes(
      "whales",
      5,
      Promise.resolve(undefined),
      sets,
      read,
      cache,
    );
    assert.equal(lexical.meaning, false);
    assert.equal(reads, 0);
    const search = (): Promise<FoundEpisodes> =>
      searchEpisodes(
        "whales",
        5,
        Promise.resolve({ revision: MADE.revision, vector: vectorOf({ 0: 1 }) }),
        sets,
        read,
        cache,
      );
    await assert.rejects(search(), /no answer/);
    failing = false;
    await search();
    await search();
    assert.equal(reads, 2);
  });
});

describe("what a search for podcasts counts", () => {
  /**
   * A show as showRow writes it.
   *
   * @param n - Its number.
   * @param title - Its title.
   * @param over - What else it says.
   * @param near - Its vector, by dimension.
   * @returns A line of JSON.
   */
  const show = (
    n: number,
    title: string,
    over: Partial<ShowText> = {},
    near: Readonly<Record<number, number>> = { 9: 1 },
  ): string => {
    const { vector } = quantize([...vectorOf(near)]);
    return showRow(
      { id: "0".repeat(32), show: n, title, text: title, words: "", ...over },
      Buffer.from(vector.buffer).toString("base64"),
    );
  };

  /**
   * Builds a set of shows and searches it.
   *
   * @param rows - The shows.
   * @param name - The set.
   * @param abouts - What the episodes' sets say.
   * @returns Searches it: the shows' numbers and scores, best first.
   */
  const shows = async (
    rows: readonly string[],
    name = SHOWS_SET,
    abouts: readonly string[] = [],
  ) => {
    const all = [...rows, ...Array.from({ length: 60 }, (_, i) => show(900 + i, `Filler ${i}`))];
    const set = await publish(name, [found(all)], "g1", abouts);
    const read = memoryRanges(objects);
    const search = async (
      text: string,
      near?: Readonly<Record<number, number>>,
    ): Promise<[number, number][]> => {
      const vector = near && { revision: MADE.revision, vector: vectorOf(near) };
      const asked = Promise.resolve(vector);
      const got = await searchPodcasts(text, 10, asked, set, read, new SetCache());
      return got.podcasts.map(({ show, score }) => [show, score]);
    };
    return { set, read, search };
  };

  it("bounds short show searches even when every row belongs to the nearest cluster", async () => {
    const { set, read } = await shows(
      Array.from({ length: 2050 }, (_, i) => show(2000 + i, "Radio " + String(i))),
    );
    for (const limit of [10, 11]) {
      let bytes = 0;
      const found = await searchPodcasts(
        "unlisted",
        limit,
        Promise.resolve({ revision: MADE.revision, vector: vectorOf({ 9: 1 }) }),
        set,
        (path, offset, length) => {
          if (path.includes("/works-")) bytes += length;
          return read(path, offset, length);
        },
        new SetCache(),
      );
      assert.ok(found.meaning);
      assert.equal(bytes, (limit === 10 ? 2048 : 2110) * rowBytes(set.search.dims));
    }
  });

  it("can rebuild shows from pending version 1 texts and rows already missing notes", async () => {
    const { vector } = quantize([...vectorOf({ 1: 1 })]);
    const legacy = showRow(
      { id: "0".repeat(32), show: 1, title: "Seas", text: "Seas\u001fSeashore" },
      Buffer.from(vector.buffer).toString("base64"),
    );
    const { notes: _notes, ...damaged } = JSON.parse(show(2, "Mountains")) as EmbeddedEpisode;
    const { search } = await shows([legacy, JSON.stringify(damaged)]);
    assert.equal((await search("seashore"))[0]?.[0], 1);
    assert.equal((await search("mountains"))[0]?.[0], 2);
  });

  it("finds words in text without spaces, and only the ones asked for", async () => {
    const { search } = await shows([
      show(1, "毎日の歴史", { words: "日本の歴史を語る番組です。" }),
      show(2, "料理の時間", { words: "毎日の料理を語る番組です。" }),
      show(3, "นิทานก่อนนอน"),
    ]);
    const [first] = await search("日本の歴史");
    assert.equal(first?.[0], 1);
    assert.deepEqual(
      (await search("料理")).map(([n]) => n),
      [2],
    );
    assert.deepEqual(
      (await search("นิทาน")).map(([n]) => n),
      [3],
    );
  });

  it("tells a name from a text with both words, and counts it more in a name", async () => {
    const { search } = await shows([
      show(1, "Evening Talk", { words: "Ann met Lee. Later Lee and Ann talk of Lee, and Ann." }),
      show(2, "Morning Talk", { words: "In the studio is Ann B. Lee with the news of the day." }),
      show(3, "Night Talk", { author: "Ann Lee", words: "The news of the day, at night." }),
    ]);
    assert.deepEqual(
      (await search("ann lee")).map(([n]) => n),
      [3, 2, 1],
    );
  });

  it("finds a show by the hosts its feed names, as the newest set says", async () => {
    const line = (hosts: string[]): string =>
      `${JSON.stringify({ show: 1, hosts, recommends: [], episodes: 0 })}\n`;
    const { search } = await shows([show(1, "Evening Talk"), show(2, "Morning Talk")], SHOWS_SET, [
      line(["Old Host"]),
      line(["Zoe Quill"]),
    ]);
    assert.deepEqual(
      (await search("zoe quill")).map(([n]) => n),
      [1],
    );
    assert.deepEqual(await search("old host"), []);
  });

  it("puts shows in the search's language ahead, by its words or by what it finds", async () => {
    const alike = [
      show(1, "Historia uno", { language: "en-US" }, { 1: 1 }),
      show(2, "Historia dos", { language: "es" }, { 1: 1 }),
      show(3, "Historia dos", { language: "" }, { 1: 1 }),
    ];
    const { search } = await shows(alike);
    const scores = new Map(await search("una historia para los reyes", { 1: 1 }));
    assert.ok(Math.abs((scores.get(2) ?? 0) - (scores.get(1) ?? 0) - 0.1) < 0.002);
    assert.equal(scores.get(3), scores.get(1));
    // "historia" alone could be of several languages, and so are the shows it finds.
    const alone = new Map(await search("historia", { 1: 1 }));
    assert.equal(alone.get(2), alone.get(1));
    const { search: again } = await shows([
      ...Array.from({ length: 5 }, (_, i) => show(10 + i, `Kissa ${i}`, { language: "fi" })),
      show(20, "Kissa 5", { language: "en" }),
    ]);
    const cats = new Map(await again("kissa"));
    assert.ok(Math.abs((cats.get(10) ?? 0) - (cats.get(20) ?? 0) - 0.1) < 0.002);
  });

  it("puts a show others recommend a little ahead", async () => {
    const guid = "11111111-0000-5000-8000-000000000000";
    const rows = [
      show(1, "Tide one"),
      show(2, "Tide two", { guid, feed: "https://a.example/two.xml" }),
      ...Array.from({ length: 30 }, (_, i) => show(100 + i, `Reef ${i}`)),
    ];
    const about = Array.from({ length: 30 }, (_, i) =>
      JSON.stringify({ show: 100 + i, recommends: i % 2 ? [guid] : ["a.example/two.xml"] }),
    );
    const { search } = await shows(rows, SHOWS_SET, [`${about.join("\n")}\n`]);
    const scores = new Map(await search("tide"));
    assert.ok(Math.abs((scores.get(2) ?? 0) - (scores.get(1) ?? 0) - 0.05) < 0.002);
  });

  it("goes by meaning more in a long search", async () => {
    const { search } = await shows([
      show(1, "Whales", {}, { 5: 1 }),
      show(2, "Something else", {}, { 1: 1 }),
    ]);
    assert.equal((await search("whales", { 1: 1 }))[0]?.[0], 1);
    const [first] = await search("whales or another animal that lives deep under water", { 1: 1 });
    assert.equal(first?.[0], 2);
  });

  it("counts every episode equally across sets while preserving legacy summaries", async () => {
    const summary = (...dimensions: number[]): string => {
      const about = new AboutShows();
      for (const dim of dimensions) about.count(7, Int8Array.from(vectorOf({ [dim]: 1 })));
      return [...about.lines()].join("");
    };
    const total = async (...files: string[]) =>
      (
        await knownShows(
          (async function* () {
            yield* files;
          })(),
        )
      ).get(7)?.middle;
    assert.deepEqual(await total(summary(0, 1, 2)), await total(summary(0, 1), summary(2)));
    assert.deepEqual(
      (await total(summary(0, 1), summary(2)))?.slice(0, 3),
      Float32Array.of(1, 1, 1),
    );
    const legacy = (episodes: number, direction: Float32Array) =>
      JSON.stringify({
        show: 7,
        episodes,
        middle: Buffer.from(direction.buffer).toString("base64"),
      });
    const old = legacy(2, vectorOf({ 0: 1, 1: 1 }));
    const single = legacy(1, vectorOf({ 2: 1 }));
    assert.deepEqual(await total(old), vectorOf({ 0: 1, 1: 1 }));
    assert.deepEqual(await total(summary(0, 1), single), await total(summary(0, 1, 2)));
    assert.deepEqual(
      legacyRecounts([
        [0, old],
        [1, '{"show":7,"episodes":0}'],
      ]),
      new Set(),
    );
    assert.deepEqual(
      legacyRecounts([
        [0, single],
        [1, summary(0, 1)],
      ]),
      new Set(),
    );
    assert.deepEqual(
      legacyRecounts([
        [0, old],
        [1, single],
        [2, old],
      ]),
      new Set([0, 2]),
    );
    assert.deepEqual(
      legacyRecounts([
        [0, summary(0, 1)],
        [1, old],
      ]),
      new Set([1]),
    );
    await assert.rejects(total(old, summary(2)), /recount legacy/);
    await assert.rejects(total(summary(2), old), /recount legacy/);
    await assert.rejects(total(single, legacy(1, Float32Array.of(1))), /incompatible/);
  });

  it("compares shows by the middle of their episodes", async () => {
    const line = (n: number, near: Readonly<Record<number, number>>, episodes = 5): string => {
      const about = new AboutShows();
      for (let i = 0; i < episodes; i++) about.count(n, Int8Array.from(vectorOf(near)));
      return [...about.lines()].join("");
    };
    const { set, read } = await shows(
      [show(1, "One", {}, { 0: 1 }), show(2, "Two", {}, { 0: 1 }), show(3, "Three", {}, { 1: 1 })],
      ALIKE_SET,
      [line(1, { 2: 1 }, 1) + line(2, { 3: 1 }), line(1, { 4: 1 }, 9) + line(3, { 4: 1 })],
    );
    const vector = await showVector(1, set, read);
    assert.ok(vector !== undefined);
    const { 0: own = 0, 2: old = 0, 4: most = 0 } = vector.vector;
    assert.ok(most > own && own > old && old > 0, [...vector.vector].join());
    const near = await nearPodcasts(vector, 3, set, read, new SetCache());
    assert.deepEqual(
      near?.slice(0, 2).map(({ show }) => show),
      [1, 3],
    );
    assert.equal(await showVector(77, set, read), undefined);
    assert.equal(
      await showVector(1, { ...set, search: { ...set.search, works: 0 } }, read),
      undefined,
    );
  });
});

describe("building a set", () => {
  /**
   * Builds from some files.
   *
   * @param texts - The files.
   * @param name - The set's name.
   * @returns The set.
   */
  const build = (texts: string[], name = "2026-12"): Promise<EpisodeSet | undefined> =>
    buildEpisodeSet(
      name,
      "g1",
      async function* () {
        yield* texts;
      },
      () => undefined,
    );

  it("takes each episode's last row and drops those that went", async () => {
    const set = await build([
      found([row(1, 1), row(1, 2), row(2, 1), row(3, 1)]),
      found([row(1, 1)], [episodeKey(1, idOf(1)), episodeKey(2, "")]),
      found([], [episodeKey(1, idOf(2))]),
    ]);
    assert.equal(set?.search.works, 2);
    assert.equal(set.gone, 3);
  });

  it("makes nothing of no episodes, and names nothing gone in the seed", async () => {
    assert.equal(await build([]), undefined);
    assert.equal((await build([found([row(1, 1)], [episodeKey(1, "")])], "seed-03"))?.gone, 0);
  });

  it("still names what is gone when no episode is left", async () => {
    for (const texts of [
      [found([], [episodeKey(1, "")])],
      [found([row(1, 1)]), found([], [episodeKey(1, "")])],
    ]) {
      const set = await build(texts);
      assert.deepEqual([set?.search.works, set?.gone], [0, 1]);
      assert.deepEqual(
        setPieces(set as EpisodeSet).map(({ size }) => size),
        [8],
      );
    }
    const shows = await build([found([row(1, 1)]), found([], [episodeKey(1, idOf(1))])], SHOWS_SET);
    assert.deepEqual([shows?.search.works, shows?.gone], [0, 0]);
    const nothing = searchPodcasts(
      "whales",
      5,
      Promise.resolve(undefined),
      shows as EpisodeSet,
      memoryRanges(objects),
      new SetCache(),
    );
    assert.deepEqual(await nothing, { podcasts: [], meaning: false });
    const none = { revision: MADE.revision, vector: vectorOf({ 0: 1 }) };
    const like = nearPodcasts(none, 5, shows as EpisodeSet, memoryRanges(objects), new SetCache());
    assert.deepEqual(await like, []);
    const unnamed = found([row(1, 1)], [], {} as typeof MADE);
    await assert.rejects(build([unnamed]), /which model/);
  });

  it("refuses vectors of two models or sizes, and a name that is none", async () => {
    const other = { ...MADE, revision: "f".repeat(32) };
    await assert.rejects(build([found([row(1, 1)]), found([row(1, 2)], [], other)]), /two models/);
    const short = JSON.stringify({ ...(JSON.parse(row(1, 2)) as object), vector: "AAAA" });
    await assert.rejects(build([found([row(1, 1), short])]), /another size/);
    await assert.rejects(build([found([row(1, 1)])], "2026-13"), /no name/);
  });

  it("orders files by hour, part, round and piece as numbers", () => {
    const at = (name: string): string => `podcasts/found/2026-12/${name}.jsonl.gz`;
    assert.deepEqual(
      foundOrder([at("10-00-0-0"), at("9-0a-0-10"), at("9-0a-0-2"), at("9-09-1-0"), "x"]),
      [at("9-09-1-0"), at("9-0a-0-2"), at("9-0a-0-10"), at("10-00-0-0")],
    );
  });
});

describe("the files of the sets", () => {
  it("recounts split rows and rejects incomplete or oversized inputs", async () => {
    const set = await publish("seed-00", [found([row(1, 1), row(1, 2), row(2, 1)])]);
    const bytes = objects.get(setPiecePath(set, "works", 0));
    assert.ok(bytes);
    const newer = [new GoneKeys(writeGone([episodeKey(1, idOf(1)), episodeKey(2, "")]))];
    const recount = async (input: Uint8Array): Promise<string[]> => {
      async function* chunks(): AsyncGenerator<Uint8Array> {
        for (let i = 0; i < input.length; i += 83) yield input.subarray(i, i + 83);
      }
      const lines = [];
      for await (const line of visibleAbout(set.search, chunks(), newer)) lines.push(line);
      return lines;
    };
    const lines = await recount(bytes);
    assert.equal(lines.length, 1);
    assert.match(lines[0] ?? "", /"show":1,"episodes":1/);
    await assert.rejects(recount(bytes.subarray(1)), /incomplete/);
    await assert.rejects(recount(Buffer.concat([bytes, bytes])), /more episode rows/);
  });

  it("are read across pieces", async () => {
    const set = await publish("2026-12", [found([row(1, 1)])]);
    const at = (path: string, i: number): number =>
      (Number(/-(\d{3})\.bin$/.exec(path)?.[1]) * 7 + i) % 251;
    const read = async (path: string, offset: number, length: number): Promise<Uint8Array> =>
      Uint8Array.from({ length }, (_, i) => at(path, offset + i));
    const got = await readSetFile(set, read, "works", 2 * SET_PIECE - 3, 6);
    const one = setPiecePath(set, "works", 1);
    const two = setPiecePath(set, "works", 2);
    assert.deepEqual(
      [...got],
      [-3, -2, -1].map((i) => at(one, SET_PIECE + i)).concat([0, 1, 2].map((i) => at(two, i))),
    );
    assert.equal((await readSetFile(set, read, "gone", 0, 0)).length, 0);
  });

  it("have a manifest that keeps a replaced set's files for one more build", async () => {
    const set = await publish("2026-12", [found([row(1, 1)])], "2026-12-29");
    const again = { ...set, search: { ...set.search, generation: "2026-12-30" } };
    const third = { ...set, search: { ...set.search, generation: "2026-12-31" } };
    const first = withSets(undefined, [set]);
    const second = withSets(first.sets, [again]);
    assert.deepEqual([first.expired, second.expired], [[], []]);
    assert.deepEqual(second.sets.retired, [set]);
    const last = withSets(second.sets, [third]);
    assert.deepEqual(
      last.expired,
      setPieces(set).map(({ path }) => path),
    );
    assert.deepEqual(last.sets.sets, [third]);
    // The same build once more deletes nothing that is live.
    const live = new Set(setPieces(third).map(({ path }) => path));
    assert.ok(withSets(last.sets, [third]).expired.every((path) => !live.has(path)));
    const read = (value: unknown): unknown => parseEpisodeSets(value);
    const bytes = JSON.parse(new TextDecoder().decode(episodeSetsBytes(last.sets))) as {
      sets: unknown[];
    };
    assert.deepEqual(read(bytes), last.sets);
    for (const bad of [
      null,
      [],
      { ...bytes, version: 1 },
      { ...bytes, sets: {} },
      { ...bytes, sets: [...bytes.sets, ...bytes.sets] },
      { ...bytes, sets: [1] },
      { ...bytes, retired: ["x"] },
      { ...bytes, sets: Array.from({ length: MAX_SETS + 1 }, () => bytes.sets[0]) },
    ])
      assert.equal(read(bad), undefined);
  });

  it("find a gone key or its show", () => {
    const gone = new GoneKeys(
      writeGone([episodeKey(7, idOf(1)), episodeKey(8, ""), episodeKey(8, "")]),
    );
    assert.ok(gone.has(episodeKey(7, idOf(1))));
    assert.ok(gone.has(episodeKey(8, idOf(5))));
    assert.ok(!gone.has(episodeKey(7, idOf(2))));
    assert.ok(!new GoneKeys(new Uint8Array(0)).has(episodeKey(7, idOf(1))));
  });
});

describe("the daily build", () => {
  const DAY = "2026-12-29";
  const folder = mkdtempSync(join(tmpdir(), "episode-job-"));
  /** Serves the bucket's rows as the Worker does. */
  let outside: Server;
  /** Its address. */
  let origin = "";

  beforeAll(async () => {
    outside = createServer((request, response) => {
      void serveFound(new Request(CATALOG_ORIGIN + (request.url ?? "")), bucket).then(
        async (answer) => {
          response.writeHead(answer.status).end(new Uint8Array(await answer.arrayBuffer()));
        },
      );
    });
    await new Promise<void>((resolve) => outside.listen(0, "127.0.0.1", resolve));
    origin = `http://127.0.0.1:${(outside.address() as AddressInfo).port}`;
  });

  afterAll(() => {
    outside.close();
    rmSync(folder, { recursive: true, force: true });
  });

  /**
   * Runs the job's server for one build and steps the object over it.
   *
   * @param name - A folder of its own.
   * @param sets - The sets to build.
   * @returns Where the run ended.
   */
  async function run(name: string, sets = ["2026-12"]): Promise<EpisodeState> {
    const work = join(folder, name);
    const server = jobServer({
      parse: parseEpisodeStart,
      run: (start) =>
        episodeSteps((script, args) => runScript(512, script, args), work, start, origin, 1),
      out: join(work, "out"),
      serves: isEpisodeOutput,
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const job = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    try {
      await fetch(`${job}/start`, {
        method: "POST",
        body: JSON.stringify({ generation: DAY, sets }),
      });
      const deps: PodcastDeps = { get: (path) => fetch(`${job}${path}`), bucket };
      let state: EpisodeState = { phase: "running", generation: DAY };
      while (state.phase === "running" || state.phase === "copying") {
        state = await episodeTick(state, deps);
        if (state.phase === "running") await new Promise((resolve) => setTimeout(resolve, 50));
      }
      return state;
    } finally {
      server.close();
    }
  }

  it("publishes the month's episodes, and searches find them", async () => {
    await publish("seed-00", [found(FILLER)]);
    const at = (name: string): string => `podcasts/found/2026-12/${name}.jsonl.gz`;
    objects.set(
      at("496001-00-0-0"),
      gzipSync(found([row(1, 1, { title: "Whales" }), row(1, 2, { title: "Squid" })])),
    );
    objects.set(at("496002-00-0-0"), gzipSync(found([], [episodeKey(1, idOf(2))])));
    objects.set(
      "podcasts/found/2026-11/1-00-0-0.jsonl.gz",
      gzipSync(found([row(5, 1, { title: "Whales" })])),
    );
    const state = await run("good");
    assert.equal(state.phase, "published");
    assert.deepEqual(
      (await publishedSets(bucket))?.sets.map(({ name }) => name),
      ["seed-00", "2026-12"],
    );
    assert.deepEqual(
      (await find("whales")).episodes.map(({ show }) => show),
      [1],
    );
    assert.deepEqual((await find("squid")).episodes, []);
    assert.ok(!objects.has(MADE_KEY));
    // Done again it changes nothing.
    assert.equal((await run("again")).phase, "published");
  });

  it("puts an emptied month in place of the live one", async () => {
    await publish("seed-00", [found([...FILLER, row(2, 1, { title: "Whales" })])]);
    await publish("2026-12", [found([row(1, 1, { title: "Whales" })])], "2026-12-28");
    const at = (name: string): string => `podcasts/found/2026-12/${name}.jsonl.gz`;
    objects.set(at("496001-00-0-0"), gzipSync(found([row(1, 1, { title: "Whales" })])));
    const gone = [episodeKey(1, idOf(1)), episodeKey(2, idOf(1))];
    objects.set(at("496002-00-0-0"), gzipSync(found([], gone)));
    assert.equal((await run("emptied")).phase, "published");
    const live = (await publishedSets(bucket))?.sets.at(-1);
    assert.deepEqual([live?.name, live?.search.works, live?.gone], ["2026-12", 0, 2]);
    assert.deepEqual((await find("whales")).episodes, []);
  });

  it("fails without episodes or without the catalog, and leaves what is live", async () => {
    await publish("seed-00", [found(FILLER)]);
    const before = objects.get(EPISODE_SETS_KEY);
    assert.deepEqual(await run("empty"), {
      phase: "failed",
      generation: DAY,
      error: "the build step failed",
    });
    const broken = await episodeSteps(
      () => Promise.resolve(),
      folder,
      { generation: DAY, sets: ["2026-12"] },
      `${origin}/no`,
      1,
    );
    assert.equal(broken, "episodes");
    assert.deepEqual(objects.get(EPISODE_SETS_KEY), before);
  });

  it("publishes nothing that is not what it says", async () => {
    const set = await publish("2026-12", [found([row(1, 1)])], DAY);
    const pieces = new Map(setPieces(set).map(({ path }) => [path, objects.get(path)]));
    const copying: EpisodeState = { phase: "copying", generation: DAY, next: 0 };
    const deps = (over: object = {}, files = pieces): PodcastDeps => ({
      bucket,
      get: async (path) => {
        if (path === `/out/${MADE_KEY}`)
          return Response.json([{ ...(versioned(set) as object), ...over }]);
        const bytes = files.get(path.slice("/out/".length));
        return bytes === undefined
          ? new Response(null, { status: 404 })
          : new Response(new Uint8Array(bytes));
      },
    });
    const tick = async (own: PodcastDeps): Promise<string> => {
      const state = await episodeTick(copying, own);
      return state.phase === "failed" ? state.error : state.phase;
    };
    assert.equal(await tick(deps()), "published");
    assert.equal(await tick(deps({ name: "2026-11" })), "the job wrote malformed sets");
    objects.delete(EPISODE_SETS_KEY);
    assert.match(await tick(deps({}, new Map())), /did not serve/);
    const [first = ""] = pieces.keys();
    assert.match(
      await tick(deps({}, new Map([...pieces, [first, new Uint8Array(3)]]))),
      /another size/,
    );
    assert.equal(objects.has(EPISODE_SETS_KEY), false);
    assert.equal(await tick(deps()), "published");
    const newer = { ...set, search: { ...set.search, generation: "2026-12-30" } };
    objects.set(EPISODE_SETS_KEY, episodeSetsBytes({ sets: [newer], retired: [] }));
    assert.match(await tick(deps()), /newer/);
    const full = Array.from({ length: MAX_SETS }, (_, i) => ({
      ...set,
      name: `seed-${String(i).padStart(2, "0")}`,
    }));
    objects.set(EPISODE_SETS_KEY, episodeSetsBytes({ sets: full, retired: [] }));
    assert.match(await tick(deps()), /too many sets/);
    objects.set(EPISODE_SETS_KEY, new TextEncoder().encode("{}"));
    await assert.rejects(tick(deps()), /malformed/);
  });

  it("builds the shows' set beside the month's", async () => {
    const show = (n: number, title: string): string => {
      const { vector } = quantize([...vectorOf({ [n]: 1 })]);
      const text = `${title}\u001fAbout ${title.toLowerCase()} and the sea.`;
      const words = `About ${title.toLowerCase()} and the sea.`;
      return showRow(
        { id: "0".repeat(32), show: n, title, text, words },
        Buffer.from(vector.buffer).toString("base64"),
      );
    };
    const at = (name: string): string => `podcasts/found/${name}.jsonl.gz`;
    objects.set(at("2026-12/496001-00-0-0"), gzipSync(found([row(1, 1, { title: "Whales" })])));
    const shows = [show(1, "Whale Hour"), show(2, "Tax Hour"), show(3, "Old Hour")];
    objects.set(at("shows/1-ff-0-0"), gzipSync(found(shows)));
    objects.set(at("shows/496002-ff-0-0"), gzipSync(found([], [showKey(3)])));
    objects.set(at("shows/496002-ff-1-0"), gzipSync(found([show(2, "Tea Hour")])));
    // The seed says who hosts a show, and the month what its episodes are about.
    const told = JSON.parse(found([row(2, 1, { near: { 6: 1 } })]).split("\n")[0] ?? "") as object;
    const facts = { ...told, shows: [{ show: 2, hosts: ["Zoe Quill"], recommends: [] }] };
    await publish("seed-00", [`${JSON.stringify(facts)}\n${row(2, 1, { near: { 6: 1 } })}\n`]);
    const due = ["2026-12", SHOWS_SET, ALIKE_SET];
    assert.equal((await run("both", due)).phase, "published");
    const live = await publishedSets(bucket);
    const set = live?.sets.find(({ name }) => name === SHOWS_SET);
    assert.ok(live !== undefined && set !== undefined);
    assert.deepEqual(
      live.sets.map(({ name }) => name),
      ["seed-00", ...due],
    );
    const alike = live.sets.find(({ name }) => name === ALIKE_SET);
    assert.ok(alike !== undefined);
    const tea = await showVector(2, alike, memoryRanges(objects));
    assert.ok((tea?.vector[6] ?? 0) > (tea?.vector[2] ?? 1) && (tea?.vector[2] ?? 0) > 0);
    const whale = await showVector(1, alike, memoryRanges(objects));
    assert.ok((whale?.vector[9] ?? 0) > (whale?.vector[1] ?? 1));
    const search = (text: string, near?: Readonly<Record<number, number>>) =>
      searchPodcasts(
        text,
        5,
        Promise.resolve(near && { revision: MADE.revision, vector: vectorOf(near) }),
        set,
        memoryRanges(objects),
        new SetCache(),
      );
    const { podcasts, meaning } = await search("whale sea", { 1: 1 });
    assert.equal(meaning, true);
    assert.deepEqual([podcasts[0]?.show, podcasts[0]?.title], [1, "Whale Hour"]);
    assert.deepEqual(
      (await search("zoe quill")).podcasts.map(({ show }) => show),
      [2],
    );
    const all = await search("hour");
    assert.deepEqual(
      new Map(all.podcasts.map(({ show, title }) => [show, title])),
      new Map([
        [1, "Whale Hour"],
        [2, "Tea Hour"],
      ]),
    );
    // Nothing of the shows changed since, and the month's is of today.
    const rows = [...objects.keys()].filter((key) => key.startsWith("podcasts/found/shows/"));
    const newest = at(`shows/${Date.UTC(2026, 11, 30) / 3_600_000}-ff-0-0`);
    assert.deepEqual(setsDue(DAY, live, ["2026-12"], [...rows, newest]), []);
    // An episode-only build changes the shows' vectors and facts.
    assert.deepEqual(setsDue("2026-12-31", live, ["2026-12"], rows), due);
    assert.deepEqual(setsDue("2026-12-31", live, [], rows), []);
    // Even a late retry from an old export can change a show's rows.
    assert.deepEqual(setsDue("2026-12-31", live, [], [...rows, at("shows/2-ff-1-0")]), [
      SHOWS_SET,
      ALIKE_SET,
    ]);
    assert.deepEqual(setsDue("2026-12-31", live, [], [...rows, newest]), [SHOWS_SET, ALIKE_SET]);
    assert.deepEqual(setsDue(DAY, undefined, [], rows), [SHOWS_SET, ALIKE_SET]);
  });

  it("recounts a shared legacy direction without changing the seed or requiring a removal", async () => {
    const episode = (show: number, dim: number): string => row(show, dim, { near: { [dim]: 1 } });
    const seed = await publish("seed-00", [found([episode(1, 5), episode(1, 6)])]);
    const middle = Buffer.from(vectorOf({ 5: 1, 6: 1 }).buffer).toString("base64");
    const legacy = Buffer.from(`${JSON.stringify({ show: 1, episodes: 2, middle })}\n`);
    const path = setPiecePath(seed, "about", 0);
    objects.set(path, legacy);
    objects.set(
      EPISODE_SETS_KEY,
      episodeSetsBytes({ sets: [{ ...seed, about: legacy.length }], retired: [] }),
    );
    await publish("2026-11", [found([episode(1, 7), episode(2, 5), episode(2, 6), episode(2, 7)])]);
    const { vector } = quantize([...vectorOf({ 0: 1 })]);
    const shows = [1, 2].map((show) =>
      showRow(
        { id: "0".repeat(32), show, title: `Show ${show}`, text: "", words: "" },
        Buffer.from(vector.buffer).toString("base64"),
      ),
    );
    objects.set("podcasts/found/shows/1-ff-0-0.jsonl.gz", gzipSync(found(shows)));
    const due = [SHOWS_SET, ALIKE_SET];
    assert.equal((await run("legacy-sums", due)).phase, "published");
    const alike = (await publishedSets(bucket))?.sets.find(({ name }) => name === ALIKE_SET);
    assert.ok(alike);
    const one = (await showVector(1, alike, memoryRanges(objects)))?.vector;
    const two = (await showVector(2, alike, memoryRanges(objects)))?.vector;
    assert.ok(one && (one[5] ?? 0) > 0);
    assert.equal(one[5], one[7]);
    assert.deepEqual(one, two);
    assert.deepEqual(objects.get(path), legacy);

    const before = objects.get(EPISODE_SETS_KEY);
    objects.set(setPiecePath(seed, "works", 0), Uint8Array.of(0));
    assert.equal((await run("short-legacy", due)).phase, "failed");
    assert.deepEqual(objects.get(EPISODE_SETS_KEY), before);
  });

  it("compares only surviving episodes across seed, changed, empty and different-model months", async () => {
    const episode = (show: number, id: number, dim: number): string =>
      row(show, id, { near: { [dim]: 1 } });
    const changed = episodeKey(1, idOf(1));
    await publish("seed-00", [
      found([episode(1, 1, 5), episode(1, 2, 4), episode(1, 3, 3), episode(2, 1, 8)]),
    ]);
    await publish("2026-09", [found([episode(1, 1, 6)], [changed])]);
    const empty = await publish("2026-10", [found([], [episodeKey(1, idOf(2))])]);
    await publish("2026-11", [
      found([episode(3, 1, 9)], [episodeKey(2, "")], { ...MADE, revision: "a".repeat(32) }),
    ]);
    objects.set(
      "podcasts/found/2026-12/496001-00-0-0.jsonl.gz",
      gzipSync(found([episode(1, 1, 7)], [changed])),
    );
    const shows = [1, 2].map((show) => {
      const { vector } = quantize([...vectorOf({ [show]: 1 })]);
      return showRow(
        { id: "0".repeat(32), show, title: `Show ${show}`, text: "", words: "" },
        Buffer.from(vector.buffer).toString("base64"),
      );
    });
    objects.set("podcasts/found/shows/1-ff-0-0.jsonl.gz", gzipSync(found(shows)));
    const due = ["2026-12", SHOWS_SET, ALIKE_SET];
    assert.equal((await run("recount", due)).phase, "published");
    const alike = (await publishedSets(bucket))?.sets.find(({ name }) => name === ALIKE_SET);
    assert.ok(alike);
    const one = (await showVector(1, alike, memoryRanges(objects)))?.vector;
    assert.ok(one && (one[1] ?? 0) > 0 && (one[3] ?? 0) > 0);
    assert.equal(one[7], one[3]);
    assert.deepEqual([...one.slice(4, 7)], [0, 0, 0]);
    const two = (await showVector(2, alike, memoryRanges(objects)))?.vector;
    assert.deepEqual(two, vectorOf({ 2: 1 }));

    // A partial removal list must not replace the live generation.
    const before = objects.get(EPISODE_SETS_KEY);
    objects.set(setPiecePath(empty, "gone", 0), new Uint8Array(2));
    assert.equal((await run("short-gone", [SHOWS_SET, ALIKE_SET])).phase, "failed");
    assert.deepEqual(objects.get(EPISODE_SETS_KEY), before);
  });

  it("completes the month before when the build on the first failed", () => {
    assert.deepEqual(["2027-01-01", "2027-01-02", "2027-01-03", "2027-01-04"].map(monthsBuilt), [
      ["2026-12"],
      ["2026-12", "2027-01"],
      ["2026-12", "2027-01"],
      ["2027-01"],
    ]);
    const live = (generation: string): EpisodeSets => ({
      sets: [{ name: "2026-12", gone: 0, about: 0, search: { generation } } as EpisodeSet],
      retired: [],
    });
    const months = ["2026-12", "2027-01"];
    assert.deepEqual(setsDue("2027-01-02", live("2026-12-31"), months, []), months);
    assert.deepEqual(setsDue("2027-01-02", undefined, months, []), months);
    assert.deepEqual(setsDue("2027-01-02", live("2027-01-01"), months, []), ["2027-01"]);
    assert.deepEqual(setsDue("2027-01-03", live("2027-01-02"), months, []), ["2027-01"]);
    assert.deepEqual(setsDue("2027-01-02", live("2026-12-31"), ["2026-12"], []), ["2026-12"]);
  });

  it("never lets an older retry suppress a later episode at a month boundary", async () => {
    const hour = Date.UTC(2026, 10, 30, 22) / 3_600_000;
    const write = (source: number, title: string): string => {
      const file = `podcasts/changes/${source}/01-0.jsonl`;
      const episode = { id: idOf(1), guid: "g", title, notes: "", kind: "full", explicit: false };
      const change = {
        show: 7,
        title: "Show",
        episodes: [episode],
        removed: [],
        changed: [episode.id],
      };
      objects.set(file, new TextEncoder().encode(JSON.stringify(change)));
      return file;
    };
    const service: TextVectorsService = {
      embed: async () => ({ ok: true, ...MADE, vectors: [vectorOf({ 1: 1 })] }),
    };
    const old = write(hour, "Obsolete torches");
    const recent = write(hour + 1, "Current lanterns");
    await embedPiece(bucket, recent, 0, () => (hour + 1) * 3_600_000, service, false);
    await embedPiece(bucket, old, 0, () => Date.UTC(2026, 11, 1, 5), service, false);
    const missed = lateMonths(DAY, undefined, [...objects.keys()]);
    assert.deepEqual(missed.due, ["2026-11"]);
    assert.equal((await run("prior-source", missed.due)).phase, "published");
    assert.deepEqual((await find("torches")).episodes, []);
    assert.equal((await find("lanterns")).episodes[0]?.title, "Current lanterns");
  });

  it("inserts an older month's first late rows before newer replacement lists", async () => {
    await publish(
      "2026-12",
      [found([row(7, 1, { title: "Current lanterns" })], [episodeKey(7, idOf(1))])],
      "2026-12-28",
    );
    const marker = "podcasts/late-transcripts/2026-11/2026-12-27";
    objects.set(marker, Uint8Array.of(1));
    objects.set(
      "podcasts/found/2026-11/495000-01-0-0.jsonl.gz",
      gzipSync(found([row(7, 1, { title: "Obsolete torches" })])),
    );
    const live = await publishedSets(bucket);
    const { due } = lateMonths(DAY, live, [marker]);
    assert.deepEqual(setsDue(DAY, live, [], [], due), ["2026-11"]);
    assert.equal((await run("first-late", due)).phase, "published");
    assert.deepEqual(
      (await publishedSets(bucket))?.sets.map(({ name }) => name),
      ["2026-11", "2026-12"],
    );
    assert.deepEqual((await find("torches")).episodes, []);
    assert.equal((await find("lanterns")).episodes[0]?.title, "Current lanterns");
  });

  it("catches up a successful closing build and both shows' sets after a transcript retry", async () => {
    const month = "2026-11";
    const rows = found([row(7, 1, { title: "Sky" })]);
    await publish(month, [rows], "2026-12-01");
    const live = await publishedSets(bucket);
    const marker = "podcasts/late-transcripts/2026-11/2026-12-01";
    const later = "podcasts/late-transcripts/2026-11/2026-12-29";
    const shows = ["podcasts/found/shows/1-ff-0-0.jsonl.gz"];
    const { due } = lateMonths("2026-12-02", live, [marker]);
    assert.deepEqual(due, [month]);
    assert.deepEqual(setsDue("2026-12-02", live, [month, "2026-12"], shows, due), [
      month,
      "2026-12",
      SHOWS_SET,
      ALIKE_SET,
    ]);
    // A failed catch-up remains due past the ordinary three-day window.
    objects.set(marker, Uint8Array.of(1));
    objects.set(`podcasts/found/${month}/495000-01-0-0.jsonl.gz`, gzipSync(rows));
    objects.set(
      `podcasts/found/${month}/495000-01-0-10000.${"a".repeat(64)}.jsonl.gz`,
      gzipSync(found([row(7, 1, { title: "Solar eclipse" })])),
    );
    const pending = lateMonths(DAY, live, [marker, later]);
    assert.deepEqual(setsDue(DAY, live, [], [], pending.due), [month]);
    assert.equal((await run("late", [month])).phase, "published");
    assert.deepEqual(
      (await find("eclipse")).episodes.map(({ show }) => show),
      [7],
    );
    const rebuilt = await publishedSets(bucket);
    assert.deepEqual(lateMonths(DAY, rebuilt, [marker, later]), { due: [], expired: [marker] });
    assert.deepEqual(lateMonths("2026-12-30", rebuilt, [marker, later]), {
      due: [month],
      expired: [marker],
    });
  });

  it("is of the month before on the first of a month", () => {
    assert.deepEqual(["2027-01-01", "2027-01-02", "2026-03-01"].map(monthBuilt), [
      "2026-12",
      "2027-01",
      "2026-02",
    ]);
  });
});

describe("the seed's tools", () => {
  const folder = mkdtempSync(join(tmpdir(), "seed-episodes-"));
  afterAll(() => rmSync(folder, { recursive: true, force: true }));

  it("take episodes to an embedding job and its vectors to a live set", async () => {
    /** One show's line of a changes file. */
    const change = (show: number, count: number): string =>
      `${JSON.stringify({
        show,
        title: `Show ${show}`,
        replaced: true,
        episodes: Array.from({ length: count }, (_, i) => ({
          id: idOf(i),
          title: i === 0 ? "Whales" : `Part ${i}`,
          notes: "",
        })),
        removed: [],
      })}\n`;
    const changes = join(folder, "podcasts/changes/499587");
    mkdirSync(changes, { recursive: true });
    writeFileSync(join(changes, "05-0.jsonl"), change(5, 600));
    // The tenth round after it, and one of its own before that.
    writeFileSync(join(changes, "05-10.jsonl"), change(6, 1));
    writeFileSync(join(changes, "05-2.jsonl"), change(4, 1));
    writeFileSync(join(changes, "05-0.txt"), "5\n");
    writeFileSync(join(changes, "09-0.jsonl"), change(9, 1));
    const texts = join(folder, "texts.jsonl");
    await runScript(512, "seed-episodes.ts", ["texts", folder, "0-5", texts]);
    const lines = readFileSync(texts, "utf8").trim().split("\n");
    assert.equal(lines.length, 602);
    assert.deepEqual(
      lines.slice(-2).map((line) => episodeOf((JSON.parse(line) as { id: string }).id).show),
      [4, 6],
    );
    assert.deepEqual(JSON.parse(lines[0] ?? ""), {
      id: episodeKey(5, idOf(0)),
      text: "Whales\nShow 5",
    });

    const vectors = join(folder, "vectors.jsonl");
    const answer = lines.map((line, i) => {
      const { id } = JSON.parse(line) as { id: string };
      return JSON.stringify({ id, vector: [...vectorOf({ [i % 16]: 1 })] });
    });
    const rows = (own: readonly string[]): Promise<void> => {
      writeFileSync(vectors, `${own.join("\n")}\n`);
      const { model, revision } = MADE;
      return runScript(512, "seed-episodes.ts", [
        "rows",
        folder,
        "0-5",
        vectors,
        "seed-00",
        model,
        revision,
      ]);
    };
    await assert.rejects(rows(answer.slice(1)));
    await assert.rejects(rows(answer.slice(0, -1)));
    await assert.rejects(rows([...answer, answer[0] ?? ""]));
    await rows(answer);
    const out = join(folder, "out");
    await runScript(512, "build-episodes.ts", ["seed-00", "g1", folder, out, "--publish"]);
    const manifest = readFileSync(join(out, EPISODE_SETS_KEY));
    const sets = parseEpisodeSets(JSON.parse(manifest.toString()))?.sets ?? [];
    assert.deepEqual(
      sets.map(({ name, search, gone }) => [name, search.works, gone]),
      [["seed-00", 602, 0]],
    );
    const got = await searchEpisodes(
      "whales",
      5,
      Promise.resolve(undefined),
      sets,
      async (path, offset, length) =>
        new Uint8Array(readFileSync(join(out, path))).slice(offset, offset + length),
      new SetCache(),
    );
    assert.deepEqual(
      got.episodes.map(({ show, id }) => [show, id]).sort(),
      [4, 5, 6].map((show) => [show, idOf(0)]),
    );
  });

  it("does the same with the shows of the first list", async () => {
    mkdirSync(join(folder, "changes"), { recursive: true });
    const show = {
      id: "0".repeat(32),
      show: 7,
      title: "Whale Hour",
      text: "Whale Hour\u001fThe sea.",
      words: "The sea.",
    };
    writeFileSync(join(folder, "changes/texts-000.jsonl"), `${JSON.stringify(show)}\n`);
    writeFileSync(join(folder, "changes/texts-count.txt"), "1");
    const texts = join(folder, "shows.jsonl");
    await runScript(512, "seed-episodes.ts", ["texts", folder, "shows", texts]);
    const { id, text } = JSON.parse(readFileSync(texts, "utf8")) as { id: string; text: string };
    assert.deepEqual([id, text], [showKey(7), show.text]);
    const vectors = join(folder, "show-vectors.jsonl");
    writeFileSync(vectors, JSON.stringify({ id, vector: [...vectorOf({ 1: 1 })] }));
    const { model, revision } = MADE;
    const rows = (set: string): Promise<void> =>
      runScript(512, "seed-episodes.ts", ["rows", folder, "shows", vectors, set, model, revision]);
    await assert.rejects(rows("seed-00"));
    await rows(SHOWS_SET);
    const out = join(folder, "shows-out");
    await runScript(512, "build-episodes.ts", [SHOWS_SET, "2026-12-29", folder, out, "--publish"]);
    const live = parseEpisodeSets(JSON.parse(readFileSync(join(out, EPISODE_SETS_KEY), "utf8")));
    assert.deepEqual(
      live?.sets.map(({ name, search }) => [name, search.works]),
      [[SHOWS_SET, 1]],
    );
    // The legacy manifest is only an inventory. Rebuild from rows and switch
    // versions only once every set, including alike, is ready.
    const path = join(out, EPISODE_SETS_KEY);
    const old = JSON.parse(readFileSync(path, "utf8")) as {
      sets: { name: string; search: unknown; gone: number }[];
    };
    const legacy = old.sets.map(({ name, search, gone }) => ({ name, search, gone }));
    const upgrade = (generation: string): Promise<void> =>
      runScript(512, "build-episodes.ts", [
        "all",
        generation,
        folder,
        out,
        "--publish",
        "--upgrade",
      ]);
    const missing = JSON.stringify({
      version: 1,
      sets: [...legacy, { ...legacy[0], name: "seed-99" }],
      retired: [],
    });
    writeFileSync(path, missing);
    await assert.rejects(upgrade("g2"));
    assert.equal(readFileSync(path, "utf8"), missing);
    writeFileSync(path, JSON.stringify({ version: 1, sets: legacy, retired: [] }));
    await assert.rejects(upgrade("2026-12-29"));
    await upgrade("g2");
    const next = parseEpisodeSets(JSON.parse(readFileSync(path, "utf8")));
    assert.deepEqual(
      next?.sets.map(({ name, search }) => [name, search.generation, search.works]),
      [
        [SHOWS_SET, "g2", 1],
        [ALIKE_SET, "g2", 1],
      ],
    );
  });
});
