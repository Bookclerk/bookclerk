// Private binding only. A listed show selects a fixed public feed endpoint.
// The publisher never sees a reader, query, episode selection or request headers.
import { decodeFeed, fetchFeed } from "./feed-check.ts";
import { episodeId, partOf } from "./feed-state.ts";
import { podcastImportEnabled } from "./import-switch.ts";
import { isOpenAddress } from "./open-address.ts";
import { isPrivateAddress } from "./podcast-export.ts";
import { parseFeed } from "./podcast-feed.ts";
import { contentName } from "./podcast-files.ts";
import { card, label, type EpisodeCard } from "./podcast-reads.ts";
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
  // Podigee uses one public subdomain per show, with a fixed RSS route.
  const podigee =
    url &&
    /^[a-z0-9][a-z0-9-]{0,61}[a-z0-9]\.podigee\.io$/.test(url.hostname) &&
    url.pathname === "/feed/mp3";
  return url &&
    url.href === value &&
    !url.port &&
    !value.includes("?") &&
    !value.includes("#") &&
    isOpenAddress(url) &&
    !isPrivateAddress(url) &&
    (podigee || FEEDS.get(url.hostname)?.test(url.pathname))
    ? value
    : undefined;
}

/** The only values retained outside the feed read. Episode keys use the hourly ingest's IDs. */
export interface PodcastArtwork {
  /** The channel's public homepage when the listing lacks one. */
  readonly website?: string;
  /** A verified display URL for the whole show. */
  readonly cover?: string;
  /** Only public image URLs for complete feed items with stable episode IDs. */
  readonly episodes: Readonly<Record<string, string>>;
  /** Complete public episodes, newest first, confined to the bounded prefix. */
  readonly recent?: readonly EpisodeCard[];
  /** Public byline to fill a missing directory entry. */
  readonly author?: string;
  /** Plain description of the channel, at most 500 characters. */
  readonly description?: string;
  /** Language tag to fill a missing directory value. */
  readonly language?: string;
}

/** Request fresh episode metadata separately from longer-lived images. */
export type ArtworkLookup = (
  show: number,
  feed: string,
  recent?: boolean,
  selection?: string,
) => Promise<PodcastArtwork | undefined>;

/** Cap both browser-visible rows and separate episode thumbnails from a single pull. */
const RECENT = 32;

/** A short prefix with no new rows must not displace a complete menu. */
export function keepMenu(
  last: readonly EpisodeCard[] | undefined,
  recent: readonly EpisodeCard[] | undefined,
  partial: boolean,
): boolean {
  return (
    !!last?.length &&
    (!recent?.length ||
      (partial &&
        recent.length < last.length &&
        recent.every(({ id }) => last.some((row) => row.id === id))))
  );
}

/** Bound optional work separately from the normal feed check, which can read eight MiB. */
const ASK = {
  accept: "application/rss+xml, application/xml, text/xml",
  most: 256 * 1024,
  timeoutMs: 1200,
};

/**
 * Retain only complete episodes, using the normal import's stable IDs and the
 * private binding's affirmative field list. Artwork may also serve older
 * indexed episodes whose own image is missing from the selected snapshot.
 */
export async function feedArtwork(xml: string): Promise<PodcastArtwork | undefined> {
  const parsed = parseFeed(xml, true);
  if (!parsed) return undefined;
  const author = label(parsed.author, 120);
  const description = label(parsed.description, 500);
  const language = /^[a-z]{2,3}(?:-[a-z0-9]{2,8}){0,2}$/i.test(parsed.language ?? "")
    ? parsed.language
    : undefined;
  const listed = parsed.episodes.filter((item) => label(item.title, 180)).slice(0, RECENT);
  const pictures = parsed.episodes.filter((item) => item.cover).slice(0, RECENT);
  const ids = new Map(
    await Promise.all(
      [...new Set([...listed, ...pictures])].map(
        async (item) => [item, await episodeId(item.guid)] as const,
      ),
    ),
  );
  const recent = listed.map((item) => card({ ...item, id: ids.get(item)! }));
  return {
    ...(parsed.cover ? { cover: parsed.cover } : {}),
    ...(parsed.website ? { website: parsed.website } : {}),
    episodes: Object.fromEntries(pictures.map((item) => [ids.get(item)!, item.cover!])),
    ...(author ? { author } : {}),
    ...(description ? { description } : {}),
    ...(language ? { language } : {}),
    ...(recent.length ? { recent } : {}),
  };
}

/**
 * Recover missing listing facts and hand off every successful pull, even
 * under a release pin. The durable overlay is separate from the live import.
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
  return async (show, raw, recent = false, selection) => {
    const feed = artworkFeed(raw);
    const objects = env.PODCAST_NOTICES;
    if (!objects || !feed || !Number.isSafeInteger(show) || show < 1) return undefined;
    const store = objects.getByName("artwork-" + partOf(show));
    const digest = await contentName(new TextEncoder().encode(feed));
    const held = await store.claimArtwork(show, digest, recent, selection);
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
    ).then(async (answer) => {
      if (answer.kind !== "body") return undefined;
      const art = await feedArtwork(decodeFeed(answer.bytes, answer.type));
      return art ? { art, partial: answer.cut } : undefined;
    });
    ctx.waitUntil(
      reading
        .then(async (result) => {
          if (!result) return;
          // A successful commit consumes the lease, so a single retry is
          // safe even if only the acknowledgement was lost.
          const persist = async () => store.ingestArtwork(show, ticket, result.art, result.partial);
          const notify = async () => {
            if (podcastImportEnabled(env, "podcast-feeds"))
              await objects.getByName("notices").add(show);
          };
          await Promise.allSettled([persist().catch(persist), notify()]);
        })
        .catch(() => {}),
    );
    // A stale menu can still answer an exact selection while the next pull runs.
    if (selection && held.art?.recent?.some(({ id }) => id === selection)) return held.art;
    const result = await reading;
    if (!result) return held.art;
    if (held.art && keepMenu(held.art.recent, result.art.recent, result.partial))
      return {
        ...held.art,
        ...(result.art.cover ? { cover: result.art.cover } : {}),
        ...(result.art.website ? { website: result.art.website } : {}),
      };
    const display = result.art;
    if (!display.cover && held.art?.cover) return { ...display, cover: held.art.cover };
    return display;
  };
}
