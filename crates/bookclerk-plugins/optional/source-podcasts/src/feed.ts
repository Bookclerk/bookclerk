/**
 * Reads a podcast feed: RSS 2.0 with the iTunes and podcast namespaces.
 *
 * Sans IO and forgiving: a field that makes no sense is left out rather
 * than refused, and only a document that is no podcast feed at all is.
 */

import { webAddress } from "./address.ts";
import { readXml } from "./xml.ts";

/** Most episodes read from one feed, newest first as feeds list them. */
export const MAX_EPISODES = 20_000;

/** Longest one-line text kept, in characters. */
const MAX_LINE = 500;

/** Longest description kept, in characters. */
const MAX_DESCRIPTION = 20_000;

/** Longest episode, in milliseconds: a thousand hours, as the host bounds. */
const MAX_EPISODE_MS = 3_600_000_000;

/** Most people kept for a show or an episode. */
const MAX_PEOPLE = 20;

/** Most categories kept for a show. */
const MAX_CATEGORIES = 12;

/** The namespaces feeds use, by address. */
const NAMESPACES: ReadonlyMap<string, string> = new Map([
  ["http://www.itunes.com/dtds/podcast-1.0.dtd", "itunes"],
  ["https://www.itunes.com/dtds/podcast-1.0.dtd", "itunes"],
  ["https://podcastindex.org/namespace/1.0", "podcast"],
  ["https://github.com/podcastindex-org/podcast-namespace/blob/main/docs/1.0.md", "podcast"],
  ["http://purl.org/rss/1.0/modules/content", "content"],
  ["http://purl.org/rss/1.0/modules/syndication", "sy"],
  ["http://purl.org/dc/elements/1.1", "dc"],
  ["http://www.w3.org/2005/atom", "atom"],
]);

/** Someone a feed credits. */
export interface FeedPerson {
  /** Their name. */
  name: string;
  /** Whether they host the show, or are on it in another way. */
  host: boolean;
}

/** How often a show says it publishes (`podcast:updateFrequency`). */
export interface FeedFrequency {
  /** An RFC 5545 recurrence rule, as written; empty when it gave none. */
  rule: string;
  /** Whether it says the show is complete. */
  complete: boolean;
}

/** What an episode is to its show. */
export type FeedEpisodeKind = "full" | "trailer" | "bonus";

/** One episode with audio. */
export interface FeedEpisode {
  /** The feed's own id for it, or its audio's address, with the query only
   * where that is what tells it from another. */
  guid: string;
  /** Its title. */
  title: string;
  /** Its audio. */
  audio: URL;
  /** The audio's media type as the feed gives it, lower case; may be empty. */
  type: string;
  /** The audio's size in bytes, when the feed says. */
  size?: number;
  /** Show notes, HTML as the feed holds it. */
  description?: string;
  /** When it came out, in milliseconds since 1970. */
  publishedMs?: number;
  /** Its length in milliseconds. */
  durationMs?: number;
  /** Season, from 1. */
  season?: number;
  /** Number, from 1. */
  number?: number;
  /** What it is to the show. */
  kind: FeedEpisodeKind;
  /** Its own picture. */
  image?: URL;
  /** Its own page. */
  page?: string;
  /** Whether it is marked explicit. */
  explicit?: boolean;
  /** Who is on it. */
  people: FeedPerson[];
}

/** A podcast feed. */
export interface Feed {
  /** The show's name. */
  title: string;
  /** What it says of itself, HTML as the feed holds it. */
  description?: string;
  /** Who makes it (`itunes:author`). */
  author?: string;
  /** Its language, as the feed writes it. */
  language?: string;
  /** Its picture. */
  image?: URL;
  /** Its web page, as written. */
  page?: string;
  /** Categories, broadest first in each. */
  categories: string[][];
  /** Whether it is marked explicit. */
  explicit?: boolean;
  /** Who hosts it. */
  people: FeedPerson[];
  /** Whether it says it has ended (`itunes:complete`). */
  ended: boolean;
  /** Whether it asks directories not to list it. */
  blocked: boolean;
  /** Where it says it has moved for good (`itunes:new-feed-url`). */
  movedTo?: URL;
  /** The least time between two reads it asks for, in minutes. */
  ttlMinutes?: number;
  /** How often it says it publishes. */
  frequency?: FeedFrequency;
  /** Its episodes, newest first. */
  episodes: FeedEpisode[];
}

/**
 * Text as one line: no control characters, spaces joined, cut to length.
 *
 * @param raw - The text.
 * @returns The line; `undefined` when nothing is left.
 */
