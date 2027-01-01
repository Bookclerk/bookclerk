// Turns new and changed episodes into rows that can be searched
// (docs/adr/global-catalog.md#episode-vectors).
//
// The hourly run reads the changes its checks wrote, has the texts embedded
// by the model in a Container (text-embedder.ts), and keeps each episode's words and vector for the next
// build of the month's search set. A changes file is deleted once all of it
// is kept, so one that failed, or was written while no model was bound,
// waits for the next hour. Doing a piece again writes the same file again.

import type { CatalogBucket } from "./bucket.ts";
import type { ChangedShow, PublishedEpisode } from "./feed-check.ts";
import { EPISODE_MINUTE, LATE_TRANSCRIPTS, SHOWS_SET } from "./episode-sets.ts";
import { getText, listKeys } from "./feed-parts.ts";
import { cut } from "./feed-values.ts";
import { daysOf } from "./podcast-job.ts";
import { factsOf, type ShowFacts } from "./show-about.ts";
import { gzip } from "./show-episodes.ts";
import { FILE_TRANSCRIPTS, leaveTranscripts } from "./transcript-embed.ts";
import { MAX_DIMS, MIN_DIMS, MODEL_PATTERN, quantize, REVISION_PATTERN } from "./vector-files.ts";

/** What embeds texts (text-embedder.ts). */
export interface TextVectorsService {
  /** One vector a text, in their order, and the model that made them, or why there are none. */
  embed(
    texts: readonly string[],
  ): Promise<
    | { ok: true; model: string; revision: string; vectors: readonly Float32Array[] }
    | { ok: false; reason: string }
  >;
}

/**
 * Characters of an episode's notes that are embedded. An
 * episode says what it is about first; links and sponsors follow.
 */
export const EMBED_NOTES = 500;

/** Characters of an episode's notes whose words can be searched for. */
export const WORD_NOTES = 4000;

/** Texts sent to the model at a time; it takes no more. */
export const EMBED_BATCH = 64;

/** Episodes of one changes file kept in one file, which is one step of the run. */
export const PIECE_EPISODES = 512;

/** Most changes files one hour's run embeds; the rest wait for the next. */
export const FILES_AN_HOUR = 256;

/** Where changes wait to be embedded (changesKeys). */
export const CHANGES_FILE = /^podcasts\/changes\/(\d{1,9})\/([0-9a-f]{2}-\d{1,3})\.jsonl$/;

/**
 * Puts changes files in the order they were written.
 *
 * @param keys - Object keys; others than changes files are left out.
 * @returns The files by hour, part and round.
 */
export function changesOrder(keys: readonly string[]): string[] {
  return keys
    .flatMap((key) => {
      const [, hour, name] = CHANGES_FILE.exec(key) ?? [];
      const [part = "", round] = name?.split("-") ?? [];
      return hour === undefined
        ? []
        : [{ key, order: [Number(hour), parseInt(part, 16), Number(round)] }];
    })
    .sort(byOrder)
    .map(({ key }) => key);
}

/** A key and the numbers it is sorted by. */
interface Ordered {
  /** The key. */
  readonly key: string;
  /** The numbers, the weightiest first. */
  readonly order: readonly number[];
}

/**
 * Compares two keys by their numbers.
 *
 * @param a - One.
 * @param b - The other; it has as many numbers.
 * @returns Below 0 when the first comes first.
 */
function byOrder(a: Ordered, b: Ordered): number {
  const at = a.order.findIndex((n, i) => n !== b.order[i]);
  return at < 0 ? 0 : (a.order[at] as number) - (b.order[at] as number);
}

/**
 * An episode's key in search: 16 hex digits of its show's number, then its
 * id. Both can be read back from it.
 *
 * @param show - The show's Podcast Index number.
 * @param id - The episode's id, 16 hex digits.
 * @returns 32 hex digits.
 */
export function episodeKey(show: number, id: string): string {
  return show.toString(16).padStart(16, "0") + id;
}

/**
 * What an episode's key names.
 *
 * @param key - 32 hex digits.
 * @returns The show and the episode's id.
 */
export function episodeOf(key: string): { show: number; id: string } {
  return { show: parseInt(key.slice(0, 16), 16), id: key.slice(16) };
}

