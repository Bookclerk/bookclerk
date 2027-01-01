// What the catalog remembers of each podcast feed between checks
// (docs/adr/global-catalog.md#feed-checks).
//
// Shows are cut into FEED_PARTS parts by their Podcast Index number. A
// part's memory is one file with a line of JSON a show: when to check it
// next, what its server said, and a few bytes for each of its newest
// episodes, from which a changed feed's new, changed and removed episodes
// are found without keeping their texts. Sans-IO: texts and feeds in,
// texts and changes out.

import type { Feed, FeedEpisode } from "./podcast-feed.ts";
import { comparedTags, type ShowTags } from "./podcast-tags.ts";
import { parsePush, type Push } from "./podcast-hubs.ts";
import type { Habit } from "./podcast-schedule.ts";

/** Parts the shows are cut into; about 3,450 shows each. */
export const FEED_PARTS = 64;

/** Newest episodes remembered of a show. */
export const KNOWN_EPISODES = 50;

/** Newest episodes of a feed compared with the remembered ones. */
export const COMPARED_EPISODES = 1000;

/** Hex digits of one remembered episode: 16 of its id, 12 each of two hashes. */
const ENTRY_DIGITS = 40;

/** Longest `ETag` or `Last-Modified` kept, in characters; a longer one is not sent back. */
export const MAX_VALIDATOR = 256;

/** The episodes remembered of a show. */
export interface KnownEpisodes {
  /**
   * ENTRY_DIGITS hex digits for each, newest first: its id, its hash as
   * written and its hash as kept (KnownEpisode). One text rather than a
   * list, because a part holds 160,000 of them in memory.
   */
  readonly episodes: string;
  /** Whether the feed lists no others. */
  readonly all: boolean;
}

/** One remembered episode. */
export interface KnownEpisode {
  /** Its id, 16 hex digits: the hash of the feed's own id for it. */
  readonly id: string;
  /** Hash of its facts with its notes as written, 12 hex digits. */
  readonly written: string;
  /** Hash of its facts with the notes that are its own, 12 hex digits. */
  readonly own: string;
}

/**
 * Takes the remembered episodes apart.
 *
 * @param known - What is remembered; nothing when undefined.
 * @returns An entry for each, newest first.
 */
export function entriesOf(known: KnownEpisodes | undefined): KnownEpisode[] {
  const episodes = known?.episodes ?? "";
  const entries: KnownEpisode[] = [];
  for (let at = 0; at < episodes.length; at += ENTRY_DIGITS)
    entries.push({
      id: episodes.slice(at, at + 16),
      written: episodes.slice(at + 16, at + 28),
      own: episodes.slice(at + 28, at + ENTRY_DIGITS),
    });
  return entries;
}

/** What is remembered of one feed. */
export interface FeedState {
  /** The show's Podcast Index number. */
  readonly show: number;
  /** Its feed's address. */
  readonly feed: string;
  /** When to check it, seconds since the Unix epoch. */
  readonly next: number;
  /** The earliest an announcement may have it checked. */
  readonly earliest: number;
  /** Failed checks in a row. */
  readonly failures: number;
  /** The server's `ETag`. */
  readonly etag?: string;
  /** The server's `Last-Modified`. */
  readonly modified?: string;
  /** Hash of the document last read (contentName). */
  readonly body?: string;
  /** Hash of what the feed's tags said of the show (tagsHash); absent when they said nothing. */
  readonly tags?: string;
  /** When an announcement last led to a new episode; absent once one came without. */
  readonly announced?: number;
  /** When a check found a new episode that nothing had announced; an announcement may still follow. */
  readonly found?: number;
  /** Its feed's hub (podcast-hubs.ts); absent when it names none. */
  readonly push?: Push;
  /** How the show publishes; absent until its feed is read. */
  readonly habit?: Habit;
  /** Its newest episodes; absent until its feed is read. */
  readonly known?: KnownEpisodes;
}

/**
 * The part a show is in.
 *
 * @param show - Its Podcast Index number.
 * @returns The part, from 0.
 */
export function partOf(show: number): number {
  return show % FEED_PARTS;
}

/**
 * Bytes as hex digits.
 *
 * @param bytes - The bytes.
 * @returns Two digits a byte, lower case.
 */
