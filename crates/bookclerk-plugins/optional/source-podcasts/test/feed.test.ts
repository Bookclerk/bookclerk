import "./sdk.ts";
import { item, rss } from "./fake.ts";

import assert from "node:assert/strict";
import { test } from "node:test";

const { dateMs, durationMs, feedLink, parseFeed } = await import("../src/feed.ts");
const { looksPersonal, namesHost, publicLink, webAddress } = await import("../src/address.ts");
const { sha1, showId, uuid5 } = await import("../src/ids.ts");
const { readXml, unescapeXml } = await import("../src/xml.ts");
const { habitOf, learnedGapMs, nextCheckMs, ruleGapMs, MAX_WAIT_MS, MIN_WAIT_MS } =
  await import("../src/schedule.ts");

/** Where the test feeds come from. */
const AT = "https://tides.example.com/feed.xml";

/** A feed that must parse. */
function read(xml: string) {
  const feed = parseFeed(xml, AT);
  assert.ok(feed !== undefined);
  return feed;
}

const ONE = item(
  1,
  `<itunes:duration>1:02:03</itunes:duration><itunes:season>2</itunes:season>
<itunes:episode>7</itunes:episode><itunes:episodeType>Bonus</itunes:episodeType>
<itunes:image href="/one.jpg"/><itunes:explicit>true</itunes:explicit>
<link>https://tides.example.com/1</link>
<description>short</description><content:encoded><![CDATA[<p>Long &amp; full</p>]]></content:encoded>
<podcast:person role="guest">Ana Ruiz</podcast:person>`,
);

const CHANNEL = `<description>About the &lt;b&gt;sea&lt;/b&gt;</description><language>en-GB</language>
<itunes:author>Coast Radio</itunes:author><itunes:explicit>no</itunes:explicit>
<itunes:image href="https://tides.example.com/cover.jpg"/>
<itunes:category text="Science"><itunes:category text="Nature"/><itunes:category text="Earth"/></itunes:category>
<itunes:category text="Travel"/>
<podcast:person>Mara Finch</podcast:person><podcast:person role="Producer">Li Wei</podcast:person>
<ttl>60</ttl>`;

test("a show and its episodes are read", () => {
  const feed = read(rss([ONE], CHANNEL));
  assert.equal(feed.title, "Tide Lines");
  assert.equal(feed.description, "About the <b>sea</b>");
  assert.equal(feed.author, "Coast Radio");
  assert.equal(feed.language, "en-GB");
  assert.equal(feed.explicit, false);
  assert.equal(feed.image?.href, "https://tides.example.com/cover.jpg");
  assert.equal(feed.page, "https://tides.example.com/");
  assert.deepEqual(feed.categories, [["Science", "Nature"], ["Science", "Earth"], ["Travel"]]);
  assert.deepEqual(feed.people, [
    { name: "Mara Finch", host: true },
    { name: "Li Wei", host: false },
  ]);
  assert.equal(feed.ttlMinutes, 60);
  const [episode] = feed.episodes;
  assert.deepEqual(
    { ...episode, audio: episode?.audio.href, image: episode?.image?.href },
    {
      guid: "ep-1",
      title: "Episode 1",
      audio: "https://cdn.example.com/1.mp3",
      type: "audio/mpeg",
      size: 1_200_000,
      description: "<p>Long &amp; full</p>",
      publishedMs: Date.UTC(2026, 11, 1, 6),
      durationMs: 3_723_000,
      season: 2,
      number: 7,
      kind: "bonus",
      image: "https://tides.example.com/one.jpg",
      page: "https://tides.example.com/1",
      explicit: true,
      people: [{ name: "Ana Ruiz", host: false }],
    },
  );
});

test("a namespace is known by its address, whatever its prefix", () => {
  assert.deepEqual(
    read(rss([ONE], CHANNEL).replaceAll("itunes:", "it:").replace("xmlns:itunes", "xmlns:it")),
    read(rss([ONE], CHANNEL)),
  );
});

test("episodes without an id are known by their audio's address", () => {
  const bare = (url: string) =>
    `<item><title>One</title><enclosure url="https://a.example.com${url}" type="audio/mpeg"/></item>`;
  const ids = (...urls: string[]) => read(rss(urls.map(bare))).episodes.map(({ guid }) => guid);
  assert.deepEqual(ids("/play?id=2", "/play?id=1", "/x.mp3?at=5"), [
    "a.example.com/play?id=2",
    "a.example.com/play?id=1",
    "a.example.com/x.mp3",
  ]);
  assert.deepEqual(ids("/x.mp3?at=6", "/x.mp3?at=6"), ["a.example.com/x.mp3"]);
});

