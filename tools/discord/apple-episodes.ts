// A directory fallback for shows without an indexed episode page. No feed
// links, media URLs, cookies, private identifiers or search strings cross here.
import { isObject } from "./library-key.ts";
import { boundedBody } from "./public-media.ts";
import { oneLine } from "./render-parts.ts";

/** Public fields shared with the catalog's episode renderer. */
interface AppleEpisode {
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

/** One menu page, in addition to Apple's optional show row. */
const LIMIT = 10;
/** Cap the JSON even for chunked or decompressed replies. */
const MAX_BYTES = 192 * 1024;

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
  if (!validId(apple) || text.length > MAX_BYTES) return [];
  let reply: unknown;
  try {
    reply = JSON.parse(text);
  } catch {
    return [];
  }
  if (!isObject(reply)) return [];
  const rows = reply["results"];
  if (!Array.isArray(rows) || rows.length > LIMIT + 1 || reply["resultCount"] !== rows.length)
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
    if (!validId(track) || episodes.has(track)) continue;
    const title = label(row["trackName"], 180);
    if (!title) continue;
    const at = release(row["releaseDate"]);
    const ms = row["trackTimeMillis"];
    const seconds = validId(ms) && ms <= 9_999_999_000 ? Math.ceil(ms / 1000) : undefined;
    const notes = excerpt(row["description"]) || excerpt(row["shortDescription"]);
    const explicit =
      row["contentAdvisoryRating"] === "Explicit" || row["trackExplicitness"] === "explicit";
    episodes.set(track, {
      id: "a-" + track,
      title,
      ...(at ? { at } : {}),
      ...(seconds ? { seconds } : {}),
      ...(notes ? { notes } : {}),
      ...(explicit ? { explicit } : {}),
      page: "https://podcasts.apple.com/podcast/id" + apple + "?i=" + track,
    });
  }
  return [...episodes.values()].sort((a, b) => (b.at ?? 0) - (a.at ?? 0)).slice(0, LIMIT);
}

/**
 * Fetch one public page, using only a catalog-provided Apple Podcasts show id.
 *
 * @param apple - Public numeric show identifier.
 * @returns A public episode page, or no episodes if the directory is unavailable.
 */
export async function recentEpisodes(apple: number): Promise<readonly AppleEpisode[]> {
  if (!validId(apple)) return [];
  const url =
    "https://itunes.apple.com/lookup?id=" +
    apple +
    "&entity=podcastEpisode&limit=" +
    LIMIT +
    "&country=us";
  try {
    const response = await fetch(url, {
      redirect: "error",
      signal: AbortSignal.timeout(1800),
      cf: { cacheEverything: true, cacheTtlByStatus: { "200": 600, "300-599": 0 } },
    });
    if (response.status !== 200) {
      await response.body?.cancel();
      return [];
    }
    const body = await boundedBody(response, MAX_BYTES);
    return body
      ? parseAppleEpisodes(apple, new TextDecoder("utf-8", { fatal: true }).decode(body))
      : [];
  } catch {
    return [];
  }
}
