// The episodes of each podcast as the catalog publishes them
// (docs/adr/global-catalog.md#episode-files).
//
// A show has one file: gzipped JSON lines, first what is said of the show,
// then a line an episode, newest first. A check that finds changes rewrites
// that show's file and no other, so nothing is merged later and a show is
// read in one go. The file comes back from the bucket and is untrusted.
// Sans-IO but for (de)compression: a file and changes in, a file out.

import type { CatalogBucket } from "./bucket.ts";
import { shardName } from "./claim-files.ts";
import type { ChangedShow, PublishedEpisode } from "./feed-check.ts";
import { partOf } from "./feed-state.ts";
import type { ShowTags } from "./podcast-tags.ts";

/** Most episodes kept of a show; the oldest go first. */
export const MAX_SHOW_EPISODES = 20_000;

/** Most characters of a show's file before compression. */
export const MAX_SHOW_TEXT = 16 * 1024 * 1024;

/** Most bytes read of a file once decompressed: a character takes up to three. */
const MAX_SHOW_BYTES = 3 * MAX_SHOW_TEXT;

/** Files rewritten at a time. */
const REWRITTEN_AT_ONCE = 4;

/** Most episodes one answer holds, and how many without a limit. */
export const EPISODE_PAGE = { most: 200, usual: 50 } as const;

/** Largest body of a request for episodes, in bytes. */
export const MAX_EPISODES_BODY = 256;

/** What a show's file holds. */
export interface ShowEpisodes {
  /** The show's Podcast Index number. */
  readonly show: number;
  /** The hour of the last change, hours since the Unix epoch. */
  readonly hour: number;
  /** Its title in its feed. */
  readonly title?: string;
  /** What its feed's tags say of it. */
  readonly tags: ShowTags;
  /** A line of JSON an episode, newest first; undated ones last. */
  readonly lines: readonly string[];
}

/**
 * Where a show's episodes are.
 *
 * @param show - Its Podcast Index number.
 * @returns The object's key.
 */
export function episodesKey(show: number): string {
  return `podcasts/episodes/${shardName(partOf(show))}/${show}.jsonl.gz`;
}

/**
 * An episode as a line of a show's file.
 *
 * @param episode - The episode.
 * @returns A line of JSON without its end. The id and the date come first,
 *   where LINE_HEAD finds them.
 */
export function episodeLine({ id, at, ...rest }: PublishedEpisode): string {
  return JSON.stringify({ id, ...(at === undefined ? {} : { at }), ...rest });
}

/** The start of an episode's line: its id, and its date when it has one. */
const LINE_HEAD = /^\{"id":"([0-9a-f]{16})",(?:"at":(\d{1,10}),)?"/;

/**
 * The first line of a show's file.
 *
 * @param text - Untrusted line.
 * @returns What it says, or undefined when malformed.
 */
function parseHead(text: string): Omit<ShowEpisodes, "lines"> | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null) return undefined;
  const { show, hour, title, tags } = value as Record<string, unknown>;
  if (!Number.isSafeInteger(show) || (show as number) < 1) return undefined;
  if (!Number.isSafeInteger(hour) || (hour as number) < 0) return undefined;
  if (typeof tags !== "object" || tags === null || Array.isArray(tags)) return undefined;
  if (title !== undefined && typeof title !== "string") return undefined;
  return {
    show: show as number,
    hour: hour as number,
    ...(title === undefined ? {} : { title }),
    tags: tags as ShowTags,
  };
}

/**
 * Reads a show's file.
 *
 * @param text - Untrusted text.
 * @returns What it holds, or undefined when the first line is malformed, a
 *   line does not start as an episode's, or an id comes twice. The rest of
 *   an episode's line is not looked at.
 */
export function parseShowEpisodes(text: string): ShowEpisodes | undefined {
  if (!text.endsWith("\n")) return undefined;
  const [first = "", ...lines] = text.slice(0, -1).split("\n");
  const head = parseHead(first);
  if (head === undefined || lines.length > MAX_SHOW_EPISODES) return undefined;
  const ids = new Set(lines.map((line) => LINE_HEAD.exec(line)?.[1]));
  if (ids.has(undefined) || ids.size !== lines.length) return undefined;
  return { ...head, lines };
}

