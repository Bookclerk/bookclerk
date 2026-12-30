// The hourly feed checks: requests to the shows' sites, a round over one
// part in the bucket, announcements, the list of changed shows, and the
// Workflow that runs them.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { env as bindings, type WorkflowStep } from "cloudflare:workers";

import {
  checkDue,
  decodeFeed,
  fetchFeed,
  MAX_FEED_BYTES,
  retryAfter,
  ROUND_LIMITS,
  type ChangedShow,
  type RoundTools,
} from "./feed-check.ts";
import { isOpenAddress, USER_AGENT } from "./open-address.ts";
import {
  changedAfter,
  CHANGED_INDEX_KEY,
  CHANGED_KEPT,
  changedKey,
  askHubs,
  changesKeys,
  nextRound,
  checkPart,
  feedStateKey,
  gatherSignals,
  parseChangedIndex,
  parseNumbers,
  publishChanged,
  signalsKey,
} from "./feed-parts.ts";
import {
  parseFeedRun,
  runHour,
  runPart,
  startFeedRun,
  type FeedRun,
  type RunTools,
} from "./feed-runs.ts";
import {
  FEED_PARTS,
  feedListText,
  feedStateText,
  parseFeedState,
  syncFeeds,
  type FeedState,
} from "./feed-state.ts";
import {
  feedListPath,
  nextManifest,
  PODCAST_MANIFEST_KEY,
  podcastManifestBytes,
} from "./podcast-files.ts";
import type { Push } from "./podcast-hubs.ts";
import type { HubNotices } from "./podcast-notices.ts";
import { NEWEST_CHANGES, type Signals } from "./podcast-signals.ts";
import { waitingChanges, type TextVectorsService } from "./episode-embed.ts";
import { readShowEpisodes } from "./show-episodes.ts";
import { seed } from "./test-support/fuzz.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import worker, { FEED_CRON, type Env } from "./worker.ts";
import { CONTEXT } from "./test-support/context.ts";

/** The hour of these tests, hours since the Unix epoch. */
const HOUR = 499_587;

/** Its start in seconds. */
const NOW = HOUR * 3600;

/** What a site answers to one request. */
type Site = (url: string, headers: Headers, init: RequestInit) => Response | Promise<Response>;

/**
 * A network of one function.
 *
 * @param site - Answers each request.
 * @returns fetch, and the addresses asked so far.
 */
function network(site: Site): { fetcher: typeof fetch; asked: string[] } {
  const asked: string[] = [];
  return {
    asked,
    fetcher: async (input, init) => {
      const url = String(input);
      asked.push(url);
      return site(url, new Headers(init?.headers), init ?? {});
    },
  };
}

/**
 * Tools whose clock moves only when something waits.
 *
 * @param site - Answers each request.
 * @returns The tools, the addresses asked and the waits.
 */
function tools(site: Site): RoundTools & { asked: string[]; waits: number[] } {
  let ms = NOW * 1000;
  const waits: number[] = [];
  return {
    ...network(site),
    waits,
    clock: () => ms,
    sleep: async (wait) => {
      waits.push(wait);
      ms += wait;
    },
  };
}

/**
 * A feed.
 *
 * @param episodes - Its episodes' numbers, newest first; a day apart.
 * @returns The document.
 */
function rss(episodes: number[]): string {
  const items = episodes.map(
    (n) =>
      `<item><title>Episode ${n}</title><guid>g${n}</guid><pubDate>${new Date((NOW - 1e6 + n * 86_400) * 1000).toUTCString()}</pubDate><description>About ${n}</description><enclosure url="https://cdn.example.com/${n}.mp3" type="audio/mpeg"/></item>`,
  );
  return `<rss><channel><title>Show</title>${items.join("")}</channel></rss>`;
}

/**
 * A feed never read.
 *
 * @param show - Its show's number.
 * @param over - What else is remembered.
 * @returns Its state, due now.
 */
function fresh(show: number, over: Partial<FeedState> = {}): FeedState {
  const feed = `https://feeds.example.com/${show}.xml`;
  return { show, feed, next: NOW, earliest: NOW, failures: 0, ...over };
}

/** States by their shows' numbers. */
const byShow = (...states: FeedState[]): Map<number, FeedState> =>
  new Map(states.map((state) => [state.show, state]));

