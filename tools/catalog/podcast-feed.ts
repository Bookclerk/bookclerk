// What a podcast's feed says of its episodes, its show and its own schedule
// (docs/adr/global-catalog.md#feed-checks).
//
// A feed is RSS 2.0 with the iTunes and podcast namespaces, written by
// anyone. A field that makes no sense is left out rather than refused, and
// only a document that is no feed at all is. The audio's address is read
// to tell an episode from a blog post and is not kept. Notes become plain
// text without the lines the show repeats in every episode, so an
// episode's text is about the episode. Sans-IO: a document in, facts out.

import {
  cleanLine,
  count,
  cut,
  dateSeconds,
  durationSeconds,
  openAddress,
  says,
} from "./feed-values.ts";
import {
  episodeTags,
  isOver,
  LINK_ELEMENTS,
  MAX_TAGS,
  showTags,
  TAG_ELEMENTS,
  type EpisodeTags,
  type FeedTag,
  type FeedTags,
  type ShowTags,
} from "./podcast-tags.ts";
import { withLink, type FeedLinks } from "./podcast-hubs.ts";
import { podcastCover } from "./podcast-cover.ts";
import { podcastWebsite } from "./podcast-links.ts";
import { readXml, unescapeXml, type XmlHandler } from "./xml.ts";

/** Most episodes read from one feed, as feeds list them. */
export const MAX_FEED_EPISODES = 20_000;

/** Longest title or id kept, in characters. */
const MAX_LINE = 500;

/** Longest notes read of one episode, in characters, markup included. */
const MAX_RAW_NOTES = 40_000;

/** Longest notes kept of one episode, in characters. */
export const MAX_NOTES = 4000;

/**
 * Text as one line of at most MAX_LINE characters.
 *
 * @param raw - Untrusted text.
 * @returns The line (cleanLine).
 */
function line(raw: string | undefined): string {
  return cleanLine(raw, MAX_LINE);
}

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
  ["http://search.yahoo.com/mrss", "media"],
]);

/** What an episode is to its show. */
export type EpisodeKind = "full" | "trailer" | "bonus";

/** One episode. */
export interface FeedEpisode {
  /** The feed's own id for it, or its audio's address without scheme and query. */
  readonly guid: string;
  /** Its title. */
  readonly title: string;
  /** Static image for this item alone, only on an artwork read. */
  readonly cover?: string;
  /** Its notes as plain text; empty when it has none of its own. */
  readonly notes: string;
  /** The same with the lines the show repeats. */
  readonly written: string;
  /** When it came out, seconds since the Unix epoch. */
  readonly at?: number;
  /** Its length in seconds. */
  readonly seconds?: number;
  /** Its season, from 1. */
  readonly season?: number;
  /** Its number, from 1. */
  readonly number?: number;
  /** What it is to the show. */
  readonly kind: EpisodeKind;
  /** Address of its own page. */
  readonly page?: string;
  /** Whether it is marked explicit. */
  readonly explicit: boolean;
  /** Set when it can be watched: its media, or another version of it, is video. */
  readonly video?: true;
  /** What its Podcasting 2.0 tags say; absent when it has none. */
  readonly tags?: EpisodeTags;
}

/** What a check needs of a feed. */
export interface Feed {
  /** Safe public channel homepage, on private display reads only. */
  readonly website?: string;
  /** Its title. */
  readonly title: string;
  /** Channel byline, when requested for a private display read. */
  readonly author?: string;
  /** Plain channel summary for a private display read. */
  readonly description?: string;
  /** Static channel artwork, only on an artwork read. */
  readonly cover?: string;
  /** Its language tag as written; absent when it names none. */
  readonly language?: string;
  /** Whether it says it has ended. */
  readonly ended: boolean;
  /** Fewest minutes between two reads it asks for. */
  readonly ttl?: number;
  /** The recurrence rule it says it publishes by (RFC 5545), as written. */
  readonly rule?: string;
  /** The hub it names, and its own address (podcast-hubs.ts). */
  readonly links: FeedLinks;
  /** What its Podcasting 2.0 tags say of the show; empty when it has none. */
  readonly tags: ShowTags;
  /** Its episodes, newest first, each id once. */
  readonly episodes: readonly FeedEpisode[];
}

