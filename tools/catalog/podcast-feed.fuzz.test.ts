// Podcast feeds: seed corpus replay, seeded mutation fuzzing and feeds
// made from known facts.
//
// A feed is written by anyone (fuzzing ADR decision 6). Whatever it holds,
// the reader must balance its elements and parseFeed must keep to its
// limits; and a feed written from known facts by the independent writer
// here must read back as those facts.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { episodeId } from "./feed-state.ts";
import { feedArtwork } from "./podcast-artwork.ts";
import { isPrivateAddress } from "./podcast-export.ts";
import { MAX_NOTES, parseFeed, textLines, type FeedEpisode } from "./podcast-feed.ts";
import type { FeedLinks } from "./podcast-hubs.ts";
import { MAX_TAG_TEXT, MAX_TAGS, type EpisodeTags, type ShowTags } from "./podcast-tags.ts";
import { habitOf, MAX_WAIT, MIN_WAIT, nextWait, ruleGap } from "./podcast-schedule.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";
import { readXml } from "./xml.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  "<",
  ">",
  "&",
  "&amp;",
  "&#0;",
  "&#xD800;",
  "&#1114112;",
  "<![CDATA[",
  "]]>",
  "<!--",
  "-->",
  "</item>",
  "<item>",
  "<channel>",
  "</channel>",
  "<title>",
  "<itunes:author>Host person@example.org</itunes:author>",
  "<description>Words https://127.0.0.1/meta?x=1</description>",
  "<guid>1</guid>",
  '<enclosure url="https://a.example.com/x.mp3" type="audio/mpeg"/>',
  '<enclosure url="file:///etc/passwd" type="audio/mpeg"/>',
  "<link>https://user:pass@example.com/</link>",
  "<link>javascript:alert(1)</link>",
  "<pubDate>Tue, 29 Dec 2026 00:00:00 GMT</pubDate>",
  "<pubDate>-1</pubDate>",
  "<itunes:duration>99:99:99</itunes:duration>",
  "<itunes:episode>99999999999</itunes:episode>",
  '<itunes:image href="https://127.0.0.1/cover.png"/>',
  '<media:thumbnail url="https://substackcdn.com/feed/podcast/123/still.jpg?user=1"/>',
  "<image><url>https://substackcdn.com/feed/podcast/123/rss.png</url></image>",
  "<ttl>999999999</ttl>",
  '<podcast:updateFrequency rrule="FREQ=DAILY;INTERVAL=0;BYDAY=,,,,"/>',
  '<podcast:person role="" href="ftp://a">A</podcast:person>',
  '<podcast:location geo="geo:91,181" osm="X1">x</podcast:location>',
  '<podcast:podroll><podcast:remoteItem feedUrl="https://u:p@a.example/"/></podcast:podroll>',
  '<podcast:soundbite startTime="1e9" duration="-1"/>',
  '<podcast:transcript url="data:," type="text/vtt"/>',
  "<podcast:medium>musicL</podcast:medium>",
  '"',
  "'",
  "\ud800",
  "<a>".repeat(50),
];

/**
 * Checks what must hold for what tags say: short clean texts, open
 * addresses, whole lists and no empty ones.
 *
 * @param value - The tags, or a part of them.
 * @param field - The name it has.
 * @param label - Name for failures.
 */
function checkTags(value: unknown, field: string, label: string): void {
  if (Array.isArray(value)) {
    assert.ok(value.length > 0 && value.length <= MAX_TAGS, `${label}: ${field}`);
    assert.equal(new Set(value.map((v) => JSON.stringify(v))).size, value.length, label);
    for (const v of value) checkTags(v, field, label);
  } else if (typeof value === "object" && value !== null) {
    for (const [name, v] of Object.entries(value)) checkTags(v, name, label);
  } else if (field === "page" || field === "feed" || field === "chapters") {
    const url = new URL(value as string);
    assert.ok(/^https?:$/.test(url.protocol) && !isPrivateAddress(url), `${label}: ${field}`);
    assert.ok(url.href.length <= 2048, label);
  } else if (typeof value === "string") {
    assert.ok(value.length <= MAX_TAG_TEXT && value === value.trim(), `${label}: ${field}`);
    assert.ok(!/[\p{Cc}\p{Cs}]/u.test(value), `${label}: ${field} is well-formed`);
  } else {
    assert.ok(typeof value === "boolean" || Number.isFinite(value), `${label}: ${field}`);
  }
}