describe("asking for a feed", () => {
  it("asks only hosts on the open internet", () => {
    const open = (address: string): boolean => isOpenAddress(new URL(address));
    for (const good of [
      "https://feeds.example.com/x",
      "http://example.co.uk:8080/",
      "https://1.example.com",
      "https://localhost.example.com/",
    ])
      assert.ok(open(good), good);
    for (const bad of [
      "http://127.0.0.1/",
      "http://2130706433/",
      "http://0x7f.1/",
      "http://[::1]/",
      "http://localhost/",
      "http://metadata.google.internal/",
      "http://printer.local/",
      "http://intranet/",
      "http://nas.lan./",
      "ftp://example.com/",
      "https://user:pass@example.com/",
    ])
      assert.ok(!open(bad), bad);
  });

  it("names itself and sends back what the server said last time", async () => {
    const { fetcher } = network((_url, headers, init) => {
      assert.equal(headers.get("user-agent"), USER_AGENT);
      assert.equal(headers.get("if-none-match"), '"abc"');
      assert.equal(headers.get("if-modified-since"), "yesterday");
      assert.equal(init.redirect, "manual");
      return new Response(null, { status: 304 });
    });
    const state = fresh(1, { etag: '"abc"', modified: "yesterday" });
    assert.deepEqual(await fetchFeed(state, NOW, fetcher), { kind: "same" });
  });

  it("follows a few redirects, never into a private network", async () => {
    const hop = (to: string): Response =>
      new Response(null, { status: 302, headers: { location: to } });
    const good = network((url) =>
      url.endsWith("/moved") ? new Response("x") : hop("https://other.example.org/moved"),
    );
    assert.equal((await fetchFeed(fresh(1), NOW, good.fetcher)).kind, "body");
    const inward = network(() => hop("http://169.254.169.254/latest/meta-data"));
    assert.equal((await fetchFeed(fresh(1), NOW, inward.fetcher)).kind, "failed");
    assert.equal(inward.asked.length, 1);
    const loop = network((url) => hop(url));
    assert.equal((await fetchFeed(fresh(1), NOW, loop.fetcher)).kind, "failed");
    assert.equal(loop.asked.length, 6);
    const nowhere = network(() => new Response(null, { status: 302 }));
    assert.equal((await fetchFeed(fresh(1), NOW, nowhere.fetcher)).kind, "failed");
  });

  it("reads no more than the limit", async () => {
    const piece = new Uint8Array(1024 * 1024).fill(97);
    let sent = 0;
    let cancelled = false;
    const endless = new ReadableStream<Uint8Array>({
      pull(controller) {
        sent++;
        controller.enqueue(piece);
      },
      cancel() {
        cancelled = true;
      },
    });
    const answer = await fetchFeed(fresh(1), NOW, network(() => new Response(endless)).fetcher);
    assert.ok(answer.kind === "body" && answer.cut);
    assert.equal(answer.bytes.length, MAX_FEED_BYTES);
    assert.ok(cancelled && sent <= 11);
  });

  it("takes an error or no answer for a failure, and hears how long to wait", async () => {
    const busy = network(
      () => new Response("", { status: 429, headers: { "retry-after": "7200" } }),
    );
    assert.deepEqual(await fetchFeed(fresh(1), NOW, busy.fetcher), {
      kind: "failed",
      wait: 7200,
      busy: true,
    });
    const down = network(() => {
      throw new Error("no route");
    });
    assert.deepEqual(await fetchFeed(fresh(1), NOW, down.fetcher), {
      kind: "failed",
      wait: 0,
      busy: false,
    });
    assert.equal(retryAfter(new Date((NOW + 60) * 1000).toUTCString(), NOW), 60);
    assert.equal(retryAfter("999999999", NOW), 7 * 86_400);
    for (const none of [null, "", "soon", "-5"]) assert.equal(retryAfter(none, NOW), 0);
  });

  it("reads the encoding a feed names", () => {
    const latin = new Uint8Array([0x3c, 0x61, 0x3e, 0xe9]);
    assert.equal(decodeFeed(latin, "text/xml; charset=ISO-8859-1"), "<a>é");
    const declared = `<?xml version="1.0" encoding="windows-1252"?>`;
    const bytes = new Uint8Array([...new TextEncoder().encode(declared), 0x80]);
    assert.equal(decodeFeed(bytes, "text/xml"), `${declared}€`);
    assert.equal(decodeFeed(new TextEncoder().encode("é"), "text/xml; charset=nonsense"), "é");
  });
});