/**
 * Cuts a text between words.
 *
 * @param text - The text.
 * @param most - Most characters kept.
 * @returns The start of it, never half a character.
 */
function start(text: string, most: number): string {
  if (text.length <= most) return text;
  const space = text.slice(0, most + 1).search(/\s\S*$/);
  return cut(text, space > most / 2 ? space : most);
}

/**
 * The text an episode is embedded from: its title, its show's, and how its
 * notes begin.
 *
 * @param episode - The episode.
 * @param show - Its show's title.
 * @returns The text, a line for each.
 */
export function episodeText(
  { title, notes }: Pick<PublishedEpisode, "title" | "notes">,
  show: string,
): string {
  // The model takes some control characters for marks of its own.
  return [title, show, start(notes, EMBED_NOTES)]
    .map((part) => part.replace(/\p{Cc}+/gu, " ").trim())
    .filter((part) => part !== "")
    .join("\n");
}

/**
 * What an episode can be found by besides its title and notes: the people
 * in it, the places it names, its season's name and its highlights' titles.
 * Only its words count; the vector is of what it is about.
 *
 * @param episode - The episode.
 * @returns A line for each name; empty when its tags name nothing.
 */
export function namedIn({ tags }: Pick<PublishedEpisode, "tags">): string {
  const names = [
    ...(tags?.people ?? []).map(({ name }) => name),
    ...(tags?.places ?? []).map(({ name }) => name),
    tags?.seasonName ?? "",
    ...(tags?.soundbites ?? []).map(({ title }) => title ?? ""),
  ];
  return [...new Set(names)].filter((name) => name !== "").join("\n");
}

/** An episode ready to be put in a search set. */
export interface EmbeddedEpisode {
  /** Its key (episodeKey). */
  readonly key: string;
  /** Its title. */
  readonly title: string;
  /** Its show's title. */
  readonly show: string;
  /** Its show's language tag as the feed writes it. */
  readonly language?: string;
  /** When it was published, seconds since the Unix epoch. */
  readonly at?: number;
  /** What its tags name (namedIn) and the start of its notes, for their words. */
  readonly notes: string;
  /** Its vector as int8 in base64 (quantize). */
  readonly vector: string;
}

/** A show ready to be put in a search set. */
export interface EmbeddedShow extends EmbeddedEpisode {
  /** Its author, as the feed names them. */
  readonly author?: string;
  /** Its podcast GUID. */
  readonly guid?: string;
  /** Its feed's address. */
  readonly feed?: string;
}

/** What one changes file asks for. */
export interface ChangesWork {
  /**
   * Keys whose rows so far are gone: an episode's that was removed or
   * changed, or a show's 16 digits for all it had before.
   */
  readonly gone: readonly string[];
  /** What the feeds' tags say of their shows, where that changed. */
  readonly shows: readonly ShowFacts[];
  /** The episodes to embed, each with its key and its show's title and language tag. */
  readonly episodes: readonly {
    readonly episode: PublishedEpisode;
    readonly key: string;
    readonly show: string;
    readonly language?: string | undefined;
  }[];
}

/**
 * Reads what a changes file asks for.
 *
 * @param text - The file, written by checkPart.
 * @returns What is gone and what is new.
 */
export function changesWork(text: string): ChangesWork {
  const gone: string[] = [];
  const shows: ShowFacts[] = [];
  const episodes: ChangesWork["episodes"][number][] = [];
  for (const line of text.split("\n")) {
    if (line === "") continue;
    const change = JSON.parse(line) as ChangedShow;
    if (change.replaced === true) gone.push(episodeKey(change.show, ""));
    for (const id of [...change.removed, ...(change.changed ?? [])])
      gone.push(episodeKey(change.show, id));
    if (change.tags !== undefined) shows.push(factsOf(change.show, change.tags));
    for (const episode of change.episodes) {
      const show = change.title ?? "";
      if (episodeText(episode, show) !== "")
        episodes.push({
          episode,
          key: episodeKey(change.show, episode.id),
          show,
          language: change.language,
        });
    }
  }
  return { gone, shows, episodes };
}

/**
 * An episode as a line of a file of rows, its key first.
 *
 * @param work - The episode, its key and its show's title.
 * @param vector - Its vector as int8 in base64.
 * @returns A line of JSON (EmbeddedEpisode).
 */
