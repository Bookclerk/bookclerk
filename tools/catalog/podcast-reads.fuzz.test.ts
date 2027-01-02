// Independent arithmetic and character checks for the three fields addressing a verified slice.
import assert from "node:assert/strict";
import { it } from "vitest";
import { artworkFeed } from "./podcast-artwork.ts";
import { card, episodeSpan, podcastCover, validSelection } from "./podcast-reads.ts";
import { choose, mutate, rng, seed as fixture, seeds } from "./test-support/fuzz.ts";

/** Check exactly the requested number of lowercase hexadecimal digits. */
function hex(value: unknown, length: number) {
  return (
    typeof value === "string" &&
    value.length === length &&
    [...value].every((c) => "0123456789abcdef".includes(c))
  );
}

/** Numeric inputs must be ordinary integers within a fixed inclusive range. */
function integer(value: unknown, min: number, max: number) {
  return typeof value === "number" && value % 1 === 0 && value >= min && value <= max;
}

/** Compare a decoded tuple with an independent reading, for both layouts. */
function check(text: string) {
  let row: unknown;
  try {
    row = JSON.parse(text);
  } catch {
    return;
  }
  for (const kind of ["shard", "show"] as const) {
    const [offset, length, digest] = Array.isArray(row)
      ? kind === "shard"
        ? [...(row as unknown[])].reverse()
        : (row as unknown[])
      : [];
    if (
      Array.isArray(row) &&
      row.length === 3 &&
      integer(offset, 0, 67_108_864) &&
      integer(length, 1, kind === "shard" ? 65_536 : 4_194_304) &&
      hex(digest, 64)
    ) {
      assert.deepEqual(episodeSpan(row, kind), { offset, length, digest });
    } else assert.throws(() => episodeSpan(row, kind), /episode/);
  }
}

it("only accepts bounded podcast reads and one complete selection at a time", () => {
  const corpus = seeds("podcast_details");
  const fragments = [
    '"',
    "0",
    "-1",
    "[]",
    "null",
    "9",
    "1.5",
    "65537",
    "4194305",
    "67108865",
    "/",
    ",",
    "e3",
    "A",
    "\n",
  ];
  for (const [, text] of corpus) check(text);
  for (let seed = 1; seed <= 1500; seed++) {
    const rand = rng(seed);
    check(mutate(rand, choose(rand, corpus)[1], fragments));
    const show = choose(rand, [
      1,
      0,
      -1,
      NaN,
      1.1,
      42,
      Number.MAX_SAFE_INTEGER,
      Number.MAX_SAFE_INTEGER + 1,
    ]);
    const id = () =>
      rand() < 0.35
        ? undefined
        : rand() < 0.3
          ? "0123456789abcdef"
          : mutate(rand, "0123456789abcdef", fragments);
    const episode = id(),
      after = id();
    const keys = [episode, after].filter((v) => v !== undefined);
    const accepted =
      integer(show, 1, Number.MAX_SAFE_INTEGER) &&
      keys.length <= 1 &&
      keys.every((k) => hex(k, 16));
    assert.equal(validSelection(show, episode, after), accepted);
  }
});

it("projects only bounded public episode fields from a feed item", () => {
  const example = fixture("podcast_feed", "artwork.xml");
  const fragments = ["\u0000", " ", "../", "https://", "@", "A", "<", ">", "www.", "a", "0"];
  for (let seed = 1; seed <= 600; seed++) {
    const rand = rng(seed);
    const edit = (text: string) => (seed === 1 ? text : mutate(rand, text, fragments));
    const id = rand() < 0.5 ? "0123456789abcdef" : edit("0123456789abcdef");
    const seconds = choose(rand, [100, -1, 0, NaN, 0.25, 10_000_000_000]);
    const row = {
      id,
      seconds,
      title: "Episode",
      explicit: false,
      notes: edit(example),
      guid: "private",
      tags: { transcripts: ["private"] },
      page: "https://private.example/",
      cover: "https://private.example/cover.jpg",
    };
    if (!hex(id, 16)) {
      assert.throws(() => card(row), /bad episode/);
      continue;
    }
    const result = card(row);
    assert.deepEqual(result, {
      id,
      title: "Episode",
      explicit: false,
      notes: result.notes,
      ...(integer(seconds, 1, 9_999_999_999) ? { seconds } : {}),
    });
    assert.ok(Array.from(result.notes).length <= 400);
    assert.doesNotMatch(result.notes, /:\/\/|@|www\.|[<>\p{Cc}\p{Cf}]/iu);
  }
});

