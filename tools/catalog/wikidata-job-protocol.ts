// What the Wikidata import job and the Worker object that runs it say to
// each other (docs/adr/global-catalog.md#wikidata-import), and the
// object's steps over a job, sans-IO.
//
// The object posts a start to the job and polls its status; once the job
// is done it copies the facts files from the job into the bucket, a batch
// per tick, and the manifest last, so readers never see a manifest whose
// files are missing. The job processes untrusted dump bytes, so the
// object treats its replies as untrusted too: statuses are parsed by
// parseJobStatus, the manifest by parseFactManifest, and each file must
// be one of the manifest's keys with the listed size. A full pass also
// leaves the entities it kept (entity-files.ts), so that a later run can join
// them to a newer catalog without the dump. The Podcast Index
// job (podcast-job.ts) is polled and ticked by the same code; its own step
// is podcastTick.

import {
  ENTITY_MANIFEST_KEY,
  parseEntityManifest,
  type EntityFile,
  type EntityManifest,
} from "./entity-files.ts";
import {
  FACTS_GENERATION_PATTERN,
  FACTS_MANIFEST_KEY,
  parseFactManifest,
  type FactManifest,
} from "./wikidata-facts.ts";

/** Where dumps may come from: Wikimedia's dump server only. */
export const DUMP_ORIGIN = "https://dumps.wikimedia.org/";

/** Facts files copied per tick. */
export const COPY_BATCH = 16;

/** A start the object posts to the job. */
export interface JobStart {
  /** The dump URL, under DUMP_ORIGIN; absent to join what the last full pass kept. */
  readonly url?: string;
  /** The facts generation to write. */
  readonly generation: string;
}

/** What the job reports at /status. */
export type JobStatus =
  | { readonly state: "idle" }
  | { readonly state: "running" | "done"; readonly generation: string }
  | { readonly state: "failed"; readonly generation: string; readonly error: string };

/** Longest error text kept from a failed job. */
const MAX_ERROR = 2000;

/**
 * Parses a start body.
 *
 * @param text - The body.
 * @returns The start, or undefined unless it is exactly {url, generation}
 *   or {generation}, with an https URL under DUMP_ORIGIN of at most 512 characters and a
 *   generation FACTS_GENERATION_PATTERN accepts.
 */
export function parseJobStart(text: string): JobStart | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const fields = value as Record<string, unknown>;
  const { url, generation } = fields;
  if (typeof generation !== "string" || !FACTS_GENERATION_PATTERN.test(generation))
    return undefined;
  if (Object.keys(fields).length === 1) return { generation };
  if (Object.keys(fields).length !== 2) return undefined;
  if (typeof url !== "string" || url.length > 512 || !url.startsWith(DUMP_ORIGIN)) return undefined;
  if (url.includes("..") || /[\s#?]/.test(url)) return undefined;
  return { url, generation };
}

/**
 * Parses a status the job sent.
 *
 * @param value - Untrusted JSON value.
 * @returns The status, or undefined when malformed; a failed job's error
 *   is cut to MAX_ERROR characters.
 */
export function parseJobStatus(value: unknown): JobStatus | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { state, generation, error } = value as Record<string, unknown>;
  if (state === "idle") return { state };
  if (typeof generation !== "string" || !FACTS_GENERATION_PATTERN.test(generation))
    return undefined;
  if (state === "running" || state === "done") return { state, generation };
  if (state === "failed" && typeof error === "string")
    return { state, generation, error: error.slice(0, MAX_ERROR) };
  return undefined;
}

/** What a Wikidata run keeps while it copies. */
export interface WikidataCopy {
  /** The facts packed. */
  readonly manifest: FactManifest;
  /** The entities kept, after a full pass. */
  readonly entities?: EntityManifest;
}

/**
 * Where the object is with one run.
 *
 * @typeParam Copy - What a run keeps while it copies, besides how far it is.
 */
