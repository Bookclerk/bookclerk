// The hourly podcast feed checks as a Cloudflare Workflow
// (docs/adr/global-catalog.md#feed-checks).
//
// A cron starts one instance an hour. It gathers the announcements made
// since the last one, starts an instance for each part, spread over the
// hour, and at its end publishes which shows changed. A part's instance
// checks its due feeds in rounds; feed-parts.ts has the work itself. A
// part is checked only once its first state has been put in the bucket by
// scripts/seed-feeds.ts, so a trial is a seed of some of the parts.

import { WorkflowEntrypoint, type WorkflowEvent, type WorkflowStep } from "cloudflare:workers";

import { b2Bucket, bucketConfig, type CatalogBucket } from "./bucket.ts";
import { shardName } from "./claim-files.ts";
import {
  embedPiece,
  embedShows,
  waitingChanges,
  waitingShows,
  type TextVectorsService,
} from "./episode-embed.ts";
import type { RoundTools } from "./feed-check.ts";
import {
  checkPart,
  feedStateKey,
  gatherSignals,
  getText,
  listKeys,
  publishChanged,
  signalsKey,
  type PartRound,
  type PartRun,
} from "./feed-parts.ts";
import { FEED_PARTS } from "./feed-state.ts";
import { importSecret } from "./access.ts";
import type { ImportEnv } from "./import-workflow.ts";
import { noticePath } from "./podcast-hubs.ts";
import type { HubNotices, PodcastNotices } from "./podcast-notices.ts";
import { parseSignals, type Signals } from "./podcast-signals.ts";

/** Milliseconds in an hour. */
const HOUR_MS = 3_600_000;

/** Seconds between the starts of two parts, so that a host's feeds are not all read at once. */
const PART_SPACING = 35;

/** Minutes after a run's start at which it publishes the shows that changed. */
const PUBLISH_AFTER = 50;

/** Most rounds a part may take in one hour. */
const MAX_ROUNDS = 3;

/** Seconds a part's lease lasts: longer than all its rounds and their retries. */
const LEASE_SECONDS = 3 * 3600;

/** The parameters of an instance: an hour's run, or one of its parts. */
export interface FeedRun {
  /** The run's hour, hours since the Unix epoch. */
  readonly hour: number;
  /** The part to check; absent for the run that starts them all. */
  readonly part?: number;
}

/**
 * Checks an instance's parameters.
 *
 * @param payload - The event's payload.
 * @returns The parameters, or undefined when malformed.
 */
export function parseFeedRun(payload: unknown): FeedRun | undefined {
  if (typeof payload !== "object" || payload === null) return undefined;
  const { hour, part } = payload as Record<string, unknown>;
  if (typeof hour !== "number" || !Number.isSafeInteger(hour) || hour <= 0) return undefined;
  if (part === undefined) return { hour };
  if (typeof part !== "number" || !Number.isInteger(part) || part < 0 || part >= FEED_PARTS)
    return undefined;
  return { hour, part };
}

/** The Workflow's bindings. */
export interface FeedEnv extends ImportEnv {
  /** Embeds the texts of new episodes; without it their changes wait. */
  readonly TEXT_VECTORS?: TextVectorsService;
  /** Itself, to start the parts. */
  readonly PODCAST_FEEDS: Workflow<FeedRun>;
  /** What hubs said since the last run. */
  readonly PODCAST_NOTICES?: DurableObjectNamespace<PodcastNotices>;
  /** The host the Worker is served at, which hubs call; without it no hub is asked. */
  readonly CATALOG_HOST?: string;
  /** The key that signs the addresses hubs call. */
  readonly TOKEN_SECRET: string;
}

/** Retries and timeout of a step. */
const STEP_CONFIG = {
  retries: { limit: 3, delay: "1 minute", backoff: "exponential" },
  timeout: "15 minutes",
} as const;