test("flags that stop a feed being read or listed", () => {
  const feed = read(
    rss(
      [],
      `<itunes:complete>Yes</itunes:complete><itunes:block>yes</itunes:block>
<itunes:new-feed-url>https://new.example.com/feed</itunes:new-feed-url>`,
    ),
  );
  assert.deepEqual(
    [feed.ended, feed.blocked, feed.movedTo?.href],
    [true, true, "https://new.example.com/feed"],
  );
  const one = read(
    rss(
      [],
      `<podcast:block id="amazon">yes</podcast:block>
<podcast:updateFrequency complete="true" rrule="FREQ=WEEKLY">Weekly</podcast:updateFrequency>`,
    ),
  );
  assert.deepEqual([one.blocked, one.ended, one.frequency?.rule], [false, true, "FREQ=WEEKLY"]);
});

test("items without audio are left out, and each id is listed once, newest first", () => {
  const feed = read(
    rss([
      item(1, "", "Tue, 01 Dec 2026 06:00:00 GMT"),
      item(2, "", "Thu, 03 Dec 2026 06:00:00 GMT"),
      item(2, "", "Fri, 04 Dec 2026 06:00:00 GMT"),
      "<item><title>Just text</title></item>",
      '<item><title>Film</title><enclosure url="https://a.example.com/f.mp4" type="video/mp4"/></item>',
      '<item><enclosure url="https://a.example.com/x.mp3?key=1" type=""/></item>',
    ]),
  );
  assert.deepEqual(
    feed.episodes.map(({ guid, title }) => [guid, title]),
    [
      ["ep-2", "Episode 2"],
      // No date: it stays behind the one before it.
      ["a.example.com/x.mp3", "Untitled episode"],
      ["ep-1", "Episode 1"],
    ],
  );
});

test("broken documents are read as far as they go", () => {
  const feed = read(
    `<rss><channel><title>Salt & Sand</title><item><title>One < two</title>
<enclosure url='https://a.example.com/1.mp3' type=audio/mpeg></item><item><title>Cut`,
  );
  assert.equal(feed.title, "Salt & Sand");
  assert.deepEqual(
    feed.episodes.map((episode) => episode.title),
    ["One < two"],
  );
  for (const other of [
    "",
    "plain",
    "<html><title>Page</title></html>",
    "<rss><channel></channel></rss>",
  ]) {
    assert.equal(parseFeed(other, AT), undefined);
  }
});

test("lengths and dates", () => {
  assert.equal(durationMs("95"), 95_000);
  assert.equal(durationMs("61:05"), 3_665_000);
  assert.equal(durationMs("0"), undefined);
  assert.equal(durationMs("an hour"), undefined);
  assert.equal(durationMs("99999999"), undefined);
  assert.equal(dateMs("2026-12-01T06:00:00Z"), Date.UTC(2026, 11, 1, 6));
  assert.equal(dateMs("Mon, 01 Dec 2026 06:00:00 GMT"), Date.UTC(2026, 11, 1, 6));
  assert.equal(dateMs("Foo, 01 Dec 2026 06:00:00 CEST"), Date.UTC(2026, 11, 1, 6));
  assert.equal(dateMs("01 Jan 1970 00:00:00 GMT"), undefined);
  assert.equal(dateMs("soon"), undefined);
});

test("a web page names its feed", () => {
  const link = (attributes: string) => feedLink(`<head><link ${attributes}></head>`, AT)?.href;
  assert.equal(
    link('rel="alternate" type="application/rss+xml" title="a" href="/rss?a=1&amp;b=2"'),
    "https://tides.example.com/rss?a=1&b=2",
  );
  assert.equal(link('rel="stylesheet" type="application/rss+xml" href="/rss"'), undefined);
  assert.equal(link('rel="alternate" type="text/html" href="/de"'), undefined);
});

test("addresses that hold a key are personal and never shown", () => {
  for (const personal of [
    "https://me:pw@example.com/feed",
    "https://www.patreon.com/rss/show?auth=abc",
    "https://example.com/feed?token=abc",
    "https://example.com/f/Zk3Jd82mNq0Lx7Vb5Rt1Yp6Wc9Hs4Gf2/rss",
  ]) {
    assert.equal(looksPersonal(new URL(personal)), true, personal);
    assert.equal(publicLink(personal), undefined);
  }
  for (const open of [
    "https://feeds.example.com/tide-lines",
    "https://example.com/feed?id=12",
    "https://example.com/3f0b1c9e-6c1e-4f7b-9d39-2a1f6c0e8b11/podcast.xml",
  ]) {
    assert.equal(looksPersonal(new URL(open)), false, open);
    assert.equal(publicLink(open), open);
  }
  assert.equal(publicLink("https://192.0.2.7/feed"), undefined);
  assert.equal(namesHost(new URL("https://[2001:db8::1]/")), false);
  for (const none of [undefined, " ", "ftp://example.com/a", "nonsense", "https://"]) {
    assert.equal(webAddress(none), undefined);
  }
});