it("rebuilds regional Apple episode URLs from the exact collection and track numbers", () => {
  const page = JSON.parse(fixture("podcast_details", "apple.json")) as string;
  const link = (value: string) =>
    card({ title: "Studio", notes: "", explicit: false, id: "0".repeat(16), page: value }).page;
  assert.equal(link(page), "https://podcasts.apple.com/podcast/id1296350485?i=1000807172576");
  for (const bad of [
    page + "&token=x",
    page + "?i=4",
    page + "#test",
    page.replace("id1", "id0"),
    page.replace(".com/", ".com@evil.com/"),
    page.replace("/us/", "/private/"),
  ])
    assert.equal(link(bad), undefined);
  const random = rng(872);
  for (let i = 0; i < 700; i++) {
    const raw = mutate(random, page, [
      "?i=1",
      "&",
      "0",
      "42",
      "/",
      ".",
      "#",
      "@",
      "/id1",
      "us",
      "%40",
      "\\",
    ]);
    const out = link(raw);
    if (!out) continue;
    const url = new URL(out);
    assert.equal(url.origin, "https://podcasts.apple.com");
    assert.match(url.pathname, /^\/podcast\/id[1-9]\d{0,14}$/);
    assert.match(url.search, /^\?i=[1-9]\d{0,14}$/);
    assert.ok(raw.endsWith(url.pathname.slice(8) + url.search));
    assert.equal(new URL(raw).origin, url.origin);
  }
});

it("strips CDN parameters and rejects attempts to pass a publisher's site as a cover", () => {
  const base = JSON.parse(fixture("podcast_details", "cover.json")) as string;
  assert.equal(podcastCover(base), base);
  assert.equal(podcastCover(base + "?version=2&sig=private#tag"), base);
  for (const bad of [
    0,
    base + "#".repeat(2100),
    "https://elsewhere.org/cover.jpg",
    base.replace("7057", ".."),
    base.replace(".org/", ".org@bad.test/"),
    base.replace(".jpg", ".js"),
  ]) {
    assert.equal(podcastCover(bad), undefined);
  }
  for (let seed = 1; seed <= 500; seed++) {
    const input = mutate(rng(seed), base, [
      "/",
      "a",
      "@",
      "%",
      "\\",
      "//",
      "..",
      "?",
      "#",
      "\u0000",
    ]);
    const result = podcastCover(input);
    if (result === undefined) continue;
    const url = new URL(result);
    assert.equal(url.origin, "https://f.prxu.org");
    assert.equal(url.origin + url.pathname, result);
    assert.equal(url.href, result);
    assert.ok([".jpg", ".png", ".jpeg"].some((suffix) => url.pathname.endsWith(suffix)));
  }
});