/** What a run needs from outside. */
export interface RunTools extends RoundTools {
  /** The catalog bucket. */
  readonly bucket: CatalogBucket;
  /** Takes or renews a lease; see CatalogClaims.lease. */
  readonly lease: (key: string, holder: string, now: number, seconds: number) => Promise<boolean>;
  /** Embeds texts, where the model is bound. */
  readonly vectors?: TextVectorsService | undefined;
  /** The hubs' calls after the one with a number, where hubs can call. */
  readonly notices?: ((after: number) => Promise<HubNotices>) | undefined;
  /** Starts instances; one whose id was used before is left out. */
  readonly start: (instances: readonly { id: string; params: FeedRun }[]) => Promise<void>;
}

/**
 * Runs an hour: announcements, the parts, the list of changed shows, and
 * the vectors of what they published.
 *
 * @param hour - The hour.
 * @param started - When the instance was started, milliseconds since the Unix epoch.
 * @param step - The Workflow's step runner.
 * @param tools - The bucket, requests and the rest.
 * @returns What it came to.
 */
export async function runHour(
  hour: number,
  started: number,
  step: WorkflowStep,
  tools: RunTools,
): Promise<{ announced: number; problems: string[]; changed: number; embedded: number }> {
  const { bucket, clock, fetcher } = tools;
  const signals = await step.do("announcements", STEP_CONFIG, async () => {
    let before: Signals | undefined;
    for (let h = hour - 1; before === undefined && h > hour - 4; h--) {
      const text = await getText(bucket, signalsKey(h));
      if (text !== undefined) before = parseSignals(text);
    }
    const found = await gatherSignals(before, Math.floor(clock() / 1000), fetcher, tools.notices);
    await bucket.put(signalsKey(hour), new TextEncoder().encode(JSON.stringify(found.signals)));
    return {
      announced: found.signals.feeds.length + found.signals.numbers.length,
      problems: found.problems,
    };
  });
  await step.do("start the parts", STEP_CONFIG, async () => {
    const seeded = new Set(await listKeys(bucket, "podcasts/feeds/"));
    const parts = Array.from({ length: FEED_PARTS }, (_, part) => part).filter((part) =>
      seeded.has(feedStateKey(part)),
    );
    if (parts.length > 0)
      await tools.start(
        parts.map((part) => ({ id: `feeds-${hour}-${shardName(part)}`, params: { hour, part } })),
      );
  });
  await step.sleepUntil("while the parts run", new Date(started + PUBLISH_AFTER * 60_000));
  const changed = await step.do("changed shows", STEP_CONFIG, () => publishChanged(bucket, hour));
  return { ...signals, changed, embedded: await embedChanges(hour, step, tools) };
}

/** Files of changed shows one hour embeds; a usual week leaves two or three. */
const SHOW_FILES = 10;

/**
 * Embeds the shows and episodes that wait, a step for each piece. A piece whose
 * retries all fail ends the hour's embedding; its file and the later ones
 * wait for the next hour.
 *
 * @param hour - The run's hour.
 * @param step - The Workflow's step runner.
 * @param tools - The bucket and the model.
 * @returns How many episodes were embedded.
 */
async function embedChanges(hour: number, step: WorkflowStep, tools: RunTools): Promise<number> {
  const { bucket, vectors } = tools;
  if (vectors === undefined) return 0;
  let embedded = 0;
  try {
    const shows = await step.do("shows to embed", STEP_CONFIG, () => waitingShows(bucket));
    for (const [number, file] of shows.slice(0, SHOW_FILES).entries()) {
      let more = true;
      for (let piece = 0; more; piece++)
        more = (
          await step.do(`embed ${file} ${piece}`, STEP_CONFIG, () =>
            embedShows(bucket, file, number, piece, hour, vectors),
          )
        ).more;
    }
    const files = await step.do("episodes to embed", STEP_CONFIG, () => waitingChanges(bucket));
    for (const file of files) {
      let more = true;
      for (let piece = 0; more; piece++) {
        const done = await step.do(`embed ${file} ${piece}`, STEP_CONFIG, () =>
          embedPiece(bucket, file, piece, hour, vectors),
        );
        embedded += done.embedded;
        more = done.more;
      }
    }
  } catch (error) {
    console.error(error);
  }
  return embedded;
}

