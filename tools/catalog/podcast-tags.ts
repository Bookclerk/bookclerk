// What a podcast's feed says in Podcasting 2.0 tags
// (docs/adr/global-catalog.md#podcasting-20-tags).
//
// The tags (https://podcasting2.org/docs/podcast-namespace) name the people
// of a show and of an episode, the places it is about, its transcripts and
// chapters, the shows it recommends and more, where notes only mention
// them. Each is written by hand or by a hosting service, so a tag that
// makes no sense is left out and the others stay. Sans-IO: elements in,
// facts out.

import { cleanLine, count, dateSeconds, MAX_SECONDS, openAddress, says } from "./feed-values.ts";

/** Longest name or title kept of a tag, in characters; the namespace allows no more. */
export const MAX_TAG_TEXT = 128;

/** Most elements of one name kept for a show or an episode. */
export const MAX_TAGS = 50;

/** One element of the podcast namespace. */
export interface FeedTag {
  /** Its attributes by lower-case name. */
  readonly attributes: ReadonlyMap<string, string>;
  /** The text in it. */
  readonly text: string;
}

/** The elements of a show or an episode, by name without the prefix, in the feed's order. */
export type FeedTags = ReadonlyMap<string, readonly FeedTag[]>;

/** What a feed can hold besides a podcast's episodes. */
export const MEDIUMS = [
  "podcast",
  "music",
  "video",
  "film",
  "audiobook",
  "newsletter",
  "blog",
  "publisher",
  "course",
  "mixed",
] as const;

/** What a feed holds. */
export type Medium = (typeof MEDIUMS)[number];

/** Someone who takes part. */
export interface FeedPerson {
  /** Their name, as the feed writes it. */
  readonly name: string;
  /** What they do, in lower case: `host` unless the feed says another. */
  readonly role: string;
  /** The part of the work that belongs to, in lower case: `cast` unless the feed says another. */
  readonly group: string;
  /** A page about them. */
  readonly page?: string;
}

/** A place. */
export interface FeedPlace {
  /** Its name. */
  readonly name: string;
  /** Whether the recording was made there; otherwise it is what the content is about. */
  readonly made: boolean;
  /** Latitude and longitude in degrees. */
  readonly at?: readonly [latitude: number, longitude: number];
  /** Its OpenStreetMap object: `N`, `W` or `R` and a number. */
  readonly osm?: string;
  /** Its country's ISO 3166-1 code in capitals. */
  readonly country?: string;
}

/** Terms the audio may be used under. */
export interface FeedLicense {
  /** Its name, such as `cc-by-4.0`; a known license's is in lower case. */
  readonly name: string;
  /** Its text's address. */
  readonly page?: string;
}

/** A way to support the show or episode. */
export interface FeedFunding {
  /** Its address. */
  readonly page: string;
  /** What to call it; empty when the feed gives no name. */
  readonly title: string;
}

/** Another feed one points to. */
export interface FeedLink {
  /** Its podcast GUID in lower case. */
  readonly guid?: string;
  /** Its address. */
  readonly feed?: string;
  /** Its title. */
  readonly title?: string;
}

/** A trailer of the show; its audio's address is in the feed. */
export interface FeedTrailer {
  /** Its title. */
  readonly title: string;
  /** When it came out, seconds since the Unix epoch. */
  readonly at?: number;
  /** The season it is for. */
  readonly season?: number;
}

/** A live broadcast that is announced or under way. */
export interface FeedLive {
  /** Its title. */
  readonly title: string;
  /** Whether it is on now; otherwise it is still to come. */
  readonly on: boolean;
  /** When it starts, seconds since the Unix epoch. */
  readonly start: number;
  /** When it is planned to end. */
  readonly end?: number;
}

/** A transcript of an episode. */
export interface FeedTranscript {
  /** Its address. */
  readonly page: string;
  /** Its media type in lower case, without parameters. */
  readonly type: string;
  /** Its language tag, when it is not the show's. */
  readonly language?: string;
  /** Whether it is captions, with times. */
  readonly captions?: true;
}

/** A part of an episode its maker points out. */
export interface FeedSoundbite {
  /** Where it starts, in seconds. */
  readonly start: number;
  /** How long it is, in seconds. */
  readonly seconds: number;
  /** Its title. */
  readonly title?: string;
}

/** What a show and an episode can both say. */
interface SharedTags {
  /** The people in it. An episode's replace the show's. */
  readonly people?: readonly FeedPerson[];
  /** The places it is about or was made in. */
  readonly places?: readonly FeedPlace[];
  /** Terms its audio may be used under. */
  readonly license?: FeedLicense;
  /** Ways to support it. */
  readonly funding?: readonly FeedFunding[];
  /** Whether it says it was made with generated content; absent when it does not say. */
  readonly generated?: boolean;
}