export type ImportState<Copy = WikidataCopy> =
  | { readonly phase: "running"; readonly generation: string }
  | ({
      readonly phase: "copying";
      readonly generation: string;
      readonly next: number;
    } & Copy)
  | {
      readonly phase: "published";
      readonly generation: string;
      readonly files: number;
      /** Set once the Container was stopped and the error count cleared. */
      readonly ended?: true;
    }
  | {
      readonly phase: "failed";
      readonly generation: string;
      readonly error: string;
      /** Set once the Container was stopped and the error count cleared. */
      readonly ended?: true;
    };

/** What a tick needs from outside. */
export interface TickDeps {
  /** A GET of a path on the job. */
  readonly get: (path: string) => Promise<Response>;
  /** Writes one object to the bucket. */
  readonly put: (key: string, bytes: Uint8Array) => Promise<void>;
}

/** Largest JSON reply read from the job, in bytes (a manifest of 100,000 files fits). */
export const MAX_JSON_BYTES = 32 * 1024 * 1024;

/**
 * Largest facts file copied, in bytes: name files close at 16 MB of
 * entries, and a copy holds at most one file and its growing buffer.
 */
export const MAX_FILE_BYTES = 32 * 1024 * 1024;

/** First size of readBounded's buffer, in bytes. */
const FIRST_BUFFER = 64 * 1024;

/**
 * Reads a reply's body into one buffer, stopping once it passes a limit,
 * so an oversized reply is never buffered whole. Each chunk is copied in
 * as it arrives and the buffer doubles up to the limit, so a read holds
 * at most the old and new buffer while it grows. A failing body stream
 * throws, so the caller retries instead of failing the run.
 *
 * @param response - The reply.
 * @param limit - Most bytes accepted.
 * @returns The bytes, or undefined when the body is longer than limit.
 */
export async function readBounded(
  response: Response,
  limit: number,
): Promise<Uint8Array | undefined> {
  let buffer = new Uint8Array(Math.min(limit, FIRST_BUFFER));
  let length = 0;
  if (response.body !== null) {
    const reader = response.body.getReader();
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      if (length + value.length > limit) {
        await reader.cancel();
        return undefined;
      }
      if (length + value.length > buffer.length) {
        let size = buffer.length * 2;
        while (size < length + value.length) size *= 2;
        const grown = new Uint8Array(Math.min(size, limit));
        grown.set(buffer.subarray(0, length));
        buffer = grown;
      }
      buffer.set(value, length);
      length += value.length;
    }
  }
  return buffer.subarray(0, length);
}

/**
 * Reads a reply's body as JSON.
 *
 * @param response - The reply.
 * @returns The value, or undefined when the reply failed, is longer than
 *   MAX_JSON_BYTES or is not JSON; a failing body stream throws.
 */
export async function jsonOf(response: Response): Promise<unknown> {
  if (!response.ok) return undefined;
  const bytes = await readBounded(response, MAX_JSON_BYTES);
  if (bytes === undefined) return undefined;
  try {
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    return undefined;
  }
}

/**
 * Asks a job how its run goes.
 *
 * @param generation - The generation the run writes.
 * @param deps - The job.
 * @returns "running" or "done", or why the run has failed.
 */
export async function pollJob(
  generation: string,
  deps: Pick<TickDeps, "get">,
): Promise<"running" | "done" | { readonly error: string }> {
  const status = parseJobStatus(await jsonOf(await deps.get("/status")));
  if (status === undefined) return { error: "the job sent a malformed status" };
  if (status.state === "idle") return { error: "the job restarted and lost its run" };
  if (status.generation !== generation) return { error: "the job runs another generation" };
  return status.state === "failed" ? { error: status.error } : status.state;
}

/**
 * Copies the next batch of a job's files into the bucket.
 *
 * @param all - The files its manifests list.
 * @param next - How many were copied before.
 * @param deps - The job and the bucket.
 * @returns How many are copied now, or why the run has failed.
 */
