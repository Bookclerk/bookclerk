// Checks podcast feeds for new, changed and removed episodes
// (docs/adr/global-catalog.md#feed-checks).
//
// A check asks for the feed only if it changed, follows a few redirects,
// reads a bounded body, and compares its episodes with the remembered
// ones. Feeds on one host are read one after another with a pause between
// them, and a host that asks for time is left alone for the rest of the
// round. The addresses come from the public, so only a named host on the
// open internet is asked.

import {
  compareFeed,
  MAX_VALIDATOR,
  tagsHash,
  type FeedState,
  type ListedEpisode,
} from "./feed-state.ts";
import { isOpenAddress, USER_AGENT } from "./open-address.ts";
import { parseFeed, type FeedEpisode } from "./podcast-feed.ts";
import { contentName } from "./podcast-files.ts";
import { headerLinks, pushOf, type FeedLinks } from "./podcast-hubs.ts";
import type { ShowTags } from "./podcast-tags.ts";
import { failedWait, habitOf, nextWait } from "./podcast-schedule.ts";

/** Most bytes read of a feed; a longer one is read up to here. */
export const MAX_FEED_BYTES = 8 * 1024 * 1024;

/** Most redirects followed. */
const MAX_REDIRECTS = 5;

/** Milliseconds a site has to answer and send its feed. */
const TIMEOUT_MS = 20_000;

/** Longest wait a site can ask for, in seconds. */
const MAX_ASKED = 7 * 86_400;

/**
 * Seconds a `Retry-After` header asks to wait.
 *
 * @param header - The header, untrusted: seconds or a date.
 * @param now - Current time, seconds since the Unix epoch.
 * @returns Seconds from 0 to MAX_ASKED; 0 when it asks for none.
 */
export function retryAfter(header: string | null, now: number): number {
  const text = header?.trim() ?? "";
  const seconds = /^\d{1,9}$/.test(text) ? Number(text) : Math.ceil(Date.parse(text) / 1000) - now;
  return Number.isFinite(seconds) ? Math.min(Math.max(seconds, 0), MAX_ASKED) : 0;
}

/**
 * Decodes a feed as its header or its first line says.
 *
 * @param bytes - The document.
 * @param type - Its `Content-Type`, untrusted.
 * @returns The text; UTF-8 when no known encoding is named.
 */
export function decodeFeed(bytes: Uint8Array, type: string | null): string {
  const start = new TextDecoder("latin1").decode(bytes.subarray(0, 200));
  const label =
    /charset\s*=\s*["']?([\w-]{1,32})/i.exec(type ?? "")?.[1] ??
    /^[^<]{0,3}<\?xml[^>]*\sencoding\s*=\s*["']([\w-]{1,32})["']/i.exec(start)?.[1] ??
    "utf-8";
  try {
    return new TextDecoder(label).decode(bytes);
  } catch {
    return new TextDecoder().decode(bytes);
  }
}

/** What a site answered. */
export type FeedAnswer =
  /** The feed has not changed. */
  | { readonly kind: "same" }
  /** The feed's document. */
  | {
      /** Tells the answers apart. */
      readonly kind: "body";
      /** The document. */
      readonly bytes: Uint8Array;
      /** Whether it was longer than what was asked for. */
      readonly cut: boolean;
      /** Its `Content-Type`. */
      readonly type: string | null;
      /** The hub its `Link` header names, and the feed's own address. */
      readonly links: FeedLinks;
      /** Its `ETag`, when short enough to keep. */
      readonly etag?: string;
      /** Its `Last-Modified`, when short enough to keep. */
      readonly modified?: string;
    }
  /** No feed: an error, no answer, or a request to wait. */
  | {
      /** Tells the answers apart. */
      readonly kind: "failed";
      /** Seconds the site asked to wait; 0 when it did not. */
      readonly wait: number;
      /** Whether the site is overloaded or refuses more requests for now. */
      readonly busy: boolean;
    };

/** The answer when nothing came of a request. */
const FAILED: FeedAnswer = { kind: "failed", wait: 0, busy: false };

/**
 * A header's value when it is short enough to keep.
 *
 * @param headers - The headers.
 * @param name - The header.
 * @returns The value, or undefined.
 */
function validator(headers: Headers, name: string): string | undefined {
  const value = headers.get(name);
  return value === null || value === "" || value.length > MAX_VALIDATOR ? undefined : value;
}

/** How a document is asked for. */
export interface Asking {
  /** The media types wanted, as an `Accept` header. */
  readonly accept: string;
  /** Most bytes read. */
  readonly most: number;
  /** Milliseconds the site has to answer and send it. */
  readonly timeoutMs: number;
}

/** How a feed is asked for. */
const ASK_FEED: Asking = {
  accept: "application/rss+xml, application/xml;q=0.9, text/xml;q=0.9, */*;q=0.1",
  most: MAX_FEED_BYTES,
  timeoutMs: TIMEOUT_MS,
};

/**
 * Reads a body up to a size, holding no more than has arrived.
 *
 * @param body - The body; null reads as empty.
 * @param most - Most bytes read.
 * @returns The bytes, and whether there were more.
 */
async function readFeed(
  body: ReadableStream<Uint8Array> | null,
  most: number,
): Promise<{ bytes: Uint8Array; cut: boolean }> {
  const chunks: Uint8Array[] = [];
  let length = 0;
  let cut = false;
  for await (const chunk of body ?? []) {
    const taken = chunk.subarray(0, most - length);
    chunks.push(taken);
    length += taken.length;
    cut = taken.length < chunk.length;
    // Leaving the loop cancels the rest.
    if (cut) break;
  }
  const bytes = new Uint8Array(length);
  let at = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, at);
    at += chunk.length;
  }
  return { bytes, cut };
}

