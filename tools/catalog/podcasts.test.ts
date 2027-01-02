// Podcasts from the export to the answers the Worker gives: which shows are
// listed, what their entries hold, which files a run writes, and the
// lookup, records, names and MCP routes over the published files.

import assert from "node:assert/strict";
import { createExecutionContext } from "cloudflare:test";
import { describe, it } from "vitest";

import { importSecret, signToken } from "./access.ts";
import { FEED_PARTS } from "./feed-state.ts";
import { indexKey, INDEX_SHARDS as BASE_SHARDS } from "./identifiers.ts";
import { changesKeys, publishChanged } from "./feed-parts.ts";
import { formatId } from "./ids.ts";
import { formatPrefix } from "./lookup-request.ts";
import { MCP_VERSION, META_CAPABILITIES, META_VERSION } from "./mcp-request.ts";
import { NAME_KINDS, nameKeys } from "./names.ts";
import { keyPrefix } from "./parquet-index.ts";
import {
  GRACE_DAYS,
  isPrivateAddress,
  parseExportRow,
  selectShows,
  type ExportShow,
} from "./podcast-export.ts";
import {
  contentName,
  listChangeProblem,
  livePaths,
  nextManifest,
  parsePodcastManifest,
  PODCAST_MANIFEST_KEY,
  podcastFiles,
  podcastManifestBytes,
  RETIRE_SECONDS,
  type BuiltFile,
  type PodcastManifest,
} from "./podcast-files.ts";
import {
  feedIdentifier,
  MAX_GUID_SHOWS,
  PODCAST_LABELS,
  pauseOf,
  podcastWorkId,
  sharedGuids,
  withAppleNumbers,
  showEntries,
  type ShowEntries,
} from "./podcast-records.ts";
import type { PodcastData, RecordAnswer, WorkData } from "./records.ts";
import { EPISODE_SETS_KEY, episodeSetsBytes, setPiecePath } from "./episode-sets.ts";
import { episodeKey, showKey } from "./episode-embed.ts";
import { showTerm } from "./episode-search.ts";
import { SEARCH_FILES, searchFilePath } from "./search-files.ts";
import { searchSet } from "./test-support/search-set.ts";
import { FooterCache, MANIFEST_KEY } from "./storage.ts";
import { podcastCard, podcastPreviews } from "./podcast-reads.ts";
import { decodeShowEpisodes, episodesKey, gzip, publishEpisodes } from "./show-episodes.ts";
import { seed } from "./test-support/fuzz.ts";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";
import {
  CatalogBooks,
  CHANGED_PATH,
  EPISODES_PATH,
  handle,
  LOOKUP_PATH,
  MCP_PATH,
  NAMES_PATH,
  RECORDS_PATH,
  SIMILAR_PODCASTS_PATH,
  searchPodcastsForWorker,
  podcastForWorker,
  type Deps,
  type Env,
} from "./worker.ts";

/** The export's day in these tests: 26 December 2026. */
const TODAY = Date.UTC(2026, 11, 26) / 86_400_000;

/** A row every check passes. */
const ROW = JSON.parse(seed("podcast_export", "plain.json")) as Record<string, unknown>;

/** Object keys of feed lists, one for each part. */
const FEEDS = Array.from(
  { length: FEED_PARTS },
  (_, part) => `podcasts/f-${part.toString(16).padStart(2, "0")}-${"5".repeat(16)}.txt`,
);

/**
 * A show made from the plain row.
 *
 * @param id - Its number, which its feed address and author carry too.
 * @param over - Columns that differ.
 * @returns The show.
 */
function show(id: number, over: Record<string, unknown> = {}): ExportShow {
  const own = {
    id,
    url: `https://feeds.example.com/${id}.xml`,
    originalUrl: "",
    itunesId: 5000 + id,
    itunesAuthor: `Author ${id}`,
    podcastGuid: `00000000-0000-5000-8000-${String(id).padStart(12, "0")}`,
  };
  const parsed = parseExportRow({ ...ROW, ...own, ...over });
  assert.ok(parsed !== undefined);
  return parsed;
}

/**
 * The numbers of the shows a selection lists.
 *
 * @param shows - The export's shows.
 * @param held - Shows listed before.
 * @param today - The day.
 * @returns Each number, with the day it began to fail when it does.
 */
function listed(
  shows: ExportShow[],
  held: [number, { failing?: number }][] = [],
  today = TODAY,
): (number | [number, number])[] {
  return selectShows(shows, new Map(held), today).map((l) =>
    l.failing === undefined ? l.show.id : [l.show.id, l.failing],
  );
}

