// One part's round of podcast feed checks, the announcements before it and
// the list of changed shows after it
// (docs/adr/global-catalog.md#feed-checks).
//
// feed-runs.ts runs these as a Workflow, and scripts/seed-feeds.ts on a
// workstation over a folder. A round writes what it found before what it
// remembers, so a round that stops halfway is done again and nothing is
// lost. Everything here reads and writes one bucket.

import type { CatalogBucket } from "./bucket.ts";
import { shardName } from "./claim-files.ts";
import {
  changesLine,
  checkDue,
  ROUND_LIMITS,
  type RoundLimits,
  type RoundTools,
} from "./feed-check.ts";
import {
  feedStateText,
  parseFeedList,
  parseFeedState,
  syncFeeds,
  type FeedState,
} from "./feed-state.ts";
import { parsePodcastManifest, PODCAST_MANIFEST_KEY } from "./podcast-files.ts";
import { feedSpelling } from "./podcast-records.ts";
import { USER_AGENT } from "./open-address.ts";
import {
  askHub,
  asked,
  confirmed,
  isAskDue,
  isSilent,
  leftAlone,
  type HubAnswer,
  type Push,
} from "./podcast-hubs.ts";
import type { HubNotices } from "./podcast-notices.ts";
import { publishEpisodes } from "./show-episodes.ts";
import {
  blocksRequest,
  HEAD_REQUEST,
  MAX_BLOCKS,
  NEWEST_CHANGES,
  parseChangeHead,
  parseHead,
  parsePodpings,
  parseSignals,
  type Signals,
} from "./podcast-signals.ts";

/** One part of an hour's run. */
export interface PartRun {
  /** The run's hour, hours since the Unix epoch. */
  readonly hour: number;
  /** The part to check. */
  readonly part: number;
}

/** Hours a run's announcements, and the numbers of the shows its rounds changed, are kept. */
const SIGNALS_KEPT = 48;

/** Hours a list of changed shows is kept; a library that was away longer reads its shows' feeds itself. */
export const CHANGED_KEPT = 14 * 24;

/** A Hive node that answers anyone. */
const HIVE_API = "https://api.hive.blog";

/** Hive blocks written in an hour, one every three seconds. */
const BLOCKS_AN_HOUR = 1200;

/** Most blocks read in one run; after a longer pause the oldest are left out. */
const MAX_BLOCKS_A_RUN = 2 * BLOCKS_AN_HOUR;

/** Hive requests at a time. */
const HIVE_REQUESTS = 4;

/** Most change files read in one run, one for every three minutes. */
const MAX_CHANGE_FILES = 40;

/** Most characters read of a change file before its episodes. */
const MAX_CHANGE_HEAD = 4 * 1024 * 1024;

/** Most bytes read of a Hive reply. */
const MAX_HIVE_REPLY = 16 * 1024 * 1024;

/** Milliseconds a source of announcements has to answer. */
const SIGNAL_TIMEOUT_MS = 30_000;

/** Object key of the index of published lists. */
export const CHANGED_INDEX_KEY = "podcasts/changed.json";

/** UTF-8 encoder shared by this module. */
const encoder = new TextEncoder();

/** UTF-8 decoder shared by this module. */
const decoder = new TextDecoder();

/**
 * Object key of a run's announcements.
 *
 * @param hour - The run's hour, hours since the Unix epoch.
 * @returns The key.
 */
export function signalsKey(hour: number): string {
  return `podcasts/signals/${hour}.json`;
}

/**
 * Object key of what a part remembers.
 *
 * @param part - The part.
 * @returns The key.
 */
export function feedStateKey(part: number): string {
  return `podcasts/feeds/${shardName(part)}.txt`;
}

/**
 * Object keys of what a round of checks found.
 *
 * @param hour - The run's hour.
 * @param part - The part.
 * @param round - The round, from 0; a later number when that was taken (checkPart).
 * @returns The changes (a changesLine a show), and the numbers of those
 *   shows, a line each, written after them.
 */
export function changesKeys(
  hour: number,
  part: number,
  round: number,
): { changes: string; shows: string } {
  const name = `podcasts/changes/${hour}/${shardName(part)}-${round}`;
  return { changes: `${name}.jsonl`, shows: `${name}.txt` };
}