/**
 * Asks for a feed, or for a document one names.
 *
 * @param state - The feed's address and what its server said last time.
 * @param now - Current time, seconds since the Unix epoch.
 * @param fetcher - Sends one request; it must not follow redirects itself.
 * @param asking - How to ask for it.
 * @returns The answer; a network error is a failure, never thrown.
 */
export async function fetchFeed(
  state: Pick<FeedState, "feed" | "etag" | "modified">,
  now: number,
  fetcher: typeof fetch,
  asking: Asking = ASK_FEED,
): Promise<FeedAnswer> {
  const headers: Record<string, string> = {
    "user-agent": USER_AGENT,
    accept: asking.accept,
    ...(state.etag === undefined ? {} : { "if-none-match": state.etag }),
    ...(state.modified === undefined ? {} : { "if-modified-since": state.modified }),
  };
  const signal = AbortSignal.timeout(asking.timeoutMs);
  let url = URL.parse(state.feed);
  try {
    for (let hop = 0; hop <= MAX_REDIRECTS; hop++) {
      if (url === null || !isOpenAddress(url)) return FAILED;
      const response = await fetcher(url.href, { headers, redirect: "manual", signal });
      const { status } = response;
      if (status === 200) {
        const { bytes, cut } = await readFeed(response.body, asking.most);
        const etag = validator(response.headers, "etag");
        const modified = validator(response.headers, "last-modified");
        return {
          kind: "body",
          bytes,
          cut,
          type: response.headers.get("content-type"),
          links: headerLinks(response.headers.get("link"), url.href),
          ...(etag === undefined ? {} : { etag }),
          ...(modified === undefined ? {} : { modified }),
        };
      }
      await response.body?.cancel();
      if (status === 304) return { kind: "same" };
      const next = response.headers.get("location");
      if (![301, 302, 303, 307, 308].includes(status) || next === null)
        return {
          kind: "failed",
          wait: retryAfter(response.headers.get("retry-after"), now),
          busy: status === 429 || status === 503,
        };
      url = URL.parse(next, url.href);
    }
  } catch {
    // No answer, an answer cut off, or one too slow.
  }
  return FAILED;
}

