// The Durable Object that runs the weekly LibriVox import in its Container
// (docs/adr/global-catalog.md#librivox-import).
//
// The Worker's scheduled handler calls check() once a day; the object starts
// a run when the last one started a week ago or longer.

import { CATALOG_HOST, serveCatalogFile } from "./catalog-outbound.ts";
import { ENTITY_MANIFEST_KEY } from "./entity-files.ts";
import { ImportObject, outboundBucket } from "./import-object.ts";
import {
  LIBRIVOX_POLL_SECONDS,
  librivoxGeneration,
  librivoxTick,
  publishedLibrivox,
  type LibrivoxState,
} from "./librivox-job.ts";
import type { LibrivoxManifest } from "./librivox-records.ts";
import type { Env } from "./worker.ts";

/** What a daily check came to. */
export type LibrivoxOutcome = "not seeded" | "no entities" | "waiting" | "started";

/** The LibriVox import's Container and its run. */
export class LibrivoxImport extends ImportObject<{ readonly manifest: LibrivoxManifest }> {
  /** The image runs the Wikidata job unless told otherwise. */
  override entrypoint = ["node", "scripts/librivox-job.ts"];

  protected override get source(): string {
    return "librivox";
  }

  protected override get poll(): number {
    return LIBRIVOX_POLL_SECONDS;
  }

  /**
   * Starts a run when one is due and none is going.
   *
   * @param now - The time, milliseconds since the epoch.
   * @returns What it came to. The first set is seeded by hand. Without the
   *   kept Wikidata entities nothing starts either, since a set matched
   *   without them would replace a better one.
   */
  async check(now: number): Promise<LibrivoxOutcome> {
    const bucket = this.catalogBucket();
    if (await this.startedLately(now)) return "waiting";
    if ((await publishedLibrivox(bucket)) === undefined) return "not seeded";
    if ((await bucket.get(ENTITY_MANIFEST_KEY)) === undefined) return "no entities";
    await this.beginRun({ generation: librivoxGeneration(now) });
    return "started";
  }

  protected override step(state: LibrivoxState): Promise<LibrivoxState> {
    return librivoxTick(state, { get: (path) => this.askJob(path), bucket: this.catalogBucket() });
  }
}

// Assigned rather than declared, as in wikidata-import.ts.
LibrivoxImport.outboundByHost = {
  [CATALOG_HOST]: (request: Request, env: Env) => serveCatalogFile(request, outboundBucket(env)),
};