/** Tags that end a line of text. */
const LINE_TAG = /^\/?(?:p|br|div|li|ul|ol|h[1-6]|tr|table|blockquote|hr|section)(?:[\s/]|$)/i;

/**
 * The lines of text in some HTML, or in text that is none.
 *
 * @param html - Untrusted notes.
 * @returns The lines that are not blank, spaces joined, markup left out.
 */
export function textLines(html: string): string[] {
  let text = "";
  let at = 0;
  while (at < html.length) {
    const tag = html.indexOf("<", at);
    text += html.slice(at, tag < 0 ? undefined : tag);
    if (tag < 0) break;
    const end = /[A-Za-z/!]/.test(html.charAt(tag + 1)) ? html.indexOf(">", tag) : -1;
    if (end < 0) {
      text += "<";
      at = tag + 1;
      // With no `>` left nothing after it is a tag.
      if (!html.includes(">", at)) {
        text += html.slice(at);
        break;
      }
      continue;
    }
    if (LINE_TAG.test(html.slice(tag + 1, Math.min(end, tag + 16)))) text += "\n";
    at = end + 1;
  }
  return unescapeXml(text)
    .split(/[\n\r]+/)
    .map((part) => part.replace(/[\p{Cc}\s]+/gu, " ").trim())
    .filter((part) => part !== "");
}

/** Episodes a line may be in before it is one the show repeats. */
const REPEATED_IN = 3;

/**
 * Leaves out the lines a show repeats: one in the notes of more than
 * REPEATED_IN episodes and of more than a tenth of them, such as a
 * sponsor's text and the links to follow the show.
 *
 * @param notes - Each episode's lines.
 * @returns Each episode's own lines as one text, cut to MAX_NOTES.
 */
export function ownNotes(notes: readonly (readonly string[])[]): string[] {
  const seen = new Map<string, number>();
  for (const lines of notes)
    for (const own of new Set(lines)) seen.set(own, (seen.get(own) ?? 0) + 1);
  const most = Math.max(REPEATED_IN, notes.length / 10);
  return notes.map((lines) =>
    cut(lines.filter((own) => (seen.get(own) ?? 0) <= most).join("\n"), MAX_NOTES),
  );
}

/** File endings that are audio, for feeds that give no media type. */
const AUDIO_PATH = /\.(?:mp3|m4a|m4b|aac|ogg|oga|opus|wav|flac)$/i;

/** File endings that are video, for the same. */
const VIDEO_PATH = /\.(?:mp4|m4v|mov|webm)$/i;

/**
 * Whether an enclosure is video.
 *
 * @param attributes - Its attributes.
 * @returns True when its media type says so, or its address when it gives none.
 */
function isVideo(attributes: ReadonlyMap<string, string>): boolean {
  const type = attributes.get("type")?.trim().toLowerCase() ?? "";
  if (type !== "") return type.startsWith("video/");
  return VIDEO_PATH.test(URL.parse(attributes.get("url")?.trim() ?? "")?.pathname ?? "");
}

/**
 * Where an item's audio is, without scheme and query.
 *
 * @param attributes - Its enclosure's.
 * @returns Host and path, or undefined when the enclosure is no audio or
 *   video: a show published on video is one too.
 */
function mediaPlace(attributes: ReadonlyMap<string, string>): string | undefined {
  const url = URL.parse(attributes.get("url")?.trim() ?? "");
  if (url === null || (url.protocol !== "https:" && url.protocol !== "http:")) return undefined;
  const type = attributes.get("type")?.trim().toLowerCase() ?? "";
  if (!type.startsWith("audio/") && !AUDIO_PATH.test(url.pathname) && !isVideo(attributes))
    return undefined;
  return `${url.host}${url.pathname}`;
}

/** Elements of the channel or an item whose text is kept. */
const TEXT_ELEMENTS: ReadonlySet<string> = new Set([
  "title",
  "link",
  "description",
  "guid",
  "pubdate",
  "ttl",
  "language",
  "dc:date",
  "content:encoded",
  "sy:updateperiod",
  "sy:updatefrequency",
  "itunes:title",
  "itunes:summary",
  "itunes:duration",
  "itunes:season",
  "itunes:episode",
  "itunes:episodetype",
  "itunes:explicit",
  "itunes:complete",
  "podcast:updatefrequency",
]);