describe("a round of checks", () => {
  it("reports every episode at first, then only what changed", async () => {
    let episodes = [3, 2, 1];
    const world = tools(() => new Response(rss(episodes), { headers: { etag: '"1"' } }));
    const feeds = byShow(fresh(1));
    const first = await checkDue(feeds, new Set(), world);
    assert.deepEqual([first.checked, first.failed, first.more], [1, 0, false]);
    const line = JSON.parse(first.changes[0]?.line ?? "") as { episodes: { title: string }[] };
    assert.deepEqual(
      line.episodes.map((e) => e.title),
      ["Episode 3", "Episode 2", "Episode 1"],
    );
    assert.ok(!("written" in (line.episodes[0] ?? {})));
    const state = feeds.get(1);
    assert.ok(state !== undefined && state.next > NOW && state.etag === '"1"');

    const again = async (announced: number[] = []) => {
      feeds.set(1, { ...(feeds.get(1) as FeedState), next: NOW, earliest: NOW });
      return checkDue(feeds, new Set(announced), world);
    };
    assert.deepEqual((await again()).changes, []);
    episodes = [4, 3, 1];
    const { changes } = await again([1]);
    const change = JSON.parse(changes[0]?.line ?? "") as { episodes: unknown[]; removed: string[] };
    assert.deepEqual([change.episodes.length, change.removed.length], [1, 1]);
    // The announcement led to a new episode, so announcements work for this show.
    assert.equal(feeds.get(1)?.announced, NOW);
  });

  it("reports what a feed's tags say of the show when that changes", async () => {
    let tags = "<p:medium>audiobook</p:medium>";
    let spaces = "";
    let episodes = [1];
    const world = tools(
      () =>
        new Response(
          rss(episodes)
            .replace("<rss>", `<rss xmlns:p="https://podcastindex.org/namespace/1.0">${spaces}`)
            .replace("<item>", `${tags}<item>`),
        ),
    );
    const feeds = byShow(fresh(1));
    const said = async (): Promise<unknown> => {
      feeds.set(1, { ...(feeds.get(1) as FeedState), next: NOW, earliest: NOW });
      const { changes } = await checkDue(feeds, new Set(), world);
      return changes[0] === undefined
        ? undefined
        : (JSON.parse(changes[0].line) as { tags?: unknown }).tags;
    };
    assert.deepEqual(await said(), { medium: "audiobook" });
    assert.equal(await said(), undefined, "the same document");
    assert.match(feeds.get(1)?.tags ?? "", /^[0-9a-f]{12}$/);
    spaces = " ";
    assert.equal(await said(), undefined, "another document that says the same");
    const many = (from: number): number[] => Array.from({ length: 101 }, (_, i) => from - i);
    episodes = many(200);
    assert.equal(await said(), undefined, "more episodes");
    episodes = many(500);
    assert.deepEqual(await said(), { medium: "audiobook" }, "its episodes are all replaced");
    tags = "";
    assert.deepEqual(await said(), {}, "it says nothing any more");
    assert.equal(feeds.get(1)?.tags, undefined);
  });

  it("checks what is due or announced, and nothing sooner than it allows", async () => {
    const world = tools(() => new Response(rss([1])));
    const later = NOW + 86_400;
    const feeds = byShow(
      fresh(1),
      fresh(2, { next: later }),
      fresh(3, { next: later }),
      fresh(4, { next: later, earliest: NOW + 7200 }),
    );
    const { checked } = await checkDue(feeds, new Set([3, 4, 99]), world);
    assert.equal(checked, 2);
    assert.deepEqual(world.asked.sort(), [
      "https://feeds.example.com/1.xml",
      "https://feeds.example.com/3.xml",
    ]);
    assert.equal(feeds.get(4)?.next, NOW + 7200);
  });

  it("keeps an announced feed due when the round ends before it", async () => {
    const world = tools(() => new Response(rss([1])));
    const later = NOW + 86_400;
    const feeds = byShow(fresh(1, { next: later }), fresh(2, { next: later }));
    const limits = { ...ROUND_LIMITS, checks: 1 };
    assert.equal((await checkDue(feeds, new Set([1, 2]), world, limits)).more, true);
    // The next hour has announcements of its own only.
    const { checked, more } = await checkDue(feeds, new Set(), world, limits);
    assert.deepEqual([checked, more], [1, false]);
    assert.deepEqual(
      world.asked,
      [1, 2].map((n) => `https://feeds.example.com/${n}.xml`),
    );
  });

  it("asks one host one thing at a time, with a pause", async () => {
    let open = 0;
    const world = tools(async () => {
      assert.equal(++open, 1);
      await Promise.resolve();
      open--;
      return new Response(rss([1]));
    });
    await checkDue(byShow(fresh(1), fresh(2), fresh(3)), new Set(), world);
    assert.deepEqual(world.waits, [ROUND_LIMITS.pauseMs, ROUND_LIMITS.pauseMs]);
  });

  it("leaves a host alone that asks for time", async () => {
    const world = tools(
      () => new Response("", { status: 503, headers: { "retry-after": "9000" } }),
    );
    const elsewhere = fresh(9, { feed: "https://elsewhere.example.org/9" });
    const feeds = byShow(fresh(1), fresh(2), elsewhere);
    const { checked, failed } = await checkDue(feeds, new Set(), world);
    assert.deepEqual([checked, failed, world.asked.length], [2, 2, 2]);
    assert.deepEqual([feeds.get(2)?.next, feeds.get(2)?.failures], [NOW + 9000, 0]);
    assert.equal(feeds.get(1)?.failures, 1);
  });

  it("stops at each limit and says that more is due", async () => {
    const world = (): RoundTools => tools(() => new Response(rss([2, 1])));
    const feeds = (): Map<number, FeedState> => byShow(fresh(1), fresh(2), fresh(3));
    for (const limit of [{ checks: 1 }, { bytes: 1 }, { found: 1 }, { timeMs: 1 }]) {
      const round = await checkDue(feeds(), new Set(), world(), { ...ROUND_LIMITS, ...limit });
      assert.deepEqual([round.checked, round.more], ["timeMs" in limit ? 2 : 1, true]);
    }
  });

  it("keeps what it knew when a site answers with something else", async () => {
    const world = tools(() => new Response("<html><title>Parked</title></html>"));
    const { feeds } = syncFeeds(
      parseFeedState(seed("feed_state", "two_shows.txt")) ?? new Map(),
      new Map([[5, "https://feeds.example.com/5.xml"]]),
      NOW,
    );
    const before = feeds.get(5);
    const due = { ...(before as FeedState), next: NOW };
    await checkDue(byShow(due), new Set(), world);
    const after = byShow(due);
    await checkDue(after, new Set(), world);
    assert.deepEqual(after.get(5)?.known, before?.known);
    assert.equal(after.get(5)?.failures, 1);
    // "Not changed" about a feed that was never read is no use either.
    const unread = byShow(fresh(1));
    await checkDue(
      unread,
      new Set(),
      tools(() => new Response(null, { status: 304 })),
    );
    assert.equal(unread.get(1)?.failures, 1);
  });
});

