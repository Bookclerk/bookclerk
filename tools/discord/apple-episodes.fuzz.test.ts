// Shortened public Apple results. All outbound requests use a closed mock.
import assert from "node:assert/strict";
import { afterEach, it, vi } from "vitest";
import { matchedEpisode, parseAppleEpisodes, recentEpisodes } from "./apple-episodes.ts";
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

it("links a catalog selection only to a unique verified track from that Apple show", async () => {
  // The fixture's synthetic GUID hashed independently using the catalog's 64-bit prefix.
  const id = "715dc8493c36579a";
  const [track] = await matchedEpisode(SHOW, DARKNET, id);
  assert.equal(track?.catalogId, id);
  assert.equal(track?.page, "https://podcasts.apple.com/podcast/id1296350485?i=1000807172576");
  assert.doesNotMatch(JSON.stringify(track), /private|guid/i);
  assert.deepEqual(await matchedEpisode(SHOW + 1, DARKNET, id), []);
  assert.deepEqual(await matchedEpisode(SHOW, DARKNET, "a-1000807172576"), []);
  const row = (JSON.parse(DARKNET) as { results: Record<string, unknown>[] }).results[1]!;
  const match = (results: unknown[]) =>
    matchedEpisode(SHOW, JSON.stringify({ resultCount: results.length, results }), id);
  for (const replacement of [null, undefined, 1, "", "private2", "private" + " ".repeat(500)])
    assert.deepEqual(await match([{ ...row, episodeGuid: replacement }]), []);
  assert.deepEqual(await match([row, row]), []);
  assert.deepEqual(await match([row, { ...row, trackId: 2 }]), []);
  assert.deepEqual(
    await match([
      { ...row, collectionId: SHOW + 1 },
      { ...row, episodeGuid: "other" },
    ]),
    [],
  );
  assert.deepEqual(
    await match(
      Array.from({ length: 11 }, (_, i) => ({
        ...row,
        trackId: i + 1,
        episodeGuid: i === 0 || i === 10 ? "private" : String(i),
      })),
    ),
    [],
  );
  const random = rng(142);
  for (let i = 0; i < 250; i++) {
    const guid = mutate(random, "private", ["q", "/", "?", "1", "0", "a", "b", "-", "🛰"]);
    const found = await match([{ ...row, episodeGuid: guid }]);
    assert.equal(found.length, guid === "private" ? 1 : 0);
  }
});

