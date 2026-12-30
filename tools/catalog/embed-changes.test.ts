// The embedding of changed works: what is embedded, what is kept, and that a
// reader gets the newer vector.

import assert from "node:assert/strict";
import { beforeEach, describe, it } from "vitest";

import type { CatalogBucket } from "./bucket.ts";
import {
  BATCH_CHARS,
  BATCH_TEXTS,
  batches,
  EMBED_MODEL,
  embedRange,
  publishVectors,
} from "./embed-changes.ts";
import { runEmbedding, startEmbedding, type EmbedParams } from "./embed-workflow.ts";
import type { TextVectorsService } from "./episode-embed.ts";
import { INDEX_SHARDS } from "./identifiers.ts";
import { formatId } from "./ids.ts";
import { RECORD_LAYOUT, writeNameFile } from "./name-files.ts";
import type { NameEntry } from "./name-runs.ts";
import { planImport, type ImportStarter } from "./ol-schedule.ts";
import { keyBytes, RECORD_KINDS } from "./records.ts";
import {
  blockFile,
  FooterCache,
  lookupVectors,
  MANIFEST_KEY,
  parseManifest,
  type BlockReader,
} from "./storage.ts";
import { MemoryStore } from "./test-support/import.ts";
import {
  parseVectorManifest,
  quantize,
  VECTOR_MANIFEST_KEY,
  writeVectorFile,
} from "./vector-files.ts";
import { scheduleEmbedding } from "./worker.ts";

const DIMS = 16;

/** What the model's Worker answers. */
type EmbedReply = Awaited<ReturnType<TextVectorsService["embed"]>>;

/** A work's key from its first bytes. */
const keyOf = (head: string): string => head.padEnd(32, "0");

/** One record entry. */
const entry = (head: string, kind: NameEntry["kind"], data: unknown): NameEntry => ({
  key: keyOf(head),
  kind,
  name: JSON.stringify(data),
  cid: keyBytes(keyOf(head)),
});

/** A work's entry. */
const work = (head: string, title: string, subjects: string[] = []): NameEntry =>
  entry(head, RECORD_KINDS.work, {
    title,
    authors: [formatId({ kind: "person", bytes: keyBytes(keyOf("aa")) })],
    subjects,
  });

/** A work's description. */
const described = (head: string, text: string): NameEntry =>
  entry(head, RECORD_KINDS.workDescription, { text, source: "openlibrary" });

/** A model that notes what it was asked and answers by the text's length. */
class Model implements TextVectorsService {
  readonly asked: string[] = [];
  reply: ((texts: readonly string[]) => EmbedReply) | undefined;

  async embed(texts: readonly string[]): Promise<EmbedReply> {
    this.asked.push(...texts);
    if (this.reply !== undefined) return this.reply(texts);
    const vectors = texts.map((text) => new Float32Array(DIMS).fill(1).fill(text.length, 0, 1));
    return { ok: true, model: EMBED_MODEL, revision: "r", vectors };
  }
}

let store: MemoryStore;
let model: Model;

/** Writes a JSON file. */
const putJson = (key: string, value: unknown): Promise<void> =>
  store.put(key, new TextEncoder().encode(JSON.stringify(value)));

/** Makes entries the live record changes. */
async function publishChanges(generation: string, entries: readonly NameEntry[]): Promise<void> {
  const sorted = [...entries].sort((a, b) =>
    a.key < b.key ? -1 : a.key > b.key ? 1 : a.kind - b.kind,
  );
  const { rowGroup, statistics } = RECORD_LAYOUT;
  const bytes = new Uint8Array(writeNameFile(sorted, rowGroup, statistics));
  const path = `records/${generation}/000-000.parquet`;
  await store.put(path, bytes);
  const files = { indexSizes: new Array<number>(INDEX_SHARDS).fill(0), names: {} };
  const records = [{ path, first: sorted[0]?.key ?? "", size: bytes.length }];
  await putJson(MANIFEST_KEY, {
    version: 1,
    generation: "ol-2026-11-30",
    ...files,
    records: [],
    changes: { generation, ...files, records },
  });
}

