/** Public podcast metadata for the private Worker binding. Feed addresses stay in the catalog. */
import { inTime, type BookReply } from "./book-reads.ts";
import type { FoundEpisodes, FoundPodcasts } from "./episode-search.ts";
import type { PublishedEpisode } from "./feed-check.ts";
import { podcastCover } from "./podcast-cover.ts";
import type { PodcastManifest } from "./podcast-files.ts";
import { podcastWorkId } from "./podcast-records.ts";
import { recordKey } from "./records.ts";
import { decodeShowEpisodes, episodesPage, readShowEpisodes } from "./show-episodes.ts";
import { readRecord, type FooterCache } from "./storage.ts";
import type { Deps } from "./worker.ts";
import { plainDescription } from "./work-texts.ts";

/** Missing means the selected item is absent from this snapshot. */
export type PodcastReply<T> = BookReply<T> | { ok: false; reason: "missing" };

/** Search hits retain their order and identifiers even when a preview is unavailable. */
export type PodcastHits = (FoundEpisodes | FoundPodcasts) & {
  /** Display metadata for the first three hits, matched by show and, when present, episode id. */
  previews?: PodcastCard[];
};

/** Only public listing information crosses the service boundary. */
export interface PodcastCard {
  /** The show's number on Podcast Index. */
  show: number;
  /** Public listing title. */
  title: string;
  /** Producer's byline. */
  author?: string;
  /** Public directory blurb. */
  description?: string;
  /** An image from a recognized podcast cover host, with all parameters removed. */
  cover?: string;
  /** Apple Podcasts show number. */
  apple?: number;
  /** Public categories. */
  categories: string[];
  /** Published language code. */
  language?: string;
  /** Whether marked explicit. */
  explicit: boolean;
  /** Episodes in this snapshot, absent when there is no page for this show. */
  total?: number;
  /** Newest first, absent for a specific episode. */
  episodes?: EpisodeCard[];
  /** Last id to use to get the next page. */
  next?: string;
  /** The selected public episode. */
  selected?: EpisodeCard;
}

/** A fixed, affirmative list of episode facts. Never send raw tags, media or transcripts. */
type EpisodeCard = Pick<
  PublishedEpisode,
  "id" | "title" | "at" | "seconds" | "season" | "number" | "explicit" | "notes" | "page" | "cover"
>;

/** A detail selection or page cursor is a complete id, never a path. */
const EPISODE = /^[a-f0-9]{16}$/;
/** A deployment pin or a verified slice digest. */
const SHA = /^[a-f0-9]{64}$/;
/** Episode pages on known directories without tracking parameters. */
const DIRECT =
  /^https:\/\/(?:open\.spotify\.com\/episode\/[A-Za-z0-9]{22}|podcasts\.apple\.com\/podcast\/id[1-9][0-9]{0,15}\?i=[1-9][0-9]{0,15})$/;

export { podcastCover };

/** Keep metadata short. Strip address-like pieces rather than passing feed links along. */
function label(value: unknown, limit: number) {
  if (typeof value !== "string") return "";
  return Array.from(
    value
      .slice(0, limit * 3)
      .split(/[\s\p{Cc}\p{Cf}]+/u)
      .filter((word) => !/:\/\/|@|www\.|[<>]/iu.test(word))
      .join(" ")
      .trim(),
  )
    .slice(0, limit)
    .join("");
}

/** Check the selected line even though its container already matched the show. */
function card(item: PublishedEpisode): EpisodeCard {
  const title = label(item.title, 180);
  const cover = podcastCover(item.cover);
  if (!title || typeof item.id !== "string" || !EPISODE.test(item.id))
    throw new Error("bad episode");
  const result: EpisodeCard = {
    id: item.id,
    title,
    ...(cover ? { cover } : {}),
    notes: label(item.notes, 400),
    explicit: item.explicit === true,
  };
  return {
    ...result,
    ...(typeof item.page === "string" && DIRECT.test(item.page) ? { page: item.page } : {}),
    ...Object.fromEntries(
      (["at", "seconds", "number", "season"] as const).flatMap((key) => {
        const n = item[key];
        return n !== undefined && Number.isSafeInteger(n) && n > 0 && n <= 9_999_999_999
          ? [[key, n]]
          : [];
      }),
    ),
  };
}

/** Check content before parsing it or using an offset in a later request. */
async function verify(data: Uint8Array, digest: unknown) {
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", new Uint8Array(data)));
  if (Array.from(hash, (n) => n.toString(16).padStart(2, "0")).join("") !== digest)
    throw new Error("unverified episode pages");
}