function line(raw: string | undefined): string | undefined {
  // eslint-disable-next-line no-control-regex -- removing them is the point.
  const text = (raw ?? "").replace(/[\u0000-\u001f\u007f-\u009f\s]+/g, " ").trim();
  if (text === "") return undefined;
  return cut(text, MAX_LINE);
}

/**
 * Text cut to a length without splitting a character in two.
 *
 * @param text - The text.
 * @param limit - Most UTF-16 units to keep.
 * @returns The text.
 */
function cut(text: string, limit: number): string {
  if (text.length <= limit) return text.toWellFormed();
  return text
    .slice(0, limit)
    .toWellFormed()
    .replace(/\ufffd$/, "")
    .trimEnd();
}

/**
 * A description: control characters out, cut to length.
 *
 * @param raw - The text.
 * @returns It; `undefined` when blank.
 */
function longText(raw: string | undefined): string | undefined {
  // eslint-disable-next-line no-control-regex -- removing them is the point.
  const text = (raw ?? "").replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/g, "");
  return text.trim() === "" ? undefined : cut(text.trim(), MAX_DESCRIPTION);
}

/**
 * A whole number from 1.
 *
 * @param raw - The text.
 * @returns The number; `undefined` when it is none or over nine digits.
 */
function count(raw: string | undefined): number | undefined {
  const text = raw?.trim() ?? "";
  if (!/^[0-9]{1,9}(?:\.0+)?$/.test(text)) return undefined;
  const value = Math.trunc(Number(text));
  return value > 0 ? value : undefined;
}

/**
 * Whether a flag is set: `yes`, `true` or `explicit`.
 *
 * @param raw - The text.
 * @returns The answer; `undefined` for a value that is neither.
 */
function flag(raw: string | undefined): boolean | undefined {
  const text = raw?.trim().toLowerCase() ?? "";
  if (text === "yes" || text === "true" || text === "explicit") return true;
  if (text === "no" || text === "false" || text === "clean") return false;
  return undefined;
}

/**
 * A length, as `itunes:duration` writes it.
 *
 * @param raw - Seconds, `MM:SS` or `HH:MM:SS`.
 * @returns Milliseconds; `undefined` when it is none of them, zero, or over
 *   a thousand hours.
 */
export function durationMs(raw: string | undefined): number | undefined {
  const text = raw?.trim() ?? "";
  if (!/^[0-9]{1,9}(?::[0-9]{1,2}){0,2}(?:\.[0-9]{1,6})?$/.test(text)) return undefined;
  const seconds = text.split(":").reduce((sum, part) => sum * 60 + Number(part), 0);
  const ms = Math.round(seconds * 1000);
  return ms > 0 && ms <= MAX_EPISODE_MS ? ms : undefined;
}

/**
 * A date, as feeds write it.
 *
 * @param raw - An RFC 2822 or ISO 8601 date.
 * @returns Milliseconds since 1970; `undefined` for one that is no date or
 *   outside 1990 to 2100.
 */
export function dateMs(raw: string | undefined): number | undefined {
  const text = raw?.trim().slice(0, 64) ?? "";
  if (text === "") return undefined;
  const written = Date.parse(text);
  // Some tools write a wrong weekday or a zone name no parser knows.
  const ms = Number.isNaN(written)
    ? Date.parse(text.replace(/^[^\d]{2,12},?\s*/, "").replace(/\s+[A-Z]{2,5}$/i, " GMT"))
    : written;
  return ms >= 631_152_000_000 && ms < 4_102_444_800_000 ? ms : undefined;
}

/** File endings that are audio, for feeds that give no media type. */
const AUDIO_PATH = /\.(?:mp3|m4a|m4b|aac|ogg|oga|opus|wav|flac)$/i;

/**
 * Whether an enclosure is audio.
 *
 * @param type - Its media type, lower case.
 * @param url - Its address.
 * @returns Whether it is.
 */
function isAudio(type: string, url: URL): boolean {
  if (type.startsWith("audio/")) return true;
  if (type.startsWith("video/") || type.startsWith("image/") || type.startsWith("text/")) {
    return false;
  }
  return AUDIO_PATH.test(url.pathname);
}

/** The fields of the channel or of the item being read, as text. */
interface Fields {
  /** Text by element name; the first of each name wins. */
  text: Map<string, string>;
  /** The audio enclosure. */
  audio?: { url: URL; type: string; size?: number };
  /** The picture named by an attribute. */
  image?: string;
  /** People named with `podcast:person`. */
  people: FeedPerson[];
  /** Categories (channel only). */
  categories: string[][];
  /** Publishing frequency (channel only). */
  frequency?: FeedFrequency;
  /** Whether a block element said yes. */
  blocked: boolean;
}