/**
 * The round a run started again goes on from. A round that found nothing
 * left no file, so the files cannot be counted.
 *
 * @param keys - The keys of the hour's files (changesKeys).
 * @param part - The part.
 * @returns The round after the last one that left a file; 0 without any.
 */
export function nextRound(keys: readonly string[], part: number): number {
  const rounds = keys.flatMap((key) => {
    const [, own, round] = /\/([0-9a-f]{2})-(\d+)\.\w+$/.exec(key) ?? [];
    return own === shardName(part) ? [Number(round) + 1] : [];
  });
  return Math.max(0, ...rounds);
}

/**
 * Object key of the shows that changed in an hour.
 *
 * @param hour - The hour.
 * @returns The key.
 */
export function changedKey(hour: number): string {
  return `podcasts/changed/${hour}.txt`;
}

/**
 * Reads a body as text up to a limit, stopping early when told to.
 *
 * @param response - The response.
 * @param limit - Most characters read.
 * @param done - Asked after each piece whether what has arrived is enough.
 * @returns The text that was read.
 */
async function readText(
  response: Response,
  limit: number,
  done: (text: string) => boolean = () => false,
): Promise<string> {
  let text = "";
  const pieces = new TextDecoder();
  for await (const chunk of response.body ?? []) {
    text += pieces.decode(chunk, { stream: true });
    if (text.length >= limit || done(text)) break;
  }
  return text;
}

/**
 * Asks a Hive node.
 *
 * @param body - The request's body.
 * @param fetcher - Sends the request.
 * @returns The reply's text.
 * @throws Error when the node does not answer 200.
 */
async function askHive(body: string, fetcher: typeof fetch): Promise<string> {
  const response = await fetcher(HIVE_API, {
    method: "POST",
    headers: { "content-type": "application/json", "user-agent": USER_AGENT },
    body,
    redirect: "manual",
    signal: AbortSignal.timeout(SIGNAL_TIMEOUT_MS),
  });
  if (response.status !== 200) {
    await response.body?.cancel();
    throw new Error(`the Hive node answered ${response.status}`);
  }
  return readText(response, MAX_HIVE_REPLY);
}

/**
 * Reads the podpings written since the last run.
 *
 * @param after - The last block read; 0 for the past hour's.
 * @param fetcher - Sends requests.
 * @returns The newest block read and the announced feeds.
 * @throws Error when the node's answers are of no use.
 */
async function podpings(
  after: number,
  fetcher: typeof fetch,
): Promise<{ block: number; feeds: Set<string> }> {
  const head = parseHead(await askHive(HEAD_REQUEST, fetcher));
  if (head === undefined) throw new Error("the Hive node names no newest block");
  const oldest = head - (after === 0 ? BLOCKS_AN_HOUR : MAX_BLOCKS_A_RUN) + 1;
  const starts: number[] = [];
  for (let at = Math.max(after + 1, oldest, 1); at <= head; at += MAX_BLOCKS) starts.push(at);
  const feeds = new Set<string>();
  const queue = starts.values();
  const read = async (): Promise<void> => {
    for (const first of queue) {
      const count = Math.min(MAX_BLOCKS, head - first + 1);
      const found = parsePodpings(await askHive(blocksRequest(first, count), fetcher));
      if (found === undefined) throw new Error("the Hive node's blocks are malformed");
      for (const feed of found) feeds.add(feed);
    }
  };
  await Promise.all(Array.from({ length: HIVE_REQUESTS }, read));
  return { block: Math.max(head, after), feeds };
}

/**
 * Reads Podcast Index's change files published since the last run, newest
 * first.
 *
 * @param after - `since` of the newest one read before; 0 for the past hour's.
 * @param now - Current time, seconds since the Unix epoch.
 * @param fetcher - Sends requests.
 * @returns The newest file's `since` and the changed feeds' numbers.
 * @throws Error when a file cannot be read.
 */
