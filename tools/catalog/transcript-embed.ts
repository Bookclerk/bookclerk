// Adds what an episode's transcript says to its vector
// (docs/adr/global-catalog.md#transcripts).
//
// An episode can be searched for by its title and notes as soon as those are
// embedded. That step leaves the episodes with a transcript in files that
// wait, and each hour names those that are due in messages on a queue of
// their own. Its few consumers read the transcripts, a moment between two
// requests, and write the same rows again with vectors that also hold what is
// said. A site that does not answer is asked again hours later, twice.
//
// The new rows are filed as if they had been written right after the first
// ones, so an episode that has changed or gone since stays so.

import type { CatalogBucket } from "./bucket.ts";
import {
  embedAll,
  foundPrefix,
  markLateRows,
  type ChangesWork,
  type EmbeddedEpisode,
  type TextVectorsService,
} from "./episode-embed.ts";
import { fetchFeed } from "./feed-check.ts";
import { getText, listKeys } from "./feed-parts.ts";
import { recordKey } from "./records.ts";
import { gzip } from "./show-episodes.ts";
import {
  chooseTranscript,
  heardVector,
  MAX_TRANSCRIPT_BYTES,
  passagesOf,
  readTranscript,
} from "./transcript.ts";
import { quantize } from "./vector-files.ts";

/**
 * Transcripts in one file, which one consumer reads and embeds: at 11 s to
 * read and 15 s to embed at most, about seven minutes of the 15 it has.
 */
export const FILE_TRANSCRIPTS = 16;

/** Files one hour names; the rest wait for the next. */
export const TRANSCRIPT_FILES = 600;

/** Hours after which a site that did not answer is asked again. */
const AGAIN_AFTER: readonly number[] = [1, 6];

/** Milliseconds between two requests of a consumer. */
const PAUSE_MS = 1000;

/** How a transcript is asked for. */
const ASK = {
  accept: "text/vtt, application/x-subrip, text/plain, application/json, text/html, */*;q=0.1",
  most: MAX_TRANSCRIPT_BYTES,
  timeoutMs: 10_000,
};

/** An episode whose transcript waits to be read. */
export interface WaitingTranscript {
  /** The episode's row as it was written. */
  readonly row: EmbeddedEpisode;
  /** The transcript's address. */
  readonly page: string;
}

/** What names a file of waiting transcripts. */
interface WaitingFile {
  /** The hour from which it is due, hours since the Unix epoch. */
  readonly due: number;
  /** The set the episodes' rows are in. */
  readonly set: string;
  /** The changes file the episodes came from: `<hour>-<part>-<round>`. */
  readonly from: string;
  /** Its number among that file's, from 0. */
  readonly number: number;
  /** How often its sites were asked before. */
  readonly attempt: number;
}

/** A file of waiting transcripts, as its key is written. */
const WAITING_FILE =
  /^podcasts\/transcripts\/(\d{1,9})\/(\d{4}-\d{2})_(\d{1,9}-[0-9a-f]{2}-\d{1,3})_(\d{1,4})-(\d)\.jsonl$/;

/**
 * The key of a file of waiting transcripts.
 *
 * @param file - What names it.
 * @returns The object key.
 */
export function waitingKey({ due, set, from, number, attempt }: WaitingFile): string {
  return `podcasts/transcripts/${due}/${set}_${from}_${number}-${attempt}.jsonl`;
}

/**
 * What a key names.
 *
 * @param key - Any key.
 * @returns The file, or undefined for a key waitingKey does not write.
 */
export function parseWaitingKey(key: string): WaitingFile | undefined {
  const [, due, set = "", from = "", number, attempt] = WAITING_FILE.exec(key) ?? [];
  return due === undefined
    ? undefined
    : { due: Number(due), set, from, number: Number(number), attempt: Number(attempt) };
}

/** What made some rows' vectors. */
interface Made {
  /** The model. */
  readonly model: string;
  /** Its revision. */
  readonly revision: string;
}

