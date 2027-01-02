// Mutate service data and compare the actual links and selections with an independent allowlist.
import assert from "node:assert/strict";
import { it } from "vitest";
import { V2, wireMessage } from "./discovery-layout.ts";
import { podcastThumbnail } from "./podcast-cover.ts";
import { podcastPage, podcastResults } from "./podcasts.ts";
import { choose, mutate, rng, seed as fixture, seeds } from "./test-support/fuzz.ts";

/** Reconstruct the only permitted episode URLs from the parsed host and path segments. */
function permitted(raw: string) {
  try {
    const url = new URL(raw);
    const [, base, id] = url.pathname.split("/");
    if (!id) return false;
    if (
      url.hostname === "open.spotify.com" &&
      base === "episode" &&
      id.length === 22 &&
      !/[^A-Za-z0-9]/u.test(id)
    )
      return raw === "https://open.spotify.com/episode/" + id;
    const show = id.slice(2);
    const episode = url.searchParams.get("i") ?? "";
    const valid = (s: string) =>
      s.length > 0 && s.length <= 15 && s[0] !== "0" && !/[^0-9]/u.test(s);
    return (
      valid(show) &&
      valid(episode) &&
      raw === "https://podcasts.apple.com/podcast/id" + show + "?i=" + episode
    );
  } catch {
    return false;
  }
}

it("preserves exact public episode ids and never forwards arbitrary destinations", () => {
  const corpus = seeds("podcast");
  const { cover } = JSON.parse(fixture("podcast", "cover.json")) as { cover: string };
  const fragments = [
    "..",
    "@",
    "https://private.invalid",
    "?i=1",
    "#x",
    "%2F",
    "\n",
    "0",
    ":",
    "A",
    "/",
    ">",
    "[",
    "🐱",
  ];
  const origin = {
    application: "app",
    token: "interaction",
    direct: true,
    user: { id: "user", name: "reader" },
  };
  for (let seed = -corpus.length; seed <= 1000; seed++) {
    const rand = rng(seed);
    const [name, text] = corpus[seed + corpus.length] ?? choose(rand, corpus);
    const input = JSON.parse(text) as { id: string; page: string; title: string };
    const page = seed < 0 ? input.page : mutate(rand, input.page, fragments);
    const id = seed < 0 ? input.id : mutate(rand, input.id, fragments);
    const selected = { ...input, page };
    const card = podcastPage(origin, 7, input.id, undefined, {
      ok: true,
      value: { show: 7, title: "Sky", selected },
    });
    const links = card.components
      .flatMap((row) => row.components)
      .flatMap((c) => ("url" in c ? [c.url] : []));
    const directApple = permitted(page) && page.startsWith("https://podcasts.apple.com/");
    assert.deepEqual(links, [
      ...(permitted(page) ? [page] : []),
      ...(directApple ? [] : ["https://podcastindex.org/podcast/7"]),
    ]);
    assert.equal(card.embeds?.[0]?.thumbnail?.url, name === "cover.json" ? cover : undefined);
    assert.doesNotMatch(JSON.stringify(card), /secret|private\.invalid|@everyone/u);
    const detail = wireMessage(card);
    assert.equal(detail.flags, V2);
    assert.ok(!("embeds" in detail || "content" in detail));
    const rendered = JSON.stringify(detail);
    assert.equal(rendered.includes('"label":"Open episode"'), permitted(page) && !directApple);
    assert.equal(rendered.includes('"label":"Apple Podcasts"'), directApple);
    assert.equal(rendered.includes(cover), name === "cover.json");
    assert.doesNotMatch(rendered, /secret|private\.invalid|@everyone/u);
    const answer = podcastResults(origin, "episode", {
      ok: true,
      value: { episodes: [{ ...selected, id }] },
    });
    const accepted = id.length === 16 && [...id].every((c) => "0123456789abcdef".includes(c));
    const values = answer.components
      .flatMap((row) => row.components)
      .flatMap((c) => (c.type === 3 ? c.options.map((o) => o.value) : []));
    assert.deepEqual(values, accepted ? ["episode:7:" + id] : []);
    const wire = wireMessage(answer);
    const payload = JSON.stringify(wire);
    assert.equal(wire.flags === V2, accepted);
    const buttons = [...payload.matchAll(/"custom_id":"(episode:[^"]+)"/gu)].map((m) => m[1]);
    assert.deepEqual(buttons, values);
    assert.doesNotMatch(payload, /secret|private\.invalid|@everyone/u);
    const nested = podcastPage(origin, 7, undefined, undefined, {
      ok: true,
      value: {
        show: 7,
        title: "Sky",
        episodes: [
          { ...selected, id, show: 8 },
          { ...selected, id },
          { ...selected, id },
        ],
      },
    });
    const choices = [
      ...JSON.stringify(wireMessage(nested)).matchAll(/"value":"(episode:[^"]+)"/gu),
    ].map((m) => m[1]);
    assert.deepEqual(choices, accepted ? ["episode:7:" + id] : []);
    const show = wireMessage(
      podcastResults(origin, "show", {
        ok: true,
        value: {
          podcasts: [
            { ...selected, author: page, description: mutate(rand, input.title, fragments) },
          ],
        },
      }),
    );
    assert.equal(show.flags, V2);
    assert.doesNotMatch(JSON.stringify(show), /secret|private\.invalid|@everyone/u);
    assert.equal(
      answer.embeds?.[0]?.thumbnail?.url,
      accepted && name === "cover.json" ? cover : undefined,
    );
  }
});