/** What a check found in one show's feed. */
export interface ShowChanges {
  /** The show's Podcast Index number. */
  readonly show: number;
  /** The show's title in its feed; absent for a show no longer listed. */
  readonly title?: string;
  /** Its language tag in its feed, when that names one. */
  readonly language?: string;
  /** New episodes, and those whose facts changed. */
  readonly episodes: readonly ListedEpisode[];
  /** Ids of those in `episodes` that were known before. */
  readonly changed: readonly string[];
  /** Ids of episodes the feed no longer lists. */
  readonly removed: readonly string[];
  /** Whether `episodes` replaces every episode the show had. */
  readonly replaced: boolean;
  /**
   * What the feed's tags say of the show, when that changed or `replaced`;
   * empty when they say nothing any more.
   */
  readonly tags?: ShowTags;
}

/** What one check came to. */
export interface FeedCheck {
  /** What to remember of the feed. */
  readonly state: FeedState;
  /** What changed, when anything did. */
  readonly changes?: ShowChanges;
  /** Bytes of the document that was read. */
  readonly bytes: number;
  /** Whether the site asked for fewer requests. */
  readonly busy: boolean;
}

/**
 * Works out what an answer means for a feed.
 *
 * @param state - What is remembered of it.
 * @param answer - What its site answered.
 * @param now - Current time, seconds since the Unix epoch.
 * @param announced - Whether an announcement led to this check.
 * @returns What to remember, and what changed.
 */
export async function applyAnswer(
  state: FeedState,
  answer: FeedAnswer,
  now: number,
  announced: boolean,
): Promise<FeedCheck> {
  const failed = (wait: number, busy: boolean, bytes: number): FeedCheck => {
    const failures = state.failures + 1;
    const next = now + failedWait(failures, state.habit, wait);
    return { state: { ...state, failures, next, earliest: next }, bytes, busy };
  };
  if (answer.kind === "failed") return failed(answer.wait, answer.busy, 0);

  const checked = (after: FeedState, bytes: number, changes?: ShowChanges): FeedCheck => {
    const { habit } = after;
    // A site that says "not changed" before its feed was ever read has nothing to plan from.
    if (habit === undefined) return failed(0, false, bytes);
    return {
      state: {
        ...after,
        failures: 0,
        next: now + nextWait(habit, now, after.announced),
        earliest: now + habit.least,
      },
      ...(changes === undefined ? {} : { changes }),
      bytes,
      busy: false,
    };
  };
  if (answer.kind === "same") return checked(state, 0);

  const { bytes, cut, type, etag, modified, links } = answer;
  const body = await contentName(bytes);
  const { etag: _etag, modified: _modified, tags: said, ...kept } = state;
  const read: FeedState = {
    ...kept,
    ...(etag === undefined ? {} : { etag }),
    ...(modified === undefined ? {} : { modified }),
    body,
  };
  if (body === state.body && state.known !== undefined)
    return checked({ ...read, ...(said === undefined ? {} : { tags: said }) }, bytes.length);
  const feed = parseFeed(decodeFeed(bytes, type));
  // An error page sent as an answer says nothing of the episodes.
  if (feed === undefined) return failed(0, false, bytes.length);
  const { added, changed, removed, replaced, known } = await compareFeed(state.known, feed, cut);
  const episodes = [...added, ...changed];
  const tags = await tagsHash(feed.tags);
  const { announced: before, found, push: hub, ...rest } = read;
  let push = pushOf(hub, state.feed, links, feed.links, now);
  let proof: Pick<FeedState, "announced" | "found"> = {
    ...(before === undefined ? {} : { announced: before }),
    ...(found === undefined ? {} : { found }),
  };
  if (added.length > 0 && state.known !== undefined) {
    proof = announced ? { announced: now } : { found: now };
    // A hub that calls should have told of it.
    if (push !== undefined && (announced || (push.until ?? 0) > now))
      push = { ...push, missed: announced ? 0 : push.missed + 1 };
  }
  return checked(
    {
      ...rest,
      ...proof,
      ...(push === undefined ? {} : { push }),
      known,
      habit: habitOf(feed),
      ...(tags === undefined ? {} : { tags }),
    },
    bytes.length,
    episodes.length === 0 && removed.length === 0 && !replaced && tags === said
      ? undefined
      : {
          show: state.show,
          title: feed.title,
          ...(feed.language === undefined ? {} : { language: feed.language }),
          episodes,
          changed: changed.map(({ id }) => id),
          removed,
          replaced,
          // A replaced show starts again from nothing, so its tags go along.
          ...(tags === said && !replaced ? {} : { tags: feed.tags }),
        },
  );
}