/**
 * A bucket with a manifest that lists some shows, all in part 1.
 *
 * @param shows - The shows' numbers.
 * @returns The bucket's objects.
 */
async function catalog(shows: number[]): Promise<Map<string, Uint8Array>> {
  const objects = new Map<string, Uint8Array>();
  const feeds: string[] = [];
  for (let part = 0; part < FEED_PARTS; part++) {
    const own = part === 1 ? shows : [];
    const text = feedListText(own.map((n) => [n, `https://feeds.example.com/${n}.xml`] as const));
    const bytes = new TextEncoder().encode(text);
    const path = await feedListPath(part, bytes);
    objects.set(path, bytes);
    feeds.push(path);
  }
  const state = `podcasts/state-${"0".repeat(16)}.txt`;
  const made = { export: "2026-12-26", shows: shows.length, state, feeds, files: [] };
  const { manifest } = nextManifest(made, undefined, NOW);
  objects.set(PODCAST_MANIFEST_KEY, podcastManifestBytes(manifest));
  return objects;
}

/** An object's text. */
const textOf = (objects: ReadonlyMap<string, Uint8Array>, key: string): string =>
  new TextDecoder().decode(objects.get(key));

describe("a feed's hub", () => {
  const push: Push = {
    hub: "https://hub.example.com/",
    topic: "https://feeds.example.com/1.xml",
    next: NOW,
    tries: 0,
    missed: 0,
  };
  const until = NOW + 864_000;
  const callback = async (show: number, topic: string): Promise<string> => `to:${show}:${topic}`;

  it("is taken from the feed, and counts as silent when it tells of nothing", async () => {
    let episodes = [1];
    const world = tools(
      () => new Response(rss(episodes), { headers: { link: `<${push.hub}>; rel=hub` } }),
    );
    const feeds = byShow(fresh(1));
    const again = async (announced: number[] = [], at: number = NOW): Promise<FeedState> => {
      episodes = [(episodes[0] ?? 0) + 1, ...episodes];
      feeds.set(1, { ...(feeds.get(1) as FeedState), next: NOW, earliest: NOW });
      await checkDue(feeds, new Set(announced), { ...world, clock: () => at * 1000 });
      return feeds.get(1) as FeedState;
    };
    // The first read proves nothing, nor does a hub that has not confirmed.
    assert.deepEqual((await again()).push, push);
    const unleased = await again();
    assert.deepEqual([unleased.push?.missed, unleased.found], [0, NOW]);
    feeds.set(1, { ...unleased, push: { ...push, until } });
    assert.equal((await again()).push?.missed, 1);
    assert.equal((await again()).push?.missed, 2);
    const told = await again([1]);
    assert.deepEqual([told.push?.missed, told.announced, told.found], [0, NOW, undefined]);
    // Announcements that fail to come are no longer relied on.
    const missed = await again([], NOW + 60);
    assert.deepEqual([missed.announced, missed.found], [undefined, NOW + 60]);
  });

  it("is believed when its call comes soon after a check", async () => {
    const world = tools(() => new Response(rss([1])));
    const held = (found: number): FeedState =>
      fresh(1, { found, next: NOW + 99_999, earliest: NOW + 60, push: { ...push, missed: 2 } });
    const feeds = byShow(held(NOW - 3600));
    await checkDue(feeds, new Set([1]), world);
    const { announced, found, next, push: hub } = feeds.get(1) as FeedState;
    assert.deepEqual([announced, found, hub?.missed], [NOW - 3600, undefined, 0]);
    assert.equal(next, NOW + 60);
    const late = byShow(held(NOW - 86_400));
    await checkDue(late, new Set([1]), world);
    assert.deepEqual([late.get(1)?.announced, late.get(1)?.push?.missed], [undefined, 2]);
    assert.deepEqual(world.asked, []);
  });

  it("is asked when its time has come, and left alone when it is of no use", async () => {
    const at = (host: string, over: Partial<Push> = {}): Partial<FeedState> => ({
      push: { ...push, hub: `https://${host}.example.com/`, ...over },
    });
    const feeds = byShow(
      fresh(1, at("good")),
      fresh(2, at("no")),
      fresh(3, at("silent", { missed: 3, until })),
      fresh(4, at("good", { next: NOW + 1 })),
      fresh(5),
    );
    const world = tools((url) => new Response(null, { status: url.includes("no.") ? 404 : 202 }));
    assert.equal(await askHubs(new Map(feeds), world), 0, "nothing can be called");
    assert.equal(await askHubs(feeds, { ...world, callback }), 2);
    assert.deepEqual(world.asked.sort(), ["https://good.example.com/", "https://no.example.com/"]);
    const pushes = [1, 2, 3, 4].map((show) => feeds.get(show)?.push);
    assert.deepEqual(
      pushes.map((p) => p?.tries),
      [1, 0, 0, 0],
    );
    assert.deepEqual(
      pushes.map((p) => ((p?.next ?? 0) - NOW) / 86_400 >= 180),
      [false, true, true, false],
    );
    assert.equal(pushes[2]?.until, undefined);
    assert.equal(feeds.get(5)?.push, undefined);
  });

  it("is not asked again in a round when it is busy, nor are more than fit", async () => {
    const many = (host: (show: number) => string): Map<number, FeedState> =>
      byShow(
        ...Array.from({ length: 150 }, (_, i) =>
          fresh(i + 1, { push: { ...push, hub: `https://${host(i)}.example.com/` } }),
        ),
      );
    const down = tools(() => new Response(null, { status: 503 }));
    const one = many(() => "hub");
    assert.ok((await askHubs(one, { ...down, callback })) <= 4);
    assert.equal(one.get(150)?.push?.tries, 0);
    const up = tools(() => new Response(null, { status: 202 }));
    assert.equal(
      await askHubs(
        many((i) => `h${i}`),
        { ...up, callback },
      ),
      100,
    );
    let ms = NOW * 1000;
    const slow = { ...up, callback, clock: () => (ms += 20_000) };
    assert.ok(
      (await askHubs(
        many((i) => `h${i}`),
        slow,
      )) < 10,
    );
  });

  it("tells a part how long it calls", async () => {
    const objects = await catalog([1]);
    const state = fresh(1, { next: NOW + 1e6, push: { ...push, tries: 1, next: NOW + 1e5 } });
    objects.set(feedStateKey(1), new TextEncoder().encode(feedStateText([state])));
    const signals: Signals = {
      block: 1,
      since: 1,
      feeds: [],
      numbers: [],
      notice: 4,
      leases: [
        { show: 1, until },
        { show: 65, until },
      ],
    };
    objects.set(signalsKey(HOUR), new TextEncoder().encode(JSON.stringify(signals)));
    const world = tools(() => new Response(null, { status: 202 }));
    await checkPart(memoryBucket(objects), { hour: HOUR, part: 1 }, 0, { ...world, callback });
    const after = parseFeedState(textOf(objects, feedStateKey(1)));
    assert.deepEqual(after?.get(1)?.push, { ...push, next: NOW + 691_200, until });
    assert.deepEqual(world.asked, []);
  });
});