describe("which podcasts are listed", () => {
  it("lists a show only when it passes every check", () => {
    assert.deepEqual(
      listed([
        show(1),
        show(2, { popularityScore: 6 }),
        show(3, { episodeCount: 2 }),
        show(4, { description: " " }),
        show(5, { lastHttpStatus: 404 }),
        show(6, { lastHttpStatus: 304, popularityScore: 29 }),
      ]),
      [1, 6],
    );
  });

  it("lists a show with a slightly lower score only while it publishes", () => {
    const active = (id: number, days: number, over: Record<string, unknown> = {}): ExportShow =>
      show(id, {
        popularityScore: 7,
        episodeCount: 10,
        newestItemPubdate: (TODAY - days) * 86_400,
        ...over,
      });
    const shows = [
      active(1, 90),
      active(2, 91),
      active(3, 0, { episodeCount: 9 }),
      active(4, 0, { popularityScore: 6 }),
      active(5, -30),
      active(6, 0, { newestItemPubdate: "" }),
      active(7, 365),
      active(8, 366),
    ];
    assert.deepEqual(listed(shows), [1]);
    // Once listed it may be silent for a year, and then has its 90 days.
    assert.deepEqual(
      listed(shows, [
        [2, {}],
        [7, {}],
        [8, {}],
      ]),
      [1, 2, 7, [8, TODAY]],
    );
  });

  it("leaves a duplicate out only when the show it names is listed", () => {
    assert.deepEqual(
      listed([
        show(1),
        show(2, { duplicateOf: 1 }),
        // The export no longer has 99, and 4 passes no check.
        show(3, { duplicateOf: 99 }),
        show(4, { popularityScore: 1 }),
        show(5, { duplicateOf: 4 }),
        // Through another duplicate.
        show(6, { duplicateOf: 2 }),
        // Two that name each other, one that names them, and one that names itself.
        show(7, { duplicateOf: 8 }),
        show(8, { duplicateOf: 7 }),
        show(9, { duplicateOf: 8 }),
        show(10, { duplicateOf: 10 }),
      ]),
      [1, 3, 5, 7, 10],
    );
  });

  it("keeps the best copy of a title and author, and the one listed before", () => {
    const same = { title: "Daily  NEWS", itunesAuthor: "Radio" };
    const copies = [
      show(1, { title: "Daily News", itunesAuthor: "radio", episodeCount: 10 }),
      show(2, { ...same, episodeCount: 20 }),
      show(3, { ...same, episodeCount: 20 }),
    ];
    assert.deepEqual(listed(copies), [2]);
    assert.deepEqual(listed([...copies].reverse()), [2]);
    assert.deepEqual(listed(copies, [[1, {}]]), [1]);
    // A copy that has begun to fail gives way to one that answers.
    const [first, ...rest] = copies;
    assert.ok(first !== undefined);
    assert.deepEqual(listed([{ ...first, answers: false }, ...rest], [[1, {}]]), [2]);
    // Shows that name no author share a title by chance.
    const nameless = { title: "News", itunesAuthor: "" };
    assert.deepEqual(listed([show(4, nameless), show(5, nameless)]), [4, 5]);
  });

  it("takes a listed show off only after it has failed for the grace days", () => {
    const failing = show(1, { lastHttpStatus: 500 });
    assert.deepEqual(listed([failing]), []);
    assert.deepEqual(listed([failing], [[1, {}]]), [[1, TODAY]]);
    const began = [[1, { failing: TODAY }]] as [number, { failing: number }][];
    assert.deepEqual(listed([failing], began, TODAY + GRACE_DAYS - 1), [[1, TODAY]]);
    assert.deepEqual(listed([failing], began, TODAY + GRACE_DAYS), []);
    // It answers again: the count starts over.
    assert.deepEqual(listed([show(1)], began, TODAY + 60), [1]);
    // The export no longer has it: it leaves at once.
    assert.deepEqual(listed([], began), []);
  });

  it("tells one person's address from everyone's", () => {
    const isPrivate = (text: string): boolean => isPrivateAddress(new URL(text));
    for (const text of [
      "https://www.patreon.com/rss/show?auth=x",
      "https://a.example/feed?wpmfeedkey=1",
      "https://a.example/feed?temp_url_sig=1",
      "https://a.example/feed?access-token=1",
      "https://u@a.example/feed",
      "https://x.supportingcast.fm/feed",
      "https://api.example/feed/podcast/1/private/abc.rss",
    ])
      assert.ok(isPrivate(text), text);
    for (const text of [
      "https://www.patreon.com/rss/show",
      "https://a.example/feed?format=xml&keyword=history",
      // One application's key, the same for every listener.
      "https://apis.example/feed?token_application=1",
      "https://privatepractice.example/rss",
    ])
      assert.ok(!isPrivate(text), text);
  });
});

describe("a podcast's entries", () => {
  it("describes the show and leaves out what moves every week", async () => {
    const made = await showEntries(show(7, { newestItemPubdate: 1_700_000_000 }), TODAY, false);
    const id = await podcastWorkId(7);
    const [record, description] = made.records;
    assert.ok(record !== undefined && description !== undefined);
    const data = JSON.parse(record.name) as WorkData;
    assert.deepEqual(data, {
      title: "The History Hour",
      authors: [],
      subjects: ["history", "society"],
      podcast: {
        feed: "https://feeds.example.com/7.xml",
        author: "Author 7",
        guid: "00000000-0000-5000-8000-000000000007",
        podcastIndex: 7,
        apple: 5007,
        site: "https://example.com/",
        image: "https://img.example.com/1.jpg",
        language: "eng",
        pause: "abandoned",
      } satisfies PodcastData,
    });
    assert.deepEqual(record.cid, id.bytes);
    assert.deepEqual(JSON.parse(description.name), {
      text: "Stories from the past.",
      source: "podcastindex",
    });
    const later = await showEntries(
      show(7, { newestItemPubdate: 1_700_000_000, episodeCount: 91, popularityScore: 12 }),
      TODAY + 7,
      false,
    );
    assert.deepEqual(later, made);
    assert.equal(
      made.text,
      "The History Hour\nhistory, society\nStories from the past.\u{1e}history, society",
    );
  });

  it("labels a show silent after a year and abandoned after two", () => {
    const at = (days: number): number => (TODAY - days) * 86_400;
    assert.equal(pauseOf(at(365), TODAY), undefined);
    assert.equal(pauseOf(at(366), TODAY), "silent");
    assert.equal(pauseOf(at(730), TODAY), "silent");
    assert.equal(pauseOf(at(731), TODAY), "abandoned");
    assert.equal(pauseOf(undefined, TODAY), undefined);
  });

  it("spells one feed's addresses one way", async () => {
    const value = async (text: string): Promise<string | undefined> =>
      (await feedIdentifier(text))?.value;
    for (const text of [
      "https://Feeds.Example.com/show/",
      "http://feeds.example.com/show",
      "https://feeds.example.com:443/show#top",
    ])
      assert.equal(await value(text), "feeds.example.com/show", text);
    assert.equal(await value("https://a.example/f/?b=1"), "a.example/f?b=1");
    assert.equal(await value("feed:abc"), undefined);
    assert.equal(await value("not an address"), undefined);
    const long = await value(`https://a.example/${"x".repeat(200)}`);
    assert.match(long ?? "", /^sha256:[0-9a-f]{64}$/);
  });

  it("gives a show without an Apple number the one libraries agree on", () => {
    const { apple: _apple, ...bare } = show(1, { url: "https://f.example/one/" });
    const moved = {
      ...bare,
      id: 2,
      feed: "https://f.example/2",
      formerFeed: "http://old.example/2",
    };
    const own = { ...bare, id: 3, apple: 30 };
    const taken = { ...bare, id: 4, feed: "https://f.example/4" };
    const found = new Map([
      ["f.example/one", 10],
      ["old.example/2", 20],
      ["f.example/4", 30],
    ]);
    assert.deepEqual(
      withAppleNumbers(
        [bare, moved, own, taken].map((show) => ({ show })),
        found,
      ).map(({ show }) => show.apple),
      [10, 20, 30, undefined],
    );
  });

  it("does not look a show up by a GUID a host gives to all of its shows", () => {
    const guid = "11111111-1111-5111-8111-111111111111";
    const claiming = (n: number): ExportShow[] =>
      Array.from({ length: n }, (_, i) => show(i + 1, { podcastGuid: guid }));
    assert.equal(sharedGuids(claiming(MAX_GUID_SHOWS)).size, 0);
    assert.deepEqual([...sharedGuids(claiming(MAX_GUID_SHOWS + 1))], [guid]);
  });
});

/**
 * Every file of some shows.
 *
 * @param shows - The shows.
 * @returns The files.
 */
