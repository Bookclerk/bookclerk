// The run that embeds changed works, as a Cloudflare Workflow
// (docs/adr/global-catalog.md#embedding-changes).
//
// The daily schedule starts one for each generation of record changes that
// has no vectors yet. The steps live in embed-changes.ts; this file binds
// them to the bucket and to the Worker that runs the model.

import { WorkflowEntrypoint, type WorkflowEvent, type WorkflowStep } from "cloudflare:workers";

import type { CatalogBucket } from "./bucket.ts";
import { CLAIMS_MANIFEST_KEY, parseClaimManifest } from "./claim-files.ts";
import { embedChanges, EMBED_MODEL, unembedded, type EmbedSummary } from "./embed-changes.ts";
import type { TextVectorsService } from "./episode-embed.ts";
import { importStore, STEP_CONFIG, type ImportEnv } from "./import-workflow.ts";
import { LIBRIVOX_MANIFEST_KEY, parseLibrivoxManifest } from "./librivox-records.ts";
import type { NameFile } from "./name-files.ts";
import type { Store } from "./ol-import.ts";
import { startOnce, type ImportStarter, type ScheduleOutcome } from "./ol-schedule.ts";
import { parseManifest, MANIFEST_KEY } from "./storage.ts";
import { parseVectorManifest, VECTOR_MANIFEST_KEY } from "./vector-files.ts";
import { FACTS_MANIFEST_KEY, parseFactManifest } from "./wikidata-facts.ts";

/** The Workflow's bindings. */
export interface EmbedEnv extends ImportEnv {
  /** The model's Worker; bound once that Worker is deployed. */
  readonly TEXT_VECTORS?: TextVectorsService;
}

/** What an instance is started with. */
export interface EmbedParams {
  /** The generation of record changes to embed. */
  readonly generation: string;
}

/**
 * Reads and parses a JSON file of the bucket.
 *
 * @param bucket - The bucket.
 * @param key - The file.
 * @param parse - Its parser.
 * @returns The value; undefined when there is no such file.
 * @throws Error when it is malformed: a source left out by mistake would
 *   change the texts of all its works.
 */
async function read<T>(
  bucket: Pick<CatalogBucket, "get">,
  key: string,
  parse: (value: unknown) => T | undefined,
): Promise<T | undefined> {
  const bytes = await bucket.get(key);
  if (bytes === undefined) return undefined;
  const value = parse(JSON.parse(new TextDecoder().decode(bytes)));
  if (value === undefined) throw new Error(`${key} is malformed`);
  return value;
}

/**
 * The other sources' record files, in the order the records route joins
 * them.
 *
 * @param bucket - The bucket.
 * @returns Each source's files.
 */
export async function sourceLayers(
  bucket: Pick<CatalogBucket, "get">,
): Promise<(readonly NameFile[])[]> {
  const live = await Promise.all([
    read(bucket, FACTS_MANIFEST_KEY, parseFactManifest),
    read(bucket, LIBRIVOX_MANIFEST_KEY, parseLibrivoxManifest),
    read(bucket, CLAIMS_MANIFEST_KEY, parseClaimManifest),
  ]);
  return live.flatMap((manifest) => (manifest === undefined ? [] : [manifest.records]));
}

/** What a look at the vectors led to. */
export type EmbedOutcome =
  /** Every record change has its vectors, or there are no vectors to keep current. */
  { readonly state: "current" } | Extract<ScheduleOutcome, { generation: string }>;

/**
 * Starts the embedding of the live record changes unless it is done.
 *
 * @param runs - Finds and starts instances.
 * @param bucket - The bucket.
 * @returns What came of it, and which record changes have vectors: `none`
 *   when none have, undefined when there is no set of the model's vectors to
 *   keep current.
 */
export async function startEmbedding(
  runs: ImportStarter<EmbedParams>,
  bucket: Pick<CatalogBucket, "get">,
): Promise<{ outcome: EmbedOutcome; embedded: string | undefined }> {
  const manifest = await read(bucket, MANIFEST_KEY, parseManifest);
  const vectors = await read(bucket, VECTOR_MANIFEST_KEY, parseVectorManifest);
  const model = vectors?.models[EMBED_MODEL];
  if (vectors === undefined || model === undefined)
    return { outcome: { state: "current" }, embedded: undefined };
  const embedded = model.changes?.generation ?? "none";
  const generation =
    manifest === undefined ? undefined : unembedded(manifest, vectors, EMBED_MODEL);
  if (generation === undefined) return { outcome: { state: "current" }, embedded };
  // A newly packed set has no changes yet, so it needs a run of its own.
  const name = `vectors-${generation}-${vectors.generation}`;
  const outcome = await startOnce(runs, name, () => ({ generation }));
  return { outcome, embedded };
}

/**
 * Runs an instance.
 *
 * @param payload - The event's payload.
 * @param step - The Workflow's step runner.
 * @param store - The bucket.
 * @param service - The model's Worker.
 * @returns What was done.
 * @throws Error when the payload names no generation or the model's Worker
 *   is not bound.
 */
export async function runEmbedding(
  payload: unknown,
  step: Pick<WorkflowStep, "do">,
  store: Store,
  service: TextVectorsService | undefined,
): Promise<EmbedSummary> {
  const { generation } = (payload ?? {}) as Partial<Record<string, unknown>>;
  if (typeof generation !== "string") throw new Error("the parameters name no generation");
  if (service === undefined) throw new Error("no Worker is bound that runs the model");
  const runner = {
    do: <T>(name: string, callback: () => Promise<T>): Promise<T> =>
      step.do(name, STEP_CONFIG, callback as () => Promise<never>) as Promise<T>,
  };
  return embedChanges(runner, store, service, generation, EMBED_MODEL, () => sourceLayers(store));
}

/** Embeds the works one generation of record changes changed. */
export class TextEmbedding extends WorkflowEntrypoint<EmbedEnv, unknown> {
  /**
   * Runs the embedding.
   *
   * @param event - Names the record changes.
   * @param step - Runs the steps.
   * @returns What was done.
   */
  override run(event: Readonly<WorkflowEvent<unknown>>, step: WorkflowStep): Promise<EmbedSummary> {
    return runEmbedding(event.payload, step, importStore(this.env), this.env.TEXT_VECTORS);
  }
}
