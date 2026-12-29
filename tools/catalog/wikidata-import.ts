// The Durable Object that runs the Wikidata import job in its Container
// (docs/adr/global-catalog.md#wikidata-import).
//
// The Worker's scheduled handler calls begin() once every four months.
// The object starts the Container, posts the start, and then ticks every
// TICK_SECONDS: polling the job, copying its facts files into the B2
// bucket with the Worker's bucket key, and publishing the manifest last
// (wikidata-job-protocol.ts). The job joins the facts to the live catalog,
// whose files it reads through the Worker (catalog-outbound.ts), so the
// Container holds no bucket credentials.
// Once the run is published or has failed, the object stops the
// Container; a Container that stops on its own fails the run.

import { Container } from "@cloudflare/containers";

import { b2Bucket, bucketConfig, type CatalogBucket } from "./bucket.ts";
import { CATALOG_HOST, serveCatalogFile } from "./catalog-outbound.ts";
import type { Env } from "./worker.ts";
import { RETRY_SECONDS, runTick, TICK_SECONDS, type ImportState } from "./wikidata-job-protocol.ts";

/** The job's port inside the Container (scripts/wikidata-job.ts). */
const JOB_PORT = 8080;

/** Storage key of the current run's state. */
const STATE_KEY = "run";

/** Storage key of the count of ticks in a row that threw. */
const ERRORS_KEY = "errors";

/** Storage key of when the last tick started, milliseconds since the epoch. */
const TICKED_KEY = "ticked";

/** A going run whose last tick is older than this has lost its schedule. */
const STALE_TICK_MS = 3 * TICK_SECONDS * 1000;

/** The Wikidata import's Container and its run. */
export class WikidataImport extends Container<Env> {
  /** The job's port. */
  override defaultPort = JOB_PORT;
  /** The ticks keep the Container awake; this only covers missed ticks. */
  override sleepAfter = "2h";
  /** The job downloads the dump from Wikimedia. */
  override enableInternet = true;

  /**
   * Starts a run unless one is going.
   *
   * @param url - The dump URL (wikidata-job-protocol.ts checks it).
   * @param generation - The facts generation to write.
   * @returns The run's state.
   */
  async begin(url: string, generation: string): Promise<ImportState> {
    const current = await this.ctx.storage.get<ImportState>(STATE_KEY);
    if (current !== undefined && (current.phase === "running" || current.phase === "copying")) {
      // A going run whose ticks stopped (a schedule that failed to save)
      // gets a new one; a run that still ticks is left alone.
      const ticked = (await this.ctx.storage.get<number>(TICKED_KEY)) ?? 0;
      if (Date.now() - ticked > STALE_TICK_MS) await this.schedule(RETRY_SECONDS, "tick");
      return current;
    }
    await this.startAndWaitForPorts(JOB_PORT);
    const response = await this.containerFetch(
      "http://job/start",
      { method: "POST", body: JSON.stringify({ url, generation }) },
      JOB_PORT,
    );
    const state: ImportState = response.ok
      ? { phase: "running", generation }
      : { phase: "failed", generation, error: `start refused: HTTP ${response.status}` };
    if (state.phase === "failed") {
      await this.ctx.storage.put(STATE_KEY, state);
      await this.stop();
      return state;
    }
    // The first tick is scheduled before the run is saved: if the save
    // fails, that tick finds no run and does nothing, and the next start
    // begins again; if the schedule fails, nothing was saved.
    await this.schedule(TICK_SECONDS, "tick");
    await this.ctx.storage.put(TICKED_KEY, Date.now());
    await this.ctx.storage.put(STATE_KEY, state);
    return state;
  }

  /** One tick of the run (runTick); scheduled by begin() and by itself. */
  async tick(): Promise<void> {
    const storage = this.ctx.storage;
    // Only begin() reads this, to spot a run whose ticks stopped; failing
    // to save it must not cost the tick its retry.
    await storage.put(TICKED_KEY, Date.now()).catch(() => undefined);
    await runTick({
      load: () => storage.get<ImportState>(STATE_KEY),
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
        console.log(JSON.stringify({ wikidata: state }));
        await this.stop();
      },
      get: (path) => this.containerFetch(`http://job${path}`, {}, JOB_PORT),
      put: async (key, bytes) => {
        await this.catalogBucket().put(key, bytes);
      },
    });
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
    const state = await this.ctx.storage.get<ImportState>(STATE_KEY);
    if (state?.phase === "running" || state?.phase === "copying")
      await this.ctx.storage.put(STATE_KEY, {
        phase: "failed",
        generation: state.generation,
        error: "the Container stopped during the run",
      } satisfies ImportState);
  }
}

/** The bucket client the Container's reads share, so its B2 session is reused. */
let readBucket: CatalogBucket | undefined;

// Assigned rather than declared as a static field: a field would define a
// property of its own and never reach the base class's setter, which is
// what registers the handler.
WikidataImport.outboundByHost = {
  [CATALOG_HOST]: (request: Request, env: Env) => {
    readBucket ??= b2Bucket(bucketConfig(env));
    return serveCatalogFile(request, readBucket);
  },
};
