// The Durable Object that runs the Wikidata import job in its Container
// (docs/adr/global-catalog.md#wikidata-import).
//
// The Worker's scheduled handler calls begin() once every four months, and
// the object sees the run through (import-object.ts, wikidata-job-protocol.ts).
// The job joins the facts to the live catalog, whose files it reads through
// the Worker (catalog-outbound.ts), so the Container holds no bucket
// credentials.

import { CATALOG_HOST, serveCatalogFile } from "./catalog-outbound.ts";
import { ImportObject, outboundBucket } from "./import-object.ts";
import type { FactManifest } from "./wikidata-facts.ts";
import { importTick, TICK_SECONDS, type ImportState } from "./wikidata-job-protocol.ts";
import type { Env } from "./worker.ts";

/** The Wikidata import's Container and its run. */
export class WikidataImport extends ImportObject<{ readonly manifest: FactManifest }> {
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