/**
 * An empty set of fields.
 *
 * @returns The fields.
 */
function noFields(): Fields {
  return { text: new Map(), people: [], categories: [], blocked: false };
}

/** Elements whose text is kept, HTML inside them included. */
const TEXT_ELEMENTS = new Set([
  "title",
  "link",
  "description",
  "language",
  "guid",
  "pubdate",
  "ttl",
  "dc:date",
  "dc:creator",
  "content:encoded",
  "sy:updateperiod",
  "sy:updatefrequency",
  "itunes:title",
  "itunes:author",
  "itunes:summary",
  "itunes:subtitle",
  "itunes:duration",
  "itunes:season",
  "itunes:episode",
  "itunes:episodetype",
  "itunes:explicit",
  "itunes:complete",
  "itunes:block",
  "itunes:new-feed-url",
  "podcast:season",
  "podcast:episode",
  "podcast:person",
  "podcast:block",
  "podcast:updatefrequency",
]);

/** The minutes one `sy:updatePeriod` lasts. */
const PERIOD_MINUTES: Readonly<Record<string, number>> = {
  hourly: 60,
  daily: 1440,
  weekly: 10_080,
};

/** Collects the fields of a channel and hands over each item as it ends. */
class FeedReader {
  /** The channel's own fields. */
  readonly channel = noFields();
  /** Whether the document has an RSS channel at all. */
  found = false;
  /** Episodes in document order. */
  readonly episodes: FeedEpisode[] = [];

  /** Those of them without an id of their own. */
  readonly #unnamed: FeedEpisode[] = [];
  /** Names of the open elements, outermost first. */
  readonly #path: string[] = [];
  /** The item being read. */
  #item: Fields | undefined;
  /** The element whose text is being kept: its depth, name and text. */
  #kept: { depth: number; name: string; parts: string[]; size: number } | undefined;
  /** The attributes of the `podcast:person` or frequency being read. */
  #attributes: ReadonlyMap<string, string> = new Map();
  /** What links are relative to. */
  readonly #base: string;

  /**
   * Starts a reading.
   *
   * @param base - The feed's own address.
   */
  constructor(base: string) {
    this.#base = base;
  }