export async function copyFiles(
  all: readonly EntityFile[],
  next: number,
  deps: TickDeps,
): Promise<number | { readonly error: string }> {
  const end = Math.min(next + COPY_BATCH, all.length);
  for (const { path, size } of all.slice(next, end)) {
    if (size > MAX_FILE_BYTES) return { error: `${path} is larger than any facts file` };
    const response = await deps.get(`/out/${path}`);
    if (!response.ok) return { error: `the job did not serve ${path}` };
    const bytes = await readBounded(response, size);
    if (bytes?.length !== size) return { error: `${path} is not its listed size` };
    await deps.put(path, bytes);
  }
  return end;
}

/**
 * One step of a run: polls a running job, or copies the next batch of
 * files, or publishes the manifests.
 *
 * @param state - Where the run is.
 * @param deps - The job and the bucket.
 * @returns Where it is after this step; "published" and "failed" are final.
 */
export async function importTick(state: ImportState, deps: TickDeps): Promise<ImportState> {
  const { generation } = state;
  const fail = (error: string): ImportState => ({ phase: "failed", generation, error });
  switch (state.phase) {
    case "published":
    case "failed":
      return state;
    case "running": {
      const polled = await pollJob(generation, deps);
      if (polled === "running") return state;
      if (polled !== "done") return fail(polled.error);
      const manifest = parseFactManifest(
        await jsonOf(await deps.get(`/out/${FACTS_MANIFEST_KEY}`)),
      );
      if (manifest === undefined || manifest.generation !== generation)
        return fail("the job wrote a malformed manifest");
      // Only a full pass keeps entities; joining kept ones again leaves none.
      const kept = await deps.get(`/out/${ENTITY_MANIFEST_KEY}`);
      if (kept.status === 404) {
        await kept.body?.cancel();
        return { phase: "copying", generation, manifest, next: 0 };
      }
      const entities = parseEntityManifest(await jsonOf(kept));
      if (entities === undefined || entities.generation !== generation)
        return fail("the job wrote a malformed manifest of the kept entities");
      return { phase: "copying", generation, manifest, entities, next: 0 };
    }
    case "copying": {
      const { manifest, entities } = state;
      // The kept entities, the identifier-keyed files, then the record files.
      const all = [...(entities?.files ?? []), ...manifest.files, ...manifest.records];
      const copied = await copyFiles(all, state.next, deps);
      if (typeof copied !== "number") return fail(copied.error);
      if (copied < all.length) return { ...state, next: copied };
      const publish = (key: string, value: EntityManifest | FactManifest): Promise<void> =>
        deps.put(key, new TextEncoder().encode(JSON.stringify({ version: 1, ...value }, null, 2)));
      if (entities !== undefined) await publish(ENTITY_MANIFEST_KEY, entities);
      await publish(FACTS_MANIFEST_KEY, manifest);
      return { phase: "published", generation, files: all.length };
    }
  }
}

/** Ticks in a row that may throw (a storage or transport error) before the run fails. */
export const MAX_ERRORS = 6;

/** Seconds between ticks while the job runs. */
export const TICK_SECONDS = 600;

/** Seconds before a tick that threw is tried again. */
export const RETRY_SECONDS = 60;

/**
 * What a run's ticks need from their Durable Object.
 *
 * @typeParam Copy - What a run keeps while it copies (ImportState).
 */
export interface RunHost<Copy> {
  /** Reads the saved state; undefined before the first run. */
  load(): Promise<ImportState<Copy> | undefined>;
  /** Saves the state. */
  save(state: ImportState<Copy>): Promise<void>;
  /** Schedules the next tick in this many seconds. */
  schedule(seconds: number): Promise<void>;
  /** Reads the count of ticks in a row that threw (0 when none). */
  errors(): Promise<number>;
  /** Saves the count of ticks in a row that threw; 0 clears it. */
  setErrors(count: number): Promise<void>;
  /** Stops the Container once the run has ended. */
  end(state: EndedState): Promise<void>;
}

