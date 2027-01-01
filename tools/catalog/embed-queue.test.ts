// The queue of files to embed, against a bucket and a queue in memory.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  consumeChanges,
  queueChanges,
  type EmbedMessage,
  type EmbedSender,
  type EmbedTools,
} from "./embed-queue.ts";
import { foundOrder, PIECE_EPISODES, type TextVectorsService } from "./episode-embed.ts";
import { changesKeys } from "./feed-parts.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import worker, { type Env } from "./worker.ts";

/** An hour of 29 December 2026. */
const HOUR = Date.UTC(2026, 11, 29, 8) / 3_600_000;

/** A file of shows the weekly list left. */
const SHOWS = "podcasts/show-changes/2026-12-26/texts-000.jsonl";

/** A model that answers a vector a text. */
const MODEL: TextVectorsService = {
  embed: async (texts) => ({
    ok: true,
    model: "bookclerk-a8m-1",
    revision: "0".repeat(32),
    vectors: texts.map(() => new Float32Array(16).fill(1)),
  }),
};

/**
 * A changes file.
 *
 * @param count - Its new episodes.
 * @param page - Optional transcript address.
 * @returns Its bytes.
 */
function change(count: number, page?: string): Uint8Array {
  const episodes = Array.from({ length: count }, (_, i) => ({
    id: i.toString(16).padStart(16, "0"),
    guid: `g${i}`,
    title: `Episode ${i}`,
    notes: "",
    kind: "full",
    explicit: false,
    ...(page === undefined ? {} : { tags: { transcripts: [{ page, type: "text/vtt" }] } }),
  }));
  return new TextEncoder().encode(
    `${JSON.stringify({ show: 7, title: "Show", episodes, removed: [] })}\n`,
  );
}

/**
 * A queue that keeps what is sent.
 *
 * @returns The queue, its messages, and the size of each batch.
 */
function memoryQueue(): { queue: EmbedSender; sent: EmbedMessage[]; batches: number[] } {
  const sent: EmbedMessage[] = [];
  const batches: number[] = [];
  const queue = {
    send: async (body: EmbedMessage) => void sent.push(body),
    sendBatch: async (messages: Iterable<{ body: EmbedMessage }>) => {
      const bodies = [...messages].map(({ body }) => body);
      batches.push(bodies.length);
      sent.push(...bodies);
    },
  } as unknown as EmbedSender;
  return { queue, sent, batches };
}

/**
 * Delivers a message.
 *
 * @param body - The message.
 * @param tools - What the consumer has.
 * @returns What the consumer answered.
 */
async function deliver(body: EmbedMessage, tools: EmbedTools | undefined): Promise<string[]> {
  const answers: string[] = [];
  const message = { body, ack: () => answers.push("ack"), retry: () => answers.push("retry") };
  await consumeChanges([message], tools);
  return answers;
}

