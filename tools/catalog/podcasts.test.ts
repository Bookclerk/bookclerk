// Podcasts from the export to the answers the Worker gives: which shows are
// listed, what their entries hold, which files a run writes, and the
// lookup, records, names and MCP routes over the published files.

import assert from "node:assert/strict";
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
import { showKey, type TextVectorsService } from "./episode-embed.ts";
import { SEARCH_FILES, searchFilePath } from "./search-files.ts";
import { REVISION, searchSet, vectorOf } from "./test-support/search-set.ts";
import { MANIFEST_KEY } from "./storage.ts";
import { publishEpisodes } from "./show-episodes.ts";
import { seed } from "./test-support/fuzz.ts";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";
import {
  CHANGED_PATH,
  EPISODES_PATH,
  handle,
  LOOKUP_PATH,
  MCP_PATH,
  NAMES_PATH,
  RECORDS_PATH,
  SIMILAR_PODCASTS_PATH,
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
   * @param vectors - What embeds texts, where it is bound.
   * @returns The answer; empty when it is no JSON.
   */
  async function ask(
    path: string,
    body: unknown,
    headers: Record<string, string> = {},
    status = 200,
    vectors?: TextVectorsService,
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
      ...(vectors === undefined ? {} : { TEXT_VECTORS: vectors }),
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
    const shows = [show(1, { title: "The History Hour" }), show(2, { title: "Knitting Now" })];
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
    // Both shows and one that has left the list are searched for by meaning.
    const own = searchSet([
      { n: BigInt(`0x${showKey(1)}`), title: "The History Hour", near: { 0: 1 } },
      { n: BigInt(`0x${showKey(2)}`), title: "Knitting Now", near: { 0: 1, 1: 0.3 } },
      { n: BigInt(`0x${showKey(3)}`), title: "Gone", near: { 0: 1, 1: 0.2 } },
      ...Array.from({ length: 60 }, (_, i) => ({
        n: BigInt(`0x${showKey(100 + i)}`),
        title: `Other ${i}`,
        near: { [4 + (i % 9)]: 1 },
      })),
    ]);
    const set = { name: "shows", gone: 0, search: own.manifest };
    objects.set(EPISODE_SETS_KEY, episodeSetsBytes({ sets: [set], retired: [] }));
    for (const file of SEARCH_FILES)
      objects.set(
        setPiecePath(set, file, 0),
        own.files.get(searchFilePath(own.manifest.generation, file)) ?? new Uint8Array(),
      );
    return { objects, bucket: memoryBucket(objects), id: formatId(await podcastWorkId(1)) };
  })();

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
    const texts: string[] = [];
    const made = (revision = REVISION): TextVectorsService => ({
      embed: async (batch) => {
        texts.push(...batch);
        return { ok: true, model: "tiny", revision, vectors: [vectorOf({ 0: 1 })] };
      },
    });
    const guid = { scheme: PODCAST_LABELS.guid, value: "00000000-0000-5000-8000-000000000001" };
    const key = [...(await indexKey(guid))].map((b) => b.toString(16).padStart(2, "0")).join("");
    for (const body of [{ show: 1 }, { key, limit: 5 }]) {
      const { podcasts } = (await ask(SIMILAR_PODCASTS_PATH, body, {}, 200, made())) as {
        podcasts: { title: string; score: number; podcast: PodcastData }[];
      };
      assert.deepEqual(
        podcasts.map(({ title }) => title),
        ["Knitting Now"],
      );
      const [{ score, podcast }] = podcasts as [(typeof podcasts)[0]];
      assert.ok(score > 0.5 && score <= 1, String(score));
      assert.deepEqual(
        [podcast.podcastIndex, podcast.author, podcast.feed],
        [2, "Author 2", "https://feeds.example.com/2.xml"],
      );
    }
    // The text is the one the weekly run has embedded.
    const { text } = await showEntries(show(1, { title: "The History Hour" }), TODAY, false);
    assert.deepEqual(texts, [text, text]);

    const status = (body: unknown, code: number, vectors?: TextVectorsService) =>
      ask(SIMILAR_PODCASTS_PATH, body, {}, code, vectors);
    await status({ show: 3 }, 404, made());
    await status({ key: "0".repeat(32) }, 404, made());
    await status({ show: 0 }, 400, made());
    await status({ show: 1 }, 503);
    await status({ show: 1 }, 503, made("another"));
    await status({ show: 1 }, 503, { embed: async () => ({ ok: false, reason: "busy" }) });
    await status({ show: 1 }, 503, { embed: () => Promise.reject(new Error("down")) });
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