it("counts hidden titles when checking track and GUID uniqueness, without publishing them", async () => {
  const id = "715dc8493c36579a";
  const facts = { id, title: "184: NoirNet 2", at: 1797321600, number: 184, seconds: 2101 };
  const row = (JSON.parse(DARKNET) as { results: Record<string, unknown>[] }).results[1]!;
  const byFacts = { ...row, episodeGuid: "different" };
  const directory = (...results: unknown[]) =>
    JSON.stringify({ resultCount: results.length, results });
  const match = (...results: unknown[]) => matchedEpisode(SHOW, directory(...results), id, facts);
  for (const trackName of [undefined, null, "", "  ", "https://private.invalid/episode"]) {
    const sameGuid = { ...row, trackName, trackId: 2 };
    const sameNumber = { ...row, trackName, episodeGuid: "other" };
    assert.deepEqual(await match(sameGuid), []);
    assert.deepEqual(parseAppleEpisodes(SHOW, directory(sameGuid)), []);
    for (const other of [sameGuid, sameNumber]) {
      for (const visible of [row, byFacts]) {
        assert.deepEqual(await match(other, visible), []);
        assert.deepEqual(await match(visible, other), []);
      }
    }
    const unrelated = { ...sameGuid, episodeGuid: "unrelated" };
    assert.equal((await match(unrelated, row))[0]?.title, "NoirNet 2");
    assert.equal((await match(byFacts, unrelated))[0]?.title, "NoirNet 2");
    assert.deepEqual(
      parseAppleEpisodes(SHOW, directory(sameNumber, row)),
      parseAppleEpisodes(SHOW, directory(row)),
    );
  }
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

it("identifies a reissued episode only by its unique exact show, full title, publication second and duration", async () => {
  const id = "79b4cef15dc656c6";
  const facts = { id, title: "184: NoirNet 2", at: 1797321600, number: 184, seconds: 2101 };
  const match = (fields: Record<string, unknown>, body = DARKNET) =>
    matchedEpisode(SHOW, body, id, { ...facts, ...fields });
  for (const fields of [{}, { title: "NoirNet 2", number: undefined }]) {
    const [track] = await match(fields);
    assert.equal(track?.catalogId, id);
    assert.equal(track?.id, "a-1000807172576");
  }
  for (const fields of [
    { title: "NoirNet" },
    { title: "noirnet 2" },
    { number: 185 },
    { number: undefined },
    { seconds: 2102 },
    { seconds: undefined },
    { at: undefined },
    { at: 1797321599 },
    { id: "7".repeat(16) },
  ])
    assert.deepEqual(await match(fields), []);
  assert.deepEqual(await matchedEpisode(SHOW + 1, DARKNET, id, facts), []);
  assert.deepEqual(await match({}, DARKNET.replace("2101000", "2100999")), []);
  assert.deepEqual(await match({}, DARKNET.replace("NoirNet 2", "<b>NoirNet 2</b>")), []);
  const episode = (JSON.parse(DARKNET) as { results: Record<string, unknown>[] }).results[1]!;
  assert.deepEqual(
    await match(
      {},
      JSON.stringify({ resultCount: 2, results: [episode, { ...episode, trackId: 2 }] }),
    ),
    [],
  );
});

it("matches older selections with one bounded show lookup while keeping the fallback menu at ten", async () => {
  const item = (
    JSON.parse(seed("apple_episodes", "older.json")) as { results: Record<string, unknown>[] }
  ).results[0]!;
  const facts = {
    id: "6afa9b9a0e470e74",
    title: "175: Bayrob",
    number: 175,
    at: 1780383600,
    seconds: 5795,
  };
  const newer = Array.from({ length: 50 }, (_, index) => ({
    ...item,
    trackId: index + 1,
    trackName: "Other " + index,
    episodeGuid: "other-" + index,
    description: "a".repeat(4000),
  }));
  const directory = (results: unknown[]) =>
    JSON.stringify({
      resultCount: results.length + 1,
      results: [{ wrapperType: "track", kind: "podcast", collectionId: SHOW }, ...results],
    });
  let body = "";
  const request = vi.fn(async (_url: string, _init: RequestInit) => new Response(body));
  vi.stubGlobal("fetch", request);
  for (const position of [11, 32, 50]) {
    body = directory(newer.map((row, index) => (index + 1 === position ? item : row)));
    assert.ok(body.length > 192 * 1024 && body.length < 384 * 1024);
    assert.deepEqual(parseAppleEpisodes(SHOW, body), []);
    const [track] = await recentEpisodes(SHOW, facts.id, facts);
    assert.equal(track?.catalogId, facts.id);
    assert.equal(track?.page, "https://podcasts.apple.com/podcast/id1296350485?i=1000770272343");
    assert.equal(track?.notes, undefined);
  }
  assert.equal(request.mock.calls.length, 3);
  for (const [url, init] of request.mock.calls) {
    assert.equal(
      url,
      "https://itunes.apple.com/lookup?id=1296350485&entity=podcastEpisode&limit=50&country=us",
    );
    assert.equal(init.headers, undefined);
    assert.equal(init.body, undefined);
  }
  for (body of [
    directory([...newer, item]),
    directory([item, ...newer.slice(1, 49), { ...item, trackId: 51 }]),
    directory([item]) + " ".repeat(384 * 1024),
  ])
    assert.deepEqual(await recentEpisodes(SHOW, facts.id, facts), []);
});

it("makes one fixed-origin public request and fails closed on invalid ids, redirects and oversized bodies", async () => {
  const request = vi.fn(
    async (_url: string, _init: RequestInit): Promise<Response> => new Response(DARKNET),
  );
  vi.stubGlobal("fetch", request);
  for (const value of [0, -1, NaN, 1.5, Infinity, 2 ** 53])
    assert.deepEqual(await recentEpisodes(value), []);
  assert.deepEqual(await recentEpisodes(SHOW, "not-an-id"), []);
  assert.equal(request.mock.calls.length, 0);
  assert.deepEqual(await recentEpisodes(SHOW), parseAppleEpisodes(SHOW, DARKNET));
  assert.equal(request.mock.calls.length, 1);
  const [url, init] = request.mock.calls[0]!;
  assert.equal(
    url,
    "https://itunes.apple.com/lookup?id=1296350485&entity=podcastEpisode&limit=10&country=us",
  );
  // Construct the request in workerd too. A fetch stub alone permits redirect
  // modes the real runtime rejects before any network call.
  assert.equal(new Request(url, init).redirect, "manual");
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