it("limits Podigee wrappers and RSS.com art to canonical static uploads without signed parameters", () => {
  for (const file of ["podigee.xml", "rss-com.xml"]) {
    const images = [...fixture("podcast_feed", file).matchAll(/<i:image href="([^"]+)"/g)].map(
      (m) => m[1]!,
    );
    assert.equal(images.length, 2);
    const random = rng(941);
    for (let i = 0; i < 1500; i++) {
      const raw =
        images[i] ??
        mutate(random, choose(random, images), [
          "?key=private",
          "%2F",
          "@",
          "../",
          "..",
          "//",
          "#",
          "a",
          "1",
          ":443",
          "private",
          "https://evil.org/",
          "\\",
        ]);
      const result = podcastCover(raw);
      if (!result) {
        assert.ok(i >= images.length);
        continue;
      }
      const url = new URL(result);
      assert.equal(result, url.origin + url.pathname);
      assert.equal(result, url.href);
      const parts = url.pathname.slice(1).split("/");
      if (file === "podigee.xml") {
        assert.equal(url.origin, "https://main.podigee-cdn.net");
        assert.equal(parts.length, 3);
        assert.equal(parts[0], "uploads");
        assert.match(parts[1]!, /^u\d+$/);
        assert.match(parts[2]!, /^[a-f0-9-]{36}\.(jpeg|jpg|png)$/);
        assert.ok(raw.split(/[?#]/)[0]?.endsWith(result));
      } else {
        assert.equal(url.origin, "https://media.rss.com");
        assert.equal(parts.length, 2);
        assert.match(parts[0]!, /^[a-zA-Z0-9_-]+$/);
        assert.match(parts[1]!, /^(ep_cover_)?[0-9]{8}_[0-9]{6}_[a-f0-9]{32}\.(jpeg|jpg|png)$/);
      }
    }
  }
});

it("limits on-demand feed reads to canonical, uncredentialed RSS addresses", () => {
  const base = JSON.parse(fixture("podcast_details", "feed.json")) as string;
  assert.equal(artworkFeed(base), base);
  for (let seed = 1; seed <= 1500; seed++) {
    const input = mutate(rng(seed), base, [
      "..",
      "@",
      ":",
      "?",
      "//",
      "\\",
      "%2F",
      "localhost",
      "%40",
      "\u0000",
      "sn",
      "_",
      "#",
      "private",
      "127.0.0.1",
      ":443",
      "[::1]",
    ]);
    const kept = artworkFeed(input);
    if (!kept) continue;
    const url = new URL(kept);
    assert.equal(url.origin, "https://feeds.twit.tv");
    assert.equal(input, kept);
    assert.equal(kept, url.origin + url.pathname);
    assert.equal(kept, url.href);
    assert.match(url.pathname, /^\/[a-z0-9_-]+\.xml$/);
  }
});

it("accepts the two TWiT album paths and strips parameters before crossing the binding", () => {
  const { audio, video } = JSON.parse(fixture("podcast_details", "twit.json")) as {
    audio: string;
    video: string;
  };
  const prefix =
    "https://elroy.twit.tv/sites/default/files/styles/twit_album_art_2048x2048/public/images/shows/";
  for (const cover of [audio, video]) {
    assert.equal(podcastCover(cover), cover);
    assert.equal(podcastCover(cover + "?itok=private#fragment"), cover);
    for (const bad of [
      cover.replace("elroy.twit.tv", "elroy.twit.tv.other.org"),
      cover.replace("album_art/", "album_art/../"),
      cover.replace("shows/", "shows/%2F"),
      cover.replace("shows/", "shows/" + "a".repeat(384)),
      cover.replace("shows/", "shows/%2520"),
      cover.replace(".jpg", ".svg"),
      cover.replace("2048x2048", "proxy"),
    ])
      assert.equal(podcastCover(bad), undefined);
    for (let i = 1; i <= 600; i++) {
      const raw = mutate(rng(i), cover, [
        "/",
        "..",
        "%20",
        "%2F",
        "%5C",
        "?key",
        "#tag",
        "@",
        "x",
        "-",
        ".jpg",
      ]);
      const kept = podcastCover(raw);
      if (!kept) continue;
      const url = new URL(kept);
      assert.ok(kept.startsWith(prefix));
      assert.equal(kept, url.origin + url.pathname);
      assert.equal(kept, raw.split("?")[0]?.split("#")[0]);
      const parts = kept.slice(prefix.length).split("/");
      assert.equal(parts.length, 4);
      assert.ok(parts[0]?.split("%20").every((word) => word && !/[^a-zA-Z0-9_-]/.test(word)));
      assert.equal(parts[1], "album_art");
      assert.ok(parts[2] === "audio" || parts[2] === "hd");
      assert.ok(parts[3] && parts[3].endsWith(".jpg"));
      assert.doesNotMatch(parts[3].slice(0, -4), /[^a-zA-Z0-9_-]/);
    }
  }
});