async function changeFiles(
  after: number,
  now: number,
  fetcher: typeof fetch,
): Promise<{ since: number; numbers: Set<number> }> {
  const numbers = new Set<number>();
  const oldest = after === 0 ? now - 3600 : after;
  let since = after;
  let last = Infinity;
  let url: string | undefined = NEWEST_CHANGES;
  for (let n = 0; url !== undefined && n < MAX_CHANGE_FILES; n++) {
    const response: Response = await fetcher(url, {
      headers: { "user-agent": USER_AGENT },
      redirect: "manual",
      signal: AbortSignal.timeout(SIGNAL_TIMEOUT_MS),
    });
    if (response.status !== 200) {
      await response.body?.cancel();
      throw new Error(`Podcast Index's change file answered ${response.status}`);
    }
    const text = await readText(response, MAX_CHANGE_HEAD, (t) => parseChangeHead(t) !== undefined);
    const file = parseChangeHead(text);
    if (file === undefined || file === "malformed")
      throw new Error("Podcast Index's change file is malformed");
    // A file that links to itself or a later one ends the walk too.
    if (file.since <= oldest || file.since >= last) break;
    last = file.since;
    since = Math.max(since, file.since);
    for (const feed of file.feeds) numbers.add(feed);
    url = file.previous;
  }
  return { since, numbers };
}

/**
 * Gathers the announcements made since the last run. A source that does
 * not answer is left out and read from the same place next time: feeds are
 * checked on their schedules without it.
 *
 * @param before - The last run's announcements, if they are kept.
 * @param now - Current time, seconds since the Unix epoch.
 * @param fetcher - Sends requests.
 * @param notices - The hubs' calls after the one with a number
 *   (PodcastNotices.take); absent where no hub can call.
 * @returns The announcements, and what went wrong.
 */
export async function gatherSignals(
  before: Signals | undefined,
  now: number,
  fetcher: typeof fetch,
  notices?: (after: number) => Promise<HubNotices>,
): Promise<{ signals: Signals; problems: string[] }> {
  const last = before?.notice ?? 0;
  const [hive, files, hubs] = await Promise.allSettled([
    podpings(before?.block ?? 0, fetcher),
    changeFiles(before?.since ?? 0, now, fetcher),
    notices?.(last) ?? { last, changed: [], leases: [] },
  ]);
  const problems = [hive, files, hubs].flatMap((result) =>
    result.status === "rejected" ? [String(result.reason)] : [],
  );
  const numbers = new Set([
    ...(files.status === "fulfilled" ? files.value.numbers : []),
    ...(hubs.status === "fulfilled" ? hubs.value.changed : []),
  ]);
  return {
    signals: {
      block: hive.status === "fulfilled" ? hive.value.block : (before?.block ?? 0),
      since: files.status === "fulfilled" ? files.value.since : (before?.since ?? 0),
      feeds: hive.status === "fulfilled" ? [...hive.value.feeds] : [],
      numbers: [...numbers],
      notice: hubs.status === "fulfilled" ? hubs.value.last : last,
      leases: hubs.status === "fulfilled" ? hubs.value.leases : [],
    },
    problems,
  };
}

/**
 * Reads a text from the bucket.
 *
 * @param bucket - The bucket.
 * @param key - The object's key.
 * @returns The text, or undefined when there is no such object.
 */
export async function getText(bucket: CatalogBucket, key: string): Promise<string | undefined> {
  const bytes = await bucket.get(key);
  return bytes === undefined ? undefined : decoder.decode(bytes);
}

/** What a part's round came to. */
export interface PartRound {
  /** Whether the part has been seeded; nothing is done until it is. */
  readonly seeded: boolean;
  /** Feeds checked. */
  readonly checked: number;
  /** Checks that failed. */
  readonly failed: number;
  /** Shows with changes. */
  readonly changed: number;
  /** Hubs asked to call. */
  readonly asked: number;
  /** Whether due feeds are left. */
  readonly more: boolean;
}

/**
 * Checks a part's due feeds once: brings its shows in line with the live
 * list, checks, and writes what changed, the changed shows' episodes and
 * then what to remember.
 *
 * A round may be done again although it had ended, when only the note that
 * it did was lost. It then checks other feeds, so what the first try found
 * is kept: the files go under the next number that is free.
 *
 * @param bucket - The catalog bucket.
 * @param run - The hour and the part.
 * @param round - The round, from 0.
 * @param tools - Requests, waiting and the clock.
 * @param limits - How much to do.
 * @returns What the round came to.
 * @throws Error when a file the round needs is missing or malformed.
 */
