// Announcements that a podcast's feed has changed
// (docs/adr/global-catalog.md#feed-checks).
//
// Hubs tell the catalog itself (podcast-hubs.ts), and two public sources
// tell everyone. Podping is a stream of notices that hosting
// services write to the Hive blockchain; Podcast Index publishes a file
// every three minutes with the feeds it found changed. Anyone can write a
// notice, so one can only make the catalog check a feed it already lists,
// earlier than planned and no sooner than that feed allows. Sans-IO: reply
// texts in, feed addresses and numbers out.

import type { HubLease } from "./podcast-notices.ts";
import { feedSpelling } from "./podcast-records.ts";

/** Most feed addresses read from one reply, and feeds from one change file. */
export const MAX_SIGNALS = 100_000;

/** Most blocks one Hive request may ask for. */
export const MAX_BLOCKS = 50;

/** Ids of the Hive operations that are podpings. */
const PODPING_ID = /^(?:podping|pp_podcast_[a-z_]{1,32})$/;

/**
 * Reads JSON.
 *
 * @param text - Untrusted text.
 * @returns The value, or undefined when the text is no JSON.
 */
function readJson(text: string): unknown {
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return undefined;
  }
}

/**
 * A field of an object.
 *
 * @param value - Untrusted value.
 * @param name - The field's name.
 * @returns Its value, or undefined when the value is no object or lacks it.
 */
function field(value: unknown, name: string): unknown {
  return typeof value === "object" && value !== null && Object.hasOwn(value, name)
    ? (value as Record<string, unknown>)[name]
    : undefined;
}

/**
 * A value as a list.
 *
 * @param value - Untrusted value.
 * @returns It, or an empty list when it is none.
 */
function list(value: unknown): readonly unknown[] {
  return Array.isArray(value) ? (value as unknown[]) : [];
}

/**
 * Whether a value is a whole number from 1.
 *
 * @param value - Untrusted value.
 * @returns True when it is.
 */
function isCount(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0;
}

/** The body of a request for the newest block's number. */
export const HEAD_REQUEST = JSON.stringify({
  jsonrpc: "2.0",
  id: 1,
  method: "database_api.get_dynamic_global_properties",
  params: {},
});

/**
 * The body of a request for blocks.
 *
 * @param first - Number of the first.
 * @param count - How many, at most MAX_BLOCKS.
 * @returns The body.
 */
export function blocksRequest(first: number, count: number): string {
  const params = { starting_block_num: first, count };
  return JSON.stringify({ jsonrpc: "2.0", id: 1, method: "block_api.get_block_range", params });
}

/**
 * Reads the reply to HEAD_REQUEST.
 *
 * @param text - Untrusted reply.
 * @returns The newest block's number, or undefined when it says none.
 */
export function parseHead(text: string): number | undefined {
  const head = field(field(readJson(text), "result"), "head_block_number");
  return isCount(head) ? head : undefined;
}

/**
 * Reads the podpings in some blocks.
 *
 * @param text - Untrusted reply to a blocksRequest.
 * @returns The announced feeds' spellings (feedSpelling), or undefined when
 *   the reply is no list of blocks. A notice that makes no sense is left out.
 */
export function parsePodpings(text: string): Set<string> | undefined {
  const blocks = field(field(readJson(text), "result"), "blocks");
  if (!Array.isArray(blocks)) return undefined;
  const feeds = new Set<string>();
  for (const block of list(blocks))
    for (const transaction of list(field(block, "transactions")))
      for (const operation of list(field(transaction, "operations"))) {
        if (field(operation, "type") !== "custom_json_operation") continue;
        const value = field(operation, "value");
        const [id, json] = [field(value, "id"), field(value, "json")];
        if (typeof id !== "string" || !PODPING_ID.test(id) || typeof json !== "string") continue;
        const notice = readJson(json);
        // Older notices call the list `urls`, or give one `url`.
        const named = [
          ...list(field(notice, "iris")),
          ...list(field(notice, "urls")),
          field(notice, "url"),
        ];
        for (const address of named) {
          if (typeof address !== "string" || address.length > 2048) continue;
          const spelling = feedSpelling(address);
          if (spelling !== undefined && feeds.size < MAX_SIGNALS) feeds.add(spelling);
        }
      }
  return feeds;
}

