/** Public podcast metadata for the private Worker binding. Feed addresses stay in the catalog. */
import { inTime, type BookReply } from "./book-reads.ts";
import { isPassing } from "./bucket.ts";
import {
  searchEpisodes,
  searchPodcasts,
  type SetCache,
  type FoundEpisodes,
  type FoundPodcasts,
} from "./episode-search.ts";
import { ofEpisodes, SHOWS_SET, type EpisodeSet } from "./episode-sets.ts";
import type { PublishedEpisode } from "./feed-check.ts";
import type { PodcastArtwork } from "./podcast-artwork.ts";
import { podcastCover } from "./podcast-cover.ts";
import type { PodcastManifest } from "./podcast-files.ts";
import { episodeWebsite, podcastWebsite } from "./podcast-links.ts";
import { podcastWorkId } from "./podcast-records.ts";
import { recordKey } from "./records.ts";
import type { RangeReader, SearchVector } from "./search.ts";
import type { SearchRequest } from "./search-request.ts";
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

/**
 * Share term pages, postings, tombstones and matching rows between both
 * rankings in one request. Only the main ranking needs center files and
 * large semantic ranges. Let the scorer release those bytes immediately.
 */
function sharedRanges(source: RangeReader) {
  type Span = {
    offset: number;
    end: number;
    sent: boolean;
    job: Promise<Uint8Array>;
  };
  const reads = new Map<string, Span[]>();
  const small = 16 * 1024;
  // Joining nearby lexical rows saves a separate storage round trip. Limit
  // the total bytes read across gaps to a single catalog block per request.
  let extra = 64 * 1024;
  let closed = false;
  const read: RangeReader = async (path, offset, length, size) => {
    if (closed) throw new Error("podcast search finished");
    const end = offset + length;
    const rows = path.includes("/works-");
    if (path.includes("/centers-") || (rows && length > small))
      return source(path, offset, length, size);
    const held = reads.get(path) ?? [];
    const hit = held.find((span) => span.offset <= offset && end <= span.end);
    if (hit) return (await hit.job).subarray(offset - hit.offset, end - hit.offset);
    const last = held.at(-1);
    if (
      rows &&
      last &&
      !last.sent &&
      last.end <= offset &&
      offset - last.end <= extra &&
      end - last.offset <= small
    ) {
      extra -= offset - last.end;
      last.end = end;
      return (await last.job).subarray(offset - last.offset, end - last.offset);
    }
    const span: Span = {
      offset,
      end,
      sent: false,
      // The scorer requests each batch of lexical rows in file order.
      // Gather it for one microtask. Start long postings before tiny ones
      // so a large last posting cannot hold up the entire shortlist.
      job: Promise.resolve().then(async () => {
        if (path.includes("/postings-") && length < small) await Promise.resolve();
        if (closed) throw new Error("podcast search finished");
        span.sent = true;
        try {
          const bytes = await source(path, offset, span.end - offset, size);
          if (bytes.length !== span.end - offset) throw new Error("short podcast range");
          return bytes;
        } catch (error) {
          // A speculative miss must not cache a rejection for a later
          // primary read of the same row.
          held.splice(held.indexOf(span), 1);
          throw error;
        }
      }),
    };
    held.push(span);
    reads.set(path, held);
    return (await span.job).subarray(0, length);
  };
  return {
    read,
    close() {
      closed = true;
      reads.clear();
    },
  };
}

/**
 * Run the normal ranking first. On a cold ten-choice interaction the four
 * center files alone can exceed 8 MiB. While those or the semantic rows are
 * in flight, prepare a bounded word ranking over the same verified sets.
 * Use it on a transient storage failure or near the interaction deadline,
 * leaving room for visible cards.
 */