/**
 * Runs one part of an hour. A part whose last hour is still going is left
 * for the next.
 *
 * @param run - The hour and the part.
 * @param instanceId - The Workflow instance, which holds the part's lease.
 * @param step - The Workflow's step runner.
 * @param tools - The bucket, requests and the rest.
 * @returns Each round's result.
 */
export async function runPart(
  run: PartRun,
  instanceId: string,
  step: WorkflowStep,
  tools: RunTools,
): Promise<PartRound[]> {
  if (run.part > 0) await step.sleep("until its turn", run.part * PART_SPACING * 1000);
  const key = `leases/podcast-feeds-${shardName(run.part)}`;
  const seconds = (): number => Math.floor(tools.clock() / 1000);
  const rounds: PartRound[] = [];
  let more = true;
  for (let round = 0; more && round < MAX_ROUNDS; round++) {
    const result = await step.do(`round ${round}`, STEP_CONFIG, async () => {
      if (!(await tools.lease(key, instanceId, seconds(), LEASE_SECONDS))) return null;
      const done = await checkPart(tools.bucket, run, round, tools);
      if (!done.more || round === MAX_ROUNDS - 1) await tools.lease(key, instanceId, seconds(), 0);
      return done;
    });
    if (result === null) break;
    rounds.push(result);
    more = result.more;
  }
  return rounds;
}

/** Checks podcast feeds every hour. */
export class PodcastFeeds extends WorkflowEntrypoint<FeedEnv, unknown> {
  /**
   * Runs an hour or one of its parts.
   *
   * @param event - Carries a FeedRun.
   * @param step - Runs the steps.
   * @returns What it came to.
   * @throws Error when the parameters are malformed.
   */
  override async run(
    event: Readonly<WorkflowEvent<unknown>>,
    step: WorkflowStep,
  ): Promise<unknown> {
    const run = parseFeedRun(event.payload);
    if (run === undefined) throw new Error("the feed run's parameters are malformed");
    const { hour, part } = run;
    const claims = this.env.CLAIMS.getByName("claims");
    const { CATALOG_HOST: host = "", PODCAST_NOTICES: hubs } = this.env;
    const callable = host !== "" && hubs !== undefined;
    const tools: RunTools = {
      notices: callable ? (after) => hubs.getByName("notices").take(after) : undefined,
      callback: callable
        ? async (show, topic) => {
            const key = await importSecret(this.env.TOKEN_SECRET);
            return `https://${host}${await noticePath(key, show, topic)}`;
          }
        : undefined,
      bucket: b2Bucket(bucketConfig(this.env)),
      fetcher: (input, init) => fetch(input, init),
      sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
      clock: () => Date.now(),
      vectors: this.env.TEXT_VECTORS,
      lease: (...lease) => claims.lease(...lease),
      start: async (instances) => {
        await this.env.PODCAST_FEEDS.createBatch([...instances]);
      },
    };
    return part === undefined
      ? runHour(hour, event.timestamp.getTime(), step, tools)
      : runPart({ hour, part }, event.instanceId, step, tools);
  }
}

/**
 * Starts an hour's run.
 *
 * @param env - The bindings.
 * @param time - The cron's scheduled time, milliseconds since the Unix epoch.
 */
export async function startFeedRun(
  env: Pick<FeedEnv, "PODCAST_FEEDS">,
  time: number,
): Promise<void> {
  const hour = Math.floor(time / HOUR_MS);
  await env.PODCAST_FEEDS.create({ id: `feeds-${hour}`, params: { hour } });
}