/** What a tick of the Wikidata import needs. */
export type TickHost = TickDeps & RunHost<WikidataCopy>;

/** A run that has ended, published or failed. */
export type EndedState = Extract<ImportState<unknown>, { phase: "published" | "failed" }>;

/**
 * Clears the error count, stops the Container and marks the run ended.
 * Runs on the tick that ended the run and, after a failure, on the
 * retries, which never repeat the run's steps.
 *
 * @param host - The object's storage, scheduler and Container.
 * @param state - The ended run, already saved.
 * @throws When a step fails, after scheduling a retry.
 */
async function finish<Copy>(host: RunHost<Copy>, state: EndedState): Promise<void> {
  try {
    await host.setErrors(0);
    await host.end(state);
    await host.save({ ...state, ended: true });
  } catch (error) {
    await host.schedule(RETRY_SECONDS);
    throw error;
  }
}

/**
 * Runs one tick: one step, its checkpoint and the next tick's schedule.
 *
 * A step or checkpoint that throws (a storage or transport error) is
 * retried from the last saved state, which a batch copied again overwrites
 * with the same bytes. The retry is scheduled before anything else can
 * throw, so a failing count or checkpoint write still leaves the run a
 * next tick. MAX_ERRORS throws in a row fail the run. Once a step's
 * outcome is saved it stands: a failure after that (stopping the
 * Container, clearing the count) is retried on its own and never turns a
 * published run into a failed one. A tick that finds the run ended does
 * nothing.
 *
 * @typeParam Copy - What a run keeps while it copies (ImportState).
 * @param host - The object's storage, scheduler and Container.
 * @param step - One step of the run from its saved state.
 * @param poll - Seconds between ticks while the job runs.
 * @throws When the saved state cannot be read, the run cannot be finished
 *   or the next tick cannot be scheduled (each after scheduling a retry),
 *   or when the count or the failed state cannot be saved after the retry
 *   was scheduled.
 */
export async function runSteps<Copy>(
  host: RunHost<Copy>,
  step: (state: ImportState<Copy>) => Promise<ImportState<Copy>>,
  poll: number,
): Promise<void> {
  let state: ImportState<Copy> | undefined;
  try {
    state = await host.load();
  } catch (error) {
    // Without the saved state there is nothing to count against; keep
    // the run ticking and let the next tick read it again.
    await host.schedule(RETRY_SECONDS);
    throw error;
  }
  if (state === undefined) return;
  if (state.phase === "published" || state.phase === "failed") {
    if (state.ended !== true) await finish(host, state);
    return;
  }
  let next: ImportState<Copy>;
  try {
    next = await step(state);
    await host.save(next);
  } catch (error) {
    await host.schedule(RETRY_SECONDS);
    const errors = (await host.errors()) + 1;
    if (errors < MAX_ERRORS) {
      await host.setErrors(errors);
      return;
    }
    const failed: EndedState = {
      phase: "failed",
      generation: state.generation,
      error: String(error),
    };
    await host.save(failed);
    await finish(host, failed);
    return;
  }
  if (next.phase === "published" || next.phase === "failed") {
    await finish(host, next);
    return;
  }
  try {
    await host.schedule(next.phase === "copying" ? 1 : poll);
  } catch (error) {
    await host.schedule(RETRY_SECONDS);
    throw error;
  }
  // The count only decides when a run of failures gives up; a stale one
  // fails the run a little sooner and is not worth a retry.
  await host.setErrors(0).catch(() => undefined);
}

/**
 * Runs one tick of the Wikidata import (runSteps over importTick).
 *
 * @param host - The object's storage, scheduler, Container and bucket.
 * @throws As runSteps does.
 */
export async function runTick(host: TickHost): Promise<void> {
  await runSteps(host, (state) => importTick(state, host), TICK_SECONDS);
}
