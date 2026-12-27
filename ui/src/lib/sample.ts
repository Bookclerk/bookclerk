/**
 * Where the "Sample" control of a title's details finds audio.
 *
 * A sample is a short preview, not listening: it plays in the player bar
 * through the sample player (`samplePlayer.ts`), outside the book
 * {@link Player}, so it reports no position, keeps no bookmark and never
 * reaches recommendations.
 *
 * @module
 */

import {
  editionSampleUrl,
  fetchTitleSample,
  type SampleFormat,
  type TitleMetaQuery,
  type TitleSample,
  type TitleSampleQuery,
} from "@/lib/api";
import type { Player } from "@/lib/player";

/** Path prefix of the store samples this daemon serves for storefronts. */
export const STORE_SAMPLE_PREFIX = "/api/samples/";

/**
 * Whether a path from the title-sample answer is one this page may load:
 * a same-origin store-sample path, never an absolute or protocol-relative
 * URL.
 *
 * @param path - `sample_path` as the daemon answered it.
 * @returns True for `/api/samples/<token>` paths only.
 */
export function isStoreSamplePath(path: string): boolean {
  return (
    path.startsWith(STORE_SAMPLE_PREFIX) &&
    path.length > STORE_SAMPLE_PREFIX.length &&
    !/[\s\\?#]/.test(path) &&
    !path.slice(STORE_SAMPLE_PREFIX.length).includes("/")
  );
}

/**
 * What the sample of a title depends on: the held edition and the
 * identifiers the store lookup uses. When enrichment changes it, the
 * sample is looked up again.
 *
 * @param editionId - The library edition, when the title is held.
 * @param query - The title, as sent to title-meta.
 * @returns A string equal for equal sources.
 */
export function sampleSourceKey(
  editionId: string | null | undefined,
  query: TitleMetaQuery,
): string {
  const editions = (query.store_editions ?? []).map(
    (edition) => `${edition.source}:${edition.product_id}`,
  );
  return JSON.stringify([editionId ?? "", query.asin ?? "", query.isbn ?? "", editions]);
}

/** A sample the details can play, and where it was cut from. */
export type FoundSample = {
  /** Same-origin URL of the audio. */
  url: string;
  /** Cut from the held edition, or a storefront's public sample. */
  kind: "edition" | "store";
};

/** Asks the daemon which sample a title can play (its title-sample route). */
export type SampleLookup = (query: TitleSampleQuery) => Promise<TitleSample>;

/**
 * Says whether this browser can play a media type, as
 * `HTMLMediaElement.canPlayType` does: `""`, `"maybe"` or `"probably"`.
 */
export type CanPlay = (contentType: string) => string;

/** A format name the sample routes may take: short, lower-case letters and digits. */
const FORMAT_NAME = /^[a-z0-9]{1,16}$/;

/**
 * Asks a detached audio element which media types it can play; outside a
 * browser nothing is playable, so the daemon's default is used.
 *
 * @param contentType - The media type to test.
 * @returns The element's answer, or `""` where there is no `Audio`.
 */
export function browserCanPlay(contentType: string): string {
  if (typeof Audio === "undefined") return "";
  return new Audio().canPlayType(contentType);
}

/**
 * Picks the format a sample is fetched in, the way a picture's `srcset`
 * lets the browser choose: the first offered format, best first, that the
 * audio element says it can play. The daemon re-encodes every format at a
 * constant bit rate, so each has an exact size and seeks by byte range.
 *
 * @param formats - The offered formats, best first.
 * @param canPlay - The browser's answer for a media type.
 * @returns The format's name, or `null` to take the daemon's default (MP3).
 */
export function chooseSampleFormat(
  formats: readonly SampleFormat[] | undefined,
  canPlay: CanPlay = browserCanPlay,
): string | null {
  for (const offered of formats ?? []) {
    if (!FORMAT_NAME.test(offered.format)) continue;
    if (canPlay(offered.content_type) !== "") return offered.format;
  }
  return null;
}

/**
 * Adds the chosen format to a sample URL.
 *
 * @param url - The sample's same-origin URL, without a query.
 * @param format - The chosen format, or `null` for the default.
 * @returns The URL to load.
 */
function withFormat(url: string, format: string | null): string {
  return format ? `${url}?format=${format}` : url;
}

/**
 * Reads a title-sample answer: the held edition's sample when one was
 * offered for that edition, else a same-origin store sample, else none.
 * Paths are rebuilt or checked here, never loaded as given; the format is
 * the first offered one the browser can play.
 *
 * @param answer - The daemon's answer.
 * @param editionId - The edition that was asked about, when any.
 * @param canPlay - The browser's answer for a media type.
 * @returns The sample to offer, or `null`.
 */
export function readSample(
  answer: TitleSample,
  editionId?: string | null,
  canPlay: CanPlay = browserCanPlay,
): FoundSample | null {
  const format = chooseSampleFormat(answer.formats, canPlay);
  if (editionId && answer.edition_sample_path?.trim()) {
    return { url: withFormat(editionSampleUrl(editionId), format), kind: "edition" };
  }
  const path = answer.sample_path?.trim();
  if (path && isStoreSamplePath(path)) return { url: withFormat(path, format), kind: "store" };
  return null;
}

/**
 * Finds the sample a title's details can offer, before any control is
 * shown: one cut from the edition this library holds when this node can,
 * else the public sample a storefront that listed the title offers. The
 * stores are asked only when the held edition gives none, so a held book
 * never calls out to a store.
 *
 * @param editionId - The library edition, when the title is held.
 * @param query - The title, as sent to title-meta.
 * @param lookup - Asks the daemon (the title-sample route).
 * @returns The sample, or `null` when none can be played here, so the
 *   details show no sample control.
 * @throws When the lookup itself fails (offline, a timeout, a server error).
 */
export async function findSample(
  editionId: string | null | undefined,
  query: TitleMetaQuery,
  lookup: SampleLookup = fetchTitleSample,
): Promise<FoundSample | null> {
  if (!query.title.trim() && !query.asin?.trim() && !query.isbn?.trim()) return null;
  return readSample(await lookup({ ...query, edition_id: editionId || null }), editionId);
}

/**
 * The storefront sample to fall back on when the held edition's sample
 * could not be played (its audio failed to load or decode).
 *
 * @param query - The title, as sent to title-meta.
 * @param lookup - Asks the daemon (the title-sample route).
 * @returns A store sample, or `null` when no store offers one.
 * @throws When the lookup itself fails.
 */
export async function storeSampleFallback(
  query: TitleMetaQuery,
  lookup: SampleLookup = fetchTitleSample,
): Promise<FoundSample | null> {
  if (!query.title.trim() && !query.asin?.trim() && !query.isbn?.trim()) return null;
  const found = readSample(await lookup({ ...query, edition_id: null }), null);
  return found?.kind === "store" ? found : null;
}

/**
 * Finds a sample the listener pressed, as a choice among the others: a
 * book or sample they start meanwhile, or a sign-out, comes first.
 *
 * @param player - The page's book player.
 * @param find - Looks the sample up.
 * @returns The sample, `null` when there is none, and `"overtaken"` when it
 *   is no longer what the listener asked for last.
 * @throws When the lookup fails while it is still wanted.
 */
export async function findPressedSample(
  player: Pick<Player, "claim" | "drop">,
  find: () => Promise<FoundSample | null>,
): Promise<FoundSample | null | "overtaken"> {
  const latest = player.claim();
  let sample: FoundSample | null = null;
  try {
    sample = await find();
    return latest() ? sample : "overtaken";
  } catch (err) {
    if (!latest()) return "overtaken";
    throw err;
  } finally {
    player.drop(latest, sample !== null);
  }
}

/**
 * Pauses the book player before a sample starts, so two recordings never
 * play over each other. Pausing reports the book's own position as usual
 * and records nothing about the sample. A book still being looked up to
 * play, by a press or as the next in Up next, gives way as well: the
 * sample is the later choice.
 *
 * @param player - The page's book player.
 */
export function pauseBookFor(player: Pick<Player, "pause" | "state" | "claim" | "drop">): void {
  player.drop(player.claim());
  const status = player.state.status;
  if (status === "playing" || status === "loading") player.pause();
}
