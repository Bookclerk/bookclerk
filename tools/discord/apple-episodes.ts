// A directory fallback for shows without an indexed episode page. No feed
// links, media URLs, cookies, private identifiers or search strings cross here.
import { episodeId } from "../catalog/podcast-id.ts";
import { isObject } from "./library-key.ts";
import { boundedBody } from "./public-media.ts";
import { oneLine } from "./render-parts.ts";

/** Public fields shared with the catalog's episode renderer. */
interface AppleEpisode {
  /** Set only after a unique match with a catalog selection from this show. */
  readonly catalogId?: string;
  /** A decimal track id in a namespace distinct from indexed episodes. */
  readonly id: string;
  /** A single line of plain text for the selector. */
  readonly title: string;
  /** Publication time in Unix seconds. */
  readonly at?: number;
  /** Running time in whole seconds. */
  readonly seconds?: number;
  /** A short, address-free excerpt from the publisher's description. */
  readonly notes?: string;
  /** True only when Apple marks the episode explicit. */
  readonly explicit?: boolean;
  /** Public HTTPS page built from the two validated ids. */
  readonly page: string;
}

/** A fallback menu is a single page. Bound the decoded JSON independently of row count. */
const MENU = { limit: 10, bytes: 192 * 1024 };
/** One cacheable show lookup covers the 32-item feed menu plus newer publications. */
const SELECTION = { limit: 50, bytes: 384 * 1024 };

/** Both show and track ids must fit the bot's 15-digit component grammar. */
function validId(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value > 0 &&
    value <= 999_999_999_999_999
  );
}

/** Keep plain words, discarding markup, addresses, mentions and query parameters. */
function label(value: unknown, max: number): string {
  if (typeof value !== "string") return "";
  const text = value
    .slice(0, max * 5)
    .replace(/<[^<>]{0,512}>/gu, " ")
    // One pass only. Text produced by a replacement never becomes another entity.
    .replace(/&(?:#x?[a-f0-9]+|[a-z]+);/giu, (entity) => {
      switch (entity.toLowerCase()) {
        case "&amp;":
          return "&";
        case "&apos;":
        case "&#39;":
          return "'";
        case "&quot;":
          return '"';
        default:
          return " ";
      }
    });
  return oneLine(
    text
      .split(/[\s\p{Cc}\p{Cf}\p{Cs}]+/u)
      .filter((word) => !/[@<>=]|\/\/|www\.|\.[a-z]{2,}\b|\/private\/|%40/iu.test(word))
      .join(" "),
    max,
  );
}

/** Stop at a sponsor or subscription section when the publisher labels it. */
function excerpt(value: unknown): string {
  if (typeof value !== "string") return "";
  const [about] = value
    .slice(0, 2000)
    .split(
      /\n\s*(?:sponsors|support for this show|follow the show:|learn more about your ad choices)/iu,
      1,
    );
  return label(about, 400);
}

/** Apple's UTC instant must describe a real date and fit the renderer's range. */
function release(value: unknown): number | undefined {
  if (typeof value !== "string" || !/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/u.test(value))
    return undefined;
  const ms = Date.parse(value);
  if (!(ms > 0 && ms <= 9_999_999_999_000)) return undefined;
  return new Date(ms).toISOString() === value.slice(0, -1) + ".000Z" ? ms / 1000 : undefined;
}

/**
 * Project only matching episode rows. Ignore every link in the response.
 *
 * @param apple - Apple show number from the public catalog.
 * @param text - UTF-8 JSON from the directory lookup.
 * @returns One page of unique episodes, newest first, or an empty page on failure.
 */
export function parseAppleEpisodes(apple: number, text: string): readonly AppleEpisode[] {
  return tracks(apple, text);
}

/** Unpublished comparison fields retained only while choosing a track. */
interface TrackIdentity {
  /** A normalized RSS identifier. Never transmitted to the catalog or Discord. */
  readonly guid?: string;
  /** The display title and duration are both exact and unabridged. */
  readonly exact: boolean;
}

