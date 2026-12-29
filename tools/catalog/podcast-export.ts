// The shows of Podcast Index's export that the catalog lists
// (docs/adr/global-catalog.md#podcast-index-import).
//
// The export is one SQLite table with a row a feed. What each row says was
// typed by whoever publishes the feed, so a row is checked column by column
// before anything is made of it. A show is listed when it passes the basic
// checks (its feed answers, it has a description and three episodes), has a
// popularity score at or over a setting or a slightly lower one and new
// episodes, and is the best copy of its title and author and no duplicate of
// a show that is listed too. Member feeds never pass: an address that
// carries a key belongs to the person it was given to.
//
// A listed show that stops passing keeps its place for GRACE_DAYS, since
// feeds fail for a while and scores move; one the export has dropped, or
// calls a duplicate of a listed show, leaves at once. Sans-IO: rows in, shows out.

import { capText } from "./records.ts";

/** Lowest popularity score listed unless a run is told another. Podcast Index's top score is 9. */
export const MIN_SCORE = 9;

/** Lowest popularity score an active show is listed with (isActive). */
export const ACTIVE_SCORE = 7;

/** Fewest episodes of an active show. */
export const ACTIVE_EPISODES = 10;

/**
 * Days since its newest episode within which a show is active: to be listed,
 * and once it is, so that one with a season a year does not come and go.
 */
export const ACTIVE_DAYS = { listing: 90, listed: 365 } as const;

/** Fewest episodes a show is listed with. */
export const MIN_EPISODES = 3;

/** Days a listed show may fail the checks before it is taken off. */
export const GRACE_DAYS = 90;

/** Longest web address read, in characters. */
export const MAX_ADDRESS = 2048;

/** The columns read of the export's `podcasts` table. */
export const EXPORT_COLUMNS = [
  "id",
  "url",
  "originalUrl",
  "title",
  "link",
  "lastHttpStatus",
  "dead",
  "itunesId",
  "itunesAuthor",
  "explicit",
  "imageUrl",
  "itunesType",
  "newestItemPubdate",
  "language",
  "episodeCount",
  "popularityScore",
  "podcastGuid",
  "description",
  "category1",
  "category2",
  "category3",
  "category4",
  "category5",
  "category6",
  "category7",
  "category8",
  "category9",
  "category10",
  "duplicateOf",
] as const;

/** One show as the export describes it, checked. */
export interface ExportShow {
  /** Its Podcast Index number. */
  readonly id: number;
  /** Address of its feed. */
  readonly feed: string;
  /** Address its feed was first known by, when that is another. */
  readonly formerFeed?: string;
  /** Podcast Index number of the show the export calls it a duplicate of; often one it no longer has. */
  readonly duplicateOf?: number;
  /** Its title. */
  readonly title: string;
  /** Its author as the feed names them; empty when it names none. */
  readonly author: string;
  /** Its description; empty when it has none. */
  readonly description: string;
  /** Address of its website. */
  readonly site?: string;
  /** Address of its cover image. */
  readonly image?: string;
  /** Its Apple Podcasts number. */
  readonly apple?: number;
  /** Its podcast GUID, lower case. */
  readonly guid?: string;
  /** Its language tag as written. */
  readonly language: string;
  /** Its categories, in order. */
  readonly categories: readonly string[];
  /** Whether its feed marks it explicit. */
  readonly explicit: boolean;
  /** Whether its episodes are meant to be heard in order. */
  readonly serial: boolean;
  /** When its newest episode came out, seconds since the Unix epoch, when known. */
  readonly newest?: number;
  /** Episodes in its feed. */
  readonly episodes: number;
  /** Podcast Index's popularity score. */
  readonly score: number;
  /** Whether its feed answered when Podcast Index last asked. */
  readonly answers: boolean;
}

/**
 * Whether a query parameter's name says its value is a key: it ends in
 * such a word once dashes, dots and underscores are dropped.
 */
const KEY_PARAMETER = /(?:key|token|auth|secret|password|passwd|pass|pwd|sig|signature)$/;

/** Services that give each member a feed address of their own. */
const MEMBER_HOSTS =
  /(?:^|\.)(?:memberful\.com|memberfulcontent\.com|supercast\.com|supportingcast\.fm|glow\.fm)$/;

/**
 * Whether an address looks like one given to a single person: it carries a
 * name or password, a parameter named like a key, a `private` folder, or
 * the host of a service that sells member feeds.
 *
 * @param url - The address.
 * @returns True when it must not be listed.
 */
export function isPrivateAddress(url: URL): boolean {
  if (url.username !== "" || url.password !== "") return true;
  if (MEMBER_HOSTS.test(url.hostname)) return true;
  if (/\/private(?:\/|$)/i.test(url.pathname)) return true;
  for (const name of url.searchParams.keys())
    if (KEY_PARAMETER.test(name.toLowerCase().replace(/[^a-z]/g, ""))) return true;
  return false;
}