/** Parse an object only after its digest has matched the next level up. */
async function object(data: Uint8Array, digest: unknown) {
  await verify(data, digest);
  const value: unknown = JSON.parse(new TextDecoder().decode(data));
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new Error("bad episode index");
  return value as Record<string, unknown>;
}

/**
 * Read the size and digest of an index or one show from a verified directory.
 * @param value - A candidate JSON tuple.
 * @param kind - A shard gives the size of its data file. A show gives an offset into that file.
 * @returns The bounded range components. For a shard, the offset field holds its total data size.
 * @throws If a tuple cannot safely address a bounded read.
 */
export function episodeSpan(value: unknown, kind: "shard" | "show") {
  const index = kind === "shard";
  if (!Array.isArray(value) || value.length !== 3) throw new Error("bad episode entry");
  const [offset, length, digest]: unknown[] = index ? [value[2], value[1], value[0]] : value;
  if (
    typeof offset !== "number" ||
    !Number.isSafeInteger(offset) ||
    offset < 0 ||
    offset > 64 * 1024 * 1024 ||
    typeof length !== "number" ||
    !Number.isSafeInteger(length) ||
    length <= 0 ||
    length > (index ? 64 * 1024 : 4 * 1024 * 1024) ||
    typeof digest !== "string" ||
    !SHA.test(digest)
  )
    throw new Error("bad episode bounds");
  return { offset, length, digest };
}

/** A supplemental release names the exact podcast pair it was built from. Never consult a live feed. */
export async function supplementalEpisodes(
  show: number,
  pin: string,
  release: string | undefined,
  deps: Deps,
  preview = false,
) {
  if (!SHA.test(pin) || !release || !SHA.test(release)) throw new Error("bad episode pin");
  const root = "podcast-details/v1/" + pin + "/";
  const bytes = await deps.bucket.get(root + "manifest.json");
  if (!bytes || bytes.length > 32768) throw new Error("missing episode manifest");
  const { shards, release: expected } = await object(bytes, pin);
  if (release !== expected || !Array.isArray(shards) || shards.length !== 256)
    throw new Error("wrong podcast release");
  // Divide out the 64 feed partitions before choosing the shard. The seed covers only 16 of them.
  const part = Math.floor(show / 64) % 256;
  const path = root + part.toString(16).padStart(2, "0");
  const { offset: size, length, digest } = episodeSpan(shards[part], "shard");
  const directory = await object(await deps.readRange(path + ".idx", 0, length, length), digest);
  const entry = directory[String(show)];
  if (entry === undefined) return undefined;
  const slice = episodeSpan(entry, "show");
  if (slice.offset + slice.length > size) throw new Error("episode range outside file");
  if (preview && slice.length > 256 * 1024) return undefined;
  const packed = await deps.readRange(path + ".bin", slice.offset, slice.length, size);
  await verify(packed, slice.digest);
  return decodeShowEpisodes(packed, show, preview ? 1024 * 1024 : undefined);
}

/** Check a selection before accessing a bucket or an index. */
export function validSelection(show: number, episode?: string, after?: string) {
  return (
    Number.isSafeInteger(show) &&
    show > 0 &&
    (episode === undefined || (typeof episode === "string" && EPISODE.test(episode))) &&
    (after === undefined ||
      (episode === undefined && typeof after === "string" && EPISODE.test(after)))
  );
}

/** Resolve a listed show without loading its episode page. Missing ids never select a replacement. */
async function listing(
  show: number,
  catalog: PodcastManifest,
  footers: FooterCache,
  deps: Deps,
): Promise<{ info: PodcastCard; feed: string } | undefined> {
  const record = await readRecord(
    recordKey((await podcastWorkId(show)).bytes),
    catalog,
    deps.readBlock,
    footers,
  );
  const data = record?.data;
  if (!data || !("podcast" in data) || data.podcast?.podcastIndex !== show) return undefined;
  const { author, language, apple, explicit } = data.podcast;
  const cover = podcastCover(data.podcast.image);
  const title = label(data.title, 180);
  if (!title) return undefined;
  const info: PodcastCard = {
    show,
    title,
    ...(cover ? { cover } : {}),
    author: label(author, 120),
    language: label(language, 24),
    explicit: explicit === true,
    categories: data.subjects
      .slice(0, 5)
      .map((value) => label(value, 60))
      .filter(Boolean),
    description: label(plainDescription(record?.description?.text?.slice(0, 3000) ?? ""), 500),
    ...(apple && Number.isSafeInteger(apple) && apple > 0 ? { apple } : {}),
  };
  return { info, feed: data.podcast.feed };
}

