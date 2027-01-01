// Shortened public Apple results. All outbound requests use a closed mock.
import assert from "node:assert/strict";
import { afterEach, it, vi } from "vitest";
import { parseAppleEpisodes, recentEpisodes } from "./apple-episodes.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

/** The public Darknet Diaries show number, unrelated to the Podcast Index id. */
const SHOW = 1296350485;
/** Two real tracks and their show header, with synthetic canaries in unused fields. */
const DARKNET = seed("apple_episodes", "darknet.json");

afterEach(() => {
  vi.unstubAllGlobals();
});

it("uses the collection's exact tracks, newest first, with public pages only", () => {
  const rows = parseAppleEpisodes(SHOW, DARKNET);
  assert.equal(rows.length, 2);
  assert.deepEqual(rows[0], {
    id: "a-1000807172576",
    page: "https://podcasts.apple.com/podcast/id1296350485?i=1000807172576",
    title: "NoirNet 2",
    at: 1797321600,
    seconds: 2101,
    notes: "A holiday special: NoirNet 2.",
  });
  assert.equal(rows[1]?.explicit, true);
  assert.equal(rows[1]?.seconds, 3886);
  assert.doesNotMatch(JSON.stringify(rows), /private|sponsor/i);
  const audio = seed("apple_episodes", "audio.json");
  const video = seed("apple_episodes", "video.json");
  assert.deepEqual(
    parseAppleEpisodes(79016499, audio).map((e) => e.id),
    ["a-1000809996554", "a-1000809996553"],
  );
  assert.equal(parseAppleEpisodes(593053325, video)[0]?.id, "a-1000809998543");
  assert.deepEqual(parseAppleEpisodes(593053325, audio), []);
  assert.deepEqual(parseAppleEpisodes(79016499, video), []);
  assert.deepEqual(parseAppleEpisodes(SHOW, seed("apple_episodes", "wrong.json")), []);
});

it("decodes directory punctuation exactly once in the title and notes", () => {
  const [episode] = parseAppleEpisodes(SHOW, seed("apple_episodes", "entities.json"));
  assert.equal(episode?.title, 'Q & A "season" &quot; &#39;');
  assert.equal(episode?.notes, "It's a reader's guide &apos; &amp; keep");
});

it("rejects bad identities, strips addresses, and discards impossible dates and lengths", () => {
  const row = {
    wrapperType: "podcastEpisode",
    kind: "podcast-episode",
    collectionId: SHOW,
    trackId: 1,
    trackName: "Field <b>notes</b> @everyone",
    releaseDate: "2026-02-30T08:00:00Z",
    trackTimeMillis: -1,
    shortDescription:
      "A &amp; B\n<a href='https://private.invalid/'>C</a> @private /private/token ?id=private",
  };
  const parse = (results: unknown[]) =>
    parseAppleEpisodes(SHOW, JSON.stringify({ resultCount: results.length, results }));
  assert.equal(parse([{ ...row, trackId: 999_999_999_999_999 }])[0]?.id, "a-999999999999999");
  assert.deepEqual(parse([{ ...row, trackId: 1_000_000_000_000_000 }]), []);
  assert.deepEqual(parse([row, row]), [
    {
      id: "a-1",
      title: "Field notes",
      notes: "A & B C",
      page: "https://podcasts.apple.com/podcast/id1296350485?i=1",
    },
  ]);
  assert.deepEqual(
    parse([
      null,
      {},
      { ...row, trackId: Number.MAX_SAFE_INTEGER + 1 },
      { ...row, trackName: "@everyone" },
      { ...row, kind: "podcast" },
      { ...row, wrapperType: "track" },
      { ...row, collectionId: String(SHOW) },
    ]),
    [],
  );
  const page = Array.from({ length: 11 }, (_, i) => ({ ...row, trackId: 1 + i }));
  assert.equal(parse(page).length, 10);
  assert.deepEqual(parse([...page, row]), []);
});

