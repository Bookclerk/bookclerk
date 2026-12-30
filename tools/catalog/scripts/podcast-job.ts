// The weekly Podcast Index import job inside its Container
// (docs/adr/global-catalog.md#the-weekly-run).
//
// Usage: node scripts/podcast-job.ts (listens on JOB_PORT)
//
// The Worker's PodcastImport object starts the Container and posts
// {"generation": "<the export's day>"} to /start (job-server.ts). The job
// then runs its steps (podcast-steps.ts) and serves the files it made.

import { join } from "node:path";

import { CATALOG_ORIGIN } from "../catalog-outbound.ts";
import { EXPORT_URL, isPodcastOutput, parsePodcastStart } from "../podcast-job.ts";
import { JOB_PORT, jobServer, runScript } from "./job-server.ts";
import { podcastSteps } from "./podcast-steps.ts";

/** Where the job works, on the Container's own disk. */
const WORK = process.env["PODCAST_WORK"] ?? "/work";

/** Heap the import may use, in MB, of the Container's 4 GiB. */
const HEAP_MB = 3072;

jobServer({
  parse: parsePodcastStart,
  run: ({ generation }) =>
    podcastSteps(
      (script, args) => runScript(HEAP_MB, script, args),
      WORK,
      generation,
      EXPORT_URL,
      CATALOG_ORIGIN,
    ),
  out: join(WORK, "out"),
  serves: isPodcastOutput,
}).listen(JOB_PORT);