describe("a part's round", () => {
  it("goes on after the last one that left a file", () => {
    const keys = [changesKeys(HOUR, 5, 2), changesKeys(HOUR, 5, 10), changesKeys(HOUR, 6, 30)];
    const names = keys.flatMap(({ changes, shows }) => [changes, shows]);
    assert.deepEqual(
      [5, 6, 7].map((part) => nextRound(names, part)),
      [11, 31, 0],
    );
  });

  it("does nothing before the part is seeded", async () => {
    const world = tools(() => new Response(rss([1])));
    const done = await checkPart(
      memoryBucket(await catalog([1])),
      { hour: HOUR, part: 1 },
      0,
      world,
    );
    assert.deepEqual([done.seeded, world.asked], [false, []]);
  });

  it("writes what changed and what to remember, and drops shows no longer listed", async () => {
    const objects = await catalog([1, 65]);
    objects.set(
      feedStateKey(1),
      new TextEncoder().encode(feedStateText([fresh(65, { next: NOW + 1e6 }), fresh(129)])),
    );
    const signals: Signals = {
      block: 1,
      since: 1,
      feeds: ["feeds.example.com/65.xml"],
      numbers: [12345],
      notice: 0,
      leases: [],
    };
    objects.set(signalsKey(HOUR), new TextEncoder().encode(JSON.stringify(signals)));
    const world = tools(() => new Response(rss([2, 1])));
    const run = { hour: HOUR, part: 1 };
    const done = await checkPart(memoryBucket(objects), run, 0, world);
    assert.deepEqual(done, {
      seeded: true,
      checked: 2,
      failed: 0,
      changed: 3,
      asked: 0,
      more: false,
    });
    const keys = changesKeys(HOUR, 1, 0);
    assert.deepEqual(parseNumbers(textOf(objects, keys.shows)), [1, 65, 129]);
    // Each show's episodes are published before the round is remembered.
    for (const [show, count] of [
      [1, 2],
      [65, 2],
      [129, undefined],
    ] as const)
      assert.equal(
        (await readShowEpisodes(memoryBucket(objects), show))?.lines.length,
        count,
        String(show),
      );
    const lines = textOf(objects, keys.changes).trim().split("\n");
    // The title comes along, since an episode is searched for by its show's too.
    const { title } = JSON.parse(lines[0] ?? "") as { title?: string };
    assert.ok(title !== undefined && title !== "");
    assert.equal((await readShowEpisodes(memoryBucket(objects), 1))?.title, title);
    assert.deepEqual(JSON.parse(lines[2] ?? ""), {
      show: 129,
      replaced: true,
      episodes: [],
      removed: [],
    });
    assert.deepEqual(
      [...(parseFeedState(textOf(objects, feedStateKey(1)))?.keys() ?? [])],
      [1, 65],
    );
  });

  it("says that an old episode published anew was known", async () => {
    const objects = await catalog([1]);
    const bucket = memoryBucket(objects);
    objects.set(feedStateKey(1), new TextEncoder().encode(feedStateText([fresh(1)])));
    const numbers = Array.from({ length: 60 }, (_, i) => 60 - i);
    const found = async (feed: string, round: number, at: number): Promise<ChangedShow> => {
      const world = { ...tools(() => new Response(feed)), clock: () => at * 1000 };
      await checkPart(bucket, { hour: HOUR, part: 1 }, round, world);
      return JSON.parse(textOf(objects, changesKeys(HOUR, 1, round).changes)) as ChangedShow;
    };
    assert.equal((await found(rss(numbers), 0, NOW)).changed, undefined);
    // The third episode takes the place of a 62nd: its id with a later date.
    const anew = rss([62, 61, ...numbers.filter((n) => n !== 3)]).replace("g62<", "g3<");
    const { episodes, changed } = await found(anew, 1, NOW + 1e7);
    assert.deepEqual(
      episodes.map(({ guid }) => guid),
      ["g3", "g61"],
    );
    assert.deepEqual(changed, [episodes[0]?.id]);
  });

  it("keeps what a round found that is done again", async () => {
    const objects = await catalog([1, 65]);
    const bucket = memoryBucket(objects);
    const state = (next: number): Uint8Array =>
      new TextEncoder().encode(feedStateText([fresh(1), fresh(65, { next })]));
    objects.set(feedStateKey(1), state(NOW + 60));
    const world = tools(() => new Response(rss([1])));
    const run = { hour: HOUR, part: 1 };
    assert.equal((await checkPart(bucket, run, 0, world)).changed, 1);
    // The other show falls due before the step is tried again.
    const later = { ...world, clock: () => (NOW + 61) * 1000 };
    assert.equal((await checkPart(bucket, run, 0, later)).changed, 1);
    const found = [0, 1].map((n) => textOf(objects, changesKeys(HOUR, 1, n).shows));
    assert.deepEqual(found, ["1\n", "65\n"]);
    assert.equal((await waitingChanges(bucket)).length, 2);
    assert.equal(await publishChanged(bucket, HOUR), 2);
  });

  it("stops rather than forget its shows", async () => {
    const run = { hour: HOUR, part: 1 };
    const world = tools(() => new Response(rss([1])));
    const broken = async (key: string, text: string): Promise<void> => {
      const objects = await catalog([1]);
      objects.set(feedStateKey(1), new Uint8Array());
      objects.set(key, new TextEncoder().encode(text));
      const before = objects.get(feedStateKey(1));
      await assert.rejects(checkPart(memoryBucket(objects), run, 0, world), /malformed|unreadable/);
      assert.equal(objects.get(feedStateKey(1)), before);
    };
    await broken(feedStateKey(1), "{}\n");
    await broken(PODCAST_MANIFEST_KEY, "{}");
    const [list = ""] = [...(await catalog([1])).keys()].filter((key) => key.includes("/f-01-"));
    await broken(list, "1 nowhere\n");
  });

  it("keeps a moved feed's episodes and forgets what its old server said", () => {
    const held = byShow(
      fresh(1, { etag: "x", next: NOW + 9, known: { episodes: "", all: true }, announced: 5 }),
    );
    const { feeds, unlisted } = syncFeeds(held, new Map([[1, "https://new.example.com/"]]), NOW);
    assert.deepEqual(
      [...feeds.values()],
      [
        {
          ...fresh(1, { known: { episodes: "", all: true }, announced: 5 }),
          feed: "https://new.example.com/",
        },
      ],
    );
    assert.deepEqual(unlisted, []);
  });
});