function hex(bytes: Uint8Array): string {
  return [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * The first bytes of a text's SHA-256, in hex.
 *
 * @param text - The text.
 * @param bytes - How many bytes.
 * @returns Their hex digits.
 */
async function hashOf(text: string, bytes: number): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return hex(new Uint8Array(digest, 0, bytes));
}

/** The stable public episode id shared by the hourly ingest and on-demand artwork reads. */
export function episodeId(guid: string): Promise<string> {
  return hashOf(guid, 8);
}

/**
 * Remembers an episode.
 *
 * @param episode - The episode.
 * @returns Its entry.
 */
async function entryOf(episode: FeedEpisode): Promise<KnownEpisode> {
  const { guid, notes, written, tags, ...said } = episode;
  const { title, at, seconds, season, number, kind, page, explicit, video } = said;
  const facts: unknown[] = [title, at, seconds, season, number, kind, page, explicit];
  // Only when set, so that the hash of any other episode stays what it was.
  if (video === true) facts.push("video");
  if (tags !== undefined) facts.push(comparedTags(tags));
  const [id, asWritten, own] = await Promise.all([
    episodeId(guid),
    hashOf(JSON.stringify([...facts, written]), 6),
    hashOf(JSON.stringify([...facts, notes]), 6),
  ]);
  return { id, written: asWritten, own };
}

/**
 * The hash a show's tags are compared by.
 *
 * @param tags - What the feed's tags say of the show.
 * @returns 12 hex digits, or undefined when they say nothing.
 */
export async function tagsHash(tags: ShowTags): Promise<string | undefined> {
  return Object.keys(tags).length === 0 ? undefined : hashOf(comparedTags(tags), 6);
}

/** An episode with the id it is known by. */
export interface ListedEpisode {
  /** Its id, 16 hex digits. */
  readonly id: string;
  /** What the feed says of it. */
  readonly episode: FeedEpisode;
}

/** What a feed's episodes are against the remembered ones. */
export interface FeedChanges {
  /** Episodes that are new. */
  readonly added: readonly ListedEpisode[];
  /** Episodes whose facts or own notes changed. */
  readonly changed: readonly ListedEpisode[];
  /** Ids of episodes the feed no longer lists. */
  readonly removed: readonly string[];
  /** Whether none of what was known holds: `added` is then every episode the show has. */
  readonly replaced: boolean;
  /** What to remember. */
  readonly known: KnownEpisodes;
}

/**
 * Compares a feed with what is remembered of it.
 *
 * An episode not remembered is new when the feed has a remembered one
 * after it, or when every episode was remembered; one further back is an
 * old one that was never remembered, and is left alone. A remembered one
 * that is missing was removed when an older one is still listed; otherwise
 * the feed only stopped listing its oldest. Some feeds give their episodes
 * new ids, a few at every read, so an episode that says exactly what a
 * missing one said is that one and keeps its id. When a long feed lists
 * none of the remembered ones, it is another feed than before, and all of
 * its episodes replace the show's.
 *
 * A document that was cut short says nothing of what it does not list. When
 * it lists none of the remembered episodes, they are past the cut and those
 * it lists are new; the missing ones stay remembered until a whole document
 * is read.
 *
 * @param before - What is remembered; undefined the first time, when every
 *   episode is new.
 * @param feed - The feed.
 * @param cut - Whether the document was cut short, so that its last
 *   episodes may be missing.
 * @returns The changes.
 */
export async function compareFeed(
  before: KnownEpisodes | undefined,
  feed: Feed,
  cut: boolean,
): Promise<FeedChanges> {
  const looked = before === undefined ? feed.episodes : feed.episodes.slice(0, COMPARED_EPISODES);
  const listed: { episode: FeedEpisode; entry: KnownEpisode }[] = [];
  for (let at = 0; at < looked.length; at += 256)
    listed.push(
      ...(await Promise.all(
        looked.slice(at, at + 256).map(async (episode) => ({
          episode,
          entry: await entryOf(episode),
        })),
      )),
    );

  const old = new Map(entriesOf(before).map((entry) => [entry.id, entry]));
  const present = new Set(listed.map(({ entry }) => entry.id));
  const missing = new Map<string, string>();
  for (const { id, written } of old.values())
    if (!present.has(id) && !missing.has(written)) missing.set(written, id);
  const matched = listed.map(({ episode, entry }) => {
    const same = old.has(entry.id) ? undefined : missing.get(entry.written);
    if (same === undefined) return { episode, entry };
    missing.delete(entry.written);
    present.add(same);
    return { episode, entry: { ...entry, id: same } };
  });

  const lastKnown = matched.findLastIndex(({ entry }) => old.has(entry.id));
  if (before?.all === false && lastKnown < 0 && matched.length > 0 && !cut) {
    const whole = await compareFeed(undefined, feed, cut);
    return { ...whole, replaced: true };
  }
  const everything = before === undefined || before.all || (cut && lastKnown < 0);
  const added: ListedEpisode[] = [];
  const changed: ListedEpisode[] = [];
  for (const [i, { episode, entry }] of matched.entries()) {
    const held = old.get(entry.id);
    if (held === undefined) {
      if (everything || i < lastKnown) added.push({ id: entry.id, episode });
      // Lines cross the line between a show's own and an episode's as other
      // episodes come and go: only a change to both hashes is one of its own.
    } else if (held.written !== entry.written && held.own !== entry.own) {
      changed.push({ id: entry.id, episode });
    }
  }
  const ids = [...old.keys()];
  const oldest = ids.findLastIndex((id) => present.has(id));
  return {
    added,
    changed,
    removed: cut ? [] : ids.slice(0, oldest + 1).filter((id) => !present.has(id)),
    replaced: false,
    known: {
      episodes: [
        ...matched.map(({ entry }) => entry),
        ...(cut ? [...old.values()].filter(({ id }) => !present.has(id)) : []),
      ]
        .slice(0, KNOWN_EPISODES)
        .map(({ id, written, own }) => id + written + own)
        .join(""),
      all: !cut && feed.episodes.length <= KNOWN_EPISODES,
    },
  };
}

/**
 * A part's memory as a file: a line of JSON a show, by rising number.
 *
 * @param shows - What is remembered of each.
 * @returns The file's text.
 */
export function feedStateText(shows: Iterable<FeedState>): string {
  return [...shows]
    .sort((a, b) => a.show - b.show)
    .map(({ known, ...rest }) => `${JSON.stringify({ ...rest, ...known })}\n`)
    .join("");
}

/**
 * Whether a value is a whole number from 0.
 *
 * @param value - Untrusted value.
 * @returns True when it is.
 */
function isWhole(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

/**
 * Whether a value is absent or a text of at most MAX_VALIDATOR characters.
 *
 * @param value - Untrusted value.
 * @returns True when it is.
 */
function isShortText(value: unknown): value is string | undefined {
  return value === undefined || (typeof value === "string" && value.length <= MAX_VALIDATOR);
}

/**
 * Reads a habit.
 *
 * @param value - Untrusted value.
 * @returns The habit, or undefined when malformed.
 */
function parseHabit(value: unknown): Habit | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { newest, gap, least, ended } = value as Record<string, unknown>;
  if (!isWhole(gap) || !isWhole(least) || typeof ended !== "boolean") return undefined;
  if (newest !== undefined && !isWhole(newest)) return undefined;
  return { ...(newest === undefined ? {} : { newest }), gap, least, ended };
}

/**
 * Reads one line of a state file.
 *
 * @param text - Untrusted line.
 * @returns What is remembered of the show, or undefined when malformed.
 */
function parseFeedLine(text: string): FeedState | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null) return undefined;
  const from = value as Record<string, unknown>;
  const { show, feed, next, earliest, failures, etag, modified, body, tags } = from;
  const { announced, found } = from;
  if (!isWhole(show) || show === 0 || typeof feed !== "string" || !URL.canParse(feed))
    return undefined;
  if (!isWhole(next) || !isWhole(earliest) || !isWhole(failures)) return undefined;
  if (!isShortText(etag) || !isShortText(modified) || !isShortText(body)) return undefined;
  if (!isShortText(tags)) return undefined;
  if (announced !== undefined && !isWhole(announced)) return undefined;
  if (found !== undefined && !isWhole(found)) return undefined;
  const push = from["push"] === undefined ? undefined : parsePush(from["push"]);
  if (from["push"] !== undefined && push === undefined) return undefined;
  const habit = from["habit"] === undefined ? undefined : parseHabit(from["habit"]);
  if (from["habit"] !== undefined && habit === undefined) return undefined;
  const { all, episodes } = from;
  let known: KnownEpisodes | undefined;
  if (episodes !== undefined || all !== undefined) {
    if (typeof all !== "boolean" || typeof episodes !== "string") return undefined;
    if (episodes.length > KNOWN_EPISODES * ENTRY_DIGITS || !/^(?:[0-9a-f]{40})*$/.test(episodes))
      return undefined;
    known = { episodes, all };
  }
  return {
    show,
    feed,
    next,
    earliest,
    failures,
    ...(etag === undefined ? {} : { etag }),
    ...(modified === undefined ? {} : { modified }),
    ...(body === undefined ? {} : { body }),
    ...(tags === undefined ? {} : { tags }),
    ...(announced === undefined ? {} : { announced }),
    ...(found === undefined ? {} : { found }),
    ...(push === undefined ? {} : { push }),
    ...(habit === undefined ? {} : { habit }),
    ...(known === undefined ? {} : { known }),
  };
}