/**
 * Writes a file of waiting transcripts: what made the rows' vectors, then a
 * WaitingTranscript a line.
 *
 * @param bucket - The catalog bucket.
 * @param file - What names it.
 * @param made - What made the vectors.
 * @param waiting - The transcripts.
 */
async function writeWaiting(
  bucket: CatalogBucket,
  file: WaitingFile,
  made: Made,
  waiting: readonly WaitingTranscript[],
): Promise<void> {
  const lines = [made, ...waiting].map((line) => `${JSON.stringify(line)}\n`);
  await bucket.put(waitingKey(file), new TextEncoder().encode(lines.join("")));
}

/**
 * Leaves the episodes of a piece that have a transcript for a later hour.
 *
 * @param bucket - The catalog bucket.
 * @param from - The changes file and the piece.
 * @param made - What made the rows' vectors.
 * @param work - The piece's episodes and their rows.
 */
export async function leaveTranscripts(
  bucket: CatalogBucket,
  from: Pick<WaitingFile, "due" | "set" | "from"> & {
    /** The piece, from 0. */
    readonly piece: number;
    /** Files a whole piece can fill. */
    readonly files: number;
  },
  made: Made,
  work: readonly {
    /** The episode. */
    readonly episode: ChangesWork["episodes"][number];
    /** Its row, a line of JSON. */
    readonly line: string;
  }[],
): Promise<void> {
  const waiting = work.flatMap(({ episode: { episode, language }, line }) => {
    const page = chooseTranscript(episode.tags?.transcripts ?? [], language)?.page;
    return page === undefined ? [] : [{ row: JSON.parse(line) as EmbeddedEpisode, page }];
  });
  for (let i = 0; i * FILE_TRANSCRIPTS < waiting.length; i++)
    await writeWaiting(
      bucket,
      { ...from, number: from.piece * from.files + i, attempt: 0 },
      made,
      waiting.slice(i * FILE_TRANSCRIPTS, (i + 1) * FILE_TRANSCRIPTS),
    );
}

/**
 * The files of transcripts that are due, longest due first.
 *
 * @param bucket - The catalog bucket.
 * @param hour - The hour, hours since the Unix epoch.
 * @returns At most TRANSCRIPT_FILES keys.
 */
export async function dueTranscripts(bucket: CatalogBucket, hour: number): Promise<string[]> {
  return (await listKeys(bucket, "podcasts/transcripts/"))
    .flatMap((key) => {
      const due = parseWaitingKey(key)?.due;
      return due === undefined || due > hour ? [] : [{ key, due }];
    })
    .sort((a, b) => a.due - b.due)
    .slice(0, TRANSCRIPT_FILES)
    .map(({ key }) => key);
}

/** What reading transcripts needs. */
export interface TranscriptTools {
  /** The catalog bucket. */
  readonly bucket: CatalogBucket;
  /** The model. */
  readonly vectors: TextVectorsService;
  /** Sends one request without following redirects. */
  readonly fetcher: typeof fetch;
  /** Waits some milliseconds. */
  readonly sleep: (ms: number) => Promise<void>;
  /** The time, milliseconds since the Unix epoch. */
  readonly clock: () => number;
}

/** A transcript that was read. */
interface Heard {
  /** The episode's row as it was written. */
  readonly row: EmbeddedEpisode;
  /** What is said. */
  readonly text: string;
  /** The passages to embed. */
  readonly passages: readonly string[];
}

/**
 * Asks for some transcripts, one after another. The other transcripts of a
 * site that is busy are not asked for.
 *
 * @param waiting - The transcripts.
 * @param tools - Requests, waiting and the clock.
 * @returns Those that can be used, and those whose sites did not answer.
 */
