// The Durable Object that runs the Wikidata import job in its Container
// (docs/adr/global-catalog.md#wikidata-import).
//
// The Worker's scheduled handler calls begin() once every four months.
// The object starts the Container, posts the start, and then ticks every
// TICK_SECONDS: polling the job, copying its facts files into the bucket
// through its own R2 binding, and publishing the manifest last
// (wikidata-job-protocol.ts). The Container holds no bucket credentials.
// Once the run is published or has failed, the object stops the
// Container; a Container that stops on its own fails the run.

import { Container } from "@cloudflare/containers";

import type { Env } from "./worker.ts";
import { importTick, type ImportState } from "./wikidata-job-protocol.ts";

/** The job's port inside the Container (scripts/wikidata-job.ts). */
const JOB_PORT = 8080;

/** Seconds between ticks. */
const TICK_SECONDS = 600;

/** Storage key of the current run's state. */
const STATE_KEY = "run";

/** Storage key of the count of ticks in a row that threw. */
const ERRORS_KEY = "errors";

/** Ticks in a row that may throw (a storage or transport error) before the run fails. */
const MAX_ERRORS = 6;

/** Seconds before a tick that threw is tried again. */
const RETRY_SECONDS = 60;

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
    if (current !== undefined && (current.phase === "running" || current.phase === "copying"))
      return current;
    await this.startAndWaitForPorts(JOB_PORT);
    const response = await this.containerFetch(
      "http://job/start",
      { method: "POST", body: JSON.stringify({ url, generation }) },
      JOB_PORT,
    );
    const state: ImportState = response.ok
      ? { phase: "running", generation }
      : { phase: "failed", generation, error: `start refused: HTTP ${response.status}` };
    await this.ctx.storage.put(STATE_KEY, state);
    if (state.phase === "running") await this.schedule(TICK_SECONDS, "tick");
    else await this.stop();
    return state;
  }

  /** One tick of the run; scheduled by begin() and by itself. */
  async tick(): Promise<void> {
    const state = await this.ctx.storage.get<ImportState>(STATE_KEY);
    if (state === undefined) return;
    try {
      const next = await importTick(state, {
        get: (path) => this.containerFetch(`http://job${path}`, {}, JOB_PORT),
        put: async (key, bytes) => {
          await this.env.CATALOG.put(key, bytes);
        },
      });
      await this.settle(next);
    } catch (error) {
      // A storage or transport error, in the step or in saving its
      // checkpoint: the retry starts from the last saved state, which a
      // batch copied again overwrites with the same bytes. A tick that
      // keeps throwing fails the run.
      const errors = ((await this.ctx.storage.get<number>(ERRORS_KEY)) ?? 0) + 1;
      if (errors < MAX_ERRORS) {
        await this.schedule(RETRY_SECONDS, "tick");
        await this.ctx.storage.put(ERRORS_KEY, errors);
        return;
      }
      await this.settle({ phase: "failed", generation: state.generation, error: String(error) });
    }
  }

  /**
   * Saves a tick's outcome and schedules the next one, or ends the run.
   *
   * @param next - Where the run is now.
   */
  private async settle(next: ImportState): Promise<void> {
    await this.ctx.storage.put(STATE_KEY, next);
    if (next.phase === "running" || next.phase === "copying") {
      await this.schedule(next.phase === "copying" ? 1 : TICK_SECONDS, "tick");
      await this.ctx.storage.delete(ERRORS_KEY);
      return;
    }
    await this.ctx.storage.delete(ERRORS_KEY);
    console.log(JSON.stringify({ wikidata: next }));
    await this.stop();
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
