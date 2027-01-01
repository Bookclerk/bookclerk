// Reading transcripts and writing their episodes' rows again, against a
// bucket, a model and sites in memory.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  consumeTranscripts,
  queueTranscripts,
  TRANSCRIPT_QUEUE,
  type TranscriptSender,
} from "./embed-queue.ts";
import { embedPiece, foundOrder, isFoundFile, type TextVectorsService } from "./episode-embed.ts";
import { changesKeys } from "./feed-parts.ts";
import { seed } from "./test-support/fuzz.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import {
  dueTranscripts,
  embedTranscripts,
  FILE_TRANSCRIPTS,
  parseWaitingKey,
  type TranscriptTools,
} from "./transcript-embed.ts";
import worker, { type Env } from "./worker.ts";

/** An hour of 29 December 2026. */
const HOUR = Date.UTC(2026, 11, 29, 8) / 3_600_000;

/** The changes file of these tests. */
const CHANGES = changesKeys(HOUR, 1, 0).changes;

/** The first hour allowed to fetch transcripts for these episodes. */
const DUE = HOUR + 1;

/** The first file of transcripts it leaves. */
const WAITING = `podcasts/transcripts/${DUE}/2026-12_${HOUR}-01-0_0-0.jsonl`;

/** Where its rows are kept. */
const FOUND = `podcasts/found/2026-12/${HOUR}-01-0-`;

/**
 * A model that answers one vector for titles and another for passages.
 *
 * @param revision - Its revision.
 * @returns The service.
 */
function model(revision = "0".repeat(32)): TextVectorsService {
  return {
    embed: async (texts) => ({
      ok: true,
      model: "bookclerk-a8m-1",
      revision,
      vectors: texts.map((text) =>
        Float32Array.from({ length: 16 }, (_, i) => Number(i === (text.length > 100 ? 1 : 0))),
      ),
    }),
  };
}

/**
 * A bucket in which a changes file was embedded.
 *
 * @param pages - The transcript's address of each episode; undefined for none.
 * @returns The bucket's objects.
 */
async function embedded(pages: readonly (string | undefined)[]): Promise<Map<string, Uint8Array>> {
  const episodes = pages.map((page, i) => ({
    id: i.toString(16).padStart(16, "0"),
    guid: `g${i}`,
    title: `Episode ${i}`,
    notes: "",
    kind: "full",
    explicit: false,
    ...(page === undefined ? {} : { tags: { transcripts: [{ page, type: "text/vtt" }] } }),
  }));
  const line = { show: 7, title: "Show", language: "en", episodes, removed: [] };
  const objects = new Map([[CHANGES, new TextEncoder().encode(`${JSON.stringify(line)}\n`)]]);
  await embedPiece(memoryBucket(objects), CHANGES, 0, () => HOUR * 3_600_000, model(), true);
  return objects;
}

/**
 * What reading transcripts needs, over sites in memory.
 *
 * @param objects - The bucket's objects.
 * @param answer - What a site answers.
 * @returns The tools, the addresses asked and the milliseconds waited.
 */
function tools(
  objects: Map<string, Uint8Array>,
  answer: (url: string) => Response,
): TranscriptTools & { asked: string[]; slept: number[] } {
  const asked: string[] = [];
  const slept: number[] = [];
  return {
    bucket: memoryBucket(objects),
    vectors: model(),
    fetcher: async (input) => {
      asked.push(String(input));
      return answer(String(input));
    },
    sleep: async (ms) => void slept.push(ms),
    clock: () => DUE * 3_600_000 + 5,
    asked,
    slept,
  };
}

/**
 * The rows of a file.
 *
 * @param bytes - The file.
 * @returns Its lines after the first.
 */
async function rows(bytes: Uint8Array | undefined): Promise<Record<string, unknown>[]> {
  assert.ok(bytes);
  const stream = new Blob([bytes.slice()]).stream().pipeThrough(new DecompressionStream("gzip"));
  const [, ...lines] = (await new Response(stream).text()).trim().split("\n");
  return lines.map((line) => JSON.parse(line) as Record<string, unknown>);
}

/**
 * A good transcript.
 *
 * @returns The answer.
 */
const good = (): Response => new Response(seed("transcript", "captions.vtt"));

/** The site is unavailable, so its transcript will need another attempt. */
const missing = (): Response => new Response(null, { status: 503 });

/**
 * Reads the last vector for each episode, in the daily build's order.
 *
 * @param objects - All files in the catalog bucket.
 * @returns Titles whose vector includes the second dimension, which only transcripts supply.
 */
async function enriched(objects: Map<string, Uint8Array>): Promise<string[]> {
  const last = new Map<string, number>();
  for (const key of foundOrder([...objects.keys()])) {
    for (const row of await rows(objects.get(key)))
      last.set(String(row["title"]), atob(String(row["vector"])).charCodeAt(1));
  }
  return [...last].flatMap(([title, value]) => (value === 127 ? [title] : []));
}

