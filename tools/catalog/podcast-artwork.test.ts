// A recovery reads a verified catalog address and commits public facts after replying.
import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { episodeId, partOf } from "./feed-state.ts";
import { artworkFeed, artworkLookup, feedArtwork, type PodcastArtwork } from "./podcast-artwork.ts";
import { podcastCover } from "./podcast-cover.ts";
import { parseFeed } from "./podcast-feed.ts";
import { episodeWebsite, podcastWebsite } from "./podcast-links.ts";
import { seed } from "./test-support/fuzz.ts";
import type { Env } from "./worker.ts";

const xml = seed("podcast_feed", "artwork.xml");
const feed = "https://feeds.twit.tv/sn.xml";
const show = 738797;
const cover = "https://substackcdn.com/feed/podcast/12/show.jpg";
const story = "https://substackcdn.com/feed/podcast/12/story.png";

/** The complete public items in the artwork fixture, without enclosure addresses. */
async function menu(image = story) {
  return [
    {
      id: await episodeId("roundup-1"),
      title: "Roundup",
      notes: "",
      explicit: false,
      cover: image,
    },
    { id: await episodeId("update-2"), title: "Updates", notes: "", explicit: false },
  ];
}

/** Stand in for partitioned notices and capture every delayed task, without contacting a host. */
function harness(fetcher: typeof fetch, pinned = true, failedWrites = 0, held?: PodcastArtwork) {
  const tasks: Promise<unknown>[] = [];
  const writes: string[] = [];
  const ingested: PodcastArtwork[] = [];
  const notices: number[] = [];
  let release!: () => void;
  const wait = new Promise<void>((resolve) => {
    release = resolve;
  });
  let refresh = true;
  const objects = {
    getByName(name: string) {
      if (name === "notices") return { add: async (id: number) => notices.push(id) };
      assert.equal(name, "artwork-" + partOf(show));
      return {
        claimArtwork: async (id: number, digest: string) => {
          assert.equal(id, show);
          assert.match(digest, /^[a-f0-9]{16}$/);
          if (!refresh) return { art: ingested[0] };
          refresh = false;
          return { ticket: "claim", art: held };
        },
        ingestArtwork: async (id: number, ticket: string, art: PodcastArtwork) => {
          assert.equal(id, show);
          assert.equal(ticket, "claim");
          writes.push(ticket);
          await wait;
          if (writes.length <= failedWrites) throw new Error("storage unavailable");
          ingested.push(art);
        },
      };
    },
  } as unknown as NonNullable<Env["PODCAST_NOTICES"]>;
  const lookup = artworkLookup(
    {
      PODCAST_NOTICES: objects,
      SCHEDULED_IMPORTS: "podcast-feeds",
      ...(pinned ? { PODCAST_RELEASE: "snapshot" } : {}),
    },
    { waitUntil: (task) => tasks.push(task) },
    fetcher,
  );
  const finish = async () => {
    release();
    await Promise.all(tasks);
  };
  return { lookup, finish, tasks, ingested, notices, writes };
}

