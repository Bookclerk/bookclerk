// Podcasts as catalog records
// (docs/adr/global-catalog.md#podcast-index-import).
//
// A show is a work: its record holds what the export says of it, less what
// moves every week (its episode count, its newest episode, its score), so
// that a show whose own facts stand still has the same record from one
// export to the next. Its id is derived from its Podcast Index number, its
// description is an entry of its own, and index rows lead to it from its
// numbers, its feed's addresses and its title. Sans-IO: shows in, entries
// and rows out.

import { compareBytes, indexKey, rowCode, type Identifier } from "./identifiers.ts";
import { derivedId, type CatalogId } from "./ids.ts";
import { languageOfTag } from "./languages.ts";
import { NAME_KINDS, nameForms, nameKeys } from "./names.ts";
import type { NameEntry } from "./name-runs.ts";
import type { IndexRow } from "./parquet-index.ts";
import type { ExportShow, ListedShow } from "./podcast-export.ts";
import {
  descriptionJson,
  RECORD_KINDS,
  recordAnswers,
  recordJson,
  recordKey,
  type PodcastPause,
  type WorkData,
} from "./records.ts";
import { plainDescription, recordText } from "./work-texts.ts";

/** Labels of the ids a show is found by; each names a work. */
export const PODCAST_LABELS = {
  /** Its Podcast Index number. */
  index: "podcast-index",
  /** Its podcast GUID in lower case. */
  guid: "podcast-guid",
  /** Its feed's address (feedIdentifier). */
  feed: "podcast-feed",
  /** Its Apple Podcasts number. */
  apple: "apple-podcasts",
} as const;

/** Longest feed address used as an identifier as it is, in UTF-8 bytes; a longer one is hashed. */
export const MAX_FEED_ID = 128;

/** Most listed shows one GUID leads to: more claim it only because some host gives it to all. */
export const MAX_GUID_SHOWS = 4;

/** Days without an episode after which a show is silent, and after which it is abandoned. */
export const PAUSE_DAYS = { silent: 365, abandoned: 730 } as const;

/** Seconds in a day. */
const DAY = 86_400;

/**
 * Id of a podcast.
 *
 * @param id - Its Podcast Index number.
 * @returns The work's id.
 */
export function podcastWorkId(id: number): Promise<CatalogId> {
  return derivedId("work", `podcastindex:${id}`);
}

/**
 * The one spelling a feed's address is compared by: without its scheme,
 * its fragment, a default port and slashes at the end of its path, with the
 * host in lower case.
 *
 * @param address - A web address.
 * @returns The spelling in ASCII, or undefined when it is no http or https address.
 */
export function feedSpelling(address: string): string | undefined {
  const url = URL.parse(address);
  if (url === null || (url.protocol !== "https:" && url.protocol !== "http:")) return undefined;
  return `${url.host}${url.pathname.replace(/\/+$/, "")}${url.search}`;
}

/**
 * The identifier a feed's address is looked up by: its feedSpelling, or
 * `sha256:` and the hash of that spelling in hex when it is over
 * MAX_FEED_ID bytes.
 *
 * @param address - A web address.
 * @returns The identifier, or undefined when it is no http or https address.
 */
export async function feedIdentifier(address: string): Promise<Identifier | undefined> {
  const text = feedSpelling(address);
  if (text === undefined) return undefined;
  // URL.parse leaves ASCII only, so characters are bytes.
  let value = text;
  if (text.length > MAX_FEED_ID) {
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
    value = `sha256:${recordKey(new Uint8Array(digest))}`;
  }
  return { scheme: PODCAST_LABELS.feed, value, level: "work" };
}

/**
 * Gives listed shows the Apple numbers that libraries agree on.
 *
 * @param listed - The shows.
 * @param found - The numbers by feedSpelling (apple-claim.ts).
 * @returns The shows. One without a number gets that of its feed, else of
 *   its former feed, unless another show has it. One that has a number
 *   keeps it.
 */
export function withAppleNumbers(
  listed: readonly ListedShow[],
  found: ReadonlyMap<string, number>,
): ListedShow[] {
  const used = new Set(listed.map(({ show }) => show.apple));
  return listed.map((own) => {
    const { apple, feed, formerFeed = "" } = own.show;
    if (apple !== undefined) return own;
    const number = found.get(feedSpelling(feed) ?? "") ?? found.get(feedSpelling(formerFeed) ?? "");
    if (number === undefined || used.has(number)) return own;
    used.add(number);
    return { ...own, show: { ...own.show, apple: number } };
  });
}

/**
 * How long a show has been without a new episode.
 *
 * @param newest - When its newest episode came out, seconds since the epoch.
 * @param today - The export's day, days since the epoch.
 * @returns The label, or undefined within a year or when the time is unknown.
 */
export function pauseOf(newest: number | undefined, today: number): PodcastPause | undefined {
  if (newest === undefined) return undefined;
  const days = today - Math.floor(newest / DAY);
  if (days > PAUSE_DAYS.abandoned) return "abandoned";
  return days > PAUSE_DAYS.silent ? "silent" : undefined;
}

/**
 * The language code of a feed's language tag.
 *
 * @param tag - The tag as written, such as `en-US` or `pt_br`.
 * @returns The three-letter code, or undefined when it names no language.
 */