export async function checkPart(
  bucket: CatalogBucket,
  run: PartRun,
  round: number,
  tools: RoundTools,
  limits: RoundLimits = ROUND_LIMITS,
): Promise<PartRound> {
  const { hour, part } = run;
  const [held, manifestText, signalsText] = await Promise.all([
    getText(bucket, feedStateKey(part)),
    getText(bucket, PODCAST_MANIFEST_KEY),
    getText(bucket, signalsKey(hour)),
  ]);
  if (held === undefined || manifestText === undefined)
    return { seeded: false, checked: 0, failed: 0, changed: 0, asked: 0, more: false };
  const states = parseFeedState(held);
  if (states === undefined) throw new Error(`${feedStateKey(part)} is malformed`);
  const manifest = parsePodcastManifest(JSON.parse(manifestText));
  if (manifest === undefined) throw new Error("the podcast manifest is malformed");
  const listed = parseFeedList((await getText(bucket, manifest.feeds[part] ?? "")) ?? "?");
  if (listed === undefined) throw new Error(`the feed list of part ${part} is unreadable`);
  const signals = signalsText === undefined ? undefined : parseSignals(signalsText);

  const now = Math.floor(tools.clock() / 1000);
  const { feeds, unlisted } = syncFeeds(states, listed, now);
  for (const { show, until } of signals?.leases ?? []) {
    const state = feeds.get(show);
    if (state?.push !== undefined)
      feeds.set(show, { ...state, push: confirmed(state.push, until, now) });
  }
  const result = await checkDue(feeds, announcedShows(feeds, signals), tools, limits);
  const gone = unlisted.map((show) => ({
    show,
    line: changesLine({ show, episodes: [], changed: [], removed: [], replaced: true }),
  }));
  const changes = [...result.changes, ...gone].sort((a, b) => a.show - b.show);
  if (changes.length > 0) {
    let file = round;
    // The numbers come last before the state, so without them the state is as it was.
    while ((await bucket.get(changesKeys(hour, part, file).shows)) !== undefined) file++;
    const keys = changesKeys(hour, part, file);
    // A round done again names what the first try published as known, which does no harm.
    const lines = await publishEpisodes(
      bucket,
      changes.map(({ line }) => line),
      hour,
    );
    await bucket.put(keys.changes, encoder.encode(lines.join("")));
    await bucket.put(keys.shows, encoder.encode(numberLines(changes.map(({ show }) => show))));
  }
  const hubs = await askHubs(feeds, tools);
  await bucket.put(feedStateKey(part), encoder.encode(feedStateText(feeds.values())));
  const { checked, failed, more } = result;
  return { seeded: true, checked, failed, changed: changes.length, asked: hubs, more };
}

/** Most hubs asked in one round; the rest wait for the next. */
const MAX_ASKED = 100;

/** Hubs asked at a time. */
const ASKED_AT_ONCE = 4;

/** Milliseconds after which a round asks no further hub. */
const ASK_TIME_MS = 60_000;

/**
 * Asks the hubs whose time has come to call when their feeds change. One
 * that did not answer is not asked for its other feeds in this round.
 *
 * @param feeds - What is remembered of a part's feeds; updated for each asked.
 * @param tools - Requests, the clock and the address to call.
 * @returns How many were asked.
 */