/**
 * Checks what must hold for any document.
 *
 * @param xml - The document.
 * @param label - Name for failures.
 */
function check(xml: string, label: string): void {
  let depth = 0;
  readXml(xml, new Map(), {
    open: () => depth++,
    text: (text) => assert.ok(depth > 0 && text !== "", `${label}: text inside an element`),
    close: () => assert.ok(--depth >= 0, `${label}: closes what is open`),
  });
  assert.equal(depth, 0, `${label}: every element closes`);

  const feed = parseFeed(xml);
  if (feed === undefined) return;
  const art = parseFeed(xml, true);
  assert.equal(feed.cover, undefined);
  assert.ok(art);
  for (const entry of [art, ...art.episodes]) {
    if (!entry.cover) continue;
    const url = new URL(entry.cover);
    assert.equal(url.protocol, "https:");
    assert.equal(url.origin + url.pathname, entry.cover);
    assert.ok(!isPrivateAddress(url) && entry.cover.length <= 384);
    assert.match(url.pathname, /\.(?:png|jpg|jpeg)$/);
  }
  assert.ok(feed.title !== "", label);
  assert.equal(new Set(feed.episodes.map((e) => e.guid)).size, feed.episodes.length, label);
  for (const said of [{ tags: feed.tags }, ...feed.episodes])
    if (said.tags !== undefined) checkTags(said.tags, "tags", label);
  let last = Infinity;
  for (const episode of feed.episodes) {
    const { guid, title, notes, at, seconds, season, number, page } = episode;
    assert.ok(guid !== "" && guid.length <= 500 && title.length <= 500, label);
    assert.ok(notes.length <= MAX_NOTES, label);
    assert.ok(!/[\p{Cs}\0]/u.test(guid + title + notes), `${label}: well-formed text`);
    assert.ok(!/[\n\r]/.test(guid + title), `${label}: one line`);
    for (const n of [at, seconds, season, number])
      assert.ok(n === undefined || (Number.isSafeInteger(n) && n > 0), label);
    if (at !== undefined) {
      assert.ok(at <= last, `${label}: newest first`);
      last = at;
    }
    if (page !== undefined) {
      const url = new URL(page);
      assert.ok(/^https?:$/.test(url.protocol) && !isPrivateAddress(url), `${label}: open page`);
    }
  }
  const wait = nextWait(habitOf(feed), 1_798_500_000);
  assert.ok(Number.isInteger(wait) && wait >= MIN_WAIT && wait <= MAX_WAIT, `${label}: ${wait}`);
}

/** Characters texts are made of here, those XML gives a meaning included. */
const LETTERS = ["a", "Z", "é", "語", "😀", "&", "<", ">", '"', "'", "]", "-", "1"];

/**
 * A text of one to eight words.
 *
 * @param rand - PRNG.
 * @returns The text, words apart by one space.
 */
function words(rand: () => number): string {
  const word = (): string =>
    // A letter first, so that no word reads as a tag.
    `w${Array.from({ length: Math.floor(rand() * 6) }, () => choose(rand, LETTERS)).join("")}`;
  return Array.from({ length: 1 + Math.floor(rand() * 8) }, word).join(" ");
}

/**
 * Writes a text as XML in one of the ways tools do.
 *
 * @param rand - PRNG.
 * @param text - The text.
 * @returns Its markup.
 */
