// What the Durable Objects that run an import job in a Container share
// (docs/adr/global-catalog.md#wikidata-import).
//
// begin() starts the Container, posts the start, and then the object ticks
// by itself: polling the job, copying its files into the B2 bucket with the
// Worker's bucket key, and publishing the manifest last. Once the run is
// published or has failed, the object stops the Container; a Container that
// stops on its own fails the run. A source's own object says how it steps
// over its job (wikidata-import.ts, podcast-import.ts).

import { Container } from "@cloudflare/containers";

import { b2Bucket, bucketConfig, type CatalogBucket } from "./bucket.ts";
import type { Env } from "./worker.ts";
import { RETRY_SECONDS, runSteps, type ImportState } from "./wikidata-job-protocol.ts";

/** The job's port inside the Container (scripts/job-server.ts). */
export const JOB_PORT = 8080;

/** Storage key of the current run's state. */
const STATE_KEY = "run";

/** Storage key of the count of ticks in a row that threw. */
const ERRORS_KEY = "errors";

/** Storage key of when the last run was started, milliseconds since the epoch. */
const STARTED_KEY = "started";

/**
 * Milliseconds between the starts of two runs the daily checks begin: a run
 * that fails is not paid for again every day.
 */
export const RESTART_MS = 7 * 86_400_000;

/** Storage key of when the last tick started, milliseconds since the epoch. */
const TICKED_KEY = "ticked";

/**
 * An import's Container and its run.
 *
 * @typeParam Copy - What a run keeps while it copies (ImportState).
 */
export abstract class ImportObject<Copy> extends Container<Env> {
  /** The job's port. */
  override defaultPort = JOB_PORT;
  /** The ticks keep the Container awake; this only covers missed ticks. */
  override sleepAfter = "2h";
  /** The job downloads its source's dump. */
  override enableInternet = true;

  /** The source's name in the log. */
  protected abstract get source(): string;

  /** Seconds between ticks while the job runs. */
  protected abstract get poll(): number;

  /**
   * One step of a run (runSteps).
   *
   * @param state - Where the run is.
   * @returns Where it is after this step.
   */
  protected abstract step(state: ImportState<Copy>): Promise<ImportState<Copy>>;

  /**
   * Whether a run was started less than RESTART_MS ago. An hour is let go,
   * since a weekly run's cron does not fire at the same second each time.
   *
   * @param now - The time, milliseconds since the epoch.
   * @returns True when it was.
   */
  protected async startedLately(now: number): Promise<boolean> {
    const at = await this.ctx.storage.get<number>(STARTED_KEY);
    return at !== undefined && now - at < RESTART_MS - 3_600_000;
  }

  /**
   * Starts a run unless one is going.
   *
   * @param start - What the job is posted, its generation included.
   * @returns The run's state.
   */
  protected async beginRun<Start extends { readonly generation: string }>(
    start: Start,
  ): Promise<ImportState<Copy>> {
    const { generation } = start;
    const current = await this.ctx.storage.get<ImportState<Copy>>(STATE_KEY);
    if (current !== undefined && (current.phase === "running" || current.phase === "copying")) {
      // A going run whose ticks stopped (a schedule that failed to save)
      // gets a new one; a run that still ticks is left alone.
      const ticked = (await this.ctx.storage.get<number>(TICKED_KEY)) ?? 0;
      if (Date.now() - ticked > 3 * this.poll * 1000) await this.schedule(RETRY_SECONDS, "tick");
      return current;
    }
    await this.ctx.storage.put(STARTED_KEY, Date.now());
    await this.startAndWaitForPorts(JOB_PORT);
    const response = await this.containerFetch(
      "http://job/start",
      { method: "POST", body: JSON.stringify(start) },
      JOB_PORT,
    );
    if (!response.ok) {
      const failed = {
        phase: "failed",
        generation,
        error: `start refused: HTTP ${response.status}`,
      } as const;
      await this.ctx.storage.put(STATE_KEY, failed);
      await this.stop();
      return failed;
    }
    // The first tick is scheduled before the run is saved: if the save
    // fails, that tick finds no run and does nothing, and the next start
    // begins again; if the schedule fails, nothing was saved.
    await this.schedule(this.poll, "tick");
    await this.ctx.storage.put(TICKED_KEY, Date.now());
    const state = { phase: "running", generation } as const;
    await this.ctx.storage.put(STATE_KEY, state);
    return state;
  }

  /** One tick of the run (runSteps); scheduled by beginRun() and by itself. */
  async tick(): Promise<void> {
    const storage = this.ctx.storage;
    // Only beginRun() reads this, to spot a run whose ticks stopped; failing
    // to save it must not cost the tick its retry.
    await storage.put(TICKED_KEY, Date.now()).catch(() => undefined);
    await runSteps<Copy>(
      {
        load: () => storage.get<ImportState<Copy>>(STATE_KEY),
        save: (state) => storage.put(STATE_KEY, state),
        schedule: async (seconds) => {
          await this.schedule(seconds, "tick");
        },
        errors: async () => (await storage.get<number>(ERRORS_KEY)) ?? 0,
        setErrors: async (count) => {
          if (count === 0) await storage.delete(ERRORS_KEY);
          else await storage.put(ERRORS_KEY, count);
        },
        end: async (state) => {
          console.log(JSON.stringify({ [this.source]: state }));
          await this.stop();
        },
      },
      (state) => this.step(state),
      this.poll,
    );
  }

  /**
   * Asks the job for a path.
   *
   * @param path - The path.
   * @returns The job's reply.
   */
  protected askJob(path: string): Promise<Response> {
    return this.containerFetch(`http://job${path}`, {}, JOB_PORT);
  }

  /** The bucket client, built once so its B2 session is reused across ticks. */
  private bucket: CatalogBucket | undefined;

  /**
   * The catalog bucket.
   *
   * @returns The bucket.
   * @throws Error naming a missing or malformed bucket setting.
   */
  catalogBucket(): CatalogBucket {
    this.bucket ??= b2Bucket(bucketConfig(this.env));
    return this.bucket;
  }

  /** A Container that stops while a run is going fails the run. */
  override async onStop(): Promise<void> {
    const state = await this.ctx.storage.get<ImportState<Copy>>(STATE_KEY);
    if (state?.phase === "running" || state?.phase === "copying")
      await this.ctx.storage.put(STATE_KEY, {
        phase: "failed",
        generation: state.generation,
        error: "the Container stopped during the run",
      } satisfies ImportState<Copy>);
  }
}

/** The bucket client the Containers' reads share, so its B2 session is reused. */
let readBucket: CatalogBucket | undefined;

/**
 * The bucket a Container's requests are answered from.
 *
 * @param env - The Worker's bindings.
 * @returns The bucket.
 * @throws Error naming a missing or malformed bucket setting.
 */
export function outboundBucket(env: Env): CatalogBucket {
  readBucket ??= b2Bucket(bucketConfig(env));
  return readBucket;
}