export async function askHubs(feeds: Map<number, FeedState>, tools: RoundTools): Promise<number> {
  const { callback, clock, fetcher } = tools;
  if (callback === undefined) return 0;
  const started = clock();
  const now = Math.floor(started / 1000);
  const due: { show: number; push: Push }[] = [];
  for (const [show, state] of feeds) {
    const { push } = state;
    if (push === undefined || !isAskDue(push, now)) continue;
    if (isSilent(push)) feeds.set(show, { ...state, push: leftAlone(push, now) });
    else due.push({ show, push });
  }
  due.sort((a, b) => a.push.next - b.push.next || a.show - b.show);
  const busy = new Set<string>();
  let count = 0;
  const queue = due.slice(0, MAX_ASKED).values();
  const after: Record<HubAnswer, (push: Push) => Push> = {
    accepted: (push) => asked(push, now),
    refused: (push) => leftAlone(push, now),
    busy: (push) => asked(push, now),
  };
  const work = async (): Promise<void> => {
    for (const { show, push } of queue) {
      if (clock() - started >= ASK_TIME_MS) return;
      const state = feeds.get(show);
      if (state === undefined || busy.has(push.hub)) continue;
      count++;
      const answer = await askHub(push, await callback(show, push.topic), fetcher);
      if (answer === "busy") busy.add(push.hub);
      feeds.set(show, { ...state, push: after[answer](push) });
    }
  };
  await Promise.all(Array.from({ length: ASKED_AT_ONCE }, work));
  return count;
}

/**
 * The shows of a part that were announced.
 *
 * @param feeds - The part's feeds.
 * @param signals - The run's announcements, if there are any.
 * @returns The shows' numbers.
 */
function announcedShows(
  feeds: ReadonlyMap<number, FeedState>,
  signals: Signals | undefined,
): Set<number> {
  const spellings = new Set(signals?.feeds);
  const numbers = new Set(signals?.numbers);
  const announced = new Set<number>();
  for (const { show, feed } of feeds.values())
    if (numbers.has(show) || spellings.has(feedSpelling(feed) ?? "")) announced.add(show);
  return announced;
}

/**
 * Show numbers as a file.
 *
 * @param shows - The numbers.
 * @returns A line each.
 */
function numberLines(shows: readonly number[]): string {
  return shows.map((show) => `${show}\n`).join("");
}

/**
 * Reads a file of show numbers.
 *
 * @param text - Untrusted text.
 * @returns The numbers, or undefined when a line is none.
 */
export function parseNumbers(text: string): number[] | undefined {
  if (text === "") return [];
  if (!/^(?:[1-9]\d{0,14}\n)+$/.test(text)) return undefined;
  return text.slice(0, -1).split("\n").map(Number);
}

/** Which lists of changed shows are published. */
export interface ChangedIndex {
  /** The hours with a list, rising. */
  readonly hours: readonly number[];
  /** The rounds of the last two hours that a list holds (changesKeys' `shows`). */
  readonly counted: readonly string[];
}

/**
 * Reads the index of published lists.
 *
 * @param text - Untrusted text.
 * @returns The index, or undefined when malformed.
 */
export function parseChangedIndex(text: string): ChangedIndex | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null) return undefined;
  const { hours, counted } = value as Record<string, unknown>;
  if (!Array.isArray(hours) || !Array.isArray(counted)) return undefined;
  const isHour = (hour: unknown, i: number): hour is number =>
    typeof hour === "number" &&
    Number.isSafeInteger(hour) &&
    hour > 0 &&
    (i === 0 || hour > (hours[i - 1] as number));
  if (!hours.every(isHour)) return undefined;
  if (!counted.every((key): key is string => typeof key === "string")) return undefined;
  return { hours, counted };
}

/**
 * Every key under a prefix.
 *
 * @param bucket - The bucket.
 * @param prefix - The prefix.
 * @returns The keys.
 */
export async function listKeys(
  bucket: Pick<CatalogBucket, "list">,
  prefix: string,
): Promise<string[]> {
  const keys: string[] = [];
  let cursor: string | undefined;
  do {
    const page = await bucket.list(prefix, cursor);
    keys.push(...page.keys);
    cursor = page.cursor;
  } while (cursor !== undefined);
  return keys;
}

/**
 * Publishes the shows that changed: those of every round since the last list
 * was made, and of rounds of its hour and the one before that ended after
 * it. So hours without a list, as when a run failed, are told in the next
 * one. The list comes first and the index last. Lists, announcements and rounds' numbers past their
 * time are deleted.
 *
 * @param bucket - The catalog bucket.
 * @param hour - The run's hour.
 * @returns How many shows the list has.
 * @throws Error when a file is malformed.
 */