/** What a show's tags say. */
export interface ShowTags extends SharedTags {
  /** Its podcast GUID in lower case. */
  readonly guid?: string;
  /** What its feed holds; absent for a podcast. */
  readonly medium?: Exclude<Medium, "podcast">;
  /** Whether the feed only lists items of other feeds. */
  readonly list?: true;
  /** The shows it recommends. */
  readonly recommends?: readonly FeedLink[];
  /** Its publisher's feed. */
  readonly publisher?: FeedLink;
  /** Its trailers. */
  readonly trailers?: readonly FeedTrailer[];
  /** Its live broadcasts, now and to come. */
  readonly live?: readonly FeedLive[];
}

/** What an episode's tags say. */
export interface EpisodeTags extends SharedTags {
  /** Its season's name. */
  readonly seasonName?: string;
  /** What to show for its number, such as `Ch.3`. */
  readonly numberName?: string;
  /** Its transcripts, one for each format and language. */
  readonly transcripts?: readonly FeedTranscript[];
  /** Address of its chapters file. */
  readonly chapters?: string;
  /** The parts its maker points out. */
  readonly soundbites?: readonly FeedSoundbite[];
}

/** Elements a show or an episode is read from. */
export const TAG_ELEMENTS: ReadonlySet<string> = new Set([
  "podcast:guid",
  "podcast:medium",
  "podcast:person",
  "podcast:location",
  "podcast:license",
  "podcast:funding",
  "podcast:txt",
  "podcast:trailer",
  "podcast:season",
  "podcast:episode",
  "podcast:transcript",
  "podcast:chapters",
  "podcast:soundbite",
]);

/** Elements of a show whose `podcast:remoteItem` elements are read. */
export const LINK_ELEMENTS: ReadonlySet<string> = new Set(["podcast:podroll", "podcast:publisher"]);

/**
 * A tag's text or attribute on one line.
 *
 * @param raw - Untrusted text.
 * @returns It, cut to MAX_TAG_TEXT; undefined when it is empty.
 */
function short(raw: string | undefined): string | undefined {
  const text = cleanLine(raw, MAX_TAG_TEXT);
  return text === "" ? undefined : text;
}

/**
 * The facts of each element of one name that makes sense, each once.
 *
 * @param tags - The elements.
 * @param name - The name.
 * @param read - Reads one; undefined leaves it out.
 * @returns The facts, or undefined when there are none.
 */
function all<T>(
  tags: FeedTags,
  name: string,
  read: (tag: FeedTag) => T | undefined,
): readonly T[] | undefined {
  const seen = new Map<string, T>();
  for (const tag of tags.get(name) ?? []) {
    const fact = read(tag);
    if (fact !== undefined) seen.set(JSON.stringify(fact), fact);
  }
  return seen.size === 0 ? undefined : [...seen.values()];
}

/**
 * Reads a `podcast:person`.
 *
 * @param tag - The element.
 * @returns The person, or undefined without a name.
 */
function personOf({ text, attributes }: FeedTag): FeedPerson | undefined {
  const name = short(text);
  const page = openAddress(attributes.get("href"));
  if (name === undefined) return undefined;
  return {
    name,
    role: short(attributes.get("role"))?.toLowerCase() ?? "host",
    group: short(attributes.get("group"))?.toLowerCase() ?? "cast",
    ...(page === undefined ? {} : { page }),
  };
}

/** A place in a `geo:` address (RFC 5870): latitude and longitude in decimal degrees. */
const GEO = /^geo:\s*(-?\d{1,2}(?:\.\d{1,15})?),\s*(-?\d{1,3}(?:\.\d{1,15})?)(?:[,;]|$)/i;

/**
 * Reads a `podcast:location`.
 *
 * @param tag - The element.
 * @returns The place, or undefined without a name.
 */