export async function searchPodcastPage(
  { text, limit }: SearchRequest,
  kind: "show" | "episode",
  vector: Promise<SearchVector | undefined>,
  sets: readonly EpisodeSet[],
  source: RangeReader,
  cache: SetCache,
  deadline: number,
): Promise<FoundEpisodes | FoundPodcasts | undefined> {
  const show = kind === "show" ? sets.find(({ name }) => name === SHOWS_SET) : undefined;
  const episodes = kind === "episode" ? sets.filter(({ name }) => ofEpisodes(name)) : [];
  if ((!show && !episodes.length) || Date.now() >= deadline) return undefined;
  const run = (read: RangeReader, preview = false): Promise<FoundEpisodes | FoundPodcasts> =>
    show
      ? searchPodcasts(text, limit, vector, show, read, cache, preview)
      : searchEpisodes(text, limit, vector, episodes, read, cache, preview);
  if (limit > 10) return run(source);
  const requests = sharedRanges(source);
  const left = () => Math.max(0, deadline - Date.now());
  let backup: Promise<FoundEpisodes | FoundPodcasts | undefined> | undefined;
  // An empty word match must not preempt a semantic-only result.
  const words = () =>
    (backup ??= run(requests.read, true)
      .then((result) =>
        ("episodes" in result ? result.episodes : result.podcasts).length ? result : undefined,
      )
      .catch(() => undefined));
  try {
    const normal = run(requests.read).catch(async (error: unknown) => {
      // Only a transient bucket failure can yield to a lexical answer.
      // Invalid content, ranges and credentials remain hard errors.
      if (!isPassing(error)) throw error;
      const fallback = await words();
      if (!fallback) throw error;
      return fallback;
    });
    const hot = await inTime(normal, Math.min(2000, Math.max(0, left() - 1500)));
    if (hot || !left()) return hot;
    const pending = words();
    const ready = await inTime(normal, Math.max(0, left() - 1500));
    if (ready) return ready;
    const usable = pending.then((result) => result ?? normal);
    return await inTime(Promise.race([normal, usable]), left());
  } finally {
    requests.close();
  }
}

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
  /** Public homepage from the listing or channel, never the feed address. */
  website?: string;
  /** Public categories. */
  categories: string[];
  /** Published language code. */
  language?: string;
  /** Whether marked explicit. */
  explicit: boolean;
  /** Indexed episode count. A recent feed prefix cannot establish the full count. */
  total?: number;
  /** Newest first, absent for a specific episode. */
  episodes?: EpisodeCard[];
  /** Last id to use to get the next page. */
  next?: string;
  /** The selected public episode. */
  selected?: EpisodeCard;
}

/** A fixed, affirmative list of episode facts. Never send raw tags, media or transcripts. */
export type EpisodeCard = Pick<
  PublishedEpisode,
  "id" | "title" | "at" | "seconds" | "season" | "number" | "explicit" | "notes" | "page" | "cover"
> & {
  /** A public publisher page, kept apart from supported listening directories. */
  readonly website?: string;
};

/** A detail selection or page cursor is a complete id, never a path. */
const EPISODE = /^[a-f0-9]{16}$/;
/** A deployment pin or a verified slice digest. */
const SHA = /^[a-f0-9]{64}$/;
/** Rebuild a directory URL only from the supplied numeric IDs, without region or show slug. */
function directoryPage(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length > 384) return undefined;
  if (/^https:\/\/open\.spotify\.com\/episode\/[A-Za-z0-9]{22}$/.test(value)) return value;
  const ids =
    /^https:\/\/podcasts\.apple\.com\/(?:[a-z]{2}\/)?podcast\/(?:[a-zA-Z0-9_-]{1,140}\/)?id([1-9]\d{0,14})\?i=([1-9]\d{0,14})$/.exec(
      value,
    );
  return ids ? "https://podcasts.apple.com/podcast/id" + ids[1] + "?i=" + ids[2] : undefined;
}

export { podcastCover };