test("ids are those of the podcast namespace", () => {
  const hex = (bytes: Uint8Array) => Buffer.from(bytes).toString("hex");
  assert.equal(
    hex(sha1(new TextEncoder().encode("abc"))),
    "a9993e364706816aba3e25717850c26c9cd0d89d",
  );
  assert.equal(hex(sha1(new Uint8Array(64))), "c8d7d0ef0eedfa82d2ea1aa592845b9a6d4b02b7");
  assert.equal(
    uuid5("6ba7b810-9dad-11d1-80b4-00c04fd430c8", "python.org"),
    "886313e1-3b8a-5372-9b90-0c9aee199e5d",
  );
  // The namespace specification's own example.
  assert.equal(
    showId("https://mp3s.nashownotes.com/pc20rss.xml"),
    "917393e3-1b1e-5cef-ace4-edaa54e1f810",
  );
  assert.equal(
    showId("http://mp3s.nashownotes.com/pc20rss.xml/"),
    showId("https://mp3s.nashownotes.com/pc20rss.xml"),
  );
});

test("the XML reader closes what it opens and skips what is too deep", () => {
  const said: string[] = [];
  readXml(
    `<a>${"<b>".repeat(40)}deep${"</b>".repeat(40)}<c x=1 x="2"/>end<!-- no --><?p?></z>`,
    new Map(),
    {
      open: (name, attributes) => said.push(`+${name}${attributes.get("x") ?? ""}`),
      text: (text) => said.push(text),
      close: (name) => said.push(`-${name}`),
    },
  );
  assert.equal(said.filter((s) => s === "+b").length, said.filter((s) => s === "-b").length);
  assert.equal(said.includes("deep"), false);
  assert.deepEqual(said.slice(-4), ["+c1", "-c", "end", "-a"]);
  assert.equal(unescapeXml("&#x41;&#66;&amp;&bogus;&#0;&#xD800;"), "AB&&bogus;");
});

/** Time zero of the schedule tests. */
const NOW = Date.UTC(2026, 11, 20);
const HOUR = 3_600_000;
const DAY = 24 * HOUR;

/** A feed whose episodes came out the given number of days ago. */
function published(days: readonly number[], channel = "") {
  return read(
    rss(
      days.map((ago, at) => item(at, "", new Date(NOW - ago * DAY).toUTCString())),
      channel,
    ),
  );
}

test("a show is read rarely between episodes and often around the next one", () => {
  const weekly = (ago: number) =>
    nextCheckMs(habitOf(published([ago, ago + 7, ago + 14, ago + 21]), 0), NOW);
  assert.equal(learnedGapMs(published([1, 8, 15])), 7 * DAY);
  assert.equal(weekly(1), DAY);
  assert.ok(weekly(6.9) <= 4 * HOUR);
  assert.ok(weekly(21) > DAY);
  assert.equal(weekly(365), MAX_WAIT_MS);
});

test("what a feed says of its schedule goes before what was learned", () => {
  const says = (rule: string) =>
    habitOf(
      published([1, 2, 3], `<podcast:updateFrequency rrule="${rule}">x</podcast:updateFrequency>`),
      0,
    ).gapMs;
  assert.equal(says("FREQ=WEEKLY"), 7 * DAY);
  assert.equal(says("FREQ=WEEKLY;BYDAY=MO,TH"), 3.5 * DAY);
  assert.equal(says("FREQ=SECONDLY"), DAY);
  assert.equal(ruleGapMs("INTERVAL=2;FREQ=DAILY"), 2 * DAY);
  assert.equal(
    nextCheckMs(habitOf(published([1], "<itunes:complete>yes</itunes:complete>"), 0), NOW),
    MAX_WAIT_MS,
  );
});

test("the least wait a site asks for is kept, up to a day", () => {
  const busy = published([0.01, 0.02, 0.03]);
  assert.equal(nextCheckMs(habitOf(busy, 0), NOW), MIN_WAIT_MS);
  assert.equal(nextCheckMs(habitOf(busy, 2 * HOUR), NOW), 2 * HOUR);
  assert.equal(nextCheckMs(habitOf(busy, 90 * DAY), NOW), DAY);
  assert.equal(nextCheckMs(habitOf(read(rss([])), 0), NOW), DAY);
});