describe("announcements", () => {
  /** Answers as both sources do: 120 new blocks and two change files. */
  const sources: Site = (url, _headers, init) => {
    if (url === "https://api.hive.blog") {
      const body = JSON.parse(String(init.body)) as { method: string; params: { count: number } };
      if (body.method.startsWith("database_api"))
        return new Response(seed("podcast_signals", "head.json"));
      assert.ok(body.params.count <= 50);
      return new Response(seed("podcast_signals", "blocks.json"));
    }
    const text = seed("podcast_signals", "changes.json");
    if (url === NEWEST_CHANGES) return new Response(text);
    return new Response(text.replace("1798513541", "1798513361").replace("5615744", "77"));
  };

  it("reads on from the last run", async () => {
    const world = network(sources);
    const before = {
      block: 112_936_664 - 120,
      since: 1_798_513_181,
      feeds: [],
      numbers: [],
      notice: 0,
      leases: [],
    };
    // Every change file here links to the same one, so the walk ends when it comes again.
    const { signals, problems } = await gatherSignals(before, NOW, world.fetcher);
    assert.deepEqual(problems, []);
    assert.equal(world.asked.filter((url) => url.includes("hive")).length, 4);
    assert.deepEqual([signals.block, signals.since], [112_936_664, 1_798_513_541]);
    assert.deepEqual(
      [...signals.numbers].sort((a, b) => a - b),
      [77, 5_315_425, 5_615_744],
    );
    assert.equal(signals.feeds.length, 3);
    assert.equal(world.asked.filter((url) => url.includes("tracking")).length, 3);
  });

  it("takes in what hubs said since the last run", async () => {
    const lease = { show: 9, until: NOW + 5 };
    const { fetcher } = network(() => new Response("{}", { status: 500 }));
    const asked: number[] = [];
    const notices = async (after: number): Promise<HubNotices> => {
      asked.push(after);
      return { last: 12, changed: [3, 7], leases: [lease] };
    };
    const { signals } = await gatherSignals(undefined, NOW, fetcher, notices);
    assert.deepEqual(asked, [0]);
    assert.deepEqual([signals.numbers, signals.notice, signals.leases], [[3, 7], 12, [lease]]);
    await gatherSignals(signals, NOW, fetcher, notices);
    assert.deepEqual(asked, [0, 12]);
  });

  it("goes on without a source that fails, and from the same place next time", async () => {
    const before = {
      block: 7,
      since: 9,
      feeds: ["old"],
      numbers: [1],
      notice: 5,
      leases: [{ show: 1, until: 2 }],
    };
    const down = (): Promise<never> => Promise.reject(new Error("no object"));
    for (const status of [500, 200]) {
      const { fetcher } = network(() => new Response("{}", { status }));
      const { signals, problems } = await gatherSignals(before, NOW, fetcher, down);
      assert.deepEqual(signals, { ...before, feeds: [], numbers: [], leases: [] });
      assert.equal(problems.length, 3);
    }
  });
});

