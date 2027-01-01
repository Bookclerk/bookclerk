/** Public podcast metadata for the private Worker binding. Never fetch a publisher's URL. */
import type { BookReply } from "./book-reads.ts";
import type { PublishedEpisode } from "./feed-check.ts";
import type { PodcastManifest } from "./podcast-files.ts";
import { podcastWorkId } from "./podcast-records.ts";
import { recordKey } from "./records.ts";
import { decodeShowEpisodes, episodesPage, readShowEpisodes } from "./show-episodes.ts";
import { readRecord, type FooterCache } from "./storage.ts";
import type { Deps } from "./worker.ts";

/** Missing means the selected item is absent from this snapshot. */
export type PodcastReply<T> = BookReply<T> | { ok: false; reason: "missing" };

/** Only the listing and its public description cross the service boundary. */
export interface PodcastCard {
  /** The show's number on Podcast Index. */
  show: number;
  /** Public listing title. */
  title: string;
  /** Producer's byline. */
  author?: string;
  /** Public directory blurb. */
  description?: string;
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
  "id" | "title" | "at" | "seconds" | "season" | "number" | "explicit" | "notes" | "page"
>;

/** A detail selection or page cursor is a complete id, never a path. */
const EPISODE = /^[a-f0-9]{16}$/;
/** A deployment pin or a verified slice digest. */
const SHA = /^[a-f0-9]{64}$/;
/** Episode pages on known directories without tracking parameters. */
const DIRECT =
  /^https:\/\/(?:open\.spotify\.com\/episode\/[A-Za-z0-9]{22}|podcasts\.apple\.com\/podcast\/id[1-9][0-9]{0,15}\?i=[1-9][0-9]{0,15})$/;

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
  if (!title || typeof item.id !== "string" || !EPISODE.test(item.id))
    throw new Error("bad episode");
  const result: EpisodeCard = {
    id: item.id,
    title,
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
  const packed = await deps.readRange(path + ".bin", slice.offset, slice.length, size);
  await verify(packed, slice.digest);
  return decodeShowEpisodes(packed, show);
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
  const record = await readRecord(
    recordKey((await podcastWorkId(show)).bytes),
    catalog,
    deps.readBlock,
    footers,
  );
  const data = record?.data;
  const unavailable = { ok: false, reason: "missing" } as const;
  if (!data || !("podcast" in data) || data.podcast?.podcastIndex !== show) return unavailable;
  const { author, language, apple, explicit } = data.podcast;
  const title = label(data.title, 180);
  if (!title) return unavailable;
  const info: PodcastCard = {
    show,
    title,
    author: label(author, 120),
    language: label(language, 24),
    explicit: explicit === true,
    categories: data.subjects
      .slice(0, 5)
      .map((value) => label(value, 60))
      .filter(Boolean),
    description: label(record?.description?.text, 500),
    ...(apple && Number.isSafeInteger(apple) && apple > 0 ? { apple } : {}),
  };
  const held =
    details !== undefined
      ? await supplementalEpisodes(show, details, release, deps)
      : await readShowEpisodes(deps.bucket, show, (await deps.podcastPair?.())?.root);
  if (!held) return episode || after ? unavailable : { ok: true, value: info };
  info.total = held.lines.length;
  if (episode) {
    const line = held.lines.find((line) => line.startsWith('{"id":"' + episode + '"'));
    if (!line) return unavailable;
    info.selected = card(JSON.parse(line) as PublishedEpisode);
    if (info.selected.id !== episode) return unavailable;
  } else {
    const page = episodesPage(held, { show, ...(after ? { after } : {}), limit: 10 });
    if (after && !page.episodes.length) return unavailable;
    info.episodes = page.episodes.map(card);
    const next = info.episodes.at(-1);
    if (page.more && next) info.next = next.id;
  }
  return { ok: true, value: info };
}
