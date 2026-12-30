// The queue that has new shows and episodes embedded side by side
// (docs/adr/global-catalog.md#episode-vectors).
//
// The hourly run names each file of changes in a message, and Cloudflare
// Queues runs as many consumers at once as wrangler.toml allows. A consumer
// embeds one piece of its file and sends the next piece as a message of its
// own, so one file's pieces follow each other and different files do not
// wait for each other. The files in the bucket are the record of what is
// left, not the queue: a file is deleted once all of it is kept, and the
// next hour names again whatever is still there. A lost, repeated or given
// up message therefore costs time and never an episode, and no dead-letter
// queue is needed.

import type { CatalogBucket } from "./bucket.ts";
import {
  dueTranscripts,
  embedTranscripts,
  type TranscriptMessage,
  type TranscriptTools,
} from "./transcript-embed.ts";
import {
  embedPiece,
  embedShows,
  waitingChanges,
  waitingShows,
  type TextVectorsService,
} from "./episode-embed.ts";

/** Files of changed shows one hour names; a usual week leaves two or three. */
const SHOW_FILES = 10;

/** Most messages Queues takes in one call. */
const SEND_BATCH = 100;

/** Milliseconds in an hour. */
const HOUR_MS = 3_600_000;

/** One piece of a file of changes to embed. */
export interface EmbedMessage {
  /** The file's object key. */
  readonly file: string;
  /** The piece, from 0. */
  readonly piece: number;
  /** For a file of shows: what its rows are named by, so that a repeat writes the same files. */
  readonly shows?: {
    /** The hour that named the file, hours since the Unix epoch. */
    readonly hour: number;
    /** The file's number among that hour's, from 0. */
    readonly number: number;
  };
}

/** The queue of transcripts, as wrangler.toml names it. Few of its consumers run at once. */
export const TRANSCRIPT_QUEUE = "bookclerk-catalog-transcripts";

/** The part of the transcripts' queue that sends. */
export type TranscriptSender = Pick<Queue<TranscriptMessage>, "sendBatch">;

/** The part of a queue's binding that sends. */
export type EmbedSender = Pick<Queue<EmbedMessage>, "send" | "sendBatch">;

/**
 * Names every file that waits in a message.
 *
 * @param bucket - The catalog bucket.
 * @param queue - The queue.
 * @param hour - The run's hour, hours since the Unix epoch.
 * @returns How many files were named.
 */
export async function queueChanges(
  bucket: CatalogBucket,
  queue: EmbedSender,
  hour: number,
): Promise<number> {
  const [shows, episodes] = await Promise.all([waitingShows(bucket), waitingChanges(bucket)]);
  const messages: EmbedMessage[] = [
    ...shows
      .slice(0, SHOW_FILES)
      .map((file, number) => ({ file, piece: 0, shows: { hour, number } })),
    ...episodes.map((file) => ({ file, piece: 0 })),
  ];
  for (let at = 0; at < messages.length; at += SEND_BATCH)
    await queue.sendBatch(messages.slice(at, at + SEND_BATCH).map((body) => ({ body })));
  return messages.length;
}

/**
 * Names every file of transcripts that is due in a message.
 *
 * @param bucket - The catalog bucket.
 * @param queue - The transcripts' queue.
 * @param hour - The run's hour, hours since the Unix epoch.
 * @returns How many files were named.
 */
export async function queueTranscripts(
  bucket: CatalogBucket,
  queue: TranscriptSender,
  hour: number,
): Promise<number> {
  const files = await dueTranscripts(bucket, hour);
  for (let at = 0; at < files.length; at += SEND_BATCH)
    await queue.sendBatch(
      files.slice(at, at + SEND_BATCH).map((transcripts) => ({ body: { transcripts } })),
    );
  return files.length;
}

/**
 * Reads the transcripts a batch of messages names. As with changes, a file
 * that fails waits for the next hour's run in the end.
 *
 * @param messages - The messages.
 * @param tools - The bucket, the model and requests; undefined while embedding
 *   is switched off, and then the messages are dropped and their files wait.
 */
export async function consumeTranscripts(
  messages: readonly Pick<Message<TranscriptMessage>, "body" | "ack" | "retry">[],
  tools: TranscriptTools | undefined,
): Promise<void> {
  for (const message of messages) {
    try {
      if (tools !== undefined) await embedTranscripts(message.body.transcripts, tools);
      message.ack();
    } catch (error) {
      console.error(error);
      message.retry();
    }
  }
}

/** What a consumer needs. */
export interface EmbedTools {
  /** The catalog bucket. */
  readonly bucket: CatalogBucket;
  /** Takes the message of a file's next piece. */
  readonly queue: EmbedSender;
  /** The model. */
  readonly vectors: TextVectorsService;
  /** Whether episodes' transcripts are read (embedPiece). */
  readonly transcripts: boolean;
  /** The time, milliseconds since the Unix epoch. */
  readonly clock: () => number;
}

/**
 * Embeds the pieces a batch of messages names. A piece that fails is tried
 * again as often as wrangler.toml says; after that its file waits for the
 * next hour's run.
 *
 * @param messages - The messages.
 * @param tools - The bucket, the queue and the model; undefined while
 *   embedding is switched off, and then the messages are dropped and their
 *   files wait.
 */
export async function consumeChanges(
  messages: readonly Pick<Message<EmbedMessage>, "body" | "ack" | "retry">[],
  tools: EmbedTools | undefined,
): Promise<void> {
  for (const message of messages) {
    if (tools === undefined) {
      message.ack();
      continue;
    }
    const { bucket, queue, vectors, transcripts, clock } = tools;
    const { file, piece, shows } = message.body;
    try {
      const { more } =
        shows === undefined
          ? await embedPiece(
              bucket,
              file,
              piece,
              Math.floor(clock() / HOUR_MS),
              vectors,
              transcripts,
            )
          : await embedShows(bucket, file, shows.number, piece, shows.hour, vectors);
      if (more) await queue.send({ ...message.body, piece: piece + 1 });
      message.ack();
    } catch (error) {
      console.error(error);
      message.retry();
    }
  }
}