async function filesOf(shows: readonly ExportShow[]): Promise<BuiltFile[]> {
  const entries: ShowEntries[] = [];
  for (const s of shows) entries.push(await showEntries(s, TODAY, false));
  const files: BuiltFile[] = [];
  for await (const file of podcastFiles(entries, 8)) files.push(file);
  return files;
}

describe("a run's files", () => {
  const shows = Array.from({ length: 60 }, (_, i) => show(i + 1, { title: `Show ${i + 1}` }));
  const state = `podcasts/state-${"0".repeat(16)}.txt`;

  it("makes the same files again, and few new ones for a changed show", async () => {
    const before = await filesOf(shows);
    assert.deepEqual(
      (await filesOf([...shows].reverse())).map((f) => f.path),
      before.map((f) => f.path),
    );
    const old = new Set(before.map((f) => f.path));
    const fresh = (files: BuiltFile[]): string[] =>
      files.filter((f) => !old.has(f.path)).map((f) => f.part);
    const [first, ...rest] = shows;
    assert.ok(first !== undefined);
    // A new description changes the show's record file alone.
    assert.deepEqual(fresh(await filesOf([{ ...first, description: "New." }, ...rest])), ["r"]);
    // A show taken off leaves its record shard empty here, and its titles' files shorter.
    const parts = fresh(await filesOf(rest));
    assert.ok(parts.filter((p) => p === "n").length <= 1, parts.join());
    assert.ok(parts.filter((p) => p === "s").length <= 1, parts.join());
  });

  it("keeps replaced files until no reader can still want them", async () => {
    const run = (files: BuiltFile[]): Parameters<typeof nextManifest>[0] => ({
      export: "2026-12-26",
      shows: 1,
      state,
      feeds: FEEDS,
      files,
    });
    const one = nextManifest(run(await filesOf(shows)), undefined, 1000);
    assert.deepEqual([one.manifest.retired, one.expired], [[], []]);
    const text = new TextDecoder().decode(podcastManifestBytes(one.manifest));
    assert.deepEqual(parsePodcastManifest(JSON.parse(text)), one.manifest);
    const two = nextManifest(run(await filesOf(shows.slice(1))), one.manifest, 2000);
    const gone = livePaths(one.manifest).filter((p) => !livePaths(two.manifest).includes(p));
    assert.ok(gone.length > 0);
    assert.deepEqual(
      two.manifest.retired,
      gone.map((path) => ({ path, at: 2000 })),
    );
    assert.deepEqual(two.expired, []);
    const at = 2000 + RETIRE_SECONDS;
    const three = nextManifest(run(await filesOf(shows.slice(1))), two.manifest, at);
    assert.deepEqual([three.manifest.retired, three.expired], [[], gone]);
    // A file that is made again is live, whatever waited to delete it.
    const back = nextManifest(run(await filesOf(shows)), two.manifest, at);
    assert.ok(gone.every((path) => !back.expired.includes(path)));
  });

  it("stops when the list changes more than a week can explain", () => {
    assert.equal(listChangeProblem(0, 200_000), undefined);
    assert.equal(listChangeProblem(200_000, 181_000), undefined);
    assert.match(listChangeProblem(200_000, 170_000) ?? "", /200000 shows to 170000/);
    assert.match(listChangeProblem(200_000, 230_000) ?? "", /more than 10%/);
    assert.match(listChangeProblem(0, 0) ?? "", /no show/);
  });
});