/**
 * Writes a show's file.
 *
 * @param episodes - What it holds.
 * @returns The text.
 */
export function showEpisodesText({ lines, ...head }: ShowEpisodes): string {
  return [JSON.stringify(head), ...lines, ""].join("\n");
}

/**
 * Brings a show's episodes up to date. Doing it twice with the same changes
 * is the same as once, since a round that stopped is done again.
 *
 * @param held - What the show's file holds, if it has one.
 * @param changes - What a check found.
 * @param hour - The check's hour.
 * @returns What the file must hold; undefined when nothing is left, as for
 *   a show no longer listed.
 */
export function withChanges(
  held: ShowEpisodes | undefined,
  { show, title = held?.title, episodes, removed, replaced, tags }: ChangedShow,
  hour: number,
): ShowEpisodes | undefined {
  const gone = new Set([...removed, ...episodes.map(({ id }) => id)]);
  const placed = [
    ...episodes.map((episode) => ({ at: episode.at ?? 0, line: episodeLine(episode) })),
    ...(replaced === true ? [] : (held?.lines ?? [])).flatMap((line) => {
      const [, id = "", at = "0"] = LINE_HEAD.exec(line) ?? [];
      return gone.has(id) ? [] : [{ at: Number(at), line }];
    }),
  ].sort((a, b) => b.at - a.at);
  const lines: string[] = [];
  let length = 0;
  for (const { line } of placed) {
    length += line.length + 1;
    if (lines.length === MAX_SHOW_EPISODES || length > MAX_SHOW_TEXT) break;
    lines.push(line);
  }
  const said = tags ?? (replaced === true ? undefined : held?.tags) ?? {};
  if (lines.length === 0 && Object.keys(said).length === 0) return undefined;
  return { show, hour, ...(title === undefined ? {} : { title }), tags: said, lines };
}

/**
 * Compresses a text.
 *
 * @param text - The text.
 * @returns It in UTF-8 and gzip.
 */
export async function gzip(text: string): Promise<Uint8Array> {
  const packed = new Blob([text]).stream().pipeThrough(new CompressionStream("gzip"));
  return new Uint8Array(await new Response(packed).arrayBuffer());
}

/**
 * Decompresses a text.
 *
 * @param bytes - Untrusted bytes.
 * @param limit - Byte budget for this read, lower for optional search previews.
 * @returns The text, or undefined when the bytes are no gzip or hold more
 *   than MAX_SHOW_BYTES.
 */
async function gunzip(bytes: Uint8Array, limit = MAX_SHOW_BYTES): Promise<string | undefined> {
  const decoder = new TextDecoder();
  let text = "";
  let length = 0;
  try {
    const plain = new Blob([new Uint8Array(bytes)])
      .stream()
      .pipeThrough(new DecompressionStream("gzip"));
    for await (const chunk of plain) {
      length += chunk.length;
      if (length > limit || length > MAX_SHOW_BYTES) return undefined;
      text += decoder.decode(chunk, { stream: true });
    }
  } catch {
    return undefined;
  }
  return text + decoder.decode();
}

/**
 * Reads a show's episodes from the bucket.
 *
 * @param bucket - The catalog bucket.
 * @param show - The show's Podcast Index number.
 * @param root - Verified release prefix, or the live namespace when no release is pinned.
 * @returns What its file holds, or undefined when it has none.
 * @throws Error when the file is malformed.
 */
export async function readShowEpisodes(
  bucket: CatalogBucket,
  show: number,
  root = "",
): Promise<ShowEpisodes | undefined> {
  const key = root + episodesKey(show);
  const bytes = await bucket.get(key);
  if (bytes === undefined) return undefined;
  return decodeShowEpisodes(bytes, show);
}

/** Decode one gzip member within the caller's byte budget and verify it belongs to this show. */
export async function decodeShowEpisodes(
  bytes: Uint8Array,
  show: number,
  limit?: number,
): Promise<ShowEpisodes> {
  const held = parseShowEpisodes((await gunzip(bytes, limit)) ?? "");
  if (held?.show !== show) throw new Error("malformed podcast episodes");
  return held;
}

/**
 * A show's changes that also name, as known before, the new episodes its
 * file already held. A check remembers only a show's newest episodes, so it
 * takes an old one that a publisher gives a new date for new, although
 * search has a row for it from before.
 *
 * @param held - What the show's file holds, if it has one.
 * @param change - What a check found.
 * @param line - The same as a line of a changes file.
 * @returns The line to write in its place.
 */