export function rowLine(
  { episode, key, show, language }: ChangesWork["episodes"][number],
  vector: string,
): string {
  const row: EmbeddedEpisode = {
    key,
    title: episode.title,
    show,
    ...(language === undefined ? {} : { language }),
    ...(episode.at === undefined ? {} : { at: episode.at }),
    notes: start([namedIn(episode), episode.notes].join("\n").trim(), WORD_NOTES),
    vector,
  };
  return JSON.stringify(row);
}

/**
 * The month an hour is in.
 *
 * @param hour - Hours since the Unix epoch.
 * @returns `YYYY-MM`.
 */
export function monthOf(hour: number): string {
  return new Date(hour * 3_600_000).toISOString().slice(0, 7);
}

/**
 * Has some texts embedded.
 *
 * @param service - The model.
 * @param texts - The texts.
 * @returns Their vectors as int8 in base64, and what made them.
 * @throws Error when the model answers none, or something else than one
 *   vector a text, all by one revision.
 */
export async function embedAll(
  service: TextVectorsService,
  texts: readonly string[],
): Promise<{ made: { model: string; revision: string } | undefined; vectors: string[] }> {
  const vectors: string[] = [];
  let made: { model: string; revision: string } | undefined;
  for (let at = 0; at < texts.length; at += EMBED_BATCH) {
    const batch = texts.slice(at, at + EMBED_BATCH);
    const answer = await service.embed(batch);
    if (!answer.ok) throw new Error(`no vectors: ${answer.reason}`);
    const { model, revision } = answer;
    const dims = answer.vectors[0]?.length ?? 0;
    if (
      answer.vectors.length !== batch.length ||
      dims < MIN_DIMS ||
      dims > MAX_DIMS ||
      answer.vectors.some((vector) => vector.length !== dims) ||
      !MODEL_PATTERN.test(model) ||
      !REVISION_PATTERN.test(revision)
    )
      throw new Error("the model answered something else than a vector a text");
    if (made !== undefined && made.revision !== revision)
      throw new Error("the model changed on the way");
    made = { model, revision };
    for (const values of answer.vectors) {
      const { vector } = quantize(Array.from(values));
      vectors.push(btoa(String.fromCharCode(...new Uint8Array(vector.buffer))));
    }
  }
  return { made, vectors };
}

/**
 * The changes files that wait, oldest first.
 *
 * @param bucket - The catalog bucket.
 * @returns At most FILES_AN_HOUR object keys.
 */
export async function waitingChanges(bucket: CatalogBucket): Promise<string[]> {
  return changesOrder(await listKeys(bucket, "podcasts/changes/")).slice(0, FILES_AN_HOUR);
}

/**
 * Marks rows written after their source month's closing build began.
 * A retry during a catch-up build must leave a newer marker. Always call
 * after the rows are durable, before acknowledging the input file.
 *
 * @param bucket - The catalog bucket.
 * @param month - The rows' source month.
 * @param now - Current time in milliseconds since the Unix epoch.
 * @param prior - When a redelivery wrote no rows, check this prefix for an earlier success.
 */
export async function markLateRows(
  bucket: CatalogBucket,
  month: string,
  now: number,
  prior?: string,
): Promise<void> {
  const day = new Date(now - EPISODE_MINUTE * 60_000).toISOString().slice(0, 10);
  if (month >= day.slice(0, 7)) return;
  if (prior !== undefined && (await bucket.list(prior)).keys.length === 0) return;
  await bucket.put(`${LATE_TRANSCRIPTS}${month}/${day}`, Uint8Array.of(1));
}

/**
 * Embeds one piece of a changes file and keeps it; the last piece deletes
 * the file.
 *
 * The piece is gzipped JSON lines at
 * `podcasts/found/<month>/<hour>-<part>-<round>-<piece>.jsonl.gz`, under the
 * month of the original change even on a late retry. First
 * what made the vectors, with the keys that are gone and what the feeds say
 * of their shows in the first piece, then an EmbeddedEpisode a line. The
 * episodes that have a transcript are left for a later hour
 * (transcript-embed.ts).
 *
 * @param bucket - The catalog bucket.
 * @param key - The file.
 * @param piece - The piece, from 0.
 * @param clock - The time in milliseconds, for late rows and queued transcripts only.
 * @param service - The model.
 * @param transcripts - Whether episodes' transcripts are read at all; without
 *   it none are left for later.
 * @returns How many episodes were embedded, and whether more pieces follow.
 *   A file that is no longer there has none.
 * @throws Error when the model gives no vectors; the file then stays.
 */