/** Retain comparison data only for the optional, request-local match. */
function tracks(
  apple: number,
  text: string,
  identities?: Map<string, TrackIdentity>,
): readonly AppleEpisode[] {
  const { limit, bytes } = identities ? SELECTION : MENU;
  if (!validId(apple) || text.length > bytes) return [];
  let reply: unknown;
  try {
    reply = JSON.parse(text);
  } catch {
    return [];
  }
  if (!isObject(reply)) return [];
  const rows = reply["results"];
  if (!Array.isArray(rows) || rows.length > limit + 1 || reply["resultCount"] !== rows.length)
    return [];
  const episodes = new Map<number, AppleEpisode>();
  for (const row of rows) {
    if (
      !isObject(row) ||
      row["collectionId"] !== apple ||
      row["wrapperType"] !== "podcastEpisode" ||
      row["kind"] !== "podcast-episode"
    )
      continue;
    const track = row["trackId"];
    if (!validId(track)) continue;
    const id = "a-" + track;
    if (episodes.has(track)) {
      identities?.delete(id);
      continue;
    }
    const title = label(row["trackName"], 180);
    // The menu needs a display title. During selection, even a hidden row
    // can duplicate a track number or claim the requested GUID.
    if (!title && !identities) continue;
    const at = release(row["releaseDate"]);
    const ms = row["trackTimeMillis"];
    const seconds = validId(ms) && ms <= 9_999_999_000 ? Math.ceil(ms / 1000) : undefined;
    // Selection matching needs no description text from Apple.
    const notes = identities
      ? undefined
      : excerpt(row["description"]) || excerpt(row["shortDescription"]);
    const explicit =
      row["contentAdvisoryRating"] === "Explicit" || row["trackExplicitness"] === "explicit";
    const guid = row["episodeGuid"];
    identities?.set(id, {
      ...(typeof guid === "string" && guid.length <= 500 && guid.trim()
        ? { guid: guid.replace(/[\p{Cc}\s]+/gu, " ").trim() }
        : {}),
      exact:
        !!title && row["trackName"] === title && seconds !== undefined && ms === seconds * 1000,
    });
    episodes.set(track, {
      id,
      title,
      ...(at ? { at } : {}),
      ...(seconds ? { seconds } : {}),
      ...(notes ? { notes } : {}),
      ...(explicit ? { explicit } : {}),
      page: "https://podcasts.apple.com/podcast/id" + apple + "?i=" + track,
    });
  }
  return [...episodes.values()].sort((a, b) => (b.at ?? 0) - (a.at ?? 0)).slice(0, limit);
}

/**
 * Resolve only an exact, unique track in the listed Apple collection.
 * The feed's opaque GUID never enters a message, component, URL or log.
 */
export async function matchedEpisode(
  apple: number,
  text: string,
  selected: string,
  facts?: Readonly<Record<string, unknown>>,
): Promise<readonly AppleEpisode[]> {
  if (!/^[a-f0-9]{16}$/.test(selected)) return [];
  const identities = new Map<string, TrackIdentity>();
  const episodes = tracks(apple, text, identities);
  // Duplicate track numbers or a truncated page cannot prove uniqueness.
  if (identities.size !== episodes.length) return [];
  const ids = await Promise.all(
    episodes.map(async (item) => {
      const guid = identities.get(item.id)?.guid;
      return guid && (await episodeId(guid)) === selected ? item : undefined;
    }),
  );
  let matches = ids.filter((item) => item !== undefined);
  if (!matches.length && facts?.["id"] === selected) {
    // Some directories republish a show with different GUIDs. Require the
    // exact collection, full title, release second and duration. A leading
    // "184: " may be the feed's explicit episode number, never a guess.
    const name = facts["title"];
    const number = facts["number"];
    const prefix = validId(number) ? String(number) + ": " : undefined;
    if (
      typeof name !== "string" ||
      !name ||
      name.length >= 180 ||
      !validId(facts["at"]) ||
      !validId(facts["seconds"])
    )
      return [];
    matches = episodes.filter(
      (item) =>
        identities.get(item.id)?.exact &&
        item.at === facts["at"] &&
        item.seconds === facts["seconds"] &&
        (item.title === name || (prefix !== undefined && prefix + item.title === name)),
    );
  }
  const [track] = matches;
  // Check displayability last. A hidden GUID match must also prevent a
  // different track from winning on title, publication time and duration.
  return track?.title && matches.length === 1 ? [{ ...track, catalogId: selected }] : [];
}

/**
 * Fetch one public page, using only a catalog-provided Apple Podcasts show id.
 *
 * @param apple - Public numeric show identifier.
 * @param selected - Optional catalog episode ID, compared locally and never sent to Apple.
 * @param facts - Public facts for the same selection, used only for local matching.
 * @returns A public episode page, or no episodes if the directory is unavailable.
 */
export async function recentEpisodes(
  apple: number,
  selected?: string,
  facts?: Readonly<Record<string, unknown>>,
): Promise<readonly AppleEpisode[]> {
  if (!validId(apple) || (selected !== undefined && !/^[a-f0-9]{16}$/.test(selected))) return [];
  const { limit, bytes } = selected === undefined ? MENU : SELECTION;
  const url =
    "https://itunes.apple.com/lookup?id=" +
    apple +
    "&entity=podcastEpisode&limit=" +
    limit +
    "&country=us";
  try {
    const response = await fetch(url, {
      // Workers reject redirect: "error" at this compatibility date. Inspect
      // the first response ourselves and only accept a 200 from this origin.
      redirect: "manual",
      signal: AbortSignal.timeout(1800),
      cf: { cacheEverything: true, cacheTtlByStatus: { "200": 600, "300-599": 0 } },
    });
    if (response.status !== 200) {
      await response.body?.cancel();
      return [];
    }
    const body = await boundedBody(response, bytes);
    if (!body) return [];
    const text = new TextDecoder("utf-8", { fatal: true }).decode(body);
    return selected === undefined
      ? parseAppleEpisodes(apple, text)
      : await matchedEpisode(apple, text, selected, facts);
  } catch {
    return [];
  }
}
