/**
 * A show's episodes, page by page, for the host that follows it.
 */

import {
  PluginError,
  type EpisodePage,
  type ListEpisodesParams,
} from "@bookclerk/plugin-sdk/workerd";

import { namesHost, publicLink, webAddress } from "./address.ts";
import { readFeed, recentFeed, type FeedToken, type ReadFeed } from "./client.ts";
import { showId } from "./ids.ts";
import { episodeRecord, showRecord } from "./records.ts";
import { habitOf, nextCheckMs, type Habit } from "./schedule.ts";

/** Characters of text after which a page ends early: a reply is held whole. */
const PAGE_CHARACTERS = 1_500_000;

/** Characters of the feed's hash a cursor carries. */
const CURSOR_HASH = 32;

/** What the host keeps between two reads. */
export interface Token {
  /** What tells a changed feed from an unchanged one. */
  feed: FeedToken;
  /** What the next read is planned from. */
  habit: Habit;
}

/**
 * A page with no show and no episodes.
 *
 * @returns The page.
 */
function emptyPage(): EpisodePage {
  return {
    show: {
      accountId: "",
      productId: "",
      title: "",
      workKind: "podcast",
      expressionKind: "originalAudio",
      mediaKind: "audio",
      identifiers: [],
      credits: [],
      seriesEntries: [],
      abridgement: "unknown",
      genres: [],
      explicitness: "unknown",
      entitlement: "unspecified",
      access: "unspecified",
    },
    episodes: [],
    nextCursor: "",
    token: "",
    unchanged: false,
    nextCheckMs: 0,
    ended: false,
    personal: false,
  };
}

/**
 * Reads a token this plugin gave earlier.
 *
 * @param raw - The token.
 * @returns It; `undefined` when empty or from another version.
 */
export function parseToken(raw: string): Token | undefined {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return undefined;
  }
  const { feed, habit } = (parsed ?? {}) as { feed?: unknown; habit?: unknown };
  if (typeof feed !== "object" || feed === null) return undefined;
  if (typeof habit !== "object" || habit === null) return undefined;
  const { etag, modified, hash } = feed as Record<string, unknown>;
  const { newestMs, gapMs, leastMs, ended } = habit as Record<string, unknown>;
  if (typeof gapMs !== "number" || typeof leastMs !== "number") return undefined;
  const token: Token = { feed: {}, habit: { gapMs, leastMs, ended: ended === true } };
  if (typeof etag === "string") token.feed.etag = etag;
  if (typeof modified === "string") token.feed.modified = modified;
  if (typeof hash === "string") token.feed.hash = hash;
  if (typeof newestMs === "number") token.habit.newestMs = newestMs;
  return token;
}

/**
 * The show's address as the host sent it.
 *
 * @param raw - The address.
 * @returns It.
 * @throws `invalid_params` when it is no web address; the message does not
 *   repeat it.
 */
export function showAddress(raw: string | undefined): URL {
  const address = webAddress(raw);
  if (address === undefined) {
    throw PluginError.fromWire("invalid_params", "a show needs its feed's web address");
  }
  return address;
}

/**
 * The feed as it is read from now on.
 *
 * A feed can name a new address for itself; it is believed once there is a
 * feed there, since many name one that is long gone. The old one is then not
 * read for episodes: it is often left with none.
 *
 * @param read - The feed as read.
 * @returns The feed at its new address, personal when either is; or `read`
 *   itself.
 */
export async function finalFeed(read: ReadFeed): Promise<ReadFeed> {
  const said = read.feed.movedTo;
  if (said === undefined || said.href === read.address.href || !namesHost(said)) {
    return read;
  }
  try {
    const moved = await recentFeed(said);
    return { ...moved, personal: moved.personal || read.personal };
  } catch {
    return read;
  }
}

/**
 * A page of a feed that was read.
 *
 * @param read - The feed.
 * @param show - The show's id.
 * @param from - The first episode's place.
 * @param limit - Most episodes.
 * @returns The page, without the show's record.
 */
function pageOf(read: ReadFeed, show: string, from: number, limit: number): EpisodePage {
  const { feed } = read;
  const page = emptyPage();
  let characters = 0;
  let at = from;
  while (at < feed.episodes.length && page.episodes.length < limit) {
    const episode = feed.episodes[at];
    if (episode === undefined || characters > PAGE_CHARACTERS) break;
    characters += episode.description?.length ?? 0;
    page.episodes.push(episodeRecord(feed, show, episode));
    at += 1;
  }
  const habit = habitOf(feed, read.askedMs);
  if (at < feed.episodes.length) {
    page.nextCursor = `${(read.token.hash ?? "").slice(0, CURSOR_HASH)}:${at}`;
  } else {
    page.token = JSON.stringify({ feed: read.token, habit } satisfies Token);
  }
  page.nextCheckMs = nextCheckMs(habit, Date.now());
  page.ended = feed.ended;
  return page;
}

/**
 * One page of a show.
 *
 * @param params - The host's call.
 * @returns The page.
 * @throws As `readFeed`; `unavailable` when the feed changed between two
 *   pages, for the host to start over later.
 */
export async function listEpisodes(params: ListEpisodesParams): Promise<EpisodePage> {
  const address = showAddress(params.address);
  if (params.cursor !== "") {
    const [hash = "", place = ""] = params.cursor.split(":");
    const read = await finalFeed(await recentFeed(address));
    if (hash === "" || !(read.token.hash ?? "").startsWith(hash) || !/^[0-9]{1,6}$/.test(place)) {
      throw PluginError.fromWire("unavailable", "the feed changed while it was being read");
    }
    return pageOf(read, params.showId, Number(place), params.limit);
  }
  const token = parseToken(params.token);
  const asked = await readFeed(address, token?.feed ?? {});
  if (asked.feed === undefined) {
    const page = emptyPage();
    page.unchanged = true;
    page.token = params.token;
    if (token !== undefined) {
      page.nextCheckMs = nextCheckMs(token.habit, Date.now());
      page.ended = token.habit.ended;
    }
    page.personal = asked.personal;
    return page;
  }
  const read = await finalFeed(asked);
  const settled = read.address;
  const show = params.showId === "" ? showId(settled.href) : params.showId;
  const page = pageOf(read, show, 0, params.limit);
  page.show = showRecord(read.feed, show);
  page.personal = read.personal;
  if (settled.href !== address.href && settled.username === "" && settled.password === "") {
    if (namesHost(settled)) page.movedTo = settled.href;
  }
  const website = publicLink(read.feed.page);
  if (website !== undefined) page.website = website;
  return page;
}
