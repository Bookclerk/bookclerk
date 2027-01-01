// A recovery reads a verified catalog address, and commits public images after replying.
import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { episodeId, partOf } from "./feed-state.ts";
import { artworkFeed, artworkLookup, feedArtwork, type PodcastArtwork } from "./podcast-artwork.ts";
import { podcastCover } from "./podcast-cover.ts";
import { parseFeed } from "./podcast-feed.ts";
import { seed } from "./test-support/fuzz.ts";
import type { Env } from "./worker.ts";

const xml = seed("podcast_feed", "artwork.xml");
const feed = "https://feeds.twit.tv/sn.xml";
const show = 738797;
const cover = "https://substackcdn.com/feed/podcast/12/show.jpg";
const story = "https://substackcdn.com/feed/podcast/12/story.png";

/** Stand in for partitioned notices and capture every delayed task, without contacting a host. */
function harness(fetcher: typeof fetch, pinned = true) {
  const tasks: Promise<unknown>[] = [];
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
          return { ticket: "claim" };
        },
        ingestArtwork: async (id: number, ticket: string, art: PodcastArtwork) => {
          assert.equal(id, show);
          assert.equal(ticket, "claim");
          await wait;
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
  return { lookup, finish, tasks, ingested, notices };
}

describe("private podcast artwork", () => {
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
    assert.deepEqual(await feedArtwork(xml), { cover, episodes: { [id]: story } });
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
    assert.deepEqual(art, { cover, episodes: { [await episodeId("roundup-1")]: story } });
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
