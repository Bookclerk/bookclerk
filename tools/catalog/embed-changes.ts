// New vectors for the works whose text changed
// (docs/adr/global-catalog.md#embedding-changes).
//
// Every record Open Library changed since the base is in one set of files
// (changes.ts). This run goes through it in RANGES ranges of ids, builds each
// changed work's text and embeds those that have no vector of that very text
// yet. The result is a set of vector files over the base's, a file a range,
// which holds each vector made since the base was packed and replaces the
// set before it. Beside a vector is a hash of its text, so the next run
// embeds only what changed since this one.
//
// Works with neither genres nor a description are left out: their text would
// be a title and names, for which a library's own vector is as good.
//
// Steps are plain functions over a Store and a model, so tests drive them in
// memory; embed-workflow.ts runs them as a Workflow.

import { overlayRecords } from "./changes.ts";
import type { TextVectorsService } from "./episode-embed.ts";
import type { NameFile } from "./name-files.ts";
import type { NameEntry } from "./name-runs.ts";
import type { StepRunner, Store } from "./ol-import.ts";
import { RECORD_KINDS, recordAnswers, recordKey } from "./records.ts";
import {
  BLOCK,
  FooterCache,
  MANIFEST_KEY,
  parseManifest,
  readPrefixEntries,
  readPrefixVectors,
  type BlockReader,
  type Manifest,
} from "./storage.ts";
import {
  parseVectorManifest,
  quantize,
  VECTOR_MANIFEST_KEY,
  vectorFilePath,
  vectorManifestJson,
  writeVectorFile,
  type VectorManifest,
  type VectorModel,
  type VectorRow,
} from "./vector-files.ts";
import { EMBED_TEXT_FORMAT, workFields, workText } from "./work-texts.ts";

/** The model whose vectors are kept current: the one the model's Worker runs. */
export const EMBED_MODEL = "bookclerk-a8m-1";

/** Ranges of ids the run takes one after another: the first byte's values. */
export const RANGES = 256;

/** Most texts sent to the model in one call. */
export const BATCH_TEXTS = 64;

/** Most UTF-16 units sent to the model in one call. */
export const BATCH_CHARS = 400_000;

/** Calls to the model at one time. */
const PARALLEL = 4;

/** What a range's step did. */
export interface RangeResult {
  /** The range's file; absent when no work in it has a new vector. */
  readonly file?: NameFile;
  /** Texts embedded. */
  readonly made: number;
  /** Vectors kept from the set before. */
  readonly kept: number;
}

/** What a run did. */
export interface EmbedSummary {
  /** The generation of record changes the vectors now follow. */
  readonly generation: string;
  /** Texts embedded. */
  readonly made: number;
  /** Vectors kept from the set before. */
  readonly kept: number;
}

/** The live files a run reads. */
interface Live {
  /** The catalog's manifest. */
  readonly manifest: Manifest;
  /** The vector set's. */
  readonly vectors: VectorManifest;
  /** The model's part of it. */
  readonly model: VectorModel;
}

/**
 * The generation of record changes that has no vectors yet.
 *
 * @param manifest - The catalog's live manifest.
 * @param vectors - The vector set's.
 * @param model - The model.
 * @returns The generation, or undefined when there is nothing to do.
 */
export function unembedded(
  manifest: Manifest,
  vectors: VectorManifest,
  model: string,
): string | undefined {
  const live = Object.hasOwn(vectors.models, model) ? vectors.models[model] : undefined;
  const generation = manifest.changes?.generation;
  return live === undefined || generation === live.changes?.records ? undefined : generation;
}

/**
 * A JSON file of the bucket.
 *
 * @param store - The bucket.
 * @param key - The file.
 * @returns Its value; undefined when there is none.
 */
async function readJson(store: Pick<Store, "get">, key: string): Promise<unknown> {
  const bytes = await store.get(key);
  return bytes === undefined ? undefined : JSON.parse(new TextDecoder().decode(bytes));
}

/**
 * The live files, read anew.
 *
 * @param store - The bucket.
 * @param generation - The record changes the run embeds.
 * @param model - The model.
 * @returns The manifests.
 * @throws Error when those changes are not live any more, or the model's
 *   vectors were made from texts of another format than this code builds.
 */