describe("podcasts through the Worker", () => {
  /** Signing secret. */
  const SECRET = "p".repeat(40);
  /** Fixed clock. */
  const NOW = 1_800_000_000;

  /**
   * Asks the Worker over a bucket with an empty base and some podcasts.
   *
   * @param path - The route.
   * @param body - The body.
   * @param headers - More headers.
   * @param status - The status the answer must have.
   * @returns The answer; empty when it is no JSON.
   */
  async function ask(
    path: string,
    body: unknown,
    headers: Record<string, string> = {},
    status = 200,
  ): Promise<Record<string, unknown>> {
    const token = await signToken(await importSecret(SECRET), {
      key: "podcasts",
      tier: "basic",
      expires: NOW + 3600,
    });
    const { bucket, objects } = await published;
    const limiter = { limit: async () => ({ success: true }) };
    const env = {
      TOKEN_SECRET: SECRET,
      LIMIT_BASIC: limiter,
      LIMIT_CONTRIBUTOR: limiter,
      LIMIT_STEWARD: limiter,
    } as unknown as Env;
    const deps: Deps = {
      bucket,
      readBlock: async (file, index, size, count) => {
        const offset = index * 65_536;
        const length = Math.min(count * 65_536, size - offset);
        const bytes = await bucket.get(file, { offset, length });
        assert.ok(bytes !== undefined, file);
        return bytes;
      },
      readRange: memoryRanges(objects),
      now: () => NOW,
    };
    const response = await handle(
      new Request(`https://api.bookclerk.app${path}`, {
        method: "POST",
        headers: {
          authorization: `Bearer ${token}`,
          "content-type": "application/json",
          ...headers,
        },
        body: JSON.stringify(body),
      }),
      env,
      deps,
    );
    assert.equal(response.status, status, path);
    const json = response.headers.get("content-type")?.startsWith("application/json") === true;
    return json ? ((await response.json()) as Record<string, unknown>) : {};
  }

  /** Two shows, published over an empty base. */
  const published = (async () => {
    const shows = [
      show(1, { title: "The History Hour" }),
      show(2, {
        title: "Knitting Now",
        link: "https://www.example.org/shows/knitting",
        imageUrl: "https://substackcdn.com/feed/podcast/120/cover.png?v=2",
        description: "<p>Create a scarf.</p><p>Try stripes &amp; checks.</p>",
      }),
    ];
    const files = await filesOf(shows);
    const { manifest } = nextManifest(
      {
        export: "2026-12-26",
        shows: 2,
        state: `podcasts/state-${await contentName(new Uint8Array())}.txt`,
        feeds: FEEDS,
        files,
      },
      undefined,
      NOW,
    );
    const base = {
      version: 1,
      generation: "ol-test",
      indexSizes: new Array<number>(BASE_SHARDS).fill(0),
    };
    const objects = new Map(files.map((f) => [f.path, f.bytes]));
    objects.set(MANIFEST_KEY, new TextEncoder().encode(JSON.stringify(base)));
    objects.set(PODCAST_MANIFEST_KEY, podcastManifestBytes(manifest satisfies PodcastManifest));
    // What both shows and some that have left the list are like.
    const like = (show: number, title: string, near: Readonly<Record<number, number>>) => ({
      n: BigInt(`0x${showKey(show)}`),
      title,
      whole: [showTerm(show)],
      near,
    });
    const own = searchSet([
      like(1, "The History Hour", { 0: 1 }),
      like(2, "Knitting Now", { 0: 1, 1: 0.3 }),
      // The closer video feed is gone, but the audio feed is still listed.
      like(3, "Knitting Now (video) HD", { 0: 1, 1: 0.2 }),
      like(4, "History Hour (video) HD", { 0: 1, 1: 0.4 }),
      ...Array.from({ length: 60 }, (_, i) => like(100 + i, `Other ${i}`, { [4 + (i % 9)]: 1 })),
    ]);
    const set = { name: "alike", gone: 0, about: 0, search: own.manifest };
    objects.set(EPISODE_SETS_KEY, episodeSetsBytes({ sets: [set], retired: [] }));
    for (const file of SEARCH_FILES)
      objects.set(
        setPiecePath(set, file, 0),
        own.files.get(searchFilePath(own.manifest.generation, file)) ?? new Uint8Array(),
      );
    return { objects, bucket: memoryBucket(objects), id: formatId(await podcastWorkId(1)) };
  })();

  it("validates bucket settings on both podcast entrypoints", async () => {
    const books = new CatalogBooks(createExecutionContext(), { B2_BUCKET: "bad_bucket" } as Env);
    await assert.rejects(async () => books.searchPodcasts("history", "show", 10), /B2_BUCKET/);
    await assert.rejects(async () => books.podcast(1), /B2_BUCKET/);
  });

  it("browses a recent public feed only for a listed show and resolves selections by stable ID", async () => {
    const feed = "https://feeds.twit.tv/sn.xml";
    const files = await filesOf([
      show(6, { url: feed, link: "", description: "", itunesAuthor: "", language: "" }),
    ]);
    const { manifest } = nextManifest(
      {
        export: "2026-12-26",
        shows: 1,
        state: `podcasts/state-${await contentName(new Uint8Array())}.txt`,
        feeds: FEEDS,
        files,
      },
      undefined,
      NOW,
    );
    const objects = new Map(files.map((file) => [file.path, file.bytes]));
    const ranges = memoryRanges(objects);
    const image = "https://substackcdn.com/feed/podcast/120/cover.png";
    const page = "https://open.spotify.com/episode/" + "a".repeat(22);
    const rows = Array.from({ length: 12 }, (_, i) => ({
      id: (i + 1).toString(16).padStart(16, "0"),
      title: "Public story " + String(i),
      notes: "News @private https://private.test/",
      at: 100 - i,
      seconds: 100 + i,
      season: 1,
      number: 21 - i,
      explicit: false,
      page:
        i === 0
          ? page
          : i === 2
            ? "https://twit.tv/shows/security-now/episodes/1111"
            : i === 3
              ? "https://different.org/shows/episodes/4"
              : "https://private.test/",
      guid: "private",
      url: "private",
      tags: { transcripts: ["private"] },
    }));
    const first = rows[0]!;
    let recent = [
      ...rows,
      first,
      { ...first, id: "../" },
      { ...first, id: "f".repeat(16), show: 7 },
      { ...first, id: "d".repeat(16), title: "@private" },
    ];
    const reads: number[] = [];
    const selections: (string | undefined)[] = [];
    const deps: Deps = {
      bucket: memoryBucket(objects),
      now: () => NOW,
      readRange: ranges,
      readBlock: (path, index, size, count) =>
        ranges(path, index * 65536, Math.min(count * 65536, size - index * 65536), size),
      artwork: async (id, url, fresh, selection) => {
        assert.equal(url, feed);
        assert.equal(fresh, true);
        reads.push(id);
        selections.push(selection);
        return {
          description: "A public description. https://private.test/",
          website: "https://twit.tv/shows/security-now",
          author: "Broadcasts @private",
          language: "eng",
          cover: image + "?private",
          episodes: { [first.id]: image + "?private" },
          recent,
        };
      },
    };
    const cache = new FooterCache();
    const get = (id?: string, after?: string) => podcastCard(6, id, after, manifest, cache, deps);
    const missing = { ok: false, reason: "missing" };
    assert.deepEqual(await podcastCard(7, first.id, undefined, manifest, cache, deps), missing);
    assert.deepEqual(await get("../"), { ok: false, reason: "invalid" });
    assert.deepEqual(await get(first.id, first.id), { ok: false, reason: "invalid" });
    assert.equal(reads.length, 0);
    const initial = await get();
    assert.ok(initial.ok);
    assert.deepEqual(reads, [6]);
    assert.equal(initial.value.cover, image);
    assert.equal(initial.value.website, "https://twit.tv/shows/security-now");
    assert.equal(
      initial.value.episodes?.[2]?.website,
      "https://twit.tv/shows/security-now/episodes/1111",
    );
    assert.equal(initial.value.episodes?.[3]?.website, undefined);
    assert.equal(initial.value.description, "A public description.");
    assert.equal(initial.value.author, "Broadcasts");
    assert.equal(initial.value.language, "eng");
    assert.equal(initial.value.total, undefined);
    assert.equal(initial.value.episodes?.length, 10);
    assert.equal(initial.value.episodes?.[0]?.page, page);
    assert.equal(initial.value.episodes?.[0]?.cover, image);
    assert.equal(initial.value.episodes?.[1]?.page, undefined);
    assert.equal(initial.value.next, rows[9]?.id);
    // A new publication shifts the menu, but not the identity of its last row.
    recent.unshift({ ...first, id: "e".repeat(16) });
    const older = await get(undefined, initial.value.next);
    assert.equal(selections.at(-1), initial.value.next);
    assert.ok(older.ok);
    assert.deepEqual(
      older.value.episodes?.map((entry) => entry.id),
      rows.slice(10).map((entry) => entry.id),
    );
    assert.equal(older.value.next, undefined);
    assert.deepEqual(await get(undefined, rows.at(-1)?.id), missing);
    const selected = await get(first.id);
    assert.equal(selections.at(-1), first.id);
    assert.ok(selected.ok);
    assert.deepEqual(selected.value.selected, initial.value.episodes?.[0]);
    assert.equal(selected.value.selected?.notes, "News");
    assert.equal(selected.value.episodes, undefined);
    assert.equal(selected.value.next, undefined);
    const hits = {
      episodes: rows
        .slice(0, 4)
        .map(({ id, title }) => ({ id, title, show: 6, podcast: "Channel", score: 1 })),
      meaning: false,
    };
    const prior = reads.length;
    const previews = await podcastPreviews(
      hits,
      manifest,
      cache,
      deps,
      undefined,
      undefined,
      Date.now() + 5000,
    );
    assert.equal(reads.length, prior + 1);
    assert.equal(selections.at(-1), undefined);
    assert.ok("episodes" in previews);
    assert.deepEqual(previews.episodes, hits.episodes);
    assert.deepEqual(
      previews.previews?.map((preview) => preview.selected?.id),
      rows.slice(0, 3).map((r) => r.id),
    );
    assert.doesNotMatch(
      JSON.stringify([initial, older, selected, previews]),
      /private|guid|transcripts|feeds\.twit|tags/i,
    );
    recent = [];
    assert.deepEqual(await get(first.id), missing);
    assert.deepEqual(await get(undefined, initial.value.next), missing);
    const empty = await get();
    assert.ok(empty.ok && !empty.value.episodes && !empty.value.next);
    objects.set(episodesKey(6), await gzip('{"show":6,"hour":0,"tags":{}}\n'));
    recent = rows;
    const refilled = await get();
    assert.deepEqual(refilled, initial);
    // While a menu is open, the index can begin publishing episodes. Keep
    // existing titles and match feed-only fields by ID, including the cursor.
    const line = JSON.stringify({ id: first.id, title: "Indexed title", seconds: 40 });
    objects.set(episodesKey(6), await gzip('{"show":6,"hour":0,"tags":{}}\n' + line + "\n"));
    const episode = await get(first.id);
    assert.ok(episode.ok);
    assert.equal(episode.value.selected?.title, "Indexed title");
    assert.equal(episode.value.selected?.seconds, 40);
    assert.equal(episode.value.selected?.notes, "News");
    assert.equal(episode.value.selected?.page, page);
    assert.deepEqual(await get(undefined, first.id), missing);
    assert.deepEqual(await get(undefined, initial.value.next), older);
  });

  it("searches and browses the same pinned podcast pair without exposing feed or media fields", async () => {
    const files = new Map((await published).objects);
    const encoder = new TextEncoder();
    const encode = (value: unknown) => encoder.encode(JSON.stringify(value));
    const hash = async (bytes: Uint8Array) =>
      Array.from(
        new Uint8Array(await crypto.subtle.digest("SHA-256", new Uint8Array(bytes))),
        (b) => b.toString(16).padStart(2, "0"),
      ).join("");
    const first = "0000000000000001";
    const sets = ["shows", "seed-00"].map((name) => {
      const own = searchSet([
        {
          n: BigInt("0x" + (name === "shows" ? showKey(1) : episodeKey(1, first))),
          title: "Tudor history",
          authors: ["100", "History hour"],
          near: { 0: 1 },
        },
        ...Array.from({ length: 20 }, (_, i) => ({
          n: BigInt("0x" + showKey(i + 30)),
          title: "Other " + String(i),
          near: { 1: 1 },
        })),
      ]);
      const set = { name, gone: 0, about: 0, search: own.manifest };
      for (const file of SEARCH_FILES)
        files.set(
          setPiecePath(set, file, 0),
          own.files.get(searchFilePath(own.manifest.generation, file)) ?? new Uint8Array(),
        );
      return set;
    });
    const manifest = files.get(PODCAST_MANIFEST_KEY);
    assert.ok(manifest);
    const search = episodeSetsBytes({ sets, retired: [] });
    files.set(EPISODE_SETS_KEY, search);
    const release = await hash(encoder.encode((await hash(manifest)) + ":" + (await hash(search))));
    const env = { PODCAST_RELEASE: release };
    const root = "podcast-release/v2/" + release + "/";
    const staged = new Map([...files].map(([key, data]) => [root + key, data]));
    const readRange = memoryRanges(staged);
    const deps: Deps = {
      readRange,
      bucket: memoryBucket(staged),
      now: () => NOW,
      readBlock: (path, index, size, count) =>
        readRange(path, index * 65536, Math.min(count * 65536, size - index * 65536), size),
    };
    const show = await searchPodcastsForWorker("Tudor history", "show", 1, env, deps);
    assert.ok(show.ok && "podcasts" in show.value);
    assert.equal(show.value.podcasts[0]?.show, 1);
    assert.equal(show.value.previews?.[0]?.author, "Author 1");
    assert.equal(show.value.previews?.[0]?.description, "Stories from the past.");
    assert.deepEqual(show.value.previews?.[0]?.categories, ["history", "society"]);
    assert.equal(show.value.previews?.[0]?.cover, undefined);
    assert.doesNotMatch(
      JSON.stringify(show.value),
      /private|guid|transcripts|feed|tags|img\.example/i,
    );
    const failedListing = await searchPodcastsForWorker("Tudor history", "show", 1, env, {
      ...deps,
      readBlock: async () => {
        throw new Error("unreachable");
      },
    });
    assert.ok(failedListing.ok && "podcasts" in failedListing.value);
    assert.deepEqual(failedListing.value.podcasts, show.value.podcasts);
    assert.deepEqual(failedListing.value.previews, []);
    const hits = await searchPodcastsForWorker("Tudor history", "episode", 1, env, deps);
    assert.ok(hits.ok && "episodes" in hits.value);
    assert.equal(hits.value.episodes[0]?.id, first);
    assert.equal(hits.value.episodes[0]?.podcast, "History hour");
    const invalid = { ok: false, reason: "invalid" },
      missing = { ok: false, reason: "missing" },
      offline = { ok: false, reason: "not_loaded" };
    assert.deepEqual(await searchPodcastsForWorker("", "episode", 10, env, deps), invalid);
    assert.deepEqual(
      await searchPodcastsForWorker("words", "book" as "show", 10, env, deps),
      invalid,
    );
    assert.deepEqual(
      await searchPodcastsForWorker("words", "show", 10, { PODCAST_RELEASE: "invalid" }, deps),
      offline,
    );
    assert.deepEqual(
      await searchPodcastsForWorker("words", "show", 10, env, {
        ...deps,
        readRange: memoryRanges(),
      }),
      offline,
    );
    assert.deepEqual(await podcastForWorker(0, undefined, undefined, env, deps), invalid);
    assert.deepEqual(await podcastForWorker(1, "../../", undefined, env, deps), invalid);
    assert.deepEqual(await podcastForWorker(1, first, first, env, deps), invalid);
    assert.deepEqual(
      await podcastForWorker(1, undefined, undefined, { PODCAST_RELEASE: "invalid" }, deps),
      offline,
    );
    assert.deepEqual(await podcastForWorker(5, undefined, undefined, env, deps), missing);
    const page = "https://open.spotify.com/episode/" + "a".repeat(22);
    const art = "https://f.prxu.org/7057/images/18744d5d-8091-4bb8-b41a-1ed06efcd508/";
    const rows = Array.from({ length: 11 }, (_, i) =>
      JSON.stringify({
        id: (i + 1).toString(16).padStart(16, "0"),
        at: 100 - i,
        title: "Story " + String(i),
        ...(i === 1 ? { cover: art + "pinned.png?private" } : {}),
        notes: "News @private https://private.test/",
        season: 1,
        number: 2,
        seconds: 90,
        explicit: true,
        page: i === 0 ? page : "https://open.spotify.com/episode/?private",
        tags: { transcripts: ["private"] },
        guid: "private",
        url: "private",
      }),
    );
    const packed = await gzip(
      [JSON.stringify({ show: 1, hour: 0, tags: {} }), ...rows, ""].join("\n"),
    );
    await assert.rejects(decodeShowEpisodes(packed, 1, 10), /malformed podcast/);
    staged.set(episodesKey(1), packed);
    const base = await podcastForWorker(1, undefined, undefined, env, deps);
    assert.ok(base.ok && base.value.episodes === undefined);
    const other = await podcastForWorker(2, undefined, undefined, env, deps);
    assert.ok(other.ok);
    assert.equal(other.value.cover, "https://substackcdn.com/feed/podcast/120/cover.png");
    assert.equal(other.value.website, "https://www.example.org/shows/knitting");
    assert.equal(other.value.description, "Create a scarf. Try stripes & checks.");
    assert.deepEqual(await podcastForWorker(1, first, undefined, env, deps), missing);
    staged.set(root + episodesKey(1), packed);
    const fallback = await podcastForWorker(1, first, undefined, env, deps);
    assert.ok(fallback.ok && fallback.value.selected?.id === first);
    const header = JSON.stringify({ show: 1, hour: 0, tags: {} });
    staged.set(
      root + episodesKey(1),
      await gzip([header, JSON.stringify({ id: first, title: "Brief" }), ""].join("\n")),
    );
    const brief = await podcastForWorker(1, first, undefined, env, deps);
    assert.ok(brief.ok && brief.value.selected?.notes === "");
    staged.set(
      root + episodesKey(1),
      await gzip([header, JSON.stringify({ id: first, title: "@private" }), ""].join("\n")),
    );
    assert.deepEqual(await podcastForWorker(1, first, undefined, env, deps), offline);
    staged.set(root + episodesKey(1), packed);
    const directory = encode({ 1: [0, packed.byteLength, await hash(packed)] });
    const shards = Array<unknown>(256).fill(null);
    shards[0] = [await hash(directory), directory.byteLength, packed.byteLength];
    const publish = async (obj: unknown) => {
      const bytes = encode(obj);
      const pin = await hash(bytes);
      const base = "podcast-details/v1/" + pin + "/";
      staged.set(base + "manifest.json", bytes);
      staged.set(base + "00.idx", directory);
      staged.set(base + "00.bin", packed);
      return { base, pin };
    };
    const { base: path, pin } = await publish({ release, shards });
    const preview = await searchPodcastsForWorker(
      "Tudor history",
      "episode",
      1,
      { ...env, PODCAST_DETAILS: pin },
      deps,
    );
    assert.ok(preview.ok && "episodes" in preview.value);
    assert.equal(preview.value.previews?.[0]?.selected?.id, first);
    assert.equal(preview.value.previews?.[0]?.selected?.notes, "News");
    assert.equal(preview.value.previews?.[0]?.selected?.seconds, 90);
    assert.doesNotMatch(JSON.stringify(preview.value), /private|guid|transcripts|feed|tags/i);
    const lookups: [number, string][] = [];
    const enriched: Deps = {
      ...deps,
      artwork: async (show, feed) => {
        lookups.push([show, feed]);
        return {
          cover: art + "channel.jpg?private",
          episodes: {
            [first]: art + "story.jpg?private",
            "0000000000000002": art + "wrong.jpg",
            "0000000000000003": "https://private.test/path.jpg",
          },
        };
      },
    };
    const pinned = { ...env, PODCAST_DETAILS: pin };
    const enrichedShow = await searchPodcastsForWorker(
      "Tudor history",
      "show",
      1,
      pinned,
      enriched,
    );
    assert.ok(enrichedShow.ok);
    assert.equal(enrichedShow.value.previews?.[0]?.cover, art + "channel.jpg");
    const enrichedHit = await searchPodcastsForWorker(
      "Tudor history",
      "episode",
      1,
      pinned,
      enriched,
    );
    assert.ok(enrichedHit.ok);
    assert.equal(enrichedHit.value.previews?.[0]?.cover, art + "channel.jpg");
    assert.equal(enrichedHit.value.previews?.[0]?.selected?.cover, art + "story.jpg");
    const enrichedPage = await podcastForWorker(1, undefined, undefined, pinned, enriched);
    assert.ok(enrichedPage.ok);
    assert.equal(enrichedPage.value.cover, art + "channel.jpg");
    assert.equal(enrichedPage.value.episodes?.[0]?.cover, art + "story.jpg");
    assert.equal(enrichedPage.value.episodes?.[1]?.cover, art + "pinned.png");
    assert.equal(enrichedPage.value.episodes?.[2]?.cover, undefined);
    const enrichedDetail = await podcastForWorker(1, first, undefined, pinned, enriched);
    assert.ok(enrichedDetail.ok);
    assert.equal(enrichedDetail.value.selected?.cover, art + "story.jpg");
    assert.doesNotMatch(
      JSON.stringify([enrichedPage, enrichedShow, enrichedHit, enrichedDetail]),
      /private|wrong|guid|transcripts|feed|tags/i,
    );
    // A pinned image must survive a website lookup. Invalid selections never consult the feed.
    const existing = await podcastForWorker(1, "0000000000000002", undefined, pinned, enriched);
    assert.ok(existing.ok);
    assert.equal(existing.value.selected?.cover, art + "pinned.png");
    assert.deepEqual(await podcastForWorker(1, "../", undefined, pinned, enriched), invalid);
    assert.deepEqual(await podcastForWorker(5, undefined, undefined, pinned, enriched), missing);
    assert.deepEqual(
      lookups,
      Array.from({ length: 5 }, () => [1, "https://feeds.example.com/1.xml"]),
    );
    // A show can have artwork but no indexed episodes. An absent, well-formed
    // episode ID could also come from an earlier menu built from a recent feed.
    assert.deepEqual(await podcastForWorker(2, undefined, undefined, pinned, enriched), other);
    assert.deepEqual(
      await podcastForWorker(1, "f".repeat(16), undefined, pinned, enriched),
      missing,
    );
    assert.deepEqual(lookups.slice(5), [
      [2, "https://feeds.example.com/2.xml"],
      [1, "https://feeds.example.com/1.xml"],
    ]);
    const newer = {
      id: "a".repeat(16),
      title: "A new story",
      notes: "New notes.",
      explicit: false,
    };
    const fromFeed: Deps = {
      ...deps,
      artwork: async () => ({
        cover: art + "fallback.jpg",
        description: "Do not replace the listing.",
        episodes: {},
        recent: [newer, { ...newer, id: first, title: "Do not replace the title." }],
      }),
    };
    const feedOnly = await podcastForWorker(2, undefined, undefined, pinned, fromFeed);
    assert.ok(feedOnly.ok);
    assert.equal(feedOnly.value.cover, other.value.cover);
    assert.equal(feedOnly.value.description, other.value.description);
    assert.equal(feedOnly.value.total, undefined);
    assert.deepEqual(feedOnly.value.episodes?.[0], newer);
    const pinnedPage = await podcastForWorker(1, undefined, undefined, pinned, fromFeed);
    assert.ok(pinnedPage.ok);
    assert.equal(pinnedPage.value.total, 11);
    assert.equal(pinnedPage.value.episodes?.[0]?.id, first);
    assert.equal(pinnedPage.value.episodes?.[0]?.title, "Story 0");
    assert.equal(pinnedPage.value.episodes?.[0]?.notes, "News");
    assert.equal(pinnedPage.value.next, "000000000000000a");
    const old = await podcastForWorker(1, "000000000000000b", undefined, pinned, fromFeed);
    assert.ok(old.ok);
    assert.equal(old.value.selected?.title, "Story 10");
    assert.equal(old.value.cover, art + "fallback.jpg");
    const fresh = await podcastForWorker(1, newer.id, undefined, pinned, fromFeed);
    assert.ok(fresh.ok);
    assert.deepEqual(fresh.value.selected, newer);
    assert.equal(fresh.value.total, undefined);
    // Recover the publisher's own episode link and image even if the
    // published channel already has a complete description and cover.
    const pinnedEntry = { id: first, title: "Indexed", notes: "Published", explicit: false };
    staged.set(
      root + episodesKey(2),
      await gzip(
        [JSON.stringify({ show: 2, hour: 0, tags: {} }), JSON.stringify(pinnedEntry), ""].join(
          "\n",
        ),
      ),
    );
    const selected = await podcastForWorker(2, first, undefined, env, {
      ...deps,
      artwork: async () => ({
        website: "https://elsewhere.org/",
        episodes: { [first]: art + "episode.jpg" },
        recent: [{ ...newer, id: first, website: "https://example.org/shows/knitting/1" }],
      }),
    });
    assert.ok(selected.ok);
    assert.equal(selected.value.cover, other.value.cover);
    assert.equal(selected.value.website, other.value.website);
    assert.deepEqual(selected.value.selected, {
      ...pinnedEntry,
      cover: art + "episode.jpg",
      website: "https://example.org/shows/knitting/1",
    });
    // A corrupt pin remains an error. No live listing may silently replace it.
    assert.deepEqual(
      await podcastForWorker(
        1,
        newer.id,
        undefined,
        { ...pinned, PODCAST_DETAILS: "broken" },
        fromFeed,
      ),
      offline,
    );
    const liveRanges = memoryRanges(files);
    const liveShow = await searchPodcastsForWorker(
      "Tudor history",
      "show",
      1,
      {},
      {
        ...enriched,
        bucket: memoryBucket(files),
        readRange: liveRanges,
        // Keep the live cache outside the other fixtures' TTL.
        now: () => NOW - 86_400_000,
        readBlock: (path, index, size, count) =>
          liveRanges(path, index * 65536, Math.min(count * 65536, size - index * 65536), size),
      },
    );
    assert.ok(liveShow.ok);
    assert.equal(liveShow.value.previews?.[0]?.cover, art + "channel.jpg");
    assert.deepEqual(
      await searchPodcastsForWorker("Tudor history", "episode", 1, pinned, {
        ...deps,
        artwork: async () => {
          throw new Error("store unavailable");
        },
      }),
      preview,
    );
    const failedPage = await searchPodcastsForWorker(
      "Tudor history",
      "episode",
      1,
      { ...env, PODCAST_DETAILS: "broken" },
      deps,
    );
    assert.deepEqual(failedPage, hits);
    const get = (show = 1, episode?: string, after?: string, details = pin) =>
      podcastForWorker(show, episode, after, { ...env, PODCAST_DETAILS: details }, deps);
    const firstPage = await get();
    assert.ok(firstPage.ok);
    const { value } = firstPage;
    assert.equal(value.title, "The History Hour");
    assert.equal(value.apple, 5001);
    assert.equal(value.total, 11);
    assert.equal(value.episodes?.length, 10);
    assert.equal(value.episodes?.[1]?.page, undefined);
    assert.equal(value.next, "000000000000000a");
    assert.doesNotMatch(JSON.stringify(value), /private|guid|transcripts|feed|tags/i);
    const older = await get(1, undefined, value.next);
    assert.ok(older.ok && older.value.episodes?.length === 1 && !older.value.next);
    const episode = await get(1, first);
    assert.ok(episode.ok);
    assert.deepEqual(episode.value.selected, {
      id: first,
      at: 100,
      title: "Story 0",
      notes: "News",
      season: 1,
      number: 2,
      seconds: 90,
      explicit: true,
      page,
    });
    assert.equal(episode.value.episodes, undefined);
    assert.deepEqual(await get(1, undefined, "f".repeat(16)), missing);
    assert.deepEqual(await get(1, "f".repeat(16)), missing);
    assert.deepEqual(await get(2, first), missing);
    for (const bad of [
      "broken",
      "0".repeat(64),
      (await publish([])).pin,
      (await publish({ release: "x", shards })).pin,
      (await publish({ release, shards: Array<null>(256).fill(null) })).pin,
      (await publish({ release, shards: [["x", -1, 0], ...shards.slice(1)] })).pin,
      (
        await publish({
          release,
          shards: [[await hash(directory), directory.length, 0], ...shards.slice(1)],
        })
      ).pin,
    ])
      assert.deepEqual(await get(1, first, undefined, bad), offline);
    for (const key of ["00.bin", "00.idx", "manifest.json"]) {
      staged.set(path + key, new Uint8Array());
      assert.deepEqual(await get(1, first), offline);
    }
  });

  it("finds a show by its feed, GUID, numbers and title", async () => {
    const work = await podcastWorkId(1);
    const cid = [...work.bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
    const feed = await feedIdentifier("http://feeds.example.com/1.xml");
    assert.ok(feed !== undefined);
    const keys = await Promise.all(
      [
        feed,
        { scheme: PODCAST_LABELS.index, value: "1" },
        { scheme: PODCAST_LABELS.apple, value: "5001" },
        { scheme: PODCAST_LABELS.guid, value: "00000000-0000-5000-8000-000000000001" },
      ].map((id) => indexKey(id)),
    );
    const [title] = await nameKeys("podcast", "History hour");
    assert.ok(title !== undefined);
    const all = [...keys, title.key];
    const prefixes = all.map((key) => formatPrefix(keyPrefix(key)));
    const { rows } = (await ask(LOOKUP_PATH, { prefixes })) as {
      rows: Record<string, [string, number, string][]>;
    };
    for (const prefix of prefixes)
      assert.ok(
        rows[prefix]?.some((row) => row[2] === cid),
        prefix,
      );
  });

  it("answers the listed shows most like one, with what it takes to follow them", async () => {
    const guid = { scheme: PODCAST_LABELS.guid, value: "00000000-0000-5000-8000-000000000001" };
    const key = [...(await indexKey(guid))].map((b) => b.toString(16).padStart(2, "0")).join("");
    for (const body of [{ show: 1, limit: 1 }, { show: 1 }, { key, limit: 5 }]) {
      const { podcasts } = (await ask(SIMILAR_PODCASTS_PATH, body)) as {
        podcasts: { title: string; score: number; podcast: PodcastData }[];
      };
      assert.deepEqual(
        podcasts.map(({ title }) => title),
        ["Knitting Now"],
      );
      const [{ score, podcast }] = podcasts as [(typeof podcasts)[0]];
      assert.ok(score > 0.3 && score <= 1, String(score));
      assert.deepEqual(
        [podcast.podcastIndex, podcast.author, podcast.feed],
        [2, "Author 2", "https://feeds.example.com/2.xml"],
      );
    }
    const status = (body: unknown, code: number) => ask(SIMILAR_PODCASTS_PATH, body, {}, code);
    await status({ show: 3 }, 404);
    await status({ key: "0".repeat(32) }, 404);
    await status({ show: 0 }, 400);
  });

  it("asks to try again for a show that is in no set yet, or none that can be read", async () => {
    const { objects } = await published;
    const key = [...objects.keys()].find((own) => own.includes("/terms-")) ?? "";
    const held = objects.get(key);
    assert.ok(held !== undefined);
    // A table without entries holds no show.
    objects.set(key, new Uint8Array(held.length));
    await ask(SIMILAR_PODCASTS_PATH, { show: 1 }, {}, 503);
    objects.set(key, held);
    await ask(SIMILAR_PODCASTS_PATH, { show: 1 });
  });

  it("answers its record as a work and names the export", async () => {
    const work = await podcastWorkId(1);
    const prefix = formatPrefix(keyPrefix(work.bytes));
    const got = await ask(RECORDS_PATH, { prefixes: [prefix] });
    assert.deepEqual(got["sources"], { podcastindex: "2026-12-26" });
    const [answer] = (got["records"] as Record<string, RecordAnswer[]>)[prefix] ?? [];
    assert.equal(answer?.id, formatId(work));
    assert.equal(answer?.source, "podcastindex");
    assert.equal(answer?.description?.source, "podcastindex");
    assert.deepEqual(
      answer?.resolved?.genres?.map((g) => g.source),
      ["podcastindex", "podcastindex"],
    );
  });

  it("completes a podcast's title only when podcasts are asked for", async () => {
    const entries = async (body: object): Promise<unknown> =>
      (await ask(NAMES_PATH, { prefix: "histor", ...body }))["entries"];
    const work = await podcastWorkId(1);
    const cid = [...work.bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
    const expected = [["history hour", NAME_KINDS.podcast, cid]];
    assert.deepEqual(await entries({ kind: "podcast" }), expected);
    assert.deepEqual(await entries({ kind: "podcast", match: "sound" }), expected);
    assert.deepEqual(await entries({}), []);
  });

  it("tells a library which shows changed since it last asked", async () => {
    const { bucket } = await published;
    await bucket.put(changesKeys(500_000, 1, 0).shows, new TextEncoder().encode("1\n65\n"));
    await publishChanged(bucket, 500_000);
    assert.deepEqual(await ask(CHANGED_PATH, { after: 499_999 }), {
      hour: 500_000,
      latest: 500_000,
      complete: true,
      shows: [1, 65],
    });
    assert.match(
      String((await ask(CHANGED_PATH, { since: 1 }, {}, 400))["error"]),
      /"after": <hour>/,
    );
  });

  it("answers a podcast's episodes a page at a time", async () => {
    const { bucket } = await published;
    const episode = (n: number): object => ({
      id: String(n).padStart(16, "0"),
      guid: `g${n}`,
      title: `Episode ${n}`,
      notes: "",
      at: n,
      kind: "full",
      explicit: false,
    });
    const line = JSON.stringify({
      show: 1,
      tags: { medium: "audiobook" },
      episodes: [episode(1), episode(2)],
      removed: [],
    });
    await publishEpisodes(bucket, [line], 500_000);
    assert.deepEqual(await ask(EPISODES_PATH, { show: 1, limit: 1 }), {
      show: 1,
      hour: 500_000,
      tags: { medium: "audiobook" },
      total: 2,
      episodes: [episode(2)],
      more: true,
    });
    const next = await ask(EPISODES_PATH, { show: 1, after: "2".padStart(16, "0") });
    assert.deepEqual([next["episodes"], next["more"]], [[episode(1)], false]);
    assert.match(String((await ask(EPISODES_PATH, { show: 2 }, {}, 404))["error"]), /no episodes/);
    assert.match(String((await ask(EPISODES_PATH, {}, {}, 400))["error"]), /"show"/);
  });

  it("serves podcasts to MCP clients", async () => {
    const call = async (name: string, args: object): Promise<Record<string, unknown>> => {
      const answer = await ask(
        MCP_PATH,
        {
          jsonrpc: "2.0",
          id: 1,
          method: "tools/call",
          params: {
            name,
            arguments: args,
            _meta: { [META_VERSION]: MCP_VERSION, [META_CAPABILITIES]: {} },
          },
        },
        { "mcp-method": "tools/call", "mcp-name": name, "mcp-protocol-version": MCP_VERSION },
      );
      return (answer["result"] as { structuredContent: Record<string, unknown> }).structuredContent;
    };
    const { id } = await published;
    assert.deepEqual((await call("search_names", { text: "histor", kind: "podcast" }))["names"], [
      { name: "history hour", kind: "podcast", id },
    ]);
    const found = await call("lookup_identifier", {
      scheme: "podcast-feed",
      value: "feeds.example.com/1.xml",
      level: "work",
    });
    assert.deepEqual(
      (found["records"] as RecordAnswer[]).map((r) => r.id),
      [id],
    );
  });
});