describe("the queue of files to embed", () => {
  it("names every file that waits, shows first", async () => {
    const objects = new Map([[SHOWS, new Uint8Array(1)]]);
    for (let round = 0; round < 3; round++)
      for (let part = 0; part < 50; part++)
        objects.set(changesKeys(HOUR, part, round).changes, new Uint8Array(1));
    const { queue, sent, batches } = memoryQueue();
    assert.equal(await queueChanges(memoryBucket(objects), queue), 151);
    assert.deepEqual(batches, [100, 51]);
    assert.deepEqual(sent[0], { file: SHOWS, piece: 0, shows: true });
    assert.deepEqual(sent[1], { file: changesKeys(HOUR, 0, 0).changes, piece: 0 });
    assert.deepEqual(new Set(sent.map(({ file }) => file)), new Set(objects.keys()));
  });

  it("sends nothing when nothing waits", async () => {
    const { queue, batches } = memoryQueue();
    assert.equal(await queueChanges(memoryBucket(new Map()), queue), 0);
    assert.deepEqual(batches, []);
  });

  it("embeds a file's pieces one after another, and its file goes with the last", async () => {
    const file = changesKeys(HOUR, 1, 0).changes;
    const objects = new Map([[file, change(PIECE_EPISODES + 1)]]);
    const { queue, sent } = memoryQueue();
    const tools = {
      bucket: memoryBucket(objects),
      queue,
      vectors: MODEL,
      transcripts: true,
      clock: () => HOUR * 3_600_000 + 1,
    };
    assert.deepEqual(await deliver({ file, piece: 0 }, tools), ["ack"]);
    assert.deepEqual([sent, objects.has(file)], [[{ file, piece: 1 }], true]);
    assert.deepEqual(await deliver({ file, piece: 1 }, tools), ["ack"]);
    const rows = [0, 1].map((piece) => `podcasts/found/2026-12/${HOUR}-01-0-${piece}.jsonl.gz`);
    assert.deepEqual([...objects.keys()].sort(), rows);
    // A message that comes twice finds the file gone.
    assert.deepEqual(await deliver({ file, piece: 0 }, tools), ["ack"]);
    assert.deepEqual([sent.length, [...objects.keys()].sort()], [1, rows]);
  });

  it("keeps a retried change and its transcript in their source month across midnight", async () => {
    const hour = Date.UTC(2026, 11, 31, 22) / 3_600_000;
    const file = changesKeys(hour, 1, 0).changes;
    const later = changesKeys(hour + 1, 1, 0).changes;
    const objects = new Map([
      [file, change(1, "https://example.org/1.vtt")],
      [later, change(1)],
    ]);
    const { queue } = memoryQueue();
    const bucket = memoryBucket(objects);
    const tools = {
      bucket,
      queue,
      vectors: MODEL,
      transcripts: true,
      clock: () => (hour + 1) * 3_600_000,
    };
    const message = { file, piece: 0 };
    const failed: TextVectorsService = {
      embed: async () => ({ ok: false, reason: "unavailable" }),
    };
    assert.deepEqual(await deliver(message, { ...tools, vectors: failed }), ["retry"]);
    assert.deepEqual(await deliver({ file: later, piece: 0 }, tools), ["ack"]);
    const marker = "podcasts/late-transcripts/2026-12/2027-01-01";
    const clock = () => Date.UTC(2027, 0, 1, 4, 40);
    const retry = { ...tools, clock };
    const broken = {
      ...bucket,
      put: async (key: string, bytes: Uint8Array) => {
        if (key === marker) throw new Error("marker unavailable");
        await bucket.put(key, bytes);
      },
    };
    assert.deepEqual(await deliver(message, { ...retry, bucket: broken }), ["retry"]);
    assert.ok(objects.has(file));
    assert.deepEqual(await deliver(message, retry), ["ack"]);
    assert.deepEqual(foundOrder([...objects.keys()]), [
      `podcasts/found/2026-12/${hour}-01-0-0.jsonl.gz`,
      `podcasts/found/2026-12/${hour + 1}-01-0-0.jsonl.gz`,
    ]);
    assert.ok(objects.has(marker));
    assert.ok(!objects.has(file));
    assert.ok(objects.has(`podcasts/transcripts/${hour + 6}/2026-12_${hour}-01-0_0-0.jsonl`));
  });

  it("keeps weekly export order when an old file is requeued after a newer one finishes", async () => {
    const line = JSON.stringify({ id: "0".repeat(32), show: 7, title: "Show", text: "Show" });
    const older = "podcasts/show-changes/2026-12-19/texts-099.jsonl";
    const objects = new Map([
      [SHOWS, new TextEncoder().encode(`${line}\n`)],
      [older, new TextEncoder().encode(`${line.replaceAll("Show", "Earlier")}\n`)],
    ]);
    const { queue, sent } = memoryQueue();
    const tools = {
      bucket: memoryBucket(objects),
      queue,
      vectors: MODEL,
      transcripts: true,
      clock: () => (HOUR + 5) * 3_600_000,
    };
    assert.equal(await queueChanges(tools.bucket, queue), 2);
    const [old, fresh] = sent;
    assert.ok(old && fresh);
    assert.deepEqual(await deliver(fresh, tools), ["ack"]);
    assert.equal(await queueChanges(tools.bucket, queue), 1);
    assert.deepEqual(sent[2], old);
    assert.deepEqual(await deliver(old, tools), ["ack"]);
    assert.deepEqual(foundOrder([...objects.keys()]), [
      `podcasts/found/shows/${Date.UTC(2026, 11, 19) / 3_600_000}-ff-99-0.jsonl.gz`,
      `podcasts/found/shows/${Date.UTC(2026, 11, 26) / 3_600_000}-ff-0-0.jsonl.gz`,
    ]);
  });

  it("tries a piece again when the model fails, and keeps its file", async () => {
    const file = changesKeys(HOUR, 1, 0).changes;
    const objects = new Map([[file, change(1)]]);
    const { queue, sent } = memoryQueue();
    const vectors: TextVectorsService = {
      embed: async () => ({ ok: false, reason: "not_loaded" }),
    };
    const tools = {
      bucket: memoryBucket(objects),
      queue,
      vectors,
      transcripts: true,
      clock: () => 0,
    };
    assert.deepEqual(await deliver({ file, piece: 0 }, tools), ["retry"]);
    assert.deepEqual([sent, [...objects.keys()]], [[], [file]]);
  });

  it("drops the messages while the feed checks are off or no model is bound", async () => {
    const { queue, sent } = memoryQueue();
    const message = { file: changesKeys(HOUR, 1, 0).changes, piece: 0 };
    const embed = (): never => assert.fail("nothing may be embedded");
    const off = {
      EMBED_QUEUE: queue,
      TEXT_EMBEDDER: { getByName: () => ({ embed }) },
      SCHEDULED_IMPORTS: "wikidata",
    };
    const unbound = { EMBED_QUEUE: queue, SCHEDULED_IMPORTS: "podcast-feeds" };
    for (const env of [off, unbound]) {
      const answers: string[] = [];
      const messages = [
        { body: message, ack: () => answers.push("ack"), retry: () => answers.push("retry") },
      ];
      await worker.queue(
        { messages } as unknown as MessageBatch<EmbedMessage>,
        env as unknown as Env,
      );
      assert.deepEqual(answers, ["ack"]);
    }
    assert.deepEqual(sent, []);
  });

  it("reads the bucket once everything is bound and on", async () => {
    const { queue } = memoryQueue();
    const answers: string[] = [];
    const body = { file: "not/a/changes-file", piece: 0 };
    const messages = [{ body, ack: () => answers.push("ack"), retry: () => answers.push("retry") }];
    const env = {
      EMBED_QUEUE: queue,
      TEXT_EMBEDDER: { getByName: () => MODEL },
      SCHEDULED_IMPORTS: "podcast-feeds",
      B2_BUCKET: "bucket",
      B2_KEY_ID: "id",
      B2_APPLICATION_KEY: "key",
    };
    await worker.queue(
      { messages } as unknown as MessageBatch<EmbedMessage>,
      env as unknown as Env,
    );
    assert.deepEqual(answers, ["retry"]);
  });
});