async function readLive(store: Store, generation: string, model: string): Promise<Live> {
  const manifest = parseManifest(await readJson(store, MANIFEST_KEY));
  const vectors = parseVectorManifest(await readJson(store, VECTOR_MANIFEST_KEY));
  if (manifest?.changes?.generation !== generation)
    throw new Error(`the changes ${generation} are not live any more`);
  const live =
    vectors !== undefined && Object.hasOwn(vectors.models, model)
      ? vectors.models[model]
      : undefined;
  if (vectors === undefined || live === undefined) throw new Error(`${model} has no vectors`);
  if (live.textFormat !== EMBED_TEXT_FORMAT)
    throw new Error(`${model}'s vectors are not of text format ${EMBED_TEXT_FORMAT}`);
  return { manifest, vectors, model: live };
}

/**
 * The generation of the vectors one run makes. Readers keep a file's blocks
 * by its path for a year, so a path never gets other bytes: the same record
 * changes embedded again over a newly packed set go to another folder.
 *
 * @param records - The record changes.
 * @param base - The packed set's generation.
 * @returns `changes-` and 16 hex digits.
 */
async function changesGeneration(records: string, base: string): Promise<string> {
  return `changes-${await textHash(`${records} ${base}`)}`;
}

/**
 * What a text hashes to beside its vector.
 *
 * @param text - The text.
 * @returns The first 16 hex digits of its SHA-256.
 */
export async function textHash(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return recordKey(new Uint8Array(digest, 0, 8));
}

/**
 * Cuts texts into batches the model takes.
 *
 * @param texts - The texts.
 * @returns The batches, in order.
 */
export function batches<T extends { readonly text: string }>(texts: readonly T[]): T[][] {
  const out: T[][] = [];
  let chars = Infinity;
  for (const item of texts) {
    const last = out[out.length - 1];
    if (
      last === undefined ||
      last.length >= BATCH_TEXTS ||
      chars + item.text.length > BATCH_CHARS
    ) {
      out.push([item]);
      chars = item.text.length;
    } else {
      last.push(item);
      chars += item.text.length;
    }
  }
  return out;
}

/** A work whose text needs a vector. */
interface Wanted {
  /** The work's key. */
  readonly key: string;
  /** Its text. */
  readonly text: string;
  /** What the text hashes to. */
  readonly hash: string;
}

/**
 * Embeds texts.
 *
 * @param wanted - The works and their texts.
 * @param service - The model's Worker.
 * @param model - The model the vectors must come from.
 * @param dims - Its dimensions.
 * @returns A row a work.
 * @throws Error when the Worker refuses or runs another model.
 */
async function embedAll(
  wanted: readonly Wanted[],
  service: TextVectorsService,
  model: string,
  dims: number,
): Promise<VectorRow[]> {
  const rows: VectorRow[] = [];
  const queue = batches(wanted);
  const run = async (): Promise<void> => {
    for (let batch = queue.shift(); batch !== undefined; batch = queue.shift()) {
      const reply = await service.embed(batch.map(({ text }) => text));
      if (!reply.ok) throw new Error(`the model's Worker refused a batch: ${reply.reason}`);
      if (reply.model !== model) throw new Error(`the vectors came from ${reply.model}`);
      if (reply.vectors.length !== batch.length) throw new Error("not one vector a text");
      batch.forEach(({ key, hash }, i) => {
        const values = Array.from(reply.vectors[i] ?? []);
        if (values.length !== dims) throw new Error("a vector has the wrong dimensions");
        rows.push({ key, ...quantize(values), text: hash });
      });
    }
  };
  await Promise.all(Array.from({ length: PARALLEL }, run));
  return rows;
}

/**
 * Makes one range's file.
 *
 * @param store - The bucket.
 * @param service - The model's Worker.
 * @param generation - The record changes.
 * @param model - The model.
 * @param range - The range, 0 to RANGES - 1.
 * @param layers - Other sources' record files, as the records route joins them.
 * @returns The file and what was done.
 */