/**
 * Reads a web address.
 *
 * @param value - Untrusted value.
 * @returns The address, or undefined unless it is an http or https one of at
 *   most MAX_ADDRESS characters.
 */
function webAddress(value: unknown): URL | undefined {
  if (typeof value !== "string" || value.length > MAX_ADDRESS) return undefined;
  const url = URL.parse(value.trim());
  if (url === null || (url.protocol !== "https:" && url.protocol !== "http:")) return undefined;
  return url.href.length > MAX_ADDRESS ? undefined : url;
}

/**
 * An address a record may show, or undefined: a website or image is left
 * out when it is no web address or looks like one person's.
 *
 * @param value - Untrusted value.
 * @returns The address.
 */
function shownAddress(value: unknown): string | undefined {
  const url = webAddress(value);
  return url === undefined || isPrivateAddress(url) ? undefined : url.href;
}

/**
 * Reads a whole number from 0. The export holds an empty text where a
 * number is unknown.
 *
 * @param value - Untrusted value.
 * @returns The number, or 0.
 */
function whole(value: unknown): number {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : 0;
}

/**
 * A text with half a surrogate pair made the replacement character.
 *
 * @param text - Untrusted text.
 * @returns The text, which UTF-8 can hold.
 */
function wellFormed(text: string): string {
  return text.replace(/\p{Cs}/gu, "\ufffd");
}

/**
 * Reads a text on one line: control characters become spaces, half a
 * surrogate pair the replacement character.
 *
 * @param value - Untrusted value.
 * @returns The text trimmed, capped as every record text is; empty when the
 *   value is no text.
 */
function line(value: unknown): string {
  if (typeof value !== "string") return "";
  return capText(
    wellFormed(value)
      .replace(/\p{Cc}+/gu, " ")
      .trim(),
  ).trim();
}

/** A podcast GUID: a UUID, whatever its version. */
const GUID_PATTERN = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

/**
 * Checks one row of the export.
 *
 * @param row - The row by column name.
 * @returns The show, or undefined for one that is never listed: a row
 *   without a number, a title or a usable feed address, a dead feed, or a
 *   feed that looks like one person's.
 */
export function parseExportRow(row: Readonly<Record<string, unknown>>): ExportShow | undefined {
  const id = whole(row["id"]);
  const title = line(row["title"]);
  const feed = webAddress(row["url"]);
  if (id === 0 || title === "" || feed === undefined || isPrivateAddress(feed)) return undefined;
  if (whole(row["dead"]) !== 0) return undefined;
  const duplicateOf = whole(row["duplicateOf"]);
  const former = shownAddress(row["originalUrl"]);
  const site = shownAddress(row["link"]);
  const image = shownAddress(row["imageUrl"]);
  const apple = whole(row["itunesId"]);
  const guid = line(row["podcastGuid"]).toLowerCase();
  const newest = whole(row["newestItemPubdate"]);
  const status = whole(row["lastHttpStatus"]);
  const description = typeof row["description"] === "string" ? row["description"] : "";
  const categories = Array.from({ length: 10 }, (_, i) => line(row[`category${i + 1}`]));
  return {
    id,
    feed: feed.href,
    ...(former === undefined || former === feed.href ? {} : { formerFeed: former }),
    ...(duplicateOf === 0 || duplicateOf === id ? {} : { duplicateOf }),
    title,
    author: line(row["itunesAuthor"]),
    description: wellFormed(description).trim(),
    ...(site === undefined ? {} : { site }),
    ...(image === undefined ? {} : { image }),
    ...(apple === 0 ? {} : { apple }),
    ...(GUID_PATTERN.test(guid) ? { guid } : {}),
    language: line(row["language"]),
    categories: [...new Set(categories.filter((c) => c !== ""))],
    explicit: whole(row["explicit"]) !== 0,
    serial: line(row["itunesType"]).toLowerCase() === "serial",
    ...(newest === 0 ? {} : { newest }),
    episodes: whole(row["episodeCount"]),
    score: whole(row["popularityScore"]),
    answers: status >= 200 && status < 400,
  };
}

/**
 * Whether a show makes up for a score under the lowest one by publishing: it
 * has ACTIVE_SCORE, ACTIVE_EPISODES and an episode within ACTIVE_DAYS.
 *
 * @param show - The show.
 * @param today - The export's day, days since the Unix epoch.
 * @param held - Whether it was listed before.
 * @returns True when it does. A newest episode dated after tomorrow counts
 *   for nothing.
 */
function isActive(show: ExportShow, today: number, held: boolean): boolean {
  if (show.score < ACTIVE_SCORE || show.episodes < ACTIVE_EPISODES) return false;
  const days = today - Math.floor((show.newest ?? 0) / 86_400);
  return days >= -1 && days <= (held ? ACTIVE_DAYS.listed : ACTIVE_DAYS.listing);
}