describe("private podcast artwork", () => {
  it("unwraps only public Podigee uploads and keeps RSS.com episodes separate from the show", async () => {
    const feed = "https://darknet-diaries-deutsch.podigee.io/feed/mp3";
    assert.equal(artworkFeed(feed), feed);
    for (const bad of [
      feed + "/secret",
      feed + "?private",
      feed.replace(".io/", ".io.bad.org/"),
      feed.replace("/feed/mp3", "/private/mp3"),
      feed.replace("deutsch.", "deutsch.other."),
    ])
      assert.equal(artworkFeed(bad), undefined);
    for (const [file, home, website, album, episode] of [
      [
        "podigee.xml",
        "https://darknet-diaries-deutsch.podigee.io/",
        "https://darknet-diaries-deutsch.podigee.io/35-dein-trauma-im-darknet-teil-2",
        "https://main.podigee-cdn.net/uploads/u13959/a9c31b14-c6fb-47c8-861b-ba1219a0507e.jpg",
        "https://main.podigee-cdn.net/uploads/u98358/477b506d-6c89-46d0-aa43-66d727f42307.jpeg",
      ],
      [
        "rss-com.xml",
        "https://www.doingfedtime.com/",
        "https://rss.com/podcasts/darknet/930160",
        "https://media.rss.com/darknet/20230113_010146_011cb53e10010e32f3700c2b800e94a8.jpg",
        "https://media.rss.com/darknet/ep_cover_20230429_020431_dee552d19e8a6b48b25e5c1e5571de8c.jpg",
      ],
    ] as const) {
      const body = seed("podcast_feed", file);
      assert.equal(parseFeed(body)?.website, undefined);
      const art = await feedArtwork(body);
      assert.ok(art);
      assert.equal(art.cover, album);
      assert.equal(art.website, home);
      const item = art.recent?.[0];
      assert.ok(item);
      assert.equal(item.cover, episode);
      assert.equal(art.episodes[item.id], episode);
      assert.equal(episodeWebsite(item.website, art.website), website);
      assert.doesNotMatch(
        JSON.stringify(art),
        /images\.podigee|secret|enclosure|guid|sample-episode/,
      );
    }
  });

  it("keeps private addresses, media, redirects and untrusted item hosts out of the website button", () => {
    const site = "https://www.radio.org/";
    assert.equal(
      episodeWebsite("https://radio.org/episodes/1", site),
      "https://radio.org/episodes/1",
    );
    assert.equal(episodeWebsite("https://elsewhere.org/episodes/1", site), undefined);
    for (const bad of [
      undefined,
      32,
      "https://radio.local/",
      "https://127.1/",
      "https://[::1]/",
      "https://www.radio.org:8443/",
      "http://radio.org/",
      "https://u:p@radio.org/",
      "https://radio.org./",
      "https://radio.memberful.com/",
      "https://private.radio.org/",
      "https://feed.radio.org/",
      "https://radio.org/?key=123",
      site + "redirect/",
      site + "private/x",
      site + "link#fragment",
      site + "feed.xml",
      site + "audio.mp3",
      site + "../story",
      site + "%2fhidden",
      site + "a".repeat(400),
    ])
      assert.equal(podcastWebsite(bad), undefined);
  });
  it("keeps individual TWiT and PRX thumbnails apart from the channel", async () => {
    const twit =
      "https://elroy.twit.tv/sites/default/files/styles/twit_thumb_720x405/public/images/episodes/2026/12/864140/hero/SN1111_thumbnail.jpg";
    const prx =
      "https://f.prxu.org/7057/c7eef31c-f204-4e77-9dda-b16e7208f6f5/images/debee730-13af-4ef8-a0cd-1fdf4a4f45a8/EP184_NoirNet2_Square.jpg";
    const id = await episodeId("roundup-1");
    for (const image of [twit, twit.replace("twit_thumb_720x405", "twit_slideshow_400x300"), prx]) {
      assert.deepEqual(await feedArtwork(xml.replace(story, image)), {
        cover,
        episodes: { [id]: image },
        recent: await menu(image),
      });
      for (const bad of [
        image.replace("/images/", "/../images/"),
        image.replace("/images/", "/redirect/"),
        image.replace(".jpg", ".svg"),
        image.replace("/images/", "/images/%2F"),
      ])
        assert.equal(podcastCover(bad), undefined);
    }
    assert.equal(podcastCover(twit.replace("/12/", "/99/")), undefined);
    assert.equal(podcastCover(twit.replace("hero", "profile")), undefined);
    assert.equal(podcastCover(prx.replace("c7eef31c", "user")), undefined);
  });

  it("reads only static images and hashes complete items exactly as live imports do", async () => {
    assert.equal(parseFeed(xml)?.cover, undefined);
    assert.equal(parseFeed(xml)?.episodes[0]?.cover, undefined);
    const id = await episodeId("roundup-1");
    assert.deepEqual(await feedArtwork(xml), {
      cover,
      episodes: { [id]: story },
      recent: await menu(),
    });
    assert.deepEqual(await feedArtwork(xml.slice(0, xml.indexOf("</item>"))), {
      cover,
      episodes: {},
    });
    assert.equal(
      (await feedArtwork(xml.replace(cover, "http://bad.example/image.jpg")))?.cover,
      "https://substackcdn.com/feed/podcast/12/rss.png",
    );
    const episodeOnly = xml.slice(0, xml.indexOf("<image>")) + xml.slice(xml.indexOf("<item>"));
    assert.deepEqual(await feedArtwork(episodeOnly.replace("m:thumbnail url", "pod:image href")), {
      episodes: { [id]: story },
      recent: await menu(),
    });
    const attack = episodeOnly.replace(
      "<item>",
      '<item><channel><pod:image href="' + cover + '"/></channel>',
    );
    assert.equal((await feedArtwork(attack))?.cover, undefined);
    assert.equal(await feedArtwork("<html>no feed</html>"), undefined);
    const item = xml.slice(xml.indexOf("<item>"), xml.indexOf("</item>") + 7);
    const packed =
      xml.slice(0, xml.indexOf("<item>")) +
      Array.from({ length: 70 }, (_, i) => item.replace("roundup-1", "roundup-" + i)).join("") +
      "</channel></rss>";
    assert.equal(Object.keys((await feedArtwork(packed))!.episodes).length, 32);
    assert.equal((await feedArtwork(packed))?.recent?.length, 32);
  });

  it("returns art before writing it, reuses the sidecar, and keeps pinned imports idle", async () => {
    const requests: string[] = [];
    const rig = harness(async (url, init) => {
      requests.push(String(url));
      assert.equal(init?.redirect, "manual");
      assert.ok(init?.signal instanceof AbortSignal);
      assert.deepEqual([...new Headers(init?.headers).keys()].sort(), ["accept", "user-agent"]);
      return new Response(xml);
    });
    const art = await rig.lookup(show, feed);
    assert.deepEqual(art, {
      cover,
      episodes: { [await episodeId("roundup-1")]: story },
      recent: await menu(),
    });
    assert.equal(rig.tasks.length, 1);
    assert.deepEqual(rig.ingested, []);
    assert.equal(await rig.lookup(show, feed), undefined);
    await rig.finish();
    assert.deepEqual(rig.ingested, [art]);
    assert.deepEqual(await rig.lookup(show, feed), art);
    assert.deepEqual(requests, [feed]);
    assert.deepEqual(rig.notices, []);
    assert.doesNotMatch(
      JSON.stringify(rig.ingested),
      /secret|roundup|media\.example|token|private/,
    );
  });

  it("hands off every successful pull without waiting for storage and retries one failed pinned write", async () => {
    const coverOnly = xml.slice(0, xml.indexOf("<item>")) + "</channel></rss>";
    for (const pinned of [true, false]) {
      for (const source of [coverOnly, xml, seed("podcast_feed", "menu.xml")]) {
        const rig = harness(async () => new Response(source), pinned, pinned ? 1 : 0);
        const projected = await rig.lookup(show, feed, true);
        assert.ok(projected);
        assert.equal(rig.tasks.length, 1);
        assert.deepEqual(rig.writes, ["claim"]);
        assert.deepEqual(rig.ingested, []);
        await rig.finish();
        assert.deepEqual(rig.writes, pinned ? ["claim", "claim"] : ["claim"]);
        assert.deepEqual(rig.ingested, [projected]);
        assert.deepEqual(rig.notices, pinned ? [] : [show]);
        assert.deepEqual(await rig.lookup(show, feed, true), projected);
        assert.equal(rig.tasks.length, 1);
      }
    }
    const outage = harness(async () => new Response(xml), true, 2);
    assert.ok((await outage.lookup(show, feed, true))?.recent?.length);
    await outage.finish();
    assert.equal(outage.writes.length, 2);
    assert.deepEqual(outage.ingested, []);
  });

  it("persists a bounded public menu without artwork or a live import, newest complete item first", async () => {
    const source = seed("podcast_feed", "menu.xml");
    const rig = harness(async () => new Response(source));
    const result = await rig.lookup(show, feed, true);
    assert.deepEqual(result, {
      author: "Radio Makers",
      description: "Conversations from the studio.",
      language: "en-US",
      episodes: {},
      recent: [
        {
          id: await episodeId("second-private-guid"),
          title: "Day two",
          notes: "Another guest.",
          explicit: true,
          at: 1735776000,
          number: 2,
          season: 3,
          seconds: 245,
        },
        {
          id: await episodeId("first-private-guid"),
          title: "Day one",
          notes: "Meet the host.",
          explicit: false,
          at: 1735689600,
        },
      ],
    });
    assert.deepEqual(rig.ingested, []);
    await rig.finish();
    assert.deepEqual(rig.ingested, [result]);
    assert.deepEqual(rig.notices, []);
    assert.doesNotMatch(
      JSON.stringify(result),
      /private|secret|host\.example|127\.0\.0\.1|@|https?:|<|>/i,
    );
    assert.equal(parseFeed(source)?.author, undefined);
    assert.equal(parseFeed(source)?.description, undefined);
  });

  it("queues a live ingest from a long feed but never publishes its final cut item", async () => {
    const item = (i: number) =>
      `<item><guid>key-${i}</guid><title>Episode ${i}</title><enclosure url="https://media.example/episode-${i}.mp3"/><description>${"long ".repeat(3900)}</description></item>`;
    const body =
      "<rss><channel><title>Studio</title>" +
      Array.from({ length: 40 }, (_, i) => item(i)).join("") +
      "</channel></rss>";
    const rig = harness(async () => new Response(body), false);
    const result = await rig.lookup(show, feed, true);
    const complete = body.slice(0, 256 * 1024).split("</item>").length - 1;
    assert.ok(complete > 10 && complete < 32);
    assert.equal(result?.recent?.length, complete);
    assert.equal(result?.recent?.at(-1)?.id, await episodeId("key-" + (complete - 1)));
    assert.equal(rig.tasks.length, 1);
    await rig.finish();
    assert.deepEqual(rig.notices, [show]);
    assert.deepEqual(rig.ingested, [result]);
  });

  it("adds a recovered channel website to a retained menu before a truncated refresh is stored", async () => {
    const held = { cover, episodes: {}, recent: await menu() };
    const website = "https://twit.tv/shows/security-now";
    const body =
      "<rss><channel><title>Show</title><link>" +
      website +
      "</link><item><title>Incomplete</title><description>" +
      "x".repeat(300 * 1024);
    const rig = harness(async () => new Response(body), true, 0, held);
    const result = await rig.lookup(show, feed, true);
    assert.deepEqual(result, { ...held, website });
    assert.deepEqual(rig.ingested, []);
    await rig.finish();
    assert.deepEqual(rig.ingested, [{ website, episodes: {} }]);
  });

  it("uses a persisted selection immediately while a refreshed feed and its write are still pending", async () => {
    const saved = { cover, episodes: {}, recent: await menu() };
    const selected = saved.recent[1]!.id;
    const tasks: Promise<unknown>[] = [];
    const writes: PodcastArtwork[] = [];
    let release!: (response: Response) => void;
    const stalled = new Promise<Response>((resolve) => {
      release = resolve;
    });
    const store = {
      claimArtwork: async (_show: number, _digest: string, recent: boolean, id: string) => {
        assert.equal(recent, true);
        assert.equal(id, selected);
        return { ticket: "holder", art: saved };
      },
      ingestArtwork: async (_show: number, _ticket: string, art: PodcastArtwork) => {
        writes.push(art);
      },
    };
    const objects = { getByName: () => store } as unknown as NonNullable<Env["PODCAST_NOTICES"]>;
    const lookup = artworkLookup(
      { PODCAST_RELEASE: "pinned", PODCAST_NOTICES: objects },
      { waitUntil: (task) => tasks.push(task) },
      async (url) => {
        assert.equal(url, feed);
        return stalled;
      },
    );
    assert.deepEqual(await lookup(show, feed, true, selected), saved);
    assert.equal(tasks.length, 1);
    assert.deepEqual(writes, []);
    release(new Response(xml));
    await Promise.all(tasks);
    assert.equal(writes.length, 1);
  });

  it("schedules a live refresh only after an eligible feed read, with at most one vetted redirect", async () => {
    const addresses: string[] = [];
    const target = "https://feeds.twit.tv/sn_video_hd.xml";
    const rig = harness(async (url) => {
      addresses.push(String(url));
      if (url === feed) return Response.redirect(target);
      return new Response(xml);
    }, false);
    assert.equal((await rig.lookup(show, feed))?.cover, cover);
    await rig.finish();
    assert.deepEqual(addresses, [feed, target]);
    assert.deepEqual(rig.notices, [show]);
    assert.equal(rig.ingested.length, 1);
  });

  it("fails closed on unknown hosts, private paths, unbounded redirects and errors", async () => {
    assert.equal(
      artworkFeed("https://podcast.darknetdiaries.com/"),
      "https://podcast.darknetdiaries.com/",
    );
    const bad = [
      feed + "?p=private",
      feed + "#",
      feed.replace("https:", "http:"),
      feed.replace("sn", "../sn"),
      feed.replace("twit.tv", "twit.tv.example.org"),
      feed.replace("sn", "%2fsn"),
      feed.replace("feeds", "ftp@feeds"),
      "https://feeds.simplecast.com/private",
      "https://127.0.0.1/test",
      "https://[::1]/",
      "https://localhost/",
      "https://192.168.10.1/news",
      "https://evil.example/a.xml",
      "https://feeds.twit.tv:8080/sn.xml",
    ];
    for (const address of bad) {
      let count = 0;
      const rig = harness(async () => {
        count++;
        return Response.redirect(address);
      }, false);
      assert.equal(await rig.lookup(show, address), undefined);
      assert.equal(count, 0);
      assert.equal(await rig.lookup(show, feed), undefined);
      await rig.finish();
      // A relative ".." resolves back to the original allowlisted path.
      assert.equal(count, new URL(address).href === feed ? 2 : 1, address);
      assert.deepEqual(rig.notices, []);
    }
    let count = 0;
    const loop = harness(async () => {
      count++;
      return Response.redirect(feed);
    });
    assert.equal(await loop.lookup(show, feed), undefined);
    assert.equal(count, 2);
    const failed = harness(async () => {
      throw new Error("offline");
    });
    assert.equal(await failed.lookup(show, feed), undefined);
    const large = harness(async () => new Response(" ".repeat(256 * 1024) + xml));
    assert.equal(await large.lookup(show, feed), undefined);
    const skipped = harness(async () => new Response(xml));
    assert.equal(await skipped.lookup(-2, feed), undefined);
    assert.equal(skipped.tasks.length, 0);
  });
});