function languageOf(tag: string): string | undefined {
  const base = /^[A-Za-z]{2,3}(?=$|[-_ ])/.exec(tag)?.[0];
  return base === undefined ? undefined : languageOfTag(base.toLowerCase());
}

/** What the published files hold of one show. */
export interface ShowEntries {
  /** The show's record key. */
  readonly key: string;
  /** Its record and description. */
  readonly records: readonly NameEntry[];
  /** Its identifier and title index rows. */
  readonly index: readonly IndexRow[];
  /** Its title as autocomplete finds it by spelling. */
  readonly names: readonly NameEntry[];
  /** The same by sound. */
  readonly sounds: readonly NameEntry[];
  /** The text it is embedded from. */
  readonly text: string | undefined;
}

/**
 * Makes one show's entries.
 *
 * @param show - The show.
 * @param today - The export's day, days since the epoch.
 * @param sharedGuid - Whether more than MAX_GUID_SHOWS listed shows claim its GUID.
 * @returns The entries.
 */
export async function showEntries(
  show: ExportShow,
  today: number,
  sharedGuid: boolean,
): Promise<ShowEntries> {
  const cid = (await podcastWorkId(show.id)).bytes;
  const key = recordKey(cid);
  const language = languageOf(show.language);
  const pause = pauseOf(show.newest, today);
  const data: WorkData = {
    title: show.title,
    authors: [],
    subjects: [...show.categories],
    podcast: {
      feed: show.feed,
      ...(show.author === "" ? {} : { author: show.author }),
      ...(show.guid === undefined ? {} : { guid: show.guid }),
      podcastIndex: show.id,
      ...(show.apple === undefined ? {} : { apple: show.apple }),
      ...(show.site === undefined ? {} : { site: show.site }),
      ...(show.image === undefined ? {} : { image: show.image }),
      ...(language === undefined ? {} : { language }),
      ...(show.explicit ? { explicit: true } : {}),
      ...(show.serial ? { serial: true } : {}),
      ...(pause === undefined ? {} : { pause }),
    },
  };
  const records: NameEntry[] = [];
  const json = recordJson(data);
  if (json !== undefined) records.push({ key, name: json, kind: RECORD_KINDS.podcast, cid });
  const description =
    show.description === "" ? undefined : descriptionJson(show.description, "podcastindex");
  if (description !== undefined)
    records.push({ key, name: description, kind: RECORD_KINDS.podcastDescription, cid });

  const ids: (Identifier | undefined)[] = [
    { scheme: PODCAST_LABELS.index, value: String(show.id), level: "work" },
    show.guid === undefined || sharedGuid
      ? undefined
      : { scheme: PODCAST_LABELS.guid, value: show.guid, level: "work" },
    show.apple === undefined
      ? undefined
      : { scheme: PODCAST_LABELS.apple, value: String(show.apple), level: "work" },
    await feedIdentifier(show.feed),
    show.formerFeed === undefined ? undefined : await feedIdentifier(show.formerFeed),
  ];
  const rows = new Map<string, IndexRow>();
  for (const id of ids)
    if (id !== undefined)
      rows.set(`${id.scheme}:${id.value}`, { key: await indexKey(id), scheme: rowCode(id), cid });
  for (const { key: hash, scheme, match } of await nameKeys("podcast", show.title))
    rows.set(`${match} title`, { key: hash, scheme, cid });

  const forms = nameForms("podcast", show.title);
  const kind = NAME_KINDS.podcast;
  const [answer] = recordAnswers(records);
  return {
    key,
    records,
    index: [...rows.values()],
    names: forms === undefined ? [] : [{ key: forms.normalized, name: "", kind, cid }],
    sounds: forms === undefined ? [] : [{ key: forms.phonetic, name: forms.normalized, kind, cid }],
    text: answer === undefined ? undefined : recordText(answer, new Map()),
  };
}

/**
 * What a show says of itself besides its names, for its words.
 *
 * @param show - The show.
 * @returns Its categories, then its description as plain text.
 */
export function showWords({ categories, description }: ExportShow): string {
  return [...categories, plainDescription(description)].filter((part) => part !== "").join("\n");
}

/**
 * The GUIDs that say nothing about a show, because too many claim them.
 *
 * @param shows - The listed shows.
 * @returns The GUIDs more than MAX_GUID_SHOWS of them claim.
 */
export function sharedGuids(shows: Iterable<ExportShow>): Set<string> {
  const counts = new Map<string, number>();
  for (const { guid } of shows)
    if (guid !== undefined) counts.set(guid, (counts.get(guid) ?? 0) + 1);
  return new Set([...counts].filter(([, n]) => n > MAX_GUID_SHOWS).map(([guid]) => guid));
}

/**
 * Orders index rows by key, then id, then code, so a shard's file is the
 * same whichever order its shows were read in.
 *
 * @param a - One row.
 * @param b - The other.
 * @returns Negative, zero or positive as a sorts before, with or after b.
 */
export function rowOrder(a: IndexRow, b: IndexRow): number {
  return compareBytes(a.key, b.key) || compareBytes(a.cid, b.cid) || a.scheme - b.scheme;
}