/**
 * Whether a show passes the checks for being listed.
 *
 * @param show - The show.
 * @param today - The export's day, days since the Unix epoch.
 * @param held - Whether it was listed before.
 * @param minScore - Lowest popularity score listed whether active or not.
 * @returns True when it does.
 */
function passes(show: ExportShow, today: number, held: boolean, minScore: number): boolean {
  return (
    show.answers &&
    show.description !== "" &&
    show.episodes >= MIN_EPISODES &&
    (show.score >= minScore || isActive(show, today, held))
  );
}

/** What the last run knew of a listed show. */
export interface HeldShow {
  /** The day it began to fail the checks, days since the Unix epoch; absent while it passes. */
  readonly failing?: number;
}

/** A show the catalog lists. */
export interface ListedShow {
  /** The show. */
  readonly show: ExportShow;
  /** The day it began to fail the checks; absent while it passes. */
  readonly failing?: number;
}

/**
 * The spelling under which two shows are copies: title and author without
 * case or spacing. A show that names no author is a copy of none, since
 * many are called `News` or `Sermons`.
 *
 * @param show - The show.
 * @returns The spelling, or undefined.
 */
function copyKey(show: ExportShow): string | undefined {
  const fold = (text: string): string =>
    text.normalize("NFKC").toLowerCase().split(/\s+/u).join(" ").trim();
  const author = fold(show.author);
  return author === "" ? undefined : `${fold(show.title)}\n${author}`;
}

/**
 * Whether a show is a duplicate of one that would be listed. Many name an
 * original the export no longer has, or one that passes no check; the
 * duplicate is then the only copy and stays.
 *
 * @param show - The show.
 * @param kept - The shows that would be listed, by number.
 * @returns True when following the originals from the show leads to another
 *   kept one. Of shows that name each other the one with the lowest number
 *   is no duplicate.
 */
function isDuplicate(show: ExportShow, kept: ReadonlyMap<number, ListedShow>): boolean {
  const seen = new Set([show.id]);
  let original = show.duplicateOf;
  let lowest = show.id;
  while (original !== undefined) {
    if (original === show.id) return lowest !== show.id;
    const next = kept.get(original)?.show;
    if (next === undefined) return seen.size > 1;
    // A ring further along: the show only leads to it.
    if (seen.has(original)) return true;
    seen.add(original);
    lowest = Math.min(lowest, original);
    original = next.duplicateOf;
  }
  return seen.size > 1;
}

/**
 * Picks the shows to list.
 *
 * @param shows - The export's shows, in any order; at least those that pass
 *   and those listed before.
 * @param held - The shows listed before, by Podcast Index number.
 * @param today - The export's day, days since the Unix epoch.
 * @param minScore - Lowest popularity score listed whether active or not.
 * @returns The shows by rising number. Of several copies the one that
 *   passes the checks is listed, then the one listed before, the one with
 *   the highest score, the most episodes, the newest episode and the lowest
 *   number, in that order. A duplicate (isDuplicate) is then left out.
 */
export function selectShows(
  shows: Iterable<ExportShow>,
  held: ReadonlyMap<number, HeldShow>,
  today: number,
  minScore: number = MIN_SCORE,
): ListedShow[] {
  const listed: ListedShow[] = [];
  const best = new Map<string, ListedShow>();
  /** Whether a is the better copy. */
  const better = (a: ListedShow, b: ListedShow): boolean => {
    const rank = ({ show, failing }: ListedShow): number[] => [
      failing === undefined ? 1 : 0,
      held.has(show.id) ? 1 : 0,
      show.score,
      show.episodes,
      show.newest ?? 0,
      -show.id,
    ];
    const [x, y] = [rank(a), rank(b)];
    const at = x.findIndex((value, i) => value !== y[i]);
    return at >= 0 && (x[at] ?? 0) > (y[at] ?? 0);
  };
  for (const show of shows) {
    let candidate: ListedShow = { show };
    const before = held.get(show.id);
    if (!passes(show, today, before !== undefined, minScore)) {
      if (before === undefined) continue;
      const failing = before.failing ?? today;
      if (today - failing >= GRACE_DAYS) continue;
      candidate = { show, failing };
    }
    const key = copyKey(show);
    if (key === undefined) {
      listed.push(candidate);
      continue;
    }
    const other = best.get(key);
    if (other === undefined || better(candidate, other)) best.set(key, candidate);
  }
  const kept = new Map([...listed, ...best.values()].map((l) => [l.show.id, l]));
  return [...kept.values()]
    .filter(({ show }) => !isDuplicate(show, kept))
    .sort((a, b) => a.show.id - b.show.id);
}