/** One feed read at most for all visible results from a verified show. */
async function illustrate(cards: PodcastCard[], feed: string, deps: Deps, deadline: number) {
  const first = cards[0];
  const wait = Math.min(1350, deadline - Date.now());
  if (
    !first ||
    first.cover ||
    cards.every((row) => !!row.selected?.cover) ||
    !deps.artwork ||
    wait <= 0
  )
    return cards;
  try {
    const art = await inTime(deps.artwork(first.show, feed), wait);
    if (!art) return cards;
    const cover = podcastCover(art.cover);
    const withImage = (episode: EpisodeCard) => {
      const image = episode.cover ?? podcastCover(art.episodes[episode.id]);
      return image ? { ...episode, cover: image } : episode;
    };
    return cards.map((row) => ({
      ...row,
      ...(cover ? { cover } : {}),
      ...(row.selected ? { selected: withImage(row.selected) } : {}),
      ...(row.episodes ? { episodes: row.episodes.map(withImage) } : {}),
    }));
  } catch {
    // Unavailable artwork must never remove a search result or a selected episode.
    return cards;
  }
}

/** A trusted episode key must agree with both the serialized line and the decoded id. */
function selected(lines: readonly string[], id: string) {
  const line = lines.find((row) => row.startsWith('{"id":"' + id + '"'));
  if (!line) return undefined;
  const result = card(JSON.parse(line) as PublishedEpisode);
  return result.id === id ? result : undefined;
}

/**
 * Decorate only the visible results on the private binding. One pair of reads per distinct
 * show, with a shared deadline. An unavailable or slow supplement cannot hide a ranked hit.
 */
export async function podcastPreviews(
  hits: FoundEpisodes | FoundPodcasts,
  catalog: PodcastManifest,
  footers: FooterCache,
  deps: Deps,
  details: string | undefined,
  release: string | undefined,
  deadline: number,
): Promise<PodcastHits> {
  const wait = Math.min(1500, deadline - Date.now());
  if (wait <= 0) return hits;
  const until = Math.min(deadline, Date.now() + wait);
  const episodes = "episodes" in hits ? hits.episodes.slice(0, 3) : [];
  const ids = new Set(
    ("podcasts" in hits ? hits.podcasts.slice(0, 3) : episodes).map((hit) => hit.show),
  );
  const rows = await Promise.all(
    [...ids].map(async (show): Promise<PodcastCard[]> => {
      const [record, page] = await Promise.all([
        inTime(listing(show, catalog, footers, deps), wait).catch(() => undefined),
        episodes.length && details && release
          ? inTime(supplementalEpisodes(show, details, release, deps, true), wait).catch(
              () => undefined,
            )
          : undefined,
      ]);
      if (!record) return [];
      const { info, feed } = record;
      if (!page) return illustrate([info], feed, deps, until);
      const previews: PodcastCard[] = [];
      for (const row of episodes) {
        if (row.show !== show) continue;
        try {
          const item = selected(page.lines, row.id);
          if (item) previews.push({ ...info, selected: item });
        } catch {
          // A malformed entry can only cost this hit its optional notes.
        }
      }
      return illustrate(previews.length ? previews : [info], feed, deps, until);
    }),
  );
  return { ...hits, previews: rows.flat() };
}

/** Read only a listed show and one selected episode or ten rows. Stale IDs never select a replacement. */
export async function podcastCard(
  show: number,
  episode: string | undefined,
  after: string | undefined,
  catalog: PodcastManifest,
  footers: FooterCache,
  deps: Deps,
  details?: string,
  release?: string,
): Promise<PodcastReply<PodcastCard>> {
  const unavailable = { ok: false, reason: "missing" } as const;
  const record = await listing(show, catalog, footers, deps);
  if (!record) return unavailable;
  const { info, feed } = record;
  const result = async () => ({
    ok: true as const,
    value: (await illustrate([info], feed, deps, Date.now() + 1350))[0]!,
  });
  const held =
    details !== undefined
      ? await supplementalEpisodes(show, details, release, deps)
      : await readShowEpisodes(deps.bucket, show, (await deps.podcastPair?.())?.root);
  if (!held) return episode || after ? unavailable : result();
  info.total = held.lines.length;
  if (episode) {
    const item = selected(held.lines, episode);
    if (!item) return unavailable;
    info.selected = item;
  } else {
    const page = episodesPage(held, { show, ...(after ? { after } : {}), limit: 10 });
    if (after && !page.episodes.length) return unavailable;
    info.episodes = page.episodes.map(card);
    const next = info.episodes.at(-1);
    if (page.more && next) info.next = next.id;
  }
  return result();
}