  /**
   * An element opens.
   *
   * @param name - Its name.
   * @param attributes - Its attributes.
   */
  open(name: string, attributes: ReadonlyMap<string, string>): void {
    this.#path.push(name);
    if (this.#kept !== undefined) {
      // HTML written without escaping it: keep the words apart.
      if (this.#kept.parts.length > 0) this.#kept.parts.push(" ");
      return;
    }
    const depth = this.#path.length;
    const parent = this.#path[depth - 2];
    if (name === "channel" && (depth === 2 || depth === 1)) {
      this.found = true;
      return;
    }
    if (name === "item" && this.#item === undefined && this.found) {
      this.#item = noFields();
      return;
    }
    const into = this.#item ?? this.channel;
    if (parent !== "item" && parent !== "channel" && !name.startsWith("itunes:category")) {
      if (name === "url" && parent === "image" && this.#path[depth - 3] === "channel") {
        this.#keep("image-url", depth);
      }
      return;
    }
    if (name === "enclosure") this.#enclosure(into, attributes);
    else if (name === "itunes:image") into.image ??= attributes.get("href") ?? "";
    else if (name === "itunes:category") this.#category(into, attributes.get("text"), parent);
    else if (TEXT_ELEMENTS.has(name)) {
      this.#attributes = attributes;
      this.#keep(name, depth);
    }
  }

  /**
   * Text of the innermost open element.
   *
   * @param text - The text.
   */
  text(text: string): void {
    const kept = this.#kept;
    if (kept === undefined || kept.size > MAX_DESCRIPTION * 4) return;
    kept.parts.push(text);
    kept.size += text.length;
  }

  /** The innermost open element closes. */
  close(): void {
    const depth = this.#path.length;
    const name = this.#path.pop();
    if (this.#kept !== undefined) {
      if (this.#kept.depth === depth) this.#take(this.#kept.name, this.#kept.parts.join(""));
      return;
    }
    if (name === "item" && this.#item !== undefined && this.#path.at(-1) !== "item") {
      const episode = this.episodes.length < MAX_EPISODES ? this.#episode(this.#item) : undefined;
      if (episode !== undefined) this.episodes.push(episode);
      this.#item = undefined;
    }
  }

  /**
   * Starts keeping the text of an element.
   *
   * @param name - What to file it under.
   * @param depth - How deep it is.
   */
  #keep(name: string, depth: number): void {
    this.#kept = { depth, name, parts: [], size: 0 };
  }

  /**
   * Files the text of an element that closed.
   *
   * @param name - Its name.
   * @param text - Its text.
   */
  #take(name: string, text: string): void {
    this.#kept = undefined;
    const into = this.#item ?? this.channel;
    if (name === "podcast:person") {
      const person = line(text);
      if (person === undefined || into.people.length >= MAX_PEOPLE) return;
      const role = this.#attributes.get("role")?.trim().toLowerCase() ?? "host";
      into.people.push({ name: person, host: role === "host" || role === "co-host" });
      return;
    }
    if (name === "podcast:updatefrequency") {
      into.frequency ??= {
        rule: this.#attributes.get("rrule")?.trim().slice(0, 256) ?? "",
        complete: flag(this.#attributes.get("complete")) === true,
      };
      return;
    }
    if (name === "podcast:block" || name === "itunes:block") {
      // A block for one named service is not one for everyone.
      if (flag(text) === true && !this.#attributes.has("id")) into.blocked = true;
      return;
    }
    if (!into.text.has(name) && text.trim() !== "") into.text.set(name, text);
  }

  /**
   * Notes the first audio enclosure.
   *
   * @param into - The item.
   * @param attributes - The enclosure's.
   */
  #enclosure(into: Fields, attributes: ReadonlyMap<string, string>): void {
    if (into.audio !== undefined) return;
    const url = webAddress(attributes.get("url"), this.#base);
    const type = (attributes.get("type") ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
    if (url === undefined || !isAudio(type, url)) return;
    into.audio = { url, type };
    const size = count(attributes.get("length"));
    // Some tools write the length in seconds, or 1, where the size goes.
    if (size !== undefined && size > 10_000) into.audio.size = size;
  }

  /**
   * Notes a category; one inside another is a part of it.
   *
   * @param into - The channel.
   * @param text - Its name.
   * @param parent - The element it is in.
   */
  #category(into: Fields, text: string | undefined, parent: string | undefined): void {
    const name = line(text);
    if (name === undefined || this.#item !== undefined) return;
    const last = into.categories.at(-1);
    if (parent === "itunes:category" && last !== undefined) {
      if (last.length === 1) last.push(name);
      else if (into.categories.length < MAX_CATEGORIES) {
        into.categories.push([last[0] as string, name]);
      }
    } else if (into.categories.length < MAX_CATEGORIES) {
      into.categories.push([name]);
    }
  }

  /**
   * An item as an episode.
   *
   * @param item - Its fields.
   * @returns The episode; `undefined` for an item with no audio.
   */
  #episode(item: Fields): FeedEpisode | undefined {
    const { audio, text } = item;
    if (audio === undefined) return undefined;
    const title = line(text.get("title")) ?? line(text.get("itunes:title"));
    const kind = text.get("itunes:episodetype")?.trim().toLowerCase();
    const guid = line(text.get("guid"));
    const episode: FeedEpisode = {
      guid: guid ?? `${audio.url.host}${audio.url.pathname}`,
      title: title ?? "Untitled episode",
      audio: audio.url,
      type: audio.type,
      kind: kind === "trailer" || kind === "bonus" ? kind : "full",
      people: item.people,
    };
    if (guid === undefined) this.#unnamed.push(episode);
    const set = <K extends keyof FeedEpisode>(key: K, value: FeedEpisode[K] | undefined): void => {
      if (value !== undefined) episode[key] = value;
    };
    set("size", audio.size);
    set(
      "description",
      longText(text.get("content:encoded")) ??
        longText(text.get("description")) ??
        longText(text.get("itunes:summary")),
    );
    set("publishedMs", dateMs(text.get("pubdate")) ?? dateMs(text.get("dc:date")));
    set("durationMs", durationMs(text.get("itunes:duration")));
    set("season", count(text.get("itunes:season")) ?? count(text.get("podcast:season")));
    set("number", count(text.get("itunes:episode")) ?? count(text.get("podcast:episode")));
    set("image", webAddress(item.image, this.#base));
    set("page", line(text.get("link")));
    set("explicit", flag(text.get("itunes:explicit")));
    return episode;
  }

  /**
   * The least minutes between two reads the channel asks for.
   *
   * @returns The minutes, if it said.
   */
  #ttl(): number | undefined {
    const { text } = this.channel;
    const ttl = count(text.get("ttl"));
    const period = PERIOD_MINUTES[text.get("sy:updateperiod")?.trim().toLowerCase() ?? ""];
    const often = count(text.get("sy:updatefrequency")) ?? 1;
    // Blog software writes "hourly" in every feed; it is no less than `ttl`.
    return ttl ?? (period === undefined ? undefined : Math.ceil(period / often));
  }

  /**
   * The whole feed.
   *
   * @returns The feed; `undefined` when the document is none.
   */
  feed(): Feed | undefined {
    const { text } = this.channel;
    const title = line(text.get("title")) ?? line(text.get("itunes:title"));
    if (!this.found || title === undefined) return undefined;
    tellApart(this.#unnamed);
    const feed: Feed = {
      title,
      categories: this.channel.categories,
      people: this.channel.people,
      ended:
        flag(text.get("itunes:complete")) === true || this.channel.frequency?.complete === true,
      blocked: this.channel.blocked,
      episodes: newestFirst(this.episodes),
    };
    const set = <K extends keyof Feed>(key: K, value: Feed[K] | undefined): void => {
      if (value !== undefined) feed[key] = value;
    };
    set(
      "description",
      longText(text.get("description")) ??
        longText(text.get("itunes:summary")) ??
        longText(text.get("itunes:subtitle")),
    );
    set("author", line(text.get("itunes:author")) ?? line(text.get("dc:creator")));
    set("language", line(text.get("language"))?.slice(0, 32));
    set("image", webAddress(this.channel.image || text.get("image-url"), this.#base));
    set("page", line(text.get("link")));
    set("explicit", flag(text.get("itunes:explicit")));
    set("movedTo", webAddress(text.get("itunes:new-feed-url")));
    set("ttlMinutes", this.#ttl());
    set("frequency", this.channel.frequency);
    return feed;
  }
}

/**
 * Gives episodes without an id of their own that share an audio path, such
 * as `/audio.php?id=1`, their query too. Any other keeps its path alone:
 * many sites put a key or a time in the query that changes at each read.
 *
 * @param unnamed - The episodes known by their audio's address.
 */
function tellApart(unnamed: readonly FeedEpisode[]): void {
  const queries = new Map<string, Set<string>>();
  for (const { guid, audio } of unnamed) {
    queries.set(guid, (queries.get(guid) ?? new Set()).add(audio.search));
  }
  for (const episode of unnamed) {
    if ((queries.get(episode.guid)?.size ?? 0) > 1) episode.guid += episode.audio.search;
  }
}

/**
 * Episodes newest first, each id once. One without a date keeps its place
 * after the one before it in the feed.
 *
 * @param episodes - The episodes in the feed's order.
 * @returns The episodes.
 */
function newestFirst(episodes: readonly FeedEpisode[]): FeedEpisode[] {
  const seen = new Set<string>();
  const dated: { episode: FeedEpisode; at: number }[] = [];
  let last = Number.MAX_SAFE_INTEGER;
  for (const episode of episodes) {
    if (seen.has(episode.guid)) continue;
    seen.add(episode.guid);
    last = episode.publishedMs ?? last;
    dated.push({ episode, at: last });
  }
  return dated.sort((a, b) => b.at - a.at).map(({ episode }) => episode);
}

/**
 * Reads a podcast feed.
 *
 * @param xml - The document.
 * @param address - Where it came from, which its links are relative to.
 * @returns The feed; `undefined` when the document is no RSS channel with a
 *   title.
 */
export function parseFeed(xml: string, address: string): Feed | undefined {
  const reader = new FeedReader(address);
  readXml(xml, NAMESPACES, reader);
  return reader.feed();
}

/**
 * The feed a web page names, so a show's own page works as its address.
 *
 * @param html - The page.
 * @param address - Where it came from.
 * @returns The first RSS feed it links; `undefined` when it links none.
 */
export function feedLink(html: string, address: string): URL | undefined {
  for (const [tag] of html.slice(0, 1_000_000).matchAll(/<link\b[^>]{1,2000}>/gi)) {
    if (!/\btype\s*=\s*["']?application\/(?:rss\+)?xml/i.test(tag)) continue;
    if (!/\brel\s*=\s*["']?[^"'>]*\balternate\b/i.test(tag)) continue;
    const found: { href?: string } = {};
    readXml(tag, new Map(), {
      open: (_name, attributes) => {
        const href = attributes.get("href");
        if (href !== undefined) found.href ??= href;
      },
      text: () => undefined,
      close: () => undefined,
    });
    const url = webAddress(found.href, address);
    if (url !== undefined) return url;
  }
  return undefined;
}
