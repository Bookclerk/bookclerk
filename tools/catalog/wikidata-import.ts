// The Durable Object that runs the Wikidata import job in its Container
// (docs/adr/global-catalog.md#wikidata-import).
//
// The Worker's scheduled handler calls begin() once every four months, and
// the object sees the run through (import-object.ts, wikidata-job-protocol.ts).
// Once a day it calls rejoin(), which starts a shorter run when Open Library's
// files are newer than those the facts were joined to.
// The job joins the facts to the live catalog, whose files it reads through
// the Worker (catalog-outbound.ts), so the Container holds no bucket
// credentials.

import { CATALOG_HOST, serveCatalogFile } from "./catalog-outbound.ts";
import { ENTITY_MANIFEST_KEY, parseEntityManifest } from "./entity-files.ts";
import { ImportObject, outboundBucket } from "./import-object.ts";
import { MANIFEST_KEY, manifestVersion, parseManifest } from "./storage.ts";
import { FACTS_MANIFEST_KEY, parseFactManifest } from "./wikidata-facts.ts";
import {
  importTick,
  TICK_SECONDS,
  type ImportState,
  type WikidataCopy,
} from "./wikidata-job-protocol.ts";
import type { Env } from "./worker.ts";

/** What a daily look at the join came to. */
export type RejoinOutcome = "not seeded" | "no entities" | "current" | "waiting" | "started";

/**
 * The facts generation a run that joins kept entities writes.
 *
 * @param kept - The generation of the full pass that kept them.
 * @param time - When the run starts, milliseconds since the epoch.
 * @returns The pass's name, `-j` and the day, at most 40 characters.
 */
export function rejoinGeneration(kept: string, time: number): string {
  return `${kept.slice(0, 28)}-j${new Date(time).toISOString().slice(0, 10)}`;
}

/** The Wikidata import's Container and its run. */
export class WikidataImport extends ImportObject<WikidataCopy> {
  protected override get source(): string {
    return "wikidata";
  }

  protected override get poll(): number {
    return TICK_SECONDS;
  }

  /**
   * Starts a run unless one is going.
   *
   * @param url - The dump URL (wikidata-job-protocol.ts checks it).
   * @param generation - The facts generation to write.
   * @returns The run's state.
   */
  async begin(url: string, generation: string): Promise<ImportState> {
    return this.beginRun({ url, generation });
  }

  /**
   * Joins the entities the last full pass kept to the live catalog, when that
   * is not what the facts were joined to and no run is going.
   *
   * @param now - The time, milliseconds since the epoch.
   * @returns What it came to.
   * @throws Error when a manifest is malformed.
   */
  async rejoin(now: number): Promise<RejoinOutcome> {
    const bucket = this.catalogBucket();
    const read = async <T>(
      key: string,
      parse: (value: unknown) => T | undefined,
    ): Promise<T | undefined> => {
      const bytes = await bucket.get(key);
      if (bytes === undefined) return undefined;
      const parsed = parse(JSON.parse(new TextDecoder().decode(bytes)));
      if (parsed === undefined) throw new Error(`${key} is malformed`);
      return parsed;
    };
    const catalog = await read(MANIFEST_KEY, parseManifest);
    const facts = await read(FACTS_MANIFEST_KEY, parseFactManifest);
    if (catalog === undefined || facts === undefined) return "not seeded";
    if (facts.joined === manifestVersion(catalog)) return "current";
    const kept = await read(ENTITY_MANIFEST_KEY, parseEntityManifest);
    if (kept === undefined) return "no entities";
    if (await this.startedLately(now)) return "waiting";
    await this.beginRun({ generation: rejoinGeneration(kept.generation, now) });
    return "started";
  }

  protected override step(state: ImportState): Promise<ImportState> {
    return importTick(state, {
      get: (path) => this.askJob(path),
      put: (key, bytes) => this.catalogBucket().put(key, bytes),
    });
  }
}

// Assigned rather than declared as a static field: a field would define a
// property of its own and never reach the base class's setter, which is
// what registers the handler.
WikidataImport.outboundByHost = {
  [CATALOG_HOST]: (request: Request, env: Env) => serveCatalogFile(request, outboundBucket(env)),
};