export async function publishChanged(bucket: CatalogBucket, hour: number): Promise<number> {
  const text = await getText(bucket, CHANGED_INDEX_KEY);
  const index = text === undefined ? { hours: [], counted: [] } : parseChangedIndex(text);
  if (index === undefined) throw new Error(`${CHANGED_INDEX_KEY} is malformed`);
  const last = index.hours.at(-1) ?? 0;
  // Done again after its index was written, or after a later run's: the lists stand.
  if (hour <= last) return 0;
  const rounds = (await listKeys(bucket, "podcasts/changes/")).flatMap((key) => {
    const own = Number(/\/(\d+)\/[^/]+\.txt$/.exec(key)?.[1] ?? NaN);
    return own <= hour ? [{ key, own }] : [];
  });
  const counted = new Set(index.counted);
  const shows = new Set<number>();
  for (const { key, own } of rounds) {
    if (own < last - 1 || counted.has(key)) continue;
    const numbers = parseNumbers((await getText(bucket, key)) ?? "");
    if (numbers === undefined) throw new Error(`${key} is malformed`);
    for (const show of numbers) shows.add(show);
  }
  await bucket.put(changedKey(hour), encoder.encode(numberLines([...shows].sort((a, b) => a - b))));
  const hours = [...index.hours, hour].sort((a, b) => a - b).filter((h) => h > hour - CHANGED_KEPT);
  const recent = rounds.filter(({ own }) => own >= hour - 1).map(({ key }) => key);
  await bucket.put(CHANGED_INDEX_KEY, encoder.encode(JSON.stringify({ hours, counted: recent })));

  const old = async (prefix: string, kept: number): Promise<string[]> =>
    (await listKeys(bucket, prefix)).filter(
      (key) => Number(/\/(\d+)\.\w+$/.exec(key)?.[1] ?? hour) <= hour - kept,
    );
  // Changes themselves go once they are embedded (episode-embed.ts).
  await bucket.delete([
    ...rounds.filter(({ own }) => own <= hour - SIGNALS_KEPT).map(({ key }) => key),
    ...(await old("podcasts/signals/", SIGNALS_KEPT)),
    ...(await old("podcasts/changed/", CHANGED_KEPT)),
  ]);
  return shows.size;
}

/** The shows that changed in one hour, as a library is told. */
export interface ChangedShows {
  /** The hour of this list, or the hour asked about when there is no later one. */
  readonly hour: number;
  /** The newest hour with a list; ask again until `hour` reaches it. */
  readonly latest: number;
  /** Whether every list after the hour asked about is still kept. */
  readonly complete: boolean;
  /** Podcast Index numbers of the shows, rising. */
  readonly shows: readonly number[];
}

/**
 * The first list of changed shows after an hour.
 *
 * @param bucket - The catalog bucket.
 * @param after - The hour of the last list the library has.
 * @returns The list, or undefined when none was ever published.
 * @throws Error when a file is missing or malformed.
 */
export async function changedAfter(
  bucket: CatalogBucket,
  after: number,
): Promise<ChangedShows | undefined> {
  const text = await getText(bucket, CHANGED_INDEX_KEY);
  if (text === undefined) return undefined;
  const { hours } = parseChangedIndex(text) ?? { hours: [] };
  const [oldest, latest] = [hours[0], hours.at(-1)];
  if (oldest === undefined || latest === undefined)
    throw new Error(`${CHANGED_INDEX_KEY} is malformed`);
  const complete = after >= oldest - 1;
  const hour = hours.find((h) => h > after);
  if (hour === undefined) return { hour: after, latest, complete, shows: [] };
  const shows = parseNumbers((await getText(bucket, changedKey(hour))) ?? "?");
  if (shows === undefined) throw new Error(`${changedKey(hour)} is missing or malformed`);
  return { hour, latest, complete, shows };
}

/**
 * Reads the body of a request for changed shows.
 *
 * @param body - Untrusted body.
 * @returns The hour after which to answer, or undefined unless the body is
 *   `{"after": <whole number from 0>}`.
 */
export function parseChangedRequest(body: string): number | undefined {
  const after = /^\s*\{\s*"after"\s*:\s*(0|[1-9]\d{0,8})\s*\}\s*$/.exec(body)?.[1];
  return after === undefined ? undefined : Number(after);
}