export async function embedRange(
  store: Store,
  service: TextVectorsService,
  generation: string,
  model: string,
  range: number,
  layers: readonly (readonly NameFile[])[],
): Promise<RangeResult> {
  const live = await readLive(store, generation, model);
  const { dims, changes } = live.model;
  const prefix = range.toString(16).padStart(2, "0");
  const footers = new FooterCache(64);
  // Each block is read once, so none is put in the cache.
  const readBlock: BlockReader = async (path, index, size, count) => {
    const offset = index * BLOCK;
    const bytes = await store.get(path, { offset, length: Math.min(count * BLOCK, size - offset) });
    if (bytes === undefined) throw new Error(`missing catalog file ${path}`);
    return bytes;
  };
  const entriesOf = async (files: readonly NameFile[]) =>
    (await readPrefixEntries(files, prefix, Infinity, Infinity, readBlock, footers)).entries;

  const changed = await entriesOf(live.manifest.changes?.records ?? []);
  const works = new Set<string>();
  const removed = new Set<string>();
  for (const { key, kind } of changed)
    if (kind === RECORD_KINDS.work) works.add(key);
    else if (kind === RECORD_KINDS.removed) removed.add(key);
  const rows = new Map<string, VectorRow>();
  const before = await readPrefixVectors(
    changes?.files ?? [],
    prefix,
    Infinity,
    dims,
    readBlock,
    footers,
  );
  for (const row of before.vectors) if (!removed.has(row.key)) rows.set(row.key, row);

  const others = (await Promise.all(layers.map(entriesOf))).flat();
  const ofWorks = overlayRecords(
    others.filter(({ key }) => works.has(key)),
    changed.filter(({ key }) => works.has(key)),
  );
  const byKey = new Map<string, NameEntry[]>();
  for (const entry of ofWorks) {
    const entries = byKey.get(entry.key);
    if (entries === undefined) byKey.set(entry.key, [entry]);
    else entries.push(entry);
  }
  const wanted: Wanted[] = [];
  for (const [key, entries] of byKey) {
    const [record] = recordAnswers(entries);
    const fields = record === undefined ? undefined : workFields(record, new Map());
    if (fields === undefined) continue;
    // A work that lost its description still has a vector made from it here,
    // which its bare text replaces.
    const bare = fields.genres.length === 0 && fields.description.trim() === "";
    if (bare && !rows.has(key)) continue;
    const text = workText(fields);
    const hash = await textHash(text);
    if (rows.get(key)?.text !== hash) wanted.push({ key, text, hash });
  }
  const made = await embedAll(wanted, service, model, dims);
  const kept = rows.size - made.filter(({ key }) => rows.has(key)).length;
  for (const row of made) rows.set(row.key, row);
  const sorted = [...rows.values()].sort((a, b) => (a.key < b.key ? -1 : 1));
  const first = sorted[0]?.key;
  if (first === undefined) return { made: 0, kept: 0 };
  const bytes = new Uint8Array(writeVectorFile(sorted, dims));
  const path = vectorFilePath(
    await changesGeneration(generation, live.vectors.generation),
    model,
    range,
  );
  await store.put(path, bytes);
  return { file: { path, first, size: bytes.length }, made: made.length, kept };
}

/**
 * Names the new files in the vector manifest, in place of the model's
 * changes before them.
 *
 * @param store - The bucket.
 * @param generation - The record changes they follow.
 * @param model - The model.
 * @param files - The files, in key order.
 * @throws Error when another set was packed while the files were made.
 */
export async function publishVectors(
  store: Store,
  generation: string,
  model: string,
  files: readonly NameFile[],
): Promise<void> {
  const live = await readLive(store, generation, model);
  const own = await changesGeneration(generation, live.vectors.generation);
  if (files.some(({ path }) => !path.startsWith(`vectors/${own}/`)))
    throw new Error("the vectors were packed anew during the run");
  const models = {
    ...live.vectors.models,
    [model]: { ...live.model, changes: { generation: own, records: generation, files } },
  };
  const json = vectorManifestJson({ ...live.vectors, models });
  await store.put(VECTOR_MANIFEST_KEY, new TextEncoder().encode(json));
}

/**
 * Embeds what one generation of record changes changed.
 *
 * @param steps - Runs the steps.
 * @param store - The bucket.
 * @param service - The model's Worker.
 * @param generation - The record changes.
 * @param model - The model.
 * @param layers - Reads the other sources' record files.
 * @returns What was done.
 */
export async function embedChanges(
  steps: StepRunner,
  store: Store,
  service: TextVectorsService,
  generation: string,
  model: string,
  layers: () => Promise<readonly (readonly NameFile[])[]>,
): Promise<EmbedSummary> {
  const files: NameFile[] = [];
  let made = 0;
  let kept = 0;
  for (let range = 0; range < RANGES; range++) {
    const done = await steps.do(`embed ${range}`, async () =>
      embedRange(store, service, generation, model, range, await layers()),
    );
    if (done.file !== undefined) files.push(done.file);
    made += done.made;
    kept += done.kept;
  }
  await steps.do("publish", async () => {
    await publishVectors(store, generation, model, files);
    return true;
  });
  return { generation, made, kept };
}