it("makes one fixed-origin public request and fails closed on invalid ids, redirects and oversized bodies", async () => {
  const request = vi.fn(
    async (_url: string, _init: RequestInit): Promise<Response> => new Response(DARKNET),
  );
  vi.stubGlobal("fetch", request);
  for (const value of [0, -1, NaN, 1.5, Infinity, 2 ** 53])
    assert.deepEqual(await recentEpisodes(value), []);
  assert.equal(request.mock.calls.length, 0);
  assert.deepEqual(await recentEpisodes(SHOW), parseAppleEpisodes(SHOW, DARKNET));
  assert.equal(request.mock.calls.length, 1);
  const [url, init] = request.mock.calls[0]!;
  assert.equal(
    url,
    "https://itunes.apple.com/lookup?id=1296350485&entity=podcastEpisode&limit=10&country=us",
  );
  assert.equal(init.redirect, "error");
  assert.ok(init.signal);
  assert.equal(init.headers, undefined);
  assert.equal(init.body, undefined);
  const oversized = new Response(DARKNET + " ".repeat(192 * 1024));
  request
    .mockResolvedValueOnce(oversized)
    .mockResolvedValueOnce(
      new Response(DARKNET, { status: 302, headers: { Location: "https://private.invalid" } }),
    )
    .mockResolvedValueOnce(new Response(Uint8Array.of(255)))
    .mockRejectedValueOnce(new Error("timeout"));
  for (let i = 0; i < 4; i++) assert.deepEqual(await recentEpisodes(SHOW), []);
  assert.equal(request.mock.calls.length, 5);
});

/** Read own properties without relying on the Worker's shape checks. */
function fields(value: unknown): Map<string, unknown> {
  return new Map(
    value && typeof value === "object" && !Array.isArray(value) ? Object.entries(value) : [],
  );
}

it("allows only directory tracks attested by the requested collection on each mutated response", () => {
  const corpus = seeds("apple_episodes");
  const random = rng(2491);
  let accepted = 0;
  for (let i = 0; i < 10_000; i++) {
    const [name, raw] = corpus[i] ?? choose(random, corpus);
    const id = name === "audio.json" ? 79016499 : name === "video.json" ? 593053325 : SHOW;
    const text =
      i < corpus.length
        ? raw
        : mutate(random, raw, [
            '"collectionId":0,',
            "null",
            "?",
            "10000",
            '"__proto__"',
            "&amp;quot;",
            "@everyone",
            "<@",
            "https://private.invalid",
            "🛰",
            "a-",
            "1e100",
          ]);
    const episodes = parseAppleEpisodes(id, text);
    if (!episodes.length) continue;
    accepted++;
    const envelope = fields(JSON.parse(text));
    const rows = envelope.get("results");
    assert.ok(
      Array.isArray(rows) && rows.length <= 11 && rows.length === envelope.get("resultCount"),
    );
    const tracks = rows
      .map(fields)
      .filter(
        (row) =>
          row.get("collectionId") === id &&
          row.get("wrapperType") === "podcastEpisode" &&
          row.get("kind") === "podcast-episode",
      );
    assert.ok(
      episodes.length <= 10 && new Set(episodes.map((item) => item.id)).size === episodes.length,
    );
    for (const item of episodes) {
      const url = new URL(item.page);
      assert.equal(url.origin, "https://podcasts.apple.com");
      assert.equal(url.pathname, "/podcast/id" + id);
      assert.match(url.search, /^\?i=[1-9]\d{0,14}$/);
      const key = url.searchParams.get("i");
      assert.equal(item.id, "a-" + key);
      assert.ok(
        Number.isSafeInteger(Number(key)) &&
          tracks.some((row) => row.get("trackId") === Number(key)),
      );
      assert.ok(item.title && item.title.length <= 180 && (item.notes?.length ?? 0) <= 400);
      assert.doesNotMatch(item.title + " " + (item.notes ?? ""), /[@<>=\p{Cc}\p{Cf}\p{Cs}]|\/\//u);
    }
  }
  assert.ok(accepted > corpus.length);
});