/** An episode as it is published: what its feed says, without the lines its show repeats. */
export type PublishedEpisode = { readonly id: string } & Omit<FeedEpisode, "written">;

/** One show's line of a changes file, read back. */
export interface ChangedShow {
  /** The show's Podcast Index number. */
  readonly show: number;
  /** The show's title in its feed; absent for a show no longer listed. */
  readonly title?: string;
  /** Its language tag in its feed, when that names one. */
  readonly language?: string;
  /** Present when `episodes` replaces every episode the show had. */
  readonly replaced?: true;
  /** What the feed's tags say of the show, when that changed or `replaced`. */
  readonly tags?: ShowTags;
  /** New episodes, and those whose facts changed. */
  readonly episodes: readonly PublishedEpisode[];
  /**
   * Ids of those in `episodes` that were known before, to the check or to the
   * show's file (publishEpisodes); absent when none was.
   */
  readonly changed?: readonly string[];
  /** Ids of episodes the feed no longer lists. */
  readonly removed: readonly string[];
}

/**
 * One show's changes as a line of a changes file.
 *
 * @param changes - The changes.
 * @returns A line of JSON (ChangedShow).
 */
export function changesLine({
  show,
  title,
  language,
  episodes,
  changed,
  removed,
  replaced,
  tags,
}: ShowChanges): string {
  return `${JSON.stringify({
    show,
    ...(title === undefined ? {} : { title }),
    ...(language === undefined ? {} : { language }),
    ...(replaced ? { replaced } : {}),
    ...(tags === undefined ? {} : { tags }),
    episodes: episodes.map(({ id, episode: { written: _written, ...episode } }) => ({
      id,
      ...episode,
    })),
    ...(changed.length === 0 ? {} : { changed }),
    removed,
  })}\n`;
}

/** How much one round of checks may do. */
export interface RoundLimits {
  /** Most feeds checked. */
  readonly checks: number;
  /** Bytes of documents read after which no further check starts. */
  readonly bytes: number;
  /** Characters of changes found after which no further check starts. */
  readonly found: number;
  /** Hosts read from at a time. */
  readonly hosts: number;
  /** Milliseconds between two requests to one host. */
  readonly pauseMs: number;
  /** Milliseconds after which no further check starts. */
  readonly timeMs: number;
}

/**
 * The limits of a round in the Worker. It may have six requests waiting for
 * an answer at once, 30 s of computing, most of which goes to reading
 * documents, and 128 MB of memory, where the changes found wait to be
 * written.
 */
export const ROUND_LIMITS: RoundLimits = {
  checks: 300,
  bytes: 64 * 1024 * 1024,
  found: 8 * 1024 * 1024,
  hosts: 6,
  pauseMs: 2000,
  timeMs: 8 * 60_000,
};

/** Seconds after a check found an episode in which its announcement still counts. */
const LATE_ANNOUNCEMENT = 6 * 3600;

/**
 * Takes in an announcement. One that comes soon after a check had found
 * the episode by itself proves as much as one that came before.
 *
 * @param state - What is remembered of the feed.
 * @param now - Current time, seconds since the Unix epoch.
 * @returns What to remember. The feed is due now, or once it allows when it
 *   was checked too recently, and stays so when the run's rounds end first:
 *   the next hour does not hear this announcement again.
 */
function heard(state: FeedState, now: number): FeedState {
  const { found, ...rest } = state;
  const late = found !== undefined && now - found < LATE_ANNOUNCEMENT;
  return {
    ...(late
      ? {
          ...rest,
          announced: found,
          ...(rest.push === undefined ? {} : { push: { ...rest.push, missed: 0 } }),
        }
      : state),
    next: Math.min(state.next, Math.max(state.earliest, now)),
  };
}