/** The live vectors under a work's prefix. */
async function vectorsUnder(head: string) {
  const manifest = parseVectorManifest(
    JSON.parse(new TextDecoder().decode(await store.get(VECTOR_MANIFEST_KEY))),
  );
  const live = manifest?.models[EMBED_MODEL];
  assert.ok(live);
  const readBlock: BlockReader = async (path, index, _size, count) =>
    (await store.get(path, { offset: index * 65_536, length: count * 65_536 })) ?? new Uint8Array();
  assert.ok(blockFile("x", 1, readBlock));
  const prefix = Number.parseInt(keyOf(head).slice(0, 5), 16);
  const found = await lookupVectors([prefix], live, readBlock, new FooterCache());
  return found.get(prefix)?.vectors ?? [];
}

/** Runs the whole Workflow over a generation. */
const run = (generation: string) =>
  runEmbedding(
    { generation },
    { do: (_: string, __: unknown, callback: () => Promise<unknown>) => callback() } as never,
    store,
    model,
  );

const FIRST = "ol-2026-12-31-changes";
const SECOND = "ol-2027-01-31-changes";

beforeEach(async () => {
  store = new MemoryStore();
  model = new Model();
  const rows = ["10", "11", "ff"].map((head) => ({
    key: keyOf(head),
    ...quantize(new Array<number>(DIMS).fill(-1)),
  }));
  const bytes = new Uint8Array(writeVectorFile(rows, DIMS));
  const path = `vectors/v-1/${EMBED_MODEL}/000-000.parquet`;
  await store.put(path, bytes);
  await putJson(VECTOR_MANIFEST_KEY, {
    version: 1,
    generation: "v-1",
    models: {
      [EMBED_MODEL]: {
        dims: DIMS,
        text_format: 4,
        files: [{ path, first: keyOf("10"), size: bytes.length }],
      },
    },
  });
});