/** Where Podcast Index publishes its change files. */
export const CHANGES_ORIGIN = "https://tracking.podcastindex.org";

/** The newest change file. */
export const NEWEST_CHANGES = `${CHANGES_ORIGIN}/current`;

/** What the address of every numbered change file starts with. */
const CHANGES_PREFIX = `${CHANGES_ORIGIN}/`;

/** What the head of a change file says. */
export interface ChangeFile {
  /** Start of the time it covers, seconds since the Unix epoch; names the file. */
  readonly since: number;
  /** The file before it. */
  readonly previous?: string;
  /** Podcast Index numbers of the feeds that changed. */
  readonly feeds: readonly number[];
}

/** Where the episodes begin, which nothing here reads: a quote inside a text is always escaped. */
const ITEMS_KEY = /,\s*"items"\s*:/;

/**
 * Reads a change file's head: everything before its episodes, which are
 * nearly all of its 16 MB.
 *
 * @param text - Untrusted start of the file, as much as has arrived.
 * @returns The head; undefined while the text does not reach the episodes
 *   yet, and `malformed` when it does and makes no sense.
 */
export function parseChangeHead(text: string): ChangeFile | "malformed" | undefined {
  const end = ITEMS_KEY.exec(text)?.index;
  if (end === undefined) return undefined;
  const head = readJson(`${text.slice(0, end)}}}`);
  const since = field(head, "since");
  const feeds = field(field(head, "data"), "feeds");
  if (!isCount(since) || !Array.isArray(feeds)) return "malformed";
  const link = field(head, "previousTrackingUrl");
  const previous =
    typeof link === "string" &&
    link.startsWith(CHANGES_PREFIX) &&
    /^\d{1,12}$/.test(link.slice(CHANGES_PREFIX.length))
      ? link
      : undefined;
  return {
    since,
    ...(previous === undefined ? {} : { previous }),
    feeds: [...new Set(list(feeds).map((feed) => field(feed, "feedId")))]
      .filter(isCount)
      .slice(0, MAX_SIGNALS),
  };
}

/** The announcements of one run, and where the next goes on. */
export interface Signals {
  /** Number of the last Hive block read; 0 when none was. */
  readonly block: number;
  /** The newest change file read, by its `since`; 0 when none was. */
  readonly since: number;
  /** Announced feeds by spelling. */
  readonly feeds: readonly string[];
  /** Announced feeds by Podcast Index number, those hubs told of included. */
  readonly numbers: readonly number[];
  /** The last call of a hub that was taken in (podcast-notices.ts); 0 when none was. */
  readonly notice: number;
  /** How long hubs said they call. */
  readonly leases: readonly HubLease[];
}

/**
 * Whether a value says how long a show's hub calls.
 *
 * @param value - Untrusted value.
 * @returns True when it does.
 */
function isLease(value: unknown): value is HubLease {
  const until = field(value, "until");
  return isCount(field(value, "show")) && (until === 0 || isCount(until));
}

/**
 * Reads kept announcements.
 *
 * @param text - What a run wrote (JSON of Signals).
 * @returns The announcements, or undefined when malformed.
 */
export function parseSignals(text: string): Signals | undefined {
  const value = readJson(text);
  const [block, since] = [field(value, "block"), field(value, "since")];
  const [feeds, numbers] = [field(value, "feeds"), field(value, "numbers")];
  const [notice, leases] = [field(value, "notice"), field(value, "leases")];
  if (block !== 0 && !isCount(block)) return undefined;
  if (since !== 0 && !isCount(since)) return undefined;
  if (!Array.isArray(feeds) || !feeds.every((f): f is string => typeof f === "string"))
    return undefined;
  if (!Array.isArray(numbers) || !numbers.every(isCount)) return undefined;
  if (notice !== 0 && !isCount(notice)) return undefined;
  if (!Array.isArray(leases) || !leases.every(isLease)) return undefined;
  return { block, since, feeds, numbers, notice, leases };
}