function placeOf({ text, attributes }: FeedTag): FeedPlace | undefined {
  const name = short(text);
  if (name === undefined) return undefined;
  const [, latitude, longitude] = GEO.exec(attributes.get("geo")?.trim() ?? "") ?? [];
  const at = [Number(latitude), Number(longitude)] as const;
  // Forms without a place filled in send 0,0, in the sea.
  const known = Math.abs(at[0]) <= 90 && Math.abs(at[1]) <= 180 && (at[0] !== 0 || at[1] !== 0);
  const osm = /^\s*([NWR])(\d{1,15})(?:#\d+)?\s*$/i.exec(attributes.get("osm") ?? "");
  const country = /^\s*([a-z]{2})\s*$/i.exec(attributes.get("country") ?? "")?.[1];
  return {
    name,
    made: attributes.get("rel")?.trim().toLowerCase() === "creator",
    ...(known ? { at } : {}),
    ...(osm === null ? {} : { osm: `${osm[1]?.toUpperCase()}${osm[2]}` }),
    ...(country === undefined ? {} : { country: country.toUpperCase() }),
  };
}

/**
 * Reads a `podcast:license`.
 *
 * @param tag - The element.
 * @returns The license, or undefined without a name.
 */
function licenseOf({ text, attributes }: FeedTag): FeedLicense | undefined {
  const name = short(text);
  if (name === undefined) return undefined;
  const page = openAddress(attributes.get("url"));
  return {
    // Custom names have an address and keep their spelling.
    name: page === undefined || /^cc[-0]/i.test(name) ? name.toLowerCase() : name,
    ...(page === undefined ? {} : { page }),
  };
}

/**
 * Reads a `podcast:funding`.
 *
 * @param tag - The element.
 * @returns The way to support, or undefined without an address.
 */
function fundingOf({ text, attributes }: FeedTag): FeedFunding | undefined {
  const page = openAddress(attributes.get("url"));
  return page === undefined ? undefined : { page, title: short(text) ?? "" };
}

/** A podcast GUID: a UUID. */
const GUID = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

/**
 * Reads a podcast GUID.
 *
 * @param raw - Untrusted text.
 * @returns It in lower case, or undefined when it is no UUID.
 */
function guidOf(raw: string | undefined): string | undefined {
  const guid = raw?.trim().toLowerCase() ?? "";
  return GUID.test(guid) ? guid : undefined;
}

/**
 * Reads a `podcast:remoteItem` that points to a feed.
 *
 * @param tag - The element.
 * @returns The feed, or undefined without a GUID or an address.
 */
function linkOf({ attributes }: FeedTag): FeedLink | undefined {
  const guid = guidOf(attributes.get("feedguid"));
  const feed = openAddress(attributes.get("feedurl"));
  const title = short(attributes.get("title"));
  if (guid === undefined && feed === undefined) return undefined;
  return {
    ...(guid === undefined ? {} : { guid }),
    ...(feed === undefined ? {} : { feed }),
    ...(title === undefined ? {} : { title }),
  };
}

/**
 * Reads a `podcast:trailer`.
 *
 * @param tag - The element.
 * @returns The trailer, or undefined without a title.
 */
function trailerOf({ text, attributes }: FeedTag): FeedTrailer | undefined {
  const title = short(text);
  if (title === undefined) return undefined;
  const at = dateSeconds(attributes.get("pubdate"));
  const season = count(attributes.get("season"));
  return {
    title,
    ...(at === undefined ? {} : { at }),
    ...(season === undefined ? {} : { season }),
  };
}

/**
 * Whether a `podcast:liveItem` is neither to come nor on.
 *
 * @param tag - The element.
 * @returns True when it has ended, or does not say.
 */
export function isOver({ attributes }: FeedTag): boolean {
  return !/^\s*(?:pending|live)\s*$/i.test(attributes.get("status") ?? "");
}

/**
 * Reads a `podcast:liveItem`.
 *
 * @param tag - The element, with its title as the text.
 * @returns The broadcast, or undefined without a title and a start.
 */
function liveOf(tag: FeedTag): FeedLive | undefined {
  const title = short(tag.text);
  const start = dateSeconds(tag.attributes.get("start"));
  const end = dateSeconds(tag.attributes.get("end"));
  if (title === undefined || start === undefined || isOver(tag)) return undefined;
  const on = tag.attributes.get("status")?.trim().toLowerCase() === "live";
  return { title, on, start, ...(end === undefined || end < start ? {} : { end }) };
}

/**
 * Reads a `podcast:transcript`.
 *
 * @param tag - The element.
 * @returns The transcript, or undefined without an address and a media type.
 */
function transcriptOf({ attributes }: FeedTag): FeedTranscript | undefined {
  const page = openAddress(attributes.get("url"));
  const type = /^\s*([a-z]+\/[\w.+-]{1,64})\s*(?:;|$)/i.exec(attributes.get("type") ?? "")?.[1];
  if (page === undefined || type === undefined) return undefined;
  const language = /^\s*([a-z]{2,3}(?:[-_][a-z0-9]{2,8}){0,3})\s*$/i.exec(
    attributes.get("language") ?? "",
  )?.[1];
  return {
    page,
    type: type.toLowerCase(),
    ...(language === undefined ? {} : { language: language.replaceAll("_", "-") }),
    ...(attributes.get("rel")?.trim().toLowerCase() === "captions" ? { captions: true } : {}),
  };
}

/**
 * Reads a time inside an episode.
 *
 * @param raw - Untrusted text: seconds, with or without decimals.
 * @returns Seconds to the millisecond, or undefined.
 */
function offset(raw: string | undefined): number | undefined {
  if (!/^\s*\d{1,7}(?:\.\d{1,20})?\s*$/.test(raw ?? "")) return undefined;
  const seconds = Math.round(Number(raw) * 1000) / 1000;
  return seconds <= MAX_SECONDS ? seconds : undefined;
}

/**
 * Reads a `podcast:soundbite`.
 *
 * @param tag - The element.
 * @returns The part, or undefined without a start and a length.
 */
function soundbiteOf({ text, attributes }: FeedTag): FeedSoundbite | undefined {
  const start = offset(attributes.get("starttime"));
  const seconds = offset(attributes.get("duration"));
  if (start === undefined || seconds === undefined || seconds === 0) return undefined;
  const title = short(text);
  return { start, seconds, ...(title === undefined ? {} : { title }) };
}

/**
 * Reads what a show and an episode can both say.
 *
 * @param tags - The elements.
 * @returns The facts.
 */
function sharedTags(tags: FeedTags): SharedTags {
  const people = all(tags, "person", personOf);
  const places = all(tags, "location", placeOf);
  const license = all(tags, "license", licenseOf)?.[0];
  const funding = all(tags, "funding", fundingOf);
  const disclosed = tags
    .get("txt")
    ?.find(({ attributes }) => attributes.get("purpose")?.trim().toLowerCase() === "ai-content");
  const answers = disclosed !== undefined && /^\s*(?:true|yes|false|no)\s*$/i.test(disclosed.text);
  return {
    ...(people === undefined ? {} : { people }),
    ...(places === undefined ? {} : { places }),
    ...(license === undefined ? {} : { license }),
    ...(funding === undefined ? {} : { funding }),
    ...(answers ? { generated: says(disclosed.text) } : {}),
  };
}

/**
 * Reads a show's tags.
 *
 * @param tags - The channel's elements; the feeds a podroll and a publisher
 *   hold are under those names.
 * @returns The facts; empty when it has none.
 */
export function showTags(tags: FeedTags): ShowTags {
  const guid = guidOf(tags.get("guid")?.[0]?.text);
  const written = tags.get("medium")?.[0]?.text.trim() ?? "";
  // A list of podcasts is `podcastL`; `mixed` is a list by itself.
  const list = /[a-z]L$/.test(written);
  const medium = MEDIUMS.find(
    (known) => known === written.slice(0, list ? -1 : undefined).toLowerCase(),
  );
  const recommends = all(tags, "podroll", linkOf);
  const publisher = all(tags, "publisher", linkOf)?.[0];
  const trailers = all(tags, "trailer", trailerOf);
  const live = all(tags, "liveitem", liveOf);
  return {
    ...(guid === undefined ? {} : { guid }),
    ...(medium === undefined || medium === "podcast" ? {} : { medium }),
    ...(medium === "mixed" || (medium !== undefined && list) ? { list: true } : {}),
    ...sharedTags(tags),
    ...(recommends === undefined ? {} : { recommends }),
    ...(publisher === undefined ? {} : { publisher }),
    ...(trailers === undefined ? {} : { trailers }),
    ...(live === undefined ? {} : { live }),
  };
}

/**
 * Reads an episode's tags.
 *
 * @param tags - The item's elements.
 * @returns The facts; empty when it has none.
 */
export function episodeTags(tags: FeedTags): EpisodeTags {
  const seasonName = short(tags.get("season")?.[0]?.attributes.get("name"));
  const numberName = short(tags.get("episode")?.[0]?.attributes.get("display"));
  const transcripts = all(tags, "transcript", transcriptOf);
  const chapters = openAddress(tags.get("chapters")?.[0]?.attributes.get("url"));
  const soundbites = all(tags, "soundbite", soundbiteOf);
  return {
    ...(seasonName === undefined ? {} : { seasonName }),
    ...(numberName === undefined ? {} : { numberName }),
    ...sharedTags(tags),
    ...(transcripts === undefined ? {} : { transcripts }),
    ...(chapters === undefined ? {} : { chapters }),
    ...(soundbites === undefined ? {} : { soundbites }),
  };
}

/**
 * An episode's tags as they are compared from one read to the next. Hosts
 * sign some addresses anew at every read, so an address counts without its
 * query.
 *
 * @param tags - The tags.
 * @returns A text that differs when what they say does.
 */
export function comparedTags(tags: EpisodeTags | ShowTags): string {
  return JSON.stringify(tags, (_, value: unknown) =>
    typeof value === "string" && /^https?:\/\//.test(value) ? value.replace(/[?#].*$/, "") : value,
  );
}
