// The Durable Object that runs the weekly Podcast Index import in its
// Container (docs/adr/global-catalog.md#the-weekly-run).
//
// The Worker's scheduled handler calls check() once a day. A day with no new
// export costs one HEAD request and one read of the manifest; the Container
// starts only for an export a week newer than the live list.

import { CATALOG_HOST, podcastFileKey, serveCatalogFile } from "./catalog-outbound.ts";
import { ImportObject, outboundBucket } from "./import-object.ts";
import {
  EXPORT_URL,
  exportDay,
  exportIsDue,
  PODCAST_POLL_SECONDS,
  podcastTick,
  publishedPodcasts,
  type PodcastState,
} from "./podcast-job.ts";
import type { Env } from "./worker.ts";

/** What a daily check came to. */
export type CheckOutcome = "not seeded" | "no export" | "current" | "started";

/** The Podcast Index import's Container and its run. */
export class PodcastImport extends ImportObject<unknown> {
  /** The image runs the Wikidata job unless told otherwise. */
  override entrypoint = ["node", "scripts/podcast-job.ts"];

  protected override get source(): string {
    return "podcast-index";
  }

  protected override get poll(): number {
    return PODCAST_POLL_SECONDS;
  }

  /**
   * Starts a run when there is a new export and none is going.
   *
   * @param fetcher - Asks for the export's date; the Worker's fetch unless a test gives one.
   * @returns What it came to. The first list is never made here: it is
   *   seeded by hand, so without one nothing starts.
   */
  async check(fetcher: typeof fetch = (...args) => fetch(...args)): Promise<CheckOutcome> {
    const live = await publishedPodcasts(this.catalogBucket());
    if (live === undefined) return "not seeded";
    const response = await fetcher(EXPORT_URL, {
      method: "HEAD",
      headers: { "user-agent": "Bookclerk-catalog/1.0 (+https://github.com/Bookclerk/bookclerk)" },
    });
    const day = response.ok ? exportDay(response.headers.get("last-modified")) : undefined;
    if (day === undefined) return "no export";
    if (!exportIsDue(day, live.export)) return "current";
    await this.beginRun({ generation: day });
    return "started";
  }

  protected override step(state: PodcastState): Promise<PodcastState> {
    return podcastTick(state, { get: (path) => this.askJob(path), bucket: this.catalogBucket() });
  }
}

// Assigned rather than declared, as in wikidata-import.ts.
PodcastImport.outboundByHost = {
  [CATALOG_HOST]: (request: Request, env: Env) =>
    serveCatalogFile(request, outboundBucket(env), podcastFileKey),
};