export async function embedPiece(
  bucket: CatalogBucket,
  key: string,
  piece: number,
  clock: () => number,
  service: TextVectorsService,
  transcripts: boolean,
): Promise<{ embedded: number; more: boolean }> {
  const [, hour = "", name = ""] = CHANGES_FILE.exec(key) ?? [];
  if (name === "") throw new Error(`${key} is no changes file`);
  const set = monthOf(Number(hour));
  const text = await getText(bucket, key);
  if (text === undefined) return { embedded: 0, more: false };
  const { gone, shows, episodes } = changesWork(text);
  const from = piece * PIECE_EPISODES;
  const own = episodes.slice(from, from + PIECE_EPISODES);
  const { made, vectors } = await embedAll(
    service,
    own.map(({ episode, show }) => episodeText(episode, show)),
  );
  const head = { ...made, ...(piece === 0 ? { gone, shows } : { gone: [] }) };
  const lines = own.map((work, i) => rowLine(work, vectors[i] ?? ""));
  if (own.length > 0 || (piece === 0 && gone.length + shows.length > 0)) {
    await bucket.put(
      `${foundPrefix(set)}${hour}-${name}-${piece}.jsonl.gz`,
      await gzip([JSON.stringify(head), ...lines, ""].join("\n")),
    );
    await markLateRows(bucket, set, clock());
  }
  if (transcripts && made !== undefined)
    await leaveTranscripts(
      bucket,
      {
        // An hourly run can still be listing transcripts after sending this piece.
        due: Math.floor(clock() / 3_600_000) + 1,
        set,
        from: `${hour}-${name}`,
        piece,
        files: PIECE_EPISODES / FILE_TRANSCRIPTS,
      },
      made,
      own.map((episode, i) => ({ episode, line: lines[i] as string })),
    );
  const more = from + PIECE_EPISODES < episodes.length;
  if (!more) await bucket.delete([key]);
  return { embedded: own.length, more };
}

/** What the weekly list left of shows that are new or changed (podcast-job.ts). */
const SHOW_CHANGES =
  /^podcasts\/show-changes\/(\d{4}-\d{2}-\d{2})\/(?:texts-(\d{3})\.jsonl|removed\.txt)$/;

/**
 * Orders each file by its source export, even after a later export finishes.
 *
 * @param key - The file the weekly list left.
 * @returns The hour, part and round in foundOrder. Removals come first.
 */
function showSource(key: string): string | undefined {
  const match = SHOW_CHANGES.exec(key);
  const day = daysOf(match?.[1] ?? "");
  if (day === undefined || day < 0) return undefined;
  const number = match?.[2];
  return `${day * 24}-${number === undefined ? "fe-0" : `ff-${Number(number)}`}`;
}

/** Most characters of a show's text that are embedded: a batch of them must fit one call. */
export const SHOW_TEXT = 6000;

/**
 * A show's own key in search.
 *
 * @param show - Its Podcast Index number.
 * @returns 32 hex digits: an episode's key whose id is all zeros.
 */
export function showKey(show: number): string {
  return episodeKey(show, "0".repeat(16));
}

/** A line of the weekly list's texts (scripts/import-podcasts.ts). */
export interface ShowText {
  /** The show's catalog id, 32 hex digits. */
  readonly id: string;
  /** Its Podcast Index number. */
  readonly show: number;
  /** Its title. */
  readonly title: string;
  /** Its author, as the feed names them. */
  readonly author?: string;
  /** Its language tag as the feed writes it. */
  readonly language?: string;
  /** Its podcast GUID. */
  readonly guid?: string;
  /** Its feed's address. */
  readonly feed?: string;
  /** What it is embedded from. */
  readonly text: string;
  /** Categories and description, absent in files queued before version 2. */
  readonly words?: string;
}

/**
 * A show as a line of a file of rows.
 *
 * @param show - The show.
 * @param vector - Its vector as int8 in base64.
 * @returns A line of JSON (EmbeddedShow); its show's title is empty.
 */
