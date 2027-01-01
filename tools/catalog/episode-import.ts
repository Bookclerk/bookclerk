// The Durable Object that builds the podcasts' search sets in its Container
// once a day: the running month's episodes, and the shows when any changed (docs/adr/global-catalog.md#podcast-search).
//
// The Worker's scheduled handler calls check(). The Container starts only
// when there is something new; it reads the rows through the Worker and
// holds no bucket credentials.

import { CATALOG_HOST, serveFound } from "./catalog-outbound.ts";
import {
  EPISODE_POLL_SECONDS,
  episodeTick,
  lateMonths,
  monthsBuilt,
  publishedSets,
  setsDue,
  type EpisodeStart,
  type EpisodeState,
} from "./episode-job.ts";
import { foundPrefix } from "./episode-embed.ts";
import { LATE_TRANSCRIPTS, SHOWS_SET } from "./episode-sets.ts";
import { listKeys } from "./feed-parts.ts";
import { ImportObject, outboundBucket } from "./import-object.ts";
import type { Env } from "./worker.ts";

/** What a daily check came to. */
export type BuildOutcome = "pinned" | "nothing new" | "started";

/** The episode search's Container and its run. */
export class EpisodeSearch extends ImportObject<unknown> {
  /** The image runs the Wikidata job unless told otherwise. */
  override entrypoint = ["node", "scripts/episode-job.ts"];

  protected override get source(): string {
    return "episode-search";
  }

  protected override get poll(): number {
    return EPISODE_POLL_SECONDS;
  }

  /**
   * Starts the day's build unless it is done or under way.
   *
   * @param day - The day, `YYYY-MM-DD`.
   * @returns What it came to.
   */
  async check(day: string): Promise<BuildOutcome> {
    if (this.env.PODCAST_RELEASE !== undefined) return "pinned";
    const bucket = this.catalogBucket();
    const withRows = async (month: string): Promise<string[]> =>
      (await bucket.list(foundPrefix(month))).keys.length > 0 ? [month] : [];
    const [live, months, shows, markers] = await Promise.all([
      publishedSets(bucket),
      Promise.all(monthsBuilt(day).map(withRows)),
      listKeys(bucket, foundPrefix(SHOWS_SET)),
      listKeys(bucket, LATE_TRANSCRIPTS),
    ]);
    const { due, expired } = lateMonths(day, live, markers);
    if (expired.length > 0) await bucket.delete(expired);
    const sets = setsDue(day, live, months.flat(), shows, due);
    if (sets.length === 0) return "nothing new";
    await this.beginRun({ generation: day, sets } satisfies EpisodeStart);
    return "started";
  }

  protected override step(state: EpisodeState): Promise<EpisodeState> {
    // A tick scheduled by a prior deployment must stop before copying or publishing.
    if (this.env.PODCAST_RELEASE !== undefined)
      return Promise.resolve({
        phase: "failed",
        generation: state.generation,
        error: "podcast release pinned",
      });
    return episodeTick(state, { get: (path) => this.askJob(path), bucket: this.catalogBucket() });
  }
}

// Assigned rather than declared, as in wikidata-import.ts.
EpisodeSearch.outboundByHost = {
  [CATALOG_HOST]: (request: Request, env: Env) =>
    env.PODCAST_RELEASE !== undefined
      ? new Response(null, { status: 503 })
      : serveFound(request, outboundBucket(env)),
};