function namingHeld(held: ShowEpisodes | undefined, change: ChangedShow, line: string): string {
  const { episodes, changed = [] } = change;
  if (held === undefined || episodes.length === changed.length) return line;
  const ids = new Set(held.lines.map((own) => LINE_HEAD.exec(own)?.[1]));
  const known = new Set(changed);
  const again = episodes.flatMap(({ id }) => (ids.has(id) && !known.has(id) ? [id] : []));
  if (again.length === 0) return line;
  return `${JSON.stringify({ ...change, changed: [...changed, ...again] })}\n`;
}

/**
 * Brings the files of some shows up to date.
 *
 * @param bucket - The catalog bucket.
 * @param changes - What a round found, a line of its changes file for each show.
 * @param hour - The round's hour.
 * @returns The lines in the same order, each naming every episode that was
 *   known before (namingHeld).
 * @throws Error when a file is malformed: writing over it would lose the
 *   episodes the feed no longer lists.
 */
export async function publishEpisodes(
  bucket: CatalogBucket,
  changes: readonly string[],
  hour: number,
): Promise<string[]> {
  const lines = [...changes];
  const queue = changes.entries();
  const work = async (): Promise<void> => {
    for (let next = queue.next(); next.done !== true; next = queue.next()) {
      const [at, line] = next.value;
      const change = JSON.parse(line) as ChangedShow;
      const { show, replaced } = change;
      const held = replaced === true ? undefined : await readShowEpisodes(bucket, show);
      lines[at] = namingHeld(held, change, line);
      const after = withChanges(held, change, hour);
      if (after === undefined) await bucket.delete([episodesKey(show)]);
      else await bucket.put(episodesKey(show), await gzip(showEpisodesText(after)));
    }
  };
  await Promise.all(Array.from({ length: REWRITTEN_AT_ONCE }, work));
  return lines;
}

/** A request for a show's episodes. */
export interface EpisodesRequest {
  /** The show's Podcast Index number. */
  readonly show: number;
  /** The last episode of the page before; absent for the newest. */
  readonly after?: string;
  /** Most episodes to answer. */
  readonly limit: number;
}

/**
 * Reads the body of a request for a show's episodes.
 *
 * @param body - Untrusted body.
 * @returns The request, or undefined when malformed or when it holds
 *   anything else.
 */
export function parseEpisodesRequest(body: string): EpisodesRequest | undefined {
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { show, after, limit = EPISODE_PAGE.usual, ...others } = value as Record<string, unknown>;
  if (Object.keys(others).length > 0) return undefined;
  if (typeof show !== "number" || !Number.isSafeInteger(show) || show < 1) return undefined;
  if (after !== undefined && (typeof after !== "string" || !/^[0-9a-f]{16}$/.test(after)))
    return undefined;
  if (typeof limit !== "number" || !Number.isInteger(limit)) return undefined;
  if (limit < 1 || limit > EPISODE_PAGE.most) return undefined;
  return { show, ...(after === undefined ? {} : { after }), limit };
}

/** One page of a show's episodes. */
export interface EpisodesPage extends Omit<ShowEpisodes, "lines"> {
  /** How many episodes the show has. */
  readonly total: number;
  /** The page's episodes, newest first. */
  readonly episodes: readonly PublishedEpisode[];
  /** Whether there are older ones. */
  readonly more: boolean;
}

/**
 * Cuts one page from a show's episodes.
 *
 * @param held - What the show's file holds.
 * @param request - Which page.
 * @returns The page; empty when `after` names no episode of the show, as
 *   when it was removed since.
 */
export function episodesPage(
  { lines, ...head }: ShowEpisodes,
  { after, limit }: EpisodesRequest,
): EpisodesPage {
  const at =
    after === undefined ? 0 : lines.findIndex((line) => line.startsWith(`{"id":"${after}"`)) + 1;
  const start = after !== undefined && at === 0 ? lines.length : at;
  return {
    ...head,
    total: lines.length,
    episodes: lines.slice(start, start + limit).map((line) => JSON.parse(line) as PublishedEpisode),
    more: start + limit < lines.length,
  };
}