/** The minutes one `sy:updatePeriod` lasts. */
const PERIOD_MINUTES: ReadonlyMap<string, number> = new Map([
  ["hourly", 60],
  ["daily", 1440],
  ["weekly", 10_080],
]);

/** An episode before the show's repeated lines are left out. */
interface DraftEpisode extends Omit<FeedEpisode, "notes" | "written"> {
  /** The lines of its notes. */
  readonly lines: readonly string[];
}

/** Collects the fields of a channel and of each item as it ends. */
class FeedReader implements XmlHandler {
  /** The private artwork read can keep images without changing published episode rows. */
  artwork = false;
  /** The channel's text by element; the first of each name wins. */
  readonly channel = new Map<string, string>();
  /** Whether the document has a channel. */
  found = false;
  /** Whether it says it publishes no more. */
  complete = false;
  /** The recurrence rule it states. */
  rule: string | undefined;
  /** The hub it names, and its own address. */
  links: FeedLinks = {};
  /** The episodes in the document's order. */
  readonly episodes: DraftEpisode[] = [];
  /** The channel's podcast elements by name. */
  readonly tags = new Map<string, FeedTag[]>();
  /** Names of the open elements, outermost first. */
  readonly #path: string[] = [];
  /** The text of the item being read. */
  #item: Map<string, string> | undefined;
  /** Its podcast elements by name. */
  #itemTags = new Map<string, FeedTag[]>();
  /** Where that item's audio is. */
  #media: string | undefined;
  /** Whether that item can be watched. */
  #video = false;
  /** The live item being read: what it says of its times, and how deep it is. */
  #live: { readonly attributes: ReadonlyMap<string, string>; readonly depth: number } | undefined;
  /** The element whose text is being kept. */
  #kept:
    | {
        /** How many elements were open with it. */
        depth: number;
        /** Its name. */
        name: string;
        /** Its text so far. */
        text: string;
        /** Its attributes, when it is one of TAG_ELEMENTS. */
        attributes?: ReadonlyMap<string, string>;
      }
    | undefined;