describe("the list of changed shows", () => {
  /** Puts a round's show numbers. */
  const found = (
    objects: Map<string, Uint8Array>,
    hour: number,
    part: number,
    text: string,
  ): void => void objects.set(changesKeys(hour, part, 0).shows, new TextEncoder().encode(text));

  it("holds each round once, late ones in the next hour's", async () => {
    const objects = new Map<string, Uint8Array>();
    const bucket = memoryBucket(objects);
    assert.equal(await changedAfter(bucket, 0), undefined);
    found(objects, HOUR, 1, "1\n65\n");
    found(objects, HOUR, 2, "2\n");
    assert.equal(await publishChanged(bucket, HOUR), 3);
    // Run again, it changes nothing.
    found(objects, HOUR, 3, "3\n");
    assert.equal(await publishChanged(bucket, HOUR), 0);
    found(objects, HOUR + 1, 2, "2\n66\n");
    assert.equal(await publishChanged(bucket, HOUR + 1), 3);
    const latest = HOUR + 1;
    assert.deepEqual(await changedAfter(bucket, HOUR - 1), {
      hour: HOUR,
      latest,
      complete: true,
      shows: [1, 2, 65],
    });
    assert.deepEqual((await changedAfter(bucket, HOUR))?.shows, [2, 3, 66]);
    assert.deepEqual(await changedAfter(bucket, latest), {
      hour: latest,
      latest,
      complete: true,
      shows: [],
    });
    assert.equal((await changedAfter(bucket, 5))?.complete, false);
  });

  it("tells what changed while no list was made", async () => {
    const objects = new Map<string, Uint8Array>();
    const bucket = memoryBucket(objects);
    await publishChanged(bucket, HOUR);
    found(objects, HOUR + 1, 1, "7\n");
    assert.equal(await publishChanged(bucket, HOUR + 3), 1);
    const list = { hour: HOUR + 3, latest: HOUR + 3, complete: true, shows: [7] };
    assert.deepEqual(await changedAfter(bucket, HOUR), list);
    // A failed run done again adds no list behind the newest, and nothing is told twice.
    assert.equal(await publishChanged(bucket, HOUR + 2), 0);
    assert.deepEqual(await changedAfter(bucket, HOUR), list);
    assert.equal(await publishChanged(bucket, HOUR + 4), 0);
    // After an outage longer than rounds are kept, they are told before they go.
    found(objects, HOUR + 5, 1, "8\n");
    assert.equal(await publishChanged(bucket, HOUR + 90), 1);
    assert.ok(!objects.has(changesKeys(HOUR + 5, 1, 0).shows));
  });

  it("deletes lists past their time", async () => {
    const objects = new Map<string, Uint8Array>();
    const bucket = memoryBucket(objects);
    await publishChanged(bucket, HOUR);
    objects.set(signalsKey(HOUR), new Uint8Array());
    const { changes, shows } = changesKeys(HOUR, 1, 0);
    objects.set(shows, new Uint8Array());
    objects.set(changes, new Uint8Array(1));
    await publishChanged(bucket, HOUR + CHANGED_KEPT);
    // The round's numbers were read; its changes wait until they are embedded.
    assert.deepEqual([objects.has(shows), objects.has(changes)], [false, true]);
    assert.deepEqual(
      [...objects.keys()].sort(),
      [CHANGED_INDEX_KEY, changedKey(HOUR + CHANGED_KEPT), changes].sort(),
    );
  });

  it("refuses files that make no sense", async () => {
    for (const text of [
      "",
      "[]",
      "null",
      '{"hours":[2,1],"counted":[]}',
      '{"hours":[1]}',
      '{"hours":[1],"counted":[1]}',
    ])
      assert.equal(parseChangedIndex(text), undefined, text);
    for (const text of ["1", "0\n", "1\n\n", "a\n"]) assert.equal(parseNumbers(text), undefined);
    const bucket = memoryBucket();
    await bucket.put(CHANGED_INDEX_KEY, new TextEncoder().encode("{}"));
    await assert.rejects(publishChanged(bucket, HOUR), /malformed/);
    await assert.rejects(changedAfter(bucket, 1), /malformed/);
    await bucket.put(
      CHANGED_INDEX_KEY,
      new TextEncoder().encode(JSON.stringify({ hours: [HOUR], counted: [] })),
    );
    await assert.rejects(changedAfter(bucket, 1), /missing/);
    found(new Map(), HOUR, 1, "");
  });
});