/**
 * Reads a part's memory.
 *
 * @param text - Untrusted text.
 * @returns What is remembered of each show by its number, or undefined when
 *   a line is malformed or the numbers do not rise: a part that forgot half
 *   its shows would take all their episodes for new.
 */
export function parseFeedState(text: string): Map<number, FeedState> | undefined {
  const shows = new Map<number, FeedState>();
  if (text === "") return shows;
  if (!text.endsWith("\n")) return undefined;
  let last = 0;
  for (const line of text.slice(0, -1).split("\n")) {
    const state = parseFeedLine(line);
    if (state === undefined || state.show <= last) return undefined;
    last = state.show;
    shows.set(last, state);
  }
  return shows;
}

/** One line of a feed list: a show's number and its feed's address. */
const LIST_LINE = /^([1-9]\d{0,14}) (https?:\/\/\S+)$/;

/**
 * The feeds of one part's listed shows as a file: a line a show, by rising
 * number.
 *
 * @param feeds - Each show's number and feed.
 * @returns The file's text.
 */
export function feedListText(feeds: Iterable<readonly [show: number, feed: string]>): string {
  return [...feeds]
    .sort(([a], [b]) => a - b)
    .map(([show, feed]) => `${show} ${feed}\n`)
    .join("");
}

/**
 * Reads a feed list.
 *
 * @param text - Untrusted text.
 * @returns Each show's feed by its number, or undefined when a line is
 *   malformed or the numbers do not rise.
 */