describe("embedding what changed", () => {
  it("embeds changed works that have genres or a description, and readers get the new vector", async () => {
    await publishChanges(FIRST, [
      work("10", "Dune", ["Science fiction"]),
      work("12", "Emma"),
      described("12", "A matchmaker errs."),
      work("13", "Only a title"),
      entry("14", RECORD_KINDS.removed, {}),
    ]);
    const done = await run(FIRST);
    assert.deepEqual([done.made, done.kept], [2, 0]);
    assert.equal(model.asked.length, 2);
    assert.ok(model.asked.includes("Emma\nA matchmaker errs."));
    assert.equal((await vectorsUnder("10"))[0]?.vector[1], quantize([32, 1]).vector[1]);
    // The same changes over a newly packed set go to files of other names,
    // since readers keep what a path once held.
    const live = async () => {
      const bytes = await store.get(VECTOR_MANIFEST_KEY);
      const manifest = parseVectorManifest(JSON.parse(new TextDecoder().decode(bytes)));
      return manifest?.models[EMBED_MODEL]?.changes;
    };
    const first = await live();
    assert.equal(first?.records, FIRST);
    const packed = { [EMBED_MODEL]: { dims: DIMS, text_format: 4, files: [] } };
    const good = await store.get(VECTOR_MANIFEST_KEY);
    await putJson(VECTOR_MANIFEST_KEY, { version: 1, generation: "v-2", models: packed });
    await assert.rejects(
      publishVectors(store, FIRST, EMBED_MODEL, first?.files ?? []),
      /packed anew/,
    );
    await run(FIRST);
    const second = await live();
    assert.equal(second?.files.length, first?.files.length);
    for (const { path } of second?.files ?? [])
      assert.ok(!first?.files.some((file) => file.path === path));
    assert.ok(good);
    await store.put(VECTOR_MANIFEST_KEY, good);
    // An untouched work keeps the base's.
    assert.equal((await vectorsUnder("11"))[0]?.vector[1], -127);
    assert.equal((await vectorsUnder("12")).length, 1);
    assert.equal((await vectorsUnder("13")).length, 0);
  });

  it("embeds only what changed since the run before, and drops removed works", async () => {
    const dune = work("10", "Dune", ["Science fiction"]);
    await publishChanges(FIRST, [
      dune,
      work("12", "Emma", ["Romance"]),
      work("15", "Persuasion", ["Romance"]),
    ]);
    await run(FIRST);
    model.asked.length = 0;
    await publishChanges(SECOND, [
      dune,
      work("12", "Emma, a novel", ["Romance"]),
      entry("15", RECORD_KINDS.removed, {}),
    ]);
    const done = await run(SECOND);
    assert.deepEqual([done.made, done.kept], [1, 1]);
    assert.equal(model.asked.length, 1);
    assert.equal((await vectorsUnder("15")).length, 0);
    assert.equal((await vectorsUnder("10")).length, 1);
    // A work that lost its genres no longer answers with their vector.
    model.asked.length = 0;
    const third = "ol-2027-02-28-changes";
    await publishChanges(third, [dune, work("12", "Emma")]);
    assert.equal((await run(third)).made, 1);
    assert.deepEqual(model.asked, ["Emma"]);
  });

  it("joins the other sources' facts to a work", async () => {
    await publishChanges(FIRST, [work("10", "Dune")]);
    const facts = entry("10", RECORD_KINDS.workPlot, {});
    const plot = { ...facts, name: "not json" };
    const { rowGroup, statistics } = RECORD_LAYOUT;
    const bytes = new Uint8Array(writeNameFile([plot], rowGroup, statistics));
    await store.put("wikidata/x", bytes);
    const layer = [{ path: "wikidata/x", first: plot.key, size: bytes.length }];
    // A statement that cannot be read says nothing, so the work stays bare.
    const done = await embedRange(store, model, FIRST, EMBED_MODEL, 0x10, [layer]);
    assert.deepEqual(done, { made: 0, kept: 0 });
  });

  it("refuses another model's vectors, a refused batch and changes no longer live", async () => {
    await publishChanges(FIRST, [work("10", "Dune", ["Science fiction"])]);
    const range = () => embedRange(store, model, FIRST, EMBED_MODEL, 0x10, []);
    const vectors = [new Float32Array(DIMS).fill(1)];
    model.reply = () => ({ ok: false, reason: "not_loaded" });
    await assert.rejects(range(), /not_loaded/);
    model.reply = () => ({ ok: true, model: "other", revision: "r", vectors });
    await assert.rejects(range(), /other/);
    model.reply = () => ({ ok: true, model: EMBED_MODEL, revision: "r", vectors: [] });
    await assert.rejects(range(), /one vector a text/);
    model.reply = () => ({
      ok: true,
      model: EMBED_MODEL,
      revision: "r",
      vectors: [new Float32Array(3)],
    });
    await assert.rejects(range(), /dimensions/);
    await publishChanges(SECOND, [work("10", "Dune")]);
    await assert.rejects(range(), /not live/);
    await assert.rejects(publishVectors(store, FIRST, EMBED_MODEL, []), /not live/);
    await assert.rejects(embedRange(store, model, SECOND, "unknown", 0, []), /no vectors/);
  });

  it("refuses vectors made from texts of another format", async () => {
    await publishChanges(FIRST, [work("10", "Dune")]);
    const models = { [EMBED_MODEL]: { dims: DIMS, text_format: 3, files: [] } };
    await putJson(VECTOR_MANIFEST_KEY, { version: 1, generation: "v-1", models });
    await assert.rejects(embedRange(store, model, FIRST, EMBED_MODEL, 0, []), /text format/);
  });

  it("cuts batches at the model's limits", () => {
    const texts = Array.from({ length: BATCH_TEXTS + 1 }, () => ({ text: "a" }));
    assert.deepEqual(
      batches(texts).map((b) => b.length),
      [BATCH_TEXTS, 1],
    );
    const long = { text: "a".repeat(BATCH_CHARS / 2 + 1) };
    assert.deepEqual(
      batches([long, long, { text: "a" }]).map((b) => b.length),
      [1, 2],
    );
    assert.deepEqual(batches([]), []);
  });
});

/** Runs in memory. */
class Runs implements ImportStarter<EmbedParams> {
  readonly started: string[] = [];
  status = "running";

  async get(id: string) {
    if (!this.started.includes(id)) throw new Error("instance.not_found");
    return { status: async () => ({ status: this.status }) };
  }