/**
 * A Workflow's steps, run at once.
 *
 * @returns The steps, and the names and waits so far.
 */
function steps(): { step: WorkflowStep; log: string[] } {
  const log: string[] = [];
  const step = {
    do: async (name: string, _config: unknown, callback: () => Promise<unknown>) => {
      log.push(name);
      return callback();
    },
    sleep: async (name: string, ms: number) => void log.push(`${name} ${ms}`),
    sleepUntil: async (name: string, at: Date) => void log.push(`${name} ${at.getTime()}`),
  };
  return { step: step as unknown as WorkflowStep, log };
}

describe("the hourly run", () => {
  it("reads its parameters", () => {
    assert.deepEqual(parseFeedRun({ hour: HOUR }), { hour: HOUR });
    assert.deepEqual(parseFeedRun({ hour: HOUR, part: 63 }), { hour: HOUR, part: 63 });
    for (const wrong of [
      null,
      "x",
      {},
      { hour: 0 },
      { hour: 1.5 },
      { hour: 1, part: 64 },
      { hour: 1, part: "1" },
    ])
      assert.equal(parseFeedRun(wrong), undefined);
  });

  it("is named by its hour, so that none runs twice", async () => {
    const made: unknown[] = [];
    const create = async (options: unknown): Promise<unknown> => made.push(options);
    const PODCAST_FEEDS = { create } as unknown as Workflow<FeedRun>;
    await startFeedRun({ PODCAST_FEEDS }, NOW * 1000 + 300_000);
    assert.deepEqual(made, [{ id: `feeds-${HOUR}`, params: { hour: HOUR } }]);
  });

  it("starts from its cron only when it is turned on", async () => {
    const crons = JSON.parse((bindings as unknown as { CRONS: string }).CRONS) as string[];
    assert.ok(crons.includes(FEED_CRON));
    const made: unknown[] = [];
    const run = { cron: FEED_CRON, scheduledTime: NOW * 1000 } as ScheduledController;
    const env = { PODCAST_FEEDS: { create: async (options: unknown) => made.push(options) } };
    for (const setting of [undefined, "", "wikidata"])
      await worker.scheduled(
        run,
        { ...env, SCHEDULED_IMPORTS: setting } as unknown as Env,
        CONTEXT,
      );
    assert.equal(made.length, 0);
    await worker.scheduled(
      run,
      { ...env, SCHEDULED_IMPORTS: "podcast-feeds" } as unknown as Env,
      CONTEXT,
    );
    assert.equal(made.length, 1);
  });

  it("gathers, starts the seeded parts, and publishes what they found", async () => {
    const objects = await catalog([1]);
    objects.set(feedStateKey(1), new Uint8Array());
    const world = tools((url) =>
      url.startsWith("https://feeds.") ? new Response(rss([1])) : new Response("", { status: 500 }),
    );
    const leases = new Map<string, string>();
    const run: RunTools = {
      ...world,
      bucket: memoryBucket(objects),
      lease: async (key, holder, _now, seconds) => {
        if ((leases.get(key) ?? holder) !== holder) return false;
        if (seconds === 0) leases.delete(key);
        else leases.set(key, holder);
        return true;
      },
      start: async (instances) => {
        assert.deepEqual(instances, [{ id: `feeds-${HOUR}-01`, params: { hour: HOUR, part: 1 } }]);
        for (const { id, params } of instances) {
          const { step, log } = steps();
          const rounds = await runPart(
            { hour: params.hour, part: params.part ?? 0 },
            id,
            step,
            run,
          );
          assert.deepEqual(
            rounds.map((r) => r.checked),
            [1],
          );
          assert.deepEqual(log, ["until its turn 35000", "round 0"]);
        }
      },
    };
    const { step, log } = steps();
    const done = await runHour(HOUR, NOW * 1000, step, run);
    assert.deepEqual([done.announced, done.problems.length, done.changed], [0, 2, 1]);
    assert.deepEqual(log, [
      "announcements",
      "start the parts",
      `while the parts run ${NOW * 1000 + 3_000_000}`,
      "changed shows",
    ]);
    assert.equal(leases.size, 0);

    // With the model bound the next hour embeds what waits; a failure leaves it waiting.
    const waiting = changesKeys(HOUR, 1, 0).changes;
    const later = { ...run, start: async () => undefined };
    const embed = async (texts: readonly string[]): ReturnType<TextVectorsService["embed"]> => ({
      ok: true,
      model: "bookclerk-a8m-1",
      revision: "0".repeat(32),
      vectors: texts.map(() => new Float32Array(16).fill(1)),
    });
    const failing = { embed: () => Promise.reject(new Error("down")) };
    const broken = await runHour(HOUR + 1, NOW, steps().step, { ...later, vectors: failing });
    assert.deepEqual([broken.embedded, objects.has(waiting)], [0, true]);
    const made = await runHour(HOUR + 2, NOW, steps().step, { ...later, vectors: { embed } });
    assert.deepEqual([made.embedded, objects.has(waiting)], [1, false]);

    // A part whose last hour is still going is left for the next.
    leases.set("leases/podcast-feeds-01", "another");
    assert.deepEqual(await runPart({ hour: HOUR, part: 1 }, "me", steps().step, run), []);
  });
});