export function parseFeedList(text: string): Map<number, string> | undefined {
  const feeds = new Map<number, string>();
  if (text === "") return feeds;
  if (!text.endsWith("\n")) return undefined;
  let last = 0;
  for (const line of text.slice(0, -1).split("\n")) {
    const [, number = "", feed = ""] = LIST_LINE.exec(line) ?? [];
    const show = Number(number);
    if (show <= last || !URL.canParse(feed)) return undefined;
    last = show;
    feeds.set(show, feed);
  }
  return feeds;
}

/**
 * Brings a part's memory in line with the shows that are listed. A show
 * whose feed moved is checked again soon and keeps its episodes; its
 * server's validators belong to the old address and go.
 *
 * @param held - What is remembered.
 * @param listed - The part's listed shows and their feeds.
 * @param now - Current time, seconds since the Unix epoch.
 * @returns What to remember of each listed show, and the shows no longer listed.
 */
export function syncFeeds(
  held: ReadonlyMap<number, FeedState>,
  listed: ReadonlyMap<number, string>,
  now: number,
): { feeds: Map<number, FeedState>; unlisted: number[] } {
  const feeds = new Map<number, FeedState>();
  for (const [show, feed] of listed) {
    const state = held.get(show);
    if (state?.feed === feed) {
      feeds.set(show, state);
      continue;
    }
    const { habit, known, tags, announced } = state ?? {};
    feeds.set(show, {
      show,
      feed,
      next: now,
      earliest: now,
      failures: 0,
      ...(tags === undefined ? {} : { tags }),
      ...(announced === undefined ? {} : { announced }),
      ...(habit === undefined ? {} : { habit }),
      ...(known === undefined ? {} : { known }),
    });
  }
  return { feeds, unlisted: [...held.keys()].filter((show) => !listed.has(show)) };
}