  async create({ id, params }: { id: string; params: EmbedParams }): Promise<unknown> {
    assert.ok(id.startsWith(`vectors-${params.generation}`));
    this.started.push(id);
    return undefined;
  }
}

describe("the embedding's schedule", () => {
  it("starts one run for changes without vectors, and none once they have them", async () => {
    const runs = new Runs();
    assert.equal((await startEmbedding(runs, store)).outcome.state, "current");
    await publishChanges(FIRST, [work("10", "Dune", ["Science fiction"])]);
    assert.deepEqual(await startEmbedding(runs, store), {
      outcome: { state: "started", generation: `vectors-${FIRST}-v-1` },
      embedded: "none",
    });
    assert.equal((await startEmbedding(runs, store)).outcome.state, "running");
    await run(FIRST);
    assert.deepEqual(await startEmbedding(runs, store), {
      outcome: { state: "current" },
      embedded: FIRST,
    });
    assert.equal(runs.started.length, 1);
    // A newly packed set starts over, though the run before is complete.
    runs.status = "complete";
    const models = { [EMBED_MODEL]: { dims: DIMS, text_format: 4, files: [] } };
    await putJson(VECTOR_MANIFEST_KEY, { version: 1, generation: "v-2", models });
    assert.equal((await startEmbedding(runs, store)).outcome.state, "started");
    // Without the model's vectors nothing is kept current.
    await putJson(VECTOR_MANIFEST_KEY, { version: 1, generation: "v-3", models: {} });
    assert.deepEqual(await startEmbedding(runs, store), {
      outcome: { state: "current" },
      embedded: undefined,
    });
  });

  it("stops at a manifest it cannot read", async () => {
    await putJson(MANIFEST_KEY, { version: 2 });
    await assert.rejects(startEmbedding(new Runs(), store), /malformed/);
  });

  it("runs only where it is switched on and the model's Worker is bound", async () => {
    await publishChanges(FIRST, [work("10", "Dune", ["Science fiction"])]);
    const runs = new Runs();
    const look = (SCHEDULED_IMPORTS: string, TEXT_VECTORS?: TextVectorsService) =>
      scheduleEmbedding(
        { EMBEDDING: runs, SCHEDULED_IMPORTS, TEXT_VECTORS } as unknown as Parameters<
          typeof scheduleEmbedding
        >[0],
        store as unknown as CatalogBucket,
      );
    assert.equal(await look("openlibrary", model), undefined);
    assert.equal(await look("vectors"), undefined);
    assert.equal(runs.started.length, 0);
    assert.equal(await look("vectors", model), "none");
    assert.equal(runs.started.length, 1);
    // A set it cannot read keeps neither the schedule nor an import from going on.
    const good = await store.get(VECTOR_MANIFEST_KEY);
    await putJson(VECTOR_MANIFEST_KEY, { version: 2 });
    assert.equal(await look("vectors", model), "none");
    assert.ok(good);
    await store.put(VECTOR_MANIFEST_KEY, good);
    await assert.rejects(
      runEmbedding({}, { do: () => Promise.reject(new Error()) } as never, store, model),
      /generation/,
    );
    await assert.rejects(
      runEmbedding(
        { generation: FIRST },
        { do: () => Promise.reject(new Error()) } as never,
        store,
        undefined,
      ),
      /no Worker/,
    );
  });

  it("builds a new base only after its last changes have vectors", async () => {
    const day = "2027-02-28";
    await publishChanges(SECOND, [work("10", "Dune")]);
    const manifest = async () =>
      parseManifest(JSON.parse(new TextDecoder().decode(await store.get(MANIFEST_KEY))))!;
    // Without vectors to keep current, the old base is built anew at once.
    assert.equal(planImport(await manifest(), day)?.changes, undefined);
    assert.ok(planImport(await manifest(), day, SECOND)?.changes);
    const last = `ol-${day}-changes`;
    await publishChanges(last, [work("10", "Dune")]);
    assert.equal(planImport(await manifest(), day, SECOND), undefined);
    assert.equal(planImport(await manifest(), day, last)?.generation, `ol-${day}`);
  });
});