async function readAll(
  waiting: readonly WaitingTranscript[],
  { fetcher, sleep, clock }: TranscriptTools,
): Promise<{ heard: Heard[]; silent: WaitingTranscript[] }> {
  const heard: Heard[] = [];
  const silent: WaitingTranscript[] = [];
  const busy = new Set<string>();
  for (const [i, own] of waiting.entries()) {
    const { row, page } = own;
    const host = URL.parse(page)?.host ?? "";
    if (busy.has(host)) {
      silent.push(own);
      continue;
    }
    if (i > 0) await sleep(PAUSE_MS);
    const answer = await fetchFeed({ feed: page }, Math.floor(clock() / 1000), fetcher, ASK);
    if (answer.kind !== "body") {
      silent.push(own);
      if (answer.kind === "failed" && answer.busy) busy.add(host);
      continue;
    }
    if (answer.cut) continue;
    const text = readTranscript(answer.bytes, answer.type, row.language);
    if (text !== undefined) heard.push({ row, text, passages: passagesOf(text) });
  }
  return { heard, silent };
}

/**
 * A vector as a row holds it.
 *
 * @param text - int8 values in base64.
 * @returns The values.
 */
function vectorOf(text: string): Int8Array {
  return Int8Array.from(atob(text), (c) => c.charCodeAt(0));
}

/**
 * Reads the transcripts of one file, writes their episodes' rows again and
 * deletes the file. Each distinct batch of successful rows has its own
 * key, so a redelivery can never overwrite a different subset.
 *
 * @param key - The file; one that is no longer there is done.
 * @param tools - The bucket, the model and requests.
 * @returns How many episodes have what is said in their vector.
 * @throws Error when the model gives no vectors; the file then stays.
 */
export async function embedTranscripts(key: string, tools: TranscriptTools): Promise<number> {
  const { bucket, vectors: service, clock } = tools;
  const file = parseWaitingKey(key);
  if (file === undefined) throw new Error(`${key} is no file of transcripts`);
  // After every piece of the changes file (embedPiece), and before any later file.
  const piece = 10_000 * (file.attempt + 1) + file.number;
  const prefix = `${foundPrefix(file.set)}${file.from}-${piece}.`;
  const [head, ...lines] = ((await getText(bucket, key)) ?? "").split("\n");
  if (head === undefined || head === "") {
    // Another delivery may have deleted the input while our marker write failed.
    await markLateRows(bucket, file.set, clock(), prefix);
    return 0;
  }
  const made = JSON.parse(head) as Made;
  const waiting = lines
    .filter((line) => line !== "")
    .map((line) => JSON.parse(line) as WaitingTranscript);
  const { heard, silent } = await readAll(waiting, tools);
  const answer = await embedAll(
    service,
    heard.flatMap(({ passages }) => passages),
  );
  const rows: string[] = [];
  // Vectors of two models cannot be mixed: the rows then stay as they are.
  if (answer.made?.revision === made.revision) {
    let at = 0;
    for (const { row, text, passages } of heard) {
      const said = answer.vectors.slice(at, (at += passages.length)).map(vectorOf);
      const mixed = heardVector(vectorOf(row.vector), said, text, row.language);
      if (mixed === undefined) continue;
      const { vector } = quantize(mixed);
      const bytes = new Uint8Array(vector.buffer);
      rows.push(JSON.stringify({ ...row, vector: btoa(String.fromCharCode(...bytes)) }));
    }
  }
  if (rows.length > 0) {
    const text = [JSON.stringify({ ...made, gone: [] }), ...rows, ""].join("\n");
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
    await bucket.put(`${prefix}${recordKey(new Uint8Array(digest))}.jsonl.gz`, await gzip(text));
  }
  // Recover a prior failed marker even if all its sites are now unavailable.
  await markLateRows(bucket, file.set, clock(), rows.length === 0 ? prefix : undefined);
  const wait = AGAIN_AFTER[file.attempt];
  if (silent.length > 0 && wait !== undefined) {
    const due = Math.floor(clock() / 3_600_000) + wait;
    await writeWaiting(bucket, { ...file, due, attempt: file.attempt + 1 }, made, silent);
  }
  await bucket.delete([key]);
  return rows.length;
}

/** A file of transcripts to read. */
export interface TranscriptMessage {
  /** The file's object key. */
  readonly transcripts: string;
}