function written(rand: () => number, text: string): string {
  if (rand() < 0.4 && !text.includes("]]>")) return `<![CDATA[${text}]]>`;
  return [...text]
    .map((c) =>
      /[&<>"']/.test(c) || rand() < 0.05
        ? rand() < 0.5
          ? `&#${c.codePointAt(0)};`
          : `&#x${c.codePointAt(0)?.toString(16)};`
        : c,
    )
    .join("");
}

/**
 * Writes text as HTML.
 *
 * @param text - The text.
 * @returns It with what HTML gives a meaning escaped.
 */
function html(text: string): string {
  return text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
}

/**
 * Podcasting 2.0 tags with known facts.
 *
 * @param rand - PRNG.
 * @param n - Which episode they are of; 0 for the show.
 * @returns The markup and what it must read as; undefined without tags.
 */
function knownTags(
  rand: () => number,
  n: number,
): { xml: string[]; tags: (ShowTags & EpisodeTags) | undefined } {
  const xml: string[] = [];
  const tags: Record<string, unknown> = {};
  const add = (field: string, facts: unknown, ...markup: string[]): void => {
    if (rand() < 0.5) return;
    tags[field] = facts;
    xml.push(...markup);
  };
  const [name, title, place] = [words(rand), words(rand), words(rand)];
  const page = `https://example.com/${n}?a=1&b=2`;
  const attribute = "https://example.com/".concat(`${n}?a=1&#38;b=2`);
  const guid = `00000000-0000-5000-8000-${String(n).padStart(12, "0")}`;
  const latitude = Math.floor(rand() * 180) - 90 + 0.5;
  const second = Math.floor(rand() * 5000);
  add(
    "people",
    [
      { name, role: "guest", group: "cast", page },
      { name: "Second", role: "host", group: "writing" },
    ],
    `<q:person role="Guest" href="${attribute}">${written(rand, name)}</q:person>`,
    `<q:person group="Writing">Second</q:person>`,
  );
  add(
    "places",
    [{ name: place, made: n % 2 === 0, at: [latitude, -1.25], osm: `R${n + 1}`, country: "NL" }],
    `<q:location geo="geo:${latitude},-1.25" osm="R${n + 1}" country="nl" rel="${n % 2 === 0 ? "creator" : "subject"}">${written(rand, place)}</q:location>`,
  );
  add("license", { name: "cc0-1.0" }, "<q:license>CC0-1.0</q:license>");
  add(
    "funding",
    [{ page, title }],
    `<q:funding url="${attribute}">${written(rand, title)}</q:funding>`,
  );
  add("generated", n % 3 === 0, `<q:txt purpose="ai-content">${n % 3 === 0}</q:txt>`);
  if (n === 0) {
    add("guid", guid, `<q:guid>${guid.toUpperCase()}</q:guid>`);
    add("medium", "music", "<q:medium>music</q:medium>");
    add(
      "trailers",
      [{ title, season: 4 }],
      `<q:trailer url="x" season="4">${written(rand, title)}</q:trailer>`,
    );
    add(
      "recommends",
      [{ guid }, { feed: page, title: "Other" }],
      `<q:podroll><q:remoteItem feedGuid="${guid}"/><q:remoteItem feedUrl="${attribute}" title="Other"/></q:podroll>`,
    );
    add(
      "live",
      [
        { title: name, on: true, start: 1_798_000_000, end: 1_798_003_600 },
        { title, on: false, start: 1_799_000_000 },
      ],
      `<q:liveItem status="ended" start="2026-01-01T00:00:00Z"><title>Over</title></q:liveItem>`,
      `<q:liveItem status="LIVE" start="${new Date(1_798_000_000_000).toISOString()}" end="${new Date(1_798_003_600_000).toISOString()}"><enclosure type="audio/mpeg" url="https://cdn.example.com/live"/><q:liveItem status="live"><title>Inner</title></q:liveItem><title>${written(rand, name)}</title><guid>live</guid><q:person>Not the show's</q:person></q:liveItem>`,
      `<q:liveItem status="pending" start="${new Date(1_799_000_000_000).toISOString()}"><title>${written(rand, title)}</title></q:liveItem>`,
    );
    add("publisher", { guid }, `<q:publisher><q:remoteItem feedGuid="${guid}"/></q:publisher>`);
  } else {
    add("seasonName", "Two", '<q:season name="Two">2</q:season>');
    add("numberName", "Ch. 9", '<q:episode display="Ch. 9">9</q:episode>');
    add(
      "transcripts",
      [{ page, type: "text/vtt", language: "nl-BE", captions: true }],
      `<q:transcript url="${attribute}" type="text/VTT; charset=utf-8" language="nl_BE" rel="captions"/>`,
    );
    add("chapters", page, `<q:chapters url="${attribute}" type="application/json"/>`);
    add(
      "soundbites",
      [{ start: second, seconds: 30.125, title }],
      `<q:soundbite startTime="${second}" duration="30.125">${written(rand, title)}</q:soundbite>`,
    );
  }
  return { xml, tags: xml.length === 0 ? undefined : tags };
}

/**
 * A feed with known facts.
 *
 * @param rand - PRNG.
 * @returns The document, and the title, tags and episodes it must read as.
 */
function known(rand: () => number): {
  xml: string;
  title: string;
  tags: ShowTags;
  links: FeedLinks;
  episodes: FeedEpisode[];
} {
  const title = words(rand);
  const count = Math.floor(rand() * 12);
  const repeated = `follow ${words(rand)}`;
  let at = 1_798_000_000;
  const episodes: FeedEpisode[] = [];
  const items: string[] = [];
  for (let i = 0; i < count; i++) {
    at -= 60 + Math.floor(rand() * 1_000_000);
    const own = [`${i} ${words(rand)}`, `${i} again ${words(rand)}`];
    const seconds = 1 + Math.floor(rand() * 20_000);
    const number = 1 + Math.floor(rand() * 500);
    const kind = choose(rand, ["full", "trailer", "bonus"] as const);
    const explicit = rand() < 0.5;
    const said = knownTags(rand, i + 1);
    const watch = choose(rand, ["no", "main", "other"] as const);
    const { seasonName } = said.tags ?? {};
    const episode = {
      guid: `g${i} ${words(rand)}`,
      title: words(rand),
      at,
      seconds,
      number,
      kind,
      explicit,
      ...(watch === "no" ? {} : { video: true as const }),
      page: `https://example.com/${i}`,
      // A line in more than three episodes is the show's.
      notes: (count > 3 ? own : [...own, repeated]).join("\n"),
      written: [...own, repeated].join("\n"),
      ...(seasonName === undefined ? {} : { season: 2 }),
      ...(said.tags === undefined ? {} : { tags: said.tags }),
    };
    episodes.push(episode);
    const clock = `${Math.floor(seconds / 3600)}:${String(Math.floor(seconds / 60) % 60).padStart(2, "0")}:${String(seconds % 60).padStart(2, "0")}`;
    const fields = [
      `<title>${written(rand, episode.title)}</title>`,
      `<guid>${written(rand, episode.guid)}</guid>`,
      `<pubDate>${new Date(at * 1000).toUTCString()}</pubDate>`,
      `<x:duration>${rand() < 0.5 ? seconds : clock}</x:duration>`,
      `<x:episode>${number}</x:episode>`,
      `<x:episodeType>${kind}</x:episodeType>`,
      `<x:explicit>${explicit ? "yes" : "no"}</x:explicit>`,
      `<link>${episode.page}</link>`,
      `<description>${written(rand, [...own, repeated].map((l) => `<p>${html(l)}</p>`).join(""))}</description>`,
      watch === "main"
        ? `<enclosure ${rand() < 0.5 ? 'type="video/mp4" ' : ""}url="https://cdn.example.com/${i}.mp4"/>`
        : `<enclosure type="audio/mpeg" url="https://cdn.example.com/${i}.mp3"/>`,
      watch === "other"
        ? `<q:alternateEnclosure type="video/mp4"><q:source uri="https://cdn.example.com/${i}.mp4"/></q:alternateEnclosure>`
        : "",
      said.xml.join(""),
    ];
    items.push(`<item>${fields.sort(() => rand() - 0.5).join("\n")}</item>`);
  }
  const shuffled = items.sort(() => rand() - 0.5).join("");
  const show = knownTags(rand, 0);
  const links = {
    ...(rand() < 0.5 ? { hub: `https://hub.example.com/${count}` } : {}),
    ...(rand() < 0.5 ? { self: `https://feeds.example.com/${count}?a=1&b=2` } : {}),
  };
  const linked = Object.entries({ alternate: "https://example.com/", ...links })
    .map(
      ([rel, href]) => `<${rand() < 0.5 ? "a:link" : "link"} rel="${rel}" href="${html(href)}"/>`,
    )
    .sort(() => rand() - 0.5)
    .join("");
  return {
    xml: `<rss xmlns:q="https://podcastindex.org/namespace/1.0" xmlns:x="http://www.itunes.com/dtds/podcast-1.0.dtd" xmlns:a="http://www.w3.org/2005/Atom"><channel>${linked}<title>${written(rand, title)}</title>${show.xml.join("")}${shuffled}</channel></rss>`,
    title,
    tags: show.tags ?? {},
    links,
    episodes,
  };
}

/** Only complete episodes and bounded public facts may be cached or sent to a caller. */
async function publicFacts(xml: string): Promise<void> {
  const result = await feedArtwork(xml);
  if (!result) return;
  const feed = parseFeed(xml, true);
  assert.ok(feed);
  const fields = new Set([
    "id",
    "title",
    "cover",
    "notes",
    "at",
    "seconds",
    "season",
    "number",
    "page",
    "website",
    "explicit",
  ]);
  const rows = result.recent ?? [];
  assert.ok(rows.length <= 32 && Object.keys(result.episodes).length <= 32);
  const ids = await Promise.all(feed.episodes.map((episode) => episodeId(episode.guid)));
  let index = -1;
  assert.ok(
    Array.from(result.author ?? "").length <= 120 &&
      Array.from(result.description ?? "").length <= 500,
  );
  assert.match(result.language ?? "en", /^[a-z]{2,3}(?:-[a-z0-9]{2,8}){0,2}$/i);
  for (const link of [result.website, ...rows.map((row) => row.website)]) {
    if (!link) continue;
    const url = new URL(link);
    assert.equal(url.protocol, "https:");
    assert.equal(url.origin + url.pathname, link);
    assert.ok(link.length <= 384 && !isPrivateAddress(url));
    assert.doesNotMatch(url.pathname, /[?#%@\\]|\.(?:mp3|mp4|rss|xml)$/iu);
  }
  for (const row of rows) {
    assert.ok(Object.keys(row).every((key) => fields.has(key)));
    assert.match(row.id, /^[0-9a-f]{16}$/);
    const found = ids.indexOf(row.id);
    assert.ok(found > index);
    index = found;
    assert.ok(
      row.title && Array.from(row.title).length <= 180 && Array.from(row.notes).length <= 400,
    );
    if (row.page)
      assert.match(
        row.page,
        /^https:\/\/(?:open\.spotify\.com\/episode\/\w{22}|podcasts\.apple\.com\/podcast\/id\d+\?i=\d+)$/,
      );
    if (row.cover) assert.equal(row.cover, feed.episodes[found]?.cover);
  }
  for (const text of [
    result.description,
    result.author,
    ...rows.flatMap((row) => [row.title, row.notes]),
  ])
    assert.doesNotMatch(text ?? "", /:\/\/|@|[<>\p{Cc}\p{Cf}]/u);
}

describe("parseFeed fuzz", () => {
  it("projects only eligible channel facts and complete episode IDs from mutated feeds", async () => {
    const corpus = seeds("podcast_feed");
    for (const [, xml] of corpus) await publicFacts(xml);
    for (let s = 1; s <= 400; s++) {
      const random = rng(s);
      await publicFacts(mutate(random, choose(random, corpus)[1], FRAGMENTS));
    }
  });

  it("replays the seed corpus", () => {
    for (const [name, xml] of seeds("podcast_feed")) check(xml, name);
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("podcast_feed");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, xml] = choose(rand, corpus);
      check(mutate(rand, xml, FRAGMENTS), `${name} seed ${s}`);
    }
  });

  it("reads back what a feed was written from", () => {
    for (let s = 1; s <= 1500; s++) {
      const { xml, title, tags, episodes, links } = known(rng(s));
      const feed = parseFeed(xml);
      assert.equal(feed?.title, title, `seed ${s}`);
      assert.deepEqual(feed.tags, tags, `seed ${s}`);
      assert.deepEqual(feed.links, links, `seed ${s}`);
      assert.deepEqual(feed.episodes, episodes, `seed ${s}`);
    }
  });

  it("keeps what the tags of a feed say and leaves out what makes no sense", () => {
    const feed = parseFeed(seed("podcast_feed", "podcasting2.xml"));
    assert.deepEqual(feed?.tags, {
      guid: "917393e3-1b1e-5cef-ace4-edaa54e1f810",
      medium: "audiobook",
      people: [
        { name: "Ana Reader", role: "host", group: "cast", page: "https://example.com/ana" },
        { name: "Bo & Co", role: "guest", group: "cast" },
      ],
      places: [
        {
          name: "Austin",
          made: true,
          at: [30.2711286, -97.7436995],
          osm: "R113314",
          country: "US",
        },
        { name: "Somewhere", made: false },
      ],
      license: { name: "cc-by-4.0" },
      funding: [{ page: "https://example.com/give", title: "Support the show" }],
      generated: false,
      recommends: [
        {
          guid: "29cdca4a-32d8-56ba-b48b-09a011c5daa9",
          feed: "https://feeds.example.com/other.rss",
          title: "Another",
        },
      ],
      publisher: { guid: "003af0a0-6a45-55cf-b765-68e3d349551a" },
      trailers: [{ title: "Season 2", at: 1_617_282_000, season: 2 }],
    });
    assert.deepEqual(
      feed.episodes.map(({ season, number, tags }) => ({ season, number, tags })),
      [
        {
          season: 1,
          number: 3,
          tags: {
            seasonName: "The First Book",
            numberName: "Ch.3",
            people: [{ name: "Cy Voice", role: "narrator", group: "cast" }],
            transcripts: [
              {
                page: "https://example.com/c3.srt",
                type: "application/x-subrip",
                language: "en-US",
                captions: true,
              },
            ],
            chapters: "https://example.com/c3.json",
            soundbites: [{ start: 73, seconds: 60.25, title: "The storm" }],
          },
        },
      ],
    );
    const list = (medium: string): unknown =>
      parseFeed(
        `<rss xmlns:p="https://podcastindex.org/namespace/1.0"><channel><title>t</title><p:medium>${medium}</p:medium></channel></rss>`,
      )?.tags;
    assert.deepEqual(list("musicL"), { medium: "music", list: true });
    assert.deepEqual(list("podcastL"), { list: true });
    assert.deepEqual(list("mixed"), { medium: "mixed", list: true });
    assert.deepEqual([list("podcast"), list("reel")], [{}, {}]);
  });

  it("reads the same episodes from a document cut anywhere, only fewer", () => {
    for (let s = 1; s <= 200; s++) {
      const rand = rng(s);
      const { xml } = known(rand);
      const ends = [...xml.matchAll(/<\/item>/g)].map(({ index }) => index + 7);
      const cut = Math.floor(rand() * xml.length);
      const whole = new Map(parseFeed(xml)?.episodes.map((e) => [e.guid, e]));
      const read = parseFeed(xml.slice(0, cut))?.episodes ?? [];
      const complete = ends.filter((end) => end <= cut).length;
      if (read.length > 0) assert.equal(read.length, complete, `seed ${s}`);
      for (const { notes: _notes, ...episode } of read) {
        const { notes: _all, ...all } = whole.get(episode.guid) ?? { notes: "" };
        assert.deepEqual(episode, all, `seed ${s}`);
      }
    }
  });

  // The runtime's clock stands still while code runs, so the runner's limit is the check.
  it("takes no more than a moment for documents made to be slow", { timeout: 15_000 }, () => {
    const n = 200_000;
    for (const xml of [
      "<".repeat(n),
      "<a ".repeat(n),
      '<a b="'.repeat(n),
      "<a>".repeat(n),
      "</a>".repeat(n),
      "&".repeat(n),
      "<![CDATA[".repeat(n),
      "<!--".repeat(n),
      `<rss><channel><title>${"<a".repeat(n)}`,
      `<rss><channel><title>t</title><item><description>${"&lt;".repeat(n)}`,
      `<rss><channel><title>t</title><item><title>${" ".repeat(n)}x${" ".repeat(n)}`,
    ])
      check(xml, xml.slice(0, 40));
    textLines("<".repeat(n));
    textLines("<a".repeat(n));
    ruleGap(";".repeat(n));
  });
});
