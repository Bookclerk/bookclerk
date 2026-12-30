/**
 * Downloads of one episode: its audio, and its picture.
 */

import {
  PluginError,
  type FetchTitleParams,
  type FetchedFile,
  type StreamedFetch,
} from "@bookclerk/plugin-sdk/workerd";

import { finalFeed, showAddress } from "./episodes.ts";
import { USER_AGENT, readFeed, recentFeed, retryAfterMs, type ReadFeed } from "./client.ts";
import type { FeedEpisode } from "./feed.ts";
import { episodeId } from "./ids.ts";

/** Longest a site may take for a picture. */
const PICTURE_TIMEOUT_MS = 30_000;

/** Largest picture taken along, in bytes. */
const MAX_PICTURE_BYTES = 10 * 1024 * 1024;

/**
 * An episode by its id.
 *
 * @param read - The feed.
 * @param show - The show's id.
 * @param id - The episode's id.
 * @returns The episode; `undefined` when the feed lists it no more.
 */
function find(read: ReadFeed, show: string, id: string): FeedEpisode | undefined {
  return read.feed.episodes.find((episode) => episodeId(show, episode.guid) === id);
}

/**
 * Asks for an episode's audio, always from its first byte: many sites put
 * other adverts into each download, so the rest of one copy does not fit the
 * start of another.
 *
 * @param audio - Its address.
 * @returns The answer.
 * @throws `not_found`, `unauthorized`, `rate_limited` or `unavailable`, by
 *   what the site answers; the message names only the site.
 */
async function audioBody(audio: URL): Promise<Response> {
  let response: Response;
  try {
    response = await fetch(audio, { headers: { "user-agent": USER_AGENT } });
  } catch {
    // The reason can repeat the address, which may hold a member's key.
    throw PluginError.fromWire("unavailable", `${audio.hostname} could not be reached`);
  }
  if (response.ok) return response;
  await response.body?.cancel();
  const { status } = response;
  if (status === 404 || status === 410) {
    throw PluginError.fromWire("not_found", `${audio.hostname} no longer has the episode's audio`);
  }
  if (status === 429) {
    const wait = retryAfterMs(response.headers.get("retry-after"));
    throw new PluginError(
      "rate_limited",
      `${audio.hostname} asks to slow down`,
      wait === undefined ? undefined : { retryAfterMs: wait },
    );
  }
  if (status === 401 || status === 403) {
    throw PluginError.fromWire("unauthorized", `${audio.hostname} refused the download`);
  }
  throw PluginError.fromWire("unavailable", `${audio.hostname} answered ${status}`);
}

/**
 * A picture, when it can be had: an episode is no worse without one.
 *
 * @param address - Its address.
 * @returns The file; `undefined` when there is none to have.
 */
async function picture(address: URL | undefined): Promise<FetchedFile | undefined> {
  if (address === undefined) return undefined;
  try {
    const response = await fetch(address, {
      headers: { "user-agent": USER_AGENT },
      signal: AbortSignal.timeout(PICTURE_TIMEOUT_MS),
    });
    const contentType = response.headers.get("content-type")?.split(";")[0]?.trim() ?? "";
    const stated = Number(response.headers.get("content-length") ?? 0);
    if (!response.ok || !contentType.startsWith("image/") || stated > MAX_PICTURE_BYTES) {
      await response.body?.cancel();
      return undefined;
    }
    const chunks: Uint8Array<ArrayBuffer>[] = [];
    let size = 0;
    for await (const chunk of (response.body ?? []) as unknown as AsyncIterable<
      Uint8Array<ArrayBuffer>
    >) {
      size += chunk.length;
      if (size > MAX_PICTURE_BYTES) return undefined;
      chunks.push(chunk);
    }
    if (size === 0) return undefined;
    const bytes = new Uint8Array(await new Blob(chunks).arrayBuffer());
    return { key: "cover", role: "cover", contentType, body: bytes };
  } catch {
    return undefined;
  }
}

/**
 * The files of one episode.
 *
 * @param params - The host's fetch request, with the show's address and id.
 * @returns Its audio in one file, and its own picture or the show's.
 * @throws `not_found` when the feed lists the episode no more, `unsupported`
 *   when the feed has become one member's own, and as the sites answer
 *   otherwise.
 */
export async function fetchTitle(params: FetchTitleParams): Promise<StreamedFetch> {
  const show = params.showId ?? "";
  if (show === "") {
    throw PluginError.fromWire("not_found", "only episodes of a followed show can be downloaded");
  }
  const address = showAddress(params.showAddress);
  let read = await finalFeed(await recentFeed(address));
  let episode = find(read, show, params.titleId);
  if (episode === undefined) {
    // The kept copy may be from just before the episode came out.
    const now = await readFeed(read.address, {});
    if (now.feed !== undefined) read = { ...now, personal: now.personal || read.personal };
    episode = find(read, show, params.titleId);
  }
  if (read.personal) {
    throw PluginError.fromWire("unsupported", "the show's feed is now made for one person");
  }
  if (episode === undefined) {
    throw PluginError.fromWire("not_found", "the show's feed no longer lists this episode");
  }
  const { audio, title, type } = episode;
  const file: FetchedFile = { key: "episode", role: "whole", title, body: () => audioBody(audio) };
  if (/^audio\/[a-z0-9.+-]{1,60}$/.test(type)) file.contentType = type;
  const cover = (await picture(episode.image)) ?? (await picture(read.feed.image));
  return {
    mediaKind: "audio",
    files: cover === undefined ? [file] : [file, cover],
    chapters: [],
    chapterKind: "chapters",
  };
}