export function showRow(
  { id: _id, show, title, text, words, ...rest }: ShowText,
  vector: string,
): string {
  const row: EmbeddedShow = {
    key: showKey(show),
    title,
    show: "",
    ...rest,
    // Earlier exports kept those words only in the embedding text.
    notes: words ?? text.replace(/\p{Cc}+/gu, "\n").trim(),
    vector,
  };
  return JSON.stringify(row);
}

/**
 * The files of shows that wait, oldest first.
 *
 * @param bucket - The catalog bucket.
 * @returns Their keys.
 */
export async function waitingShows(bucket: CatalogBucket): Promise<string[]> {
  return (await listKeys(bucket, "podcasts/show-changes/"))
    .filter((key) => showSource(key) !== undefined)
    .sort();
}

/**
 * Embeds one piece of the shows the weekly list left and keeps it, as
 * embedPiece does with episodes; the last piece deletes the file. Shows
 * taken off the list are kept as gone.
 *
 * @param bucket - The catalog bucket.
 * @param key - The file.
 * @param piece - The piece, from 0.
 * @param service - The model.
 * @returns How many shows were embedded, and whether more pieces follow.
 * @throws Error for an invalid file or when the model gives no vectors.
 */
export async function embedShows(
  bucket: CatalogBucket,
  key: string,
  piece: number,
  service: TextVectorsService,
): Promise<{ embedded: number; more: boolean }> {
  const source = showSource(key);
  if (source === undefined) throw new Error("no show changes at this key");
  const lines = ((await getText(bucket, key)) ?? "").split("\n").filter((line) => line !== "");
  const removed = key.endsWith(".txt");
  const from = piece * PIECE_EPISODES;
  const own = removed
    ? []
    : lines.slice(from, from + PIECE_EPISODES).map((line) => JSON.parse(line) as ShowText);
  // `<catalog id> <number>` a line.
  const gone = removed ? lines.map((line) => showKey(Number(line.split(" ")[1]))) : [];
  const { made, vectors } = await embedAll(
    service,
    own.map(({ text }) => cut(text, SHOW_TEXT)),
  );
  const rows = own.map((show, i) => showRow(show, vectors[i] ?? ""));
  if (rows.length > 0 || gone.length > 0)
    await bucket.put(
      `${foundPrefix(SHOWS_SET)}${source}-${piece}.jsonl.gz`,
      await gzip([JSON.stringify({ ...made, gone }), ...rows, ""].join("\n")),
    );
  const more = !removed && from + PIECE_EPISODES < lines.length;
  if (!more) await bucket.delete([key]);
  return { embedded: own.length, more };
}

/** Rows of an embedded piece or a batch of transcript results with its content digest. */
const FOUND_FILE =
  /^podcasts\/found\/(\d{4}-\d{2}|seed-\d{2}|shows)\/(\d{1,9})-([0-9a-f]{2})-(\d{1,3})-(\d{1,6})(?:\.([0-9a-f]{64}))?\.jsonl\.gz$/;

/**
 * The folder of a set's rows.
 *
 * @param set - The set's name.
 * @returns The prefix of their keys.
 */
export function foundPrefix(set: string): string {
  return `podcasts/found/${set}/`;
}

/**
 * Whether a key is that of a file of rows.
 *
 * @param key - Any key.
 * @returns True for a file of episode, show or transcript rows.
 */
export function isFoundFile(key: string): boolean {
  return FOUND_FILE.test(key);
}

/**
 * Puts files of rows in the order they were written.
 *
 * @param keys - Their keys; others are left out.
 * @returns The keys by hour, part, round and piece, then by digest for competing deliveries.
 */
export function foundOrder(keys: readonly string[]): string[] {
  return (
    keys
      .flatMap((key) => {
        const [, , hour, part, round, piece, digest = ""] = FOUND_FILE.exec(key) ?? [];
        if (part === undefined) return [];
        return [
          { key, digest, order: [Number(hour), parseInt(part, 16), Number(round), Number(piece)] },
        ];
      })
      // The digest makes overlapping deliveries deterministic, even for unordered listings.
      .sort((a, b) => byOrder(a, b) || a.digest.localeCompare(b.digest))
      .map(({ key }) => key)
  );
}