/** What a round needs from outside. */
export interface RoundTools {
  /** Sends one request without following redirects. */
  readonly fetcher: typeof fetch;
  /** Waits some milliseconds. */
  readonly sleep: (ms: number) => Promise<void>;
  /** Current time in milliseconds since the Unix epoch. */
  readonly clock: () => number;
  /**
   * The address a feed's hub is to call. Absent where nothing can be
   * called, as on a workstation: no hub is asked then.
   */
  readonly callback?: ((show: number, topic: string) => Promise<string>) | undefined;
}

/** What a round came to. */
export interface Round {
  /** Feeds checked. */
  readonly checked: number;
  /** Checks that failed. */
  readonly failed: number;
  /** The shows that changed, each with its line of a changes file (changesLine). */
  readonly changes: readonly { readonly show: number; readonly line: string }[];
  /** Whether feeds that are due were left for another round. */
  readonly more: boolean;
}

/**
 * Checks the feeds that are due, those announced first and then those
 * longest overdue.
 *
 * @param feeds - What is remembered of a part's feeds; updated as each is checked.
 * @param announced - The shows an announcement named.
 * @param tools - Requests, waiting and the clock.
 * @param limits - How much to do.
 * @returns What the round came to.
 */
export async function checkDue(
  feeds: Map<number, FeedState>,
  announced: ReadonlySet<number>,
  tools: RoundTools,
  limits: RoundLimits = ROUND_LIMITS,
): Promise<Round> {
  const started = tools.clock();
  const now = Math.floor(started / 1000);
  const wanted = (state: FeedState): boolean => announced.has(state.show) && state.earliest <= now;
  for (const show of announced) {
    const state = feeds.get(show);
    if (state !== undefined) feeds.set(show, heard(state, now));
  }
  const due = [...feeds.values()]
    .filter((state) => state.next <= now || wanted(state))
    .sort((a, b) => Number(wanted(b)) - Number(wanted(a)) || a.next - b.next || a.show - b.show);
  /** The feeds to check by host, each host's in order. */
  const byHost = new Map<string, FeedState[]>();
  for (const state of due.slice(0, limits.checks)) {
    const host = URL.parse(state.feed)?.host ?? "";
    const queue = byHost.get(host);
    if (queue === undefined) byHost.set(host, [state]);
    else queue.push(state);
  }
  const changes: { show: number; line: string }[] = [];
  let checked = 0;
  let failed = 0;
  let bytes = 0;
  let found = 0;
  const spent = (): boolean =>
    bytes >= limits.bytes || found >= limits.found || tools.clock() - started >= limits.timeMs;
  /** The document being read, if any: one at a time, since each takes several times its size. */
  let reading: Promise<unknown> = Promise.resolve();
  const hosts = byHost.values();
  const work = async (): Promise<void> => {
    for (const queue of hosts) {
      let first = true;
      for (const state of queue) {
        if (spent()) return;
        if (!first) await tools.sleep(limits.pauseMs);
        first = false;
        const at = Math.floor(tools.clock() / 1000);
        const answer = await fetchFeed(state, at, tools.fetcher);
        // A document that breaks the reader must not stop the other feeds.
        const applied = reading
          .then(() => applyAnswer(state, answer, at, wanted(state)))
          .catch(() => applyAnswer(state, FAILED, at, false));
        reading = applied;
        const check = await applied;
        feeds.set(state.show, check.state);
        checked++;
        if (check.state.failures > 0) failed++;
        bytes += check.bytes;
        if (check.changes !== undefined) {
          // Written out at once: a piece of a document keeps all of it in memory.
          const line = changesLine(check.changes);
          found += line.length;
          changes.push({ show: state.show, line });
        }
        if (check.busy) {
          // The host's other feeds wait as long as it asked, and at least until the next hour.
          for (const other of queue)
            if (feeds.get(other.show) === other) {
              const next = Math.max(other.next, check.state.next);
              feeds.set(other.show, { ...other, next, earliest: next });
            }
          break;
        }
      }
    }
  };
  await Promise.all(Array.from({ length: limits.hosts }, work));
  return { checked, failed, changes, more: checked > 0 && checked < due.length };
}