it("keeps the Website button on the listed public host or the show homepage when an item page is unsafe", () => {
  const selected = JSON.parse(fixture("podcast", "cover.json")) as { id: string };
  const origin = {
    application: "app",
    token: "interaction",
    direct: true,
    user: { id: "user", name: "reader" },
  };
  const site = "https://radio.org/";
  const page = site + "episode/1";
  let exact = 0,
    fallback = 0;
  for (let i = 0; i < 1000; i++) {
    const website =
      i === 0
        ? page
        : mutate(rng(i), page, [
            ".",
            "#",
            "?",
            "%2F",
            "%40",
            "@",
            "//",
            "..",
            "localhost",
            "[::1]",
            "/private/",
            "127.0.0.1",
            "\\",
            ":443",
            "/foo.mp3",
            "/feed.xml",
            "\u0000",
          ]);
    const card = podcastPage(origin, 7, selected.id, undefined, {
      ok: true,
      value: { show: 7, title: "Sky", website: site, selected: { ...selected, website } },
    });
    const links = card.components
      .flatMap((row) => row.components)
      .flatMap((button) => ("url" in button && button.label === "Website" ? [button.url] : []));
    assert.equal(links.length, 1);
    const target = links[0]!;
    const url = new URL(target);
    assert.ok(url.origin === "https://radio.org" || url.origin === "https://www.radio.org");
    assert.equal(target, url.origin + url.pathname);
    assert.doesNotMatch(target, /[%?#@]|\/private\/|\.mp3|\.xml/i);
    if (target === site) fallback++;
    else {
      exact++;
      assert.equal(target, website);
    }
  }
  assert.ok(exact && fallback);
});

it("falls back to show art when an episode supplies a proxy, extra path or tracking parameter", () => {
  const { cover, audio } = JSON.parse(fixture("podcast", "cover.json")) as {
    cover: string;
    audio: string;
  };
  assert.deepEqual(podcastThumbnail(cover), { thumbnail: { url: cover } });
  for (let i = 1; i <= 800; i++) {
    const raw = mutate(rng(i), cover, [
      "..",
      "?",
      "%",
      ":",
      "@",
      "\t",
      "\n",
      "#",
      "a",
      "//",
      "\\",
      "https://elsewhere.invalid/",
      "1",
      ".xml",
      "&",
    ]);
    const image = podcastThumbnail(raw).thumbnail;
    assert.equal(podcastThumbnail(raw, audio).thumbnail?.url, image?.url ?? audio);
    if (!image) continue;
    const url = new URL(image.url);
    assert.equal(url.origin, "https://f.prxu.org");
    assert.equal(url.origin + url.pathname, raw);
    const folders = url.pathname.slice(1).split("/");
    assert.equal(folders.length, 4);
    assert.equal(folders[1], "images");
    assert.equal(folders[2]?.length, 36);
    assert.ok(["jpg", "jpeg", "png"].includes(folders[3]?.split(".")[1] ?? ""));
  }
});

it("confines TWiT thumbnails to static JPEG album art and preserves each show's own cover", () => {
  const { audio, video } = JSON.parse(fixture("podcast", "cover.json")) as {
    audio: string;
    video: string;
  };
  const origin = {
    application: "app",
    token: "interaction",
    direct: true,
    user: { id: "user", name: "reader" },
  };
  const previews = [
    { show: 202764, author: "TWiT", title: "Security Now (Video)", cover: video },
    { show: 738797, author: "TWiT", title: "Security Now (Audio)", cover: audio },
  ];
  const podcasts = previews.map(({ show, title }) => ({ show, title }));
  const list = podcastResults(
    origin,
    "show",
    { ok: true, value: { podcasts, previews: [...previews].reverse() } },
    "Security Now",
  );
  assert.deepEqual(
    list.embeds?.map((card) => card.thumbnail?.url),
    [video, audio],
  );
  const sent = wireMessage(list);
  const panels = sent.components.filter((row) => row.type === 17);
  assert.equal(panels.length, 2);
  for (const [index, image] of [video, audio].entries()) {
    const panel = JSON.stringify(panels[index]);
    assert.ok(panel.includes(image));
    assert.ok(panel.includes("show:" + String(previews[index]!.show)));
    assert.ok(!panel.includes(index === 0 ? audio : video));
  }
  for (const value of previews) {
    const page = podcastPage(origin, value.show, undefined, undefined, { ok: true, value });
    const { cover } = value;
    assert.equal(page.embeds?.[0]?.thumbnail?.url, cover);
    for (const raw of [
      cover + "?itok=private",
      cover + "#fragment",
      cover.replace("shows/", "shows/%20"),
      cover.replace("shows/", "shows/%2e%2e/"),
      cover.replace("shows/", "shows/%2F"),
      cover.replace("album_art/", "album_art/extra/"),
      cover.replace(".jpg", ".xml"),
      cover.replace("elroy.twit.tv", "elroy.twit.tv@evil.example.org"),
    ])
      assert.deepEqual(podcastThumbnail(raw), {});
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
      const kept = podcastThumbnail(raw).thumbnail;
      if (!kept) continue;
      const url = new URL(kept.url);
      assert.equal(url.origin, "https://elroy.twit.tv");
      assert.equal(raw, url.origin + url.pathname);
      const parts = url.pathname.split("/");
      assert.equal(parts.length, 13);
      assert.equal(
        parts.slice(0, 9).join("/"),
        "/sites/default/files/styles/twit_album_art_2048x2048/public/images/shows",
      );
      assert.ok(parts[9]?.split("%20").every((word) => word && !/[^a-zA-Z0-9_-]/.test(word)));
      assert.equal(parts[10], "album_art");
      assert.ok(parts[11] === "hd" || parts[11] === "audio");
      assert.ok(parts[12] && parts[12].endsWith(".jpg"));
      assert.doesNotMatch(parts[12].slice(0, -4), /[^a-zA-Z0-9_-]/);
    }
  }
});