  /**
   * An element opens.
   *
   * @param name - Its name.
   * @param attributes - Its attributes.
   */
  open(name: string, attributes: ReadonlyMap<string, string>): void {
    const parent = this.#path.at(-1);
    this.#path.push(name);
    const depth = this.#path.length;
    if (this.#kept !== undefined) {
      // HTML written without escaping it: its lines stay apart.
      if (LINE_TAG.test(name)) this.text("\n");
      return;
    }
    if (name === "channel" && depth <= 2) {
      this.found = true;
    } else if (name === "item" && this.#item === undefined && this.found) {
      this.#item = new Map();
      this.#itemTags = new Map();
      this.#media = undefined;
      this.#video = false;
    } else if (name === "podcast:liveitem" && parent === "channel" && this.#item === undefined) {
      // It is written like an item, of which its title is kept.
      this.#live = { attributes, depth };
      this.#item = new Map();
      this.#itemTags = new Map();
    } else if (name === "podcast:remoteitem") {
      if (parent !== undefined && LINK_ELEMENTS.has(parent) && this.#item === undefined)
        this.#tag(parent, { attributes, text: "" });
    } else if (this.#live !== undefined) {
      if (depth === this.#live.depth + 1 && name === "title")
        this.#kept = { depth, name, text: "" };
    } else if (
      this.artwork &&
      name === "url" &&
      parent === "image" &&
      this.#path.at(-3) === "channel" &&
      depth <= 4 &&
      !this.#item
    ) {
      this.#kept = { depth, name: "rss:image", text: "" };
    } else if (parent !== "item" && parent !== "channel") {
      return;
    } else if (parent === "channel" && (this.#item || depth > 3)) {
      // A nested channel must not supply display facts for the listed show.
      return;
    } else if (parent === "channel" && (name === "itunes:author" || name === "dc:creator")) {
      this.#kept = { depth, name, text: "" };
    } else if (this.artwork && (name === "itunes:image" || name === "media:thumbnail")) {
      if (parent === "item" && (this.#path.at(-3) !== "channel" || depth > 4)) return;
      const target = parent === "item" ? this.#item : this.channel;
      const image = podcastCover(attributes.get(name === "itunes:image" ? "href" : "url")?.trim());
      if (target && image && !target.has(name)) target.set(name, image);
    } else if (parent === "channel" && attributes.has("rel") && /^(?:atom:)?link$/.test(name)) {
      // Without a prefix it is Atom's too: RSS has no such attribute.
      const { href } = URL.parse(attributes.get("href")?.trim() ?? "") ?? {};
      this.links = withLink(this.links, attributes.get("rel") ?? "", href);
    } else if (name === "enclosure") {
      if (this.#item !== undefined && this.#media === undefined) {
        this.#media = mediaPlace(attributes);
        this.#video ||= this.#media !== undefined && isVideo(attributes);
      }
    } else if (name === "podcast:alternateenclosure") {
      this.#video ||= this.#item !== undefined && isVideo(attributes);
    } else if (TAG_ELEMENTS.has(name)) {
      this.#kept = { depth, name, text: "", attributes };
    } else if (TEXT_ELEMENTS.has(name)) {
      this.#kept = { depth, name, text: "" };
      if (name === "podcast:updatefrequency" && this.#item === undefined) {
        this.rule ??= attributes.get("rrule")?.trim().slice(0, 256);
        this.complete ||= says(attributes.get("complete"));
      }
    }
  }

  /**
   * Keeps a podcast element of the item being read, or else of the channel.
   *
   * @param name - Its name with the prefix.
   * @param tag - The element.
   */
  #tag(name: string, tag: FeedTag): void {
    const tags = this.#item === undefined ? this.tags : this.#itemTags;
    const own = name.slice("podcast:".length);
    const held = tags.get(own);
    if (held === undefined) tags.set(own, [tag]);
    else if (held.length < MAX_TAGS) held.push(tag);
  }

  /**
   * Text of the innermost open element.
   *
   * @param text - The text.
   */
  text(text: string): void {
    if (this.#kept !== undefined && this.#kept.text.length < MAX_RAW_NOTES) this.#kept.text += text;
  }

  /**
   * The innermost open element closes.
   *
   * @param unfinished - Whether the document ends inside it.
   */
  close(unfinished: boolean): void {
    const depth = this.#path.length;
    const name = this.#path.pop();
    const kept = this.#kept;
    if (kept !== undefined) {
      if (kept.depth !== depth) return;
      this.#kept = undefined;
      if (kept.attributes !== undefined) {
        this.#tag(kept.name, { attributes: kept.attributes, text: kept.text });
        return;
      }
      const into = this.#item ?? this.channel;
      if (
        unfinished &&
        this.artwork &&
        !this.#item &&
        kept.name !== "title" &&
        kept.name !== "itunes:title"
      )
        return;
      if (!into.has(kept.name) && kept.text.trim() !== "") {
        into.set(kept.name, kept.text.slice(0, MAX_RAW_NOTES));
      }
      return;
    }
    if (this.#live?.depth === depth) {
      const tag = { attributes: this.#live.attributes, text: this.#item?.get("title") ?? "" };
      this.#live = this.#item = undefined;
      // Hosts leave those that are over in the feed; they must not crowd out the next.
      if (!unfinished && !isOver(tag)) this.#tag("podcast:liveitem", tag);
      return;
    }
    if (
      name !== "item" ||
      this.#live !== undefined ||
      this.#item === undefined ||
      this.#path.includes("item")
    )
      return;
    // An episode cut short would replace what is known of it with less.
    if (!unfinished && this.#media !== undefined && this.episodes.length < MAX_FEED_EPISODES)
      this.episodes.push({
        ...episodeOf(this.#item, this.#itemTags, this.#media),
        ...(this.#video ? { video: true } : {}),
      });
    this.#item = undefined;
  }
}

/**
 * An item as an episode.
 *
 * @param text - Its text by element.
 * @param elements - Its podcast elements.
 * @param media - Where its audio is.
 * @returns The episode.
 */
function episodeOf(
  text: ReadonlyMap<string, string>,
  elements: FeedTags,
  media: string,
): DraftEpisode {
  const kind = text.get("itunes:episodetype")?.trim().toLowerCase();
  const at = dateSeconds(text.get("pubdate")) ?? dateSeconds(text.get("dc:date"));
  const seconds = durationSeconds(text.get("itunes:duration"));
  const season = count(text.get("itunes:season")) ?? count(elements.get("season")?.[0]?.text);
  const number = count(text.get("itunes:episode")) ?? count(elements.get("episode")?.[0]?.text);
  const page = openAddress(text.get("link"));
  const cover = text.get("itunes:image") ?? text.get("media:thumbnail");
  const tags = episodeTags(elements);
  return {
    guid: line(text.get("guid")) || line(media),
    title: line(text.get("title")) || line(text.get("itunes:title")),
    lines: textLines(
      text.get("content:encoded") ?? text.get("description") ?? text.get("itunes:summary") ?? "",
    ),
    ...(at === undefined ? {} : { at }),
    ...(seconds === undefined ? {} : { seconds }),
    ...(season === undefined ? {} : { season }),
    ...(number === undefined ? {} : { number }),
    kind: kind === "trailer" || kind === "bonus" ? kind : "full",
    ...(page === undefined ? {} : { page }),
    ...(cover ? { cover } : {}),
    explicit: says(text.get("itunes:explicit")),
    ...(Object.keys(tags).length === 0 ? {} : { tags }),
  };
}

/**
 * Episodes newest first, each id once. One without a date keeps its place
 * after the one before it in the feed.
 *
 * @param episodes - The episodes in the feed's order.
 * @returns The episodes.
 */
function newestFirst(episodes: readonly DraftEpisode[]): DraftEpisode[] {
  const seen = new Set<string>();
  const placed: { episode: DraftEpisode; at: number }[] = [];
  let last = Number.MAX_SAFE_INTEGER;
  for (const episode of episodes) {
    if (seen.has(episode.guid)) continue;
    seen.add(episode.guid);
    last = episode.at ?? last;
    placed.push({ episode, at: last });
  }
  return placed.sort((a, b) => b.at - a.at).map(({ episode }) => episode);
}

/**
 * Reads a podcast feed.
 *
 * @param xml - The document; one cut short is read up to its end.
 * @param artwork - Retain channel display text and allowlisted covers on private reads.
 * @returns The feed, or undefined when the document is no channel with a title.
 */
export function parseFeed(xml: string, artwork = false): Feed | undefined {
  const reader = new FeedReader();
  reader.artwork = artwork;
  readXml(xml, NAMESPACES, reader);
  const { channel, rule } = reader;
  const title = line(channel.get("title")) || line(channel.get("itunes:title"));
  if (!reader.found || title === "") return undefined;
  const language = line(channel.get("language"));
  const author = artwork ? line(channel.get("itunes:author") ?? channel.get("dc:creator")) : "";
  const website = artwork ? podcastWebsite(openAddress(channel.get("link"))) : undefined;
  const description = artwork
    ? line(textLines(channel.get("description") ?? channel.get("itunes:summary") ?? "").join(" "))
    : "";
  const cover =
    channel.get("itunes:image") ??
    channel.get("media:thumbnail") ??
    podcastCover(channel.get("rss:image")?.trim());
  const period = PERIOD_MINUTES.get(channel.get("sy:updateperiod")?.trim().toLowerCase() ?? "");
  const often = count(channel.get("sy:updatefrequency")) ?? 1;
  const ttl =
    count(channel.get("ttl")) ?? (period === undefined ? undefined : Math.ceil(period / often));
  const drafts = newestFirst(reader.episodes);
  const notes = ownNotes(drafts.map(({ lines }) => lines));
  return {
    title,
    ...(website ? { website } : {}),
    ...(author ? { author } : {}),
    ...(description ? { description } : {}),
    ...(cover ? { cover } : {}),
    ...(language === "" ? {} : { language }),
    ended: reader.complete || says(channel.get("itunes:complete")),
    ...(ttl === undefined ? {} : { ttl }),
    ...(rule === undefined ? {} : { rule }),
    links: reader.links,
    tags: showTags(reader.tags),
    episodes: drafts.map(({ lines, ...episode }, i) => ({
      ...episode,
      notes: notes[i] ?? "",
      written: lines.join("\n"),
    })),
  };
}
