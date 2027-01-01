// Private binding only. A listed show selects a fixed public feed endpoint.
// The publisher never sees a reader, query, episode selection or request headers.
import { decodeFeed, fetchFeed } from "./feed-check.ts";
import { episodeId, partOf } from "./feed-state.ts";
import { podcastImportEnabled } from "./import-switch.ts";
import { isOpenAddress } from "./open-address.ts";
import { isPrivateAddress } from "./podcast-export.ts";
import { parseFeed } from "./podcast-feed.ts";
import { contentName } from "./podcast-files.ts";
import type { Env } from "./worker.ts";

/** Only static podcast distribution services and their public RSS path shapes. */
const FEEDS = new Map<string, RegExp>([
  ["feeds.twit.tv", /^\/[a-z0-9_-]+\.xml$/],
  ["podcast.darknetdiaries.com", /^\/$/],
  ["feeds.simplecast.com", /^\/[A-Za-z0-9_-]+\/?$/],
  ["feeds.megaphone.fm", /^\/[A-Za-z0-9_-]+$/],
  ["feeds.acast.com", /^\/public\/shows\/[A-Za-z0-9_-]+$/],
  ["feeds.captivate.fm", /^\/[a-z0-9_-]+\/?$/],
  ["feeds.transistor.fm", /^\/[a-z0-9_-]+\/?$/],
  ["feeds.libsyn.com", /^\/[0-9]+\/rss$/],
  ["feeds.redcircle.com", /^\/[a-f0-9-]{36}$/],
  ["feed.podbean.com", /^\/[a-zA-Z0-9_-]+\/feed\.xml$/],
  ["media.rss.com", /^\/[a-zA-Z0-9_-]+\/feed\.xml$/],
  ["anchor.fm", /^\/s\/[0-9a-f]+\/podcast\/rss$/],
  ["rss.art19.com", /^\/[A-Za-z0-9_-]+$/],
  ["rss.buzzsprout.com", /^\/[0-9]+\.rss$/],
  ["feeds.buzzsprout.com", /^\/[0-9]+\.rss$/],
  ["feeds.npr.org", /^\/[0-9]+\/podcast\.xml$/],
  ["feeds.soundcloud.com", /^\/users\/soundcloud:users:[0-9]+\/sounds\.rss$/],
  ["www.spreaker.com", /^\/show\/[0-9]+\/episodes\/feed$/],
  ["api.substack.com", /^\/feed\/podcast\/[0-9]+(?:\/s\/[0-9]+)?\.rss$/],
  ["www.thisamericanlife.org", /^\/podcast\/rss\.xml$/],
]);

/** On-demand reads accept only canonical, credential-free HTTPS URLs on known hosts. */
export function artworkFeed(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length > 384 || !value.startsWith("https://"))
    return undefined;
  const url = URL.parse(value);
  return url &&
    url.href === value &&
    !url.port &&
    !value.includes("?") &&
    !value.includes("#") &&
    isOpenAddress(url) &&
    !isPrivateAddress(url) &&
    FEEDS.get(url.hostname)?.test(url.pathname)
    ? value
    : undefined;
}

/** The only values retained outside the feed read. Episode keys use the hourly ingest's IDs. */
export interface PodcastArtwork {
  /** A verified display URL for the whole show. */
  readonly cover?: string;
  /** Only public image URLs for complete feed items with stable episode IDs. */
  readonly episodes: Readonly<Record<string, string>>;
}

/** One recovery per distinct visible show, using its catalog feed field only. */
export type ArtworkLookup = (show: number, feed: string) => Promise<PodcastArtwork | undefined>;

/** Bound optional work separately from the normal feed check, which can read eight MiB. */
const ASK = {
  accept: "application/rss+xml, application/xml, text/xml",
  most: 256 * 1024,
  timeoutMs: 1200,
};

/** Retain at most 32 images regardless of how many tiny items fit in the RSS prefix. */
export async function feedArtwork(xml: string): Promise<PodcastArtwork | undefined> {
  const parsed = parseFeed(xml, true);
  if (!parsed) return undefined;
  const entries = await Promise.all(
    parsed.episodes
      .filter((item) => item.cover)
      .slice(0, 32)
      .map(async (item) => [await episodeId(item.guid), item.cover!] as const),
  );
  return {
    ...(parsed.cover ? { cover: parsed.cover } : {}),
    episodes: Object.fromEntries(entries),
  };
}

/**
 * Recover missing public images and separately queue their persistence. A short
 * durable lease bounds retries across isolates. No live import can run on a pin.
 *
 * @param env - Existing podcast notice objects and live ingest switch.
 * @param ctx - Keeps the persistence task running after the answer.
 * @param fetcher - Requests only validated feed paths. Every redirect is checked again.
 * @returns A private, per-request lookup for the public binding.
 */
export function artworkLookup(
  env: Pick<Env, "PODCAST_NOTICES" | "PODCAST_RELEASE" | "SCHEDULED_IMPORTS">,
  ctx: Pick<ExecutionContext, "waitUntil">,
  fetcher: typeof fetch = fetch,
): ArtworkLookup {
  return async (show, raw) => {
    const feed = artworkFeed(raw);
    const objects = env.PODCAST_NOTICES;
    if (!objects || !feed || !Number.isSafeInteger(show) || show < 1) return undefined;
    const store = objects.getByName("artwork-" + partOf(show));
    const digest = await contentName(new TextEncoder().encode(feed));
    const held = await store.claimArtwork(show, digest);
    if (!held.ticket) return held.art;
    const ticket = held.ticket;
    let calls = 0;
    const reading = fetchFeed(
      { feed },
      Math.floor(Date.now() / 1000),
      async (input, init) => {
        const address = artworkFeed(input);
        if (!address || ++calls > 2) throw new Error("Feed unavailable");
        return fetcher(address, init);
      },
      ASK,
    ).then(async (answer) =>
      answer.kind === "body" ? feedArtwork(decodeFeed(answer.bytes, answer.type)) : undefined,
    );
    ctx.waitUntil(
      reading
        .then(async (art) => {
          if (!art) return;
          const tasks = [store.ingestArtwork(show, ticket, art)];
          if (podcastImportEnabled(env, "podcast-feeds"))
            tasks.push(objects.getByName("notices").add(show));
          await Promise.allSettled(tasks);
        })
        .catch(() => {}),
    );
    return reading;
  };
}