describe("transcripts of new episodes", () => {
  it("records a missed closing build before deleting the waiting file", async () => {
    const closed = Date.UTC(2027, 0, 1, 4, 40);
    const marker = "podcasts/late-transcripts/2026-12/2027-01-01";
    const early = await embedded(["https://a.example.com/1.vtt"]);
    await embedTranscripts(WAITING, { ...tools(early, good), clock: () => closed - 1 });
    assert.ok(!early.has(marker));
    const objects = await embedded(["https://a.example.com/1.vtt"]);
    const run = { ...tools(objects, good), clock: () => closed + 6 * 3_600_000 };
    const bucket = {
      ...run.bucket,
      put: async (key: string, bytes: Uint8Array) => {
        if (key === marker) throw new Error("marker unavailable");
        await run.bucket.put(key, bytes);
      },
    };
    await assert.rejects(embedTranscripts(WAITING, { ...run, bucket }), /marker unavailable/);
    assert.ok(objects.has(WAITING));
    // Even when the transcript is no longer available the saved row still needs a rebuild.
    assert.equal(await embedTranscripts(WAITING, { ...run, fetcher: async () => missing() }), 0);
    assert.ok(objects.has(marker));
    assert.ok(!objects.has(WAITING));
    assert.deepEqual(await enriched(objects), ["Episode 0"]);
    // A competing consumer may already have deleted the waiting file.
    objects.delete(marker);
    assert.equal(await embedTranscripts(WAITING, run), 0);
    assert.ok(objects.has(marker));
    objects.clear();
    assert.equal(await embedTranscripts(WAITING, run), 0);
    assert.equal(objects.size, 0);
  });

  it("retains both deliveries' successes across retry-file and deletion failures", async () => {
    for (const fault of ["retry", "delete"]) {
      const objects = await embedded(["https://a.example.com/1", "https://b.example.com/2"]);
      const first = tools(objects, (url) => (url.endsWith("1") ? good() : missing()));
      const bucket = {
        ...first.bucket,
        put: async (key: string, bytes: Uint8Array) => {
          if (fault === "retry" && parseWaitingKey(key)) throw new Error("retry failed");
          await first.bucket.put(key, bytes);
        },
        delete: async () => {
          throw new Error("delete failed");
        },
      };
      await assert.rejects(embedTranscripts(WAITING, { ...first, bucket }), new RegExp(fault));
      assert.ok(objects.has(WAITING));
      assert.deepEqual(await enriched(objects), ["Episode 0"]);
      const second = tools(objects, (url) => (url.endsWith("2") ? good() : missing()));
      assert.equal(await embedTranscripts(WAITING, second), 1);
      assert.ok(!objects.has(WAITING));
      assert.deepEqual(await enriched(objects), ["Episode 0", "Episode 1"]);
    }
  });

  it("merges overlapping concurrent deliveries with identical results stored once", async () => {
    const objects = await embedded([
      "https://a.example.com/1",
      "https://b.example.com/2",
      "https://c.example.com/3",
    ]);
    const deliver = (skip: string) =>
      embedTranscripts(
        WAITING,
        tools(objects, (url) => (url.endsWith(skip) ? missing() : good())),
      );
    assert.deepEqual(await Promise.all([deliver("1"), deliver("3"), deliver("1")]), [2, 2, 2]);
    assert.deepEqual(await enriched(objects), ["Episode 0", "Episode 1", "Episode 2"]);
    const keys = foundOrder([...objects.keys()]);
    assert.equal(keys.length, 3);
    assert.deepEqual(foundOrder([...keys].reverse()), keys);
    assert.ok(!objects.has(WAITING));
  });

  it("wait after their episodes were embedded, and are added to their rows", async () => {
    const objects = await embedded([undefined, "https://a.example.com/1.vtt"]);
    assert.deepEqual([...objects.keys()].sort(), [`${FOUND}0.jsonl.gz`, WAITING]);
    const run = tools(objects, good);
    assert.equal(await embedTranscripts(WAITING, run), 1);
    assert.deepEqual(run.asked, ["https://a.example.com/1.vtt"]);
    const [, later] = foundOrder([...objects.keys()]);
    assert.ok(
      later !== undefined && later.startsWith(`${FOUND}10000.`) && later.endsWith(".jsonl.gz"),
    );
    assert.deepEqual([...objects.keys()].sort(), [`${FOUND}0.jsonl.gz`, later]);
    const [, before] = await rows(objects.get(`${FOUND}0.jsonl.gz`));
    const [after] = await rows(objects.get(later));
    const [was, is] = [before, after].map((row) =>
      Int8Array.from(atob(String(row?.["vector"])), (c) => c.charCodeAt(0)),
    );
    assert.deepEqual([was?.[0], was?.[1]], [127, 0]);
    assert.deepEqual([is?.[0], is?.[1]], [127, 127]);
    assert.deepEqual({ ...after, vector: "" }, { ...before, vector: "" });
    // Nothing of the transcript itself is kept.
    assert.doesNotMatch(JSON.stringify(after), /mason/);
    // The new rows come after the first ones and before those of a later round.
    const next = `${FOUND.replace("-01-0-", "-01-1-")}0.jsonl.gz`;
    assert.ok(isFoundFile(later));
    assert.deepEqual(foundOrder([next, later, `${FOUND}0.jsonl.gz`]), [
      `${FOUND}0.jsonl.gz`,
      later,
      next,
    ]);
    // A message that comes twice finds the file gone.
    assert.equal(await embedTranscripts(WAITING, run), 0);
  });

  it("are read a second apart, and a busy site's later", async () => {
    const objects = await embedded(
      ["a.example.com/1", "a.example.com/2", "b.example.com/3"].map((page) => `https://${page}`),
    );
    const run = tools(objects, (url) =>
      url.includes("//a.") ? new Response(null, { status: 429 }) : good(),
    );
    assert.equal(await embedTranscripts(WAITING, run), 1);
    assert.deepEqual(run.asked, ["https://a.example.com/1", "https://b.example.com/3"]);
    assert.deepEqual(run.slept, [1000]);
    const again = `podcasts/transcripts/${DUE + 1}/2026-12_${HOUR}-01-0_0-1.jsonl`;
    assert.ok(objects.has(again));
    assert.deepEqual(await dueTranscripts(run.bucket, DUE), []);
    assert.deepEqual(await dueTranscripts(run.bucket, DUE + 1), [again]);
    // Twice more, and then the episode stays with its title and notes.
    const clock = () => (DUE + 1) * 3_600_000;
    assert.equal(await embedTranscripts(again, { ...run, clock }), 0);
    const last = `podcasts/transcripts/${DUE + 7}/2026-12_${HOUR}-01-0_0-2.jsonl`;
    assert.ok(objects.has(last));
    assert.deepEqual(await dueTranscripts(run.bucket, DUE + 6), []);
    assert.deepEqual(await dueTranscripts(run.bucket, DUE + 7), [last]);
    assert.equal(await embedTranscripts(last, { ...run, clock: () => (DUE + 7) * 3_600_000 }), 0);
    assert.deepEqual(
      [...objects.keys()].filter((key) => parseWaitingKey(key)),
      [],
    );
  });

  it("are left out when they are none, too long or by another model", async () => {
    const page = "https://a.example.com/1";
    const long = (): Response => new Response(new Uint8Array(4 * 1024 * 1024 + 1).fill(97));
    for (const answer of [() => new Response("Not found, sorry."), long]) {
      const objects = await embedded([page]);
      assert.equal(await embedTranscripts(WAITING, tools(objects, answer)), 0);
      assert.deepEqual([...objects.keys()], [`${FOUND}0.jsonl.gz`]);
    }
    const objects = await embedded([page]);
    const other = { ...tools(objects, good), vectors: model("1".repeat(32)) };
    assert.equal(await embedTranscripts(WAITING, other), 0);
    assert.deepEqual([...objects.keys()], [`${FOUND}0.jsonl.gz`]);
  });

  it("wait until the next hour even when embedding finishes before the queue listing", async () => {
    const pages = Array.from(
      { length: FILE_TRANSCRIPTS + 1 },
      (_, i) => `https://a.example.com/${i}`,
    );
    const objects = await embedded(pages);
    const sent: string[] = [];
    const queue = {
      sendBatch: async (messages: Iterable<{ body: { transcripts: string } }>) =>
        void sent.push(...[...messages].map(({ body }) => body.transcripts)),
    } as unknown as TranscriptSender;
    assert.deepEqual(await dueTranscripts(memoryBucket(objects), HOUR), []);
    assert.equal(await queueTranscripts(memoryBucket(objects), queue, HOUR), 0);
    assert.deepEqual(sent, []);
    assert.equal(await queueTranscripts(memoryBucket(objects), queue, DUE), 2);
    assert.deepEqual(sent.sort(), [WAITING, WAITING.replace("_0-0", "_1-0")]);
  });

  it("are tried again when the model fails, and dropped while it is off", async () => {
    const objects = await embedded(["https://a.example.com/1"]);
    const failing = {
      ...tools(objects, good),
      vectors: { embed: async () => ({ ok: false as const, reason: "not_loaded" }) },
    };
    const answers: string[] = [];
    const messages = [
      {
        body: { transcripts: WAITING },
        ack: () => answers.push("ack"),
        retry: () => answers.push("retry"),
      },
    ];
    await consumeTranscripts(messages, failing);
    await consumeTranscripts(messages, undefined);
    await consumeTranscripts([{ ...messages[0]!, body: { transcripts: "x" } }], failing);
    const batch = { queue: TRANSCRIPT_QUEUE, messages } as unknown as Parameters<
      typeof worker.queue
    >[0];
    await worker.queue(batch, { SCHEDULED_IMPORTS: "wikidata" } as unknown as Env);
    // The transcripts alone can be turned off as well.
    const bound = { EMBED_QUEUE: {}, TEXT_EMBEDDER: {}, SCHEDULED_IMPORTS: "podcast-feeds" };
    const bucketKeys = { B2_BUCKET: "bucket", B2_KEY_ID: "id", B2_APPLICATION_KEY: "key" };
    await worker.queue(batch, { ...bound, ...bucketKeys } as unknown as Env);
    assert.deepEqual(answers, ["retry", "ack", "retry", "ack", "ack"]);
    assert.ok(objects.has(WAITING));
  });
});