/** Keep metadata short. Strip address-like pieces rather than passing feed links along. */
export function label(value: unknown, limit: number) {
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
export function card(item: EpisodeCard): EpisodeCard {
  const title = label(item.title, 180);
  const cover = podcastCover(item.cover);
  const website = podcastWebsite(item.website ?? item.page);
  const page = directoryPage(item.page);
  if (!title || typeof item.id !== "string" || !EPISODE.test(item.id))
    throw new Error("bad episode");
  const result: EpisodeCard = {
    id: item.id,
    title,
    ...(cover ? { cover } : {}),
    ...(website ? { website } : {}),
    notes: label(item.notes, 400),
    explicit: item.explicit === true,
  };
  return {
    ...result,
    ...(page ? { page } : {}),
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
): Promise<Listing | undefined> {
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
  const website = podcastWebsite(data.podcast.site);
  const title = label(data.title, 180);
  if (!title) return undefined;
  const info: PodcastCard = {
    show,
    title,
    ...(website && website !== data.podcast.feed ? { website } : {}),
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

/** A previously verified listing is the sole authority for both the show and the feed. */
interface Listing {
  /** Public fields from the catalog. */
  info: PodcastCard;
  /** Used only by the catalog's restricted lookup. Never forwarded to callers. */
  feed: string;
}

/** Missing public data for a visible result or one menu navigation. */
interface Recovery {
  /** Details can also supply missing publisher pages. */
  website?: boolean;
  /** Check the recent feed when episode facts are missing. */
  episodes: boolean;
  /** A show or episode does not have a usable image. */
  image: boolean;
  /** Recover a selection from a recent menu locally, never in a publisher request. */
  selection?: string | undefined;
}

/** One bounded public feed read per visible show, even when several fields are missing. */
async function supplement({ info, feed }: Listing, deps: Deps, deadline: number, need: Recovery) {
  const recent = new Map<string, EpisodeCard>();
  const needText =
    need.episodes || need.website || !info.description || !info.author || !info.language;
  const wait = Math.min(1350, deadline - Date.now());
  let art: PodcastArtwork | undefined;
  if (deps.artwork && wait > 0 && (needText || need.image)) {
    try {
      const reading = needText
        ? deps.artwork(info.show, feed, true, need.selection)
        : deps.artwork(info.show, feed);
      art = await inTime(reading, wait);
    } catch {
      // An optional lookup can never hide an indexed show or episode.
    }
  }
  const cover = info.cover ?? podcastCover(art?.cover);
  const website = info.website ?? podcastWebsite(art?.website);
  const listing: PodcastCard = {
    ...info,
    ...(website && website !== feed ? { website } : {}),
    ...(cover ? { cover } : {}),
    description: info.description || label(art?.description, 500),
    author: info.author || label(art?.author, 120),
    language: info.language || label(art?.language, 24),
  };
  if (Array.isArray(art?.recent)) {
    for (const row of art.recent.slice(0, 32)) {
      try {
        if ("show" in row && row.show !== info.show) continue;
        const item = card(row);
        if (!recent.has(item.id)) recent.set(item.id, item);
      } catch {
        // A blank title or malformed ID must not hide the other menu choices.
      }
    }
  }
  // Always preserve indexed fields, in particular the title and episode ID.
  // A feed prefix may have rolled past the selected episode since the previous visit.
  const enrich = (item: EpisodeCard) => {
    const extra = recent.get(item.id);
    const image = item.cover ?? extra?.cover ?? podcastCover(art?.episodes?.[item.id]);
    const site =
      episodeWebsite(item.website, listing.website) ??
      episodeWebsite(extra?.website, listing.website);
    const { website: _site, ...fields } = { ...extra, ...item };
    return {
      ...fields,
      ...(site && site !== feed ? { website: site } : {}),
      notes: item.notes || extra?.notes || "",
      ...(image ? { cover: image } : {}),
    };
  };
  return { listing, recent, enrich };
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
      const visible = episodes
        .filter((hit) => hit.show === show)
        .map(({ id }) => {
          try {
            return { id, item: page && selected(page.lines, id) };
          } catch {
            return { id, item: undefined };
          }
        });
      const {
        listing: info,
        recent,
        enrich,
      } = await supplement(record, deps, until, {
        episodes: visible.some(({ item }) => !item?.notes),
        image: visible.length ? visible.some(({ item }) => !item?.cover) : !record.info.cover,
      });
      const previews = visible.flatMap(({ id, item }) => {
        const picked = item ?? recent.get(id);
        return picked ? [{ ...info, selected: enrich(picked) }] : [];
      });
      return previews.length ? previews : [info];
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
  if (!validSelection(show, episode, after)) return { ok: false, reason: "invalid" };
  const unavailable = { ok: false, reason: "missing" } as const;
  const record = await listing(show, catalog, footers, deps);
  if (!record) return unavailable;
  const held =
    details !== undefined
      ? await supplementalEpisodes(show, details, release, deps)
      : await readShowEpisodes(deps.bucket, show, (await deps.podcastPair?.())?.root);
  const item = episode && held ? selected(held.lines, episode) : undefined;
  const page =
    !episode && held?.lines.length
      ? episodesPage(held, { show, ...(after ? { after } : {}), limit: 10 })
      : undefined;
  // An empty page can mean either the end of the index or a cursor from
  // a feed menu shown before the index appeared. Only recover the latter.
  if (after && !page?.episodes.length && held?.lines.at(-1)?.startsWith('{"id":"' + after + '"'))
    return unavailable;
  const {
    listing: info,
    recent,
    enrich,
  } = await supplement(record, deps, Date.now() + 1350, {
    episodes: episode ? !item?.notes : !page?.episodes.length,
    image: episode ? !item?.cover : !record.info.cover,
    website:
      !record.info.website ||
      (episode !== undefined && !episodeWebsite(item?.website, record.info.website)),
    selection: episode ?? after,
  });
  if (episode) {
    const picked = item ?? recent.get(episode);
    if (!picked) return unavailable;
    info.selected = enrich(picked);
    if (item && held) info.total = held.lines.length;
  } else if (page?.episodes.length) {
    // Never splice a short recent feed into indexed history. A cursor in
    // the snapshot must continue in exactly the order of the same snapshot.
    info.total = page.total;
    info.episodes = page.episodes.map((entry) => enrich(card(entry)));
    const next = info.episodes.at(-1);
    if (page.more && next) info.next = next.id;
  } else {
    // The feed supplies a bounded prefix, not a total or a replacement index.
    // A shifted or expired cursor must never restart at the newest episode.
    const rows = [...recent.values()];
    const start = after ? rows.findIndex(({ id }) => id === after) + 1 : 0;
    if (after && (!start || start >= rows.length)) return unavailable;
    if (rows.length) {
      info.episodes = rows.slice(start, start + 10).map(enrich);
      const last = info.episodes.at(-1);
      if (last && start + info.episodes.length < rows.length) info.next = last.id;
    }
  }
  return { ok: true, value: info };
}
