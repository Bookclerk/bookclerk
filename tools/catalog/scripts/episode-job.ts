// The daily build of the podcasts' search sets inside its Container
// (docs/adr/global-catalog.md#podcast-search).
//
// Usage: node scripts/episode-job.ts (listens on JOB_PORT)
//
// The Worker's EpisodeSearch object starts the Container and posts
// {"generation": "<the day>", "sets": […]} to /start (job-server.ts). The job copies the
// sets' rows to its disk, builds the sets and serves their files.

import { join } from "node:path";

import { CATALOG_ORIGIN } from "../catalog-outbound.ts";
import { isEpisodeOutput, parseEpisodeStart } from "../episode-job.ts";
import { episodeSteps } from "./episode-steps.ts";
import { JOB_PORT, jobServer, runScript } from "./job-server.ts";

/** Where the job works, on the Container's own disk. */
const WORK = process.env["EPISODE_WORK"] ?? "/work";

/** Heap the build may use, in MB, of the Container's 12 GiB; vectors are outside it. */
const HEAP_MB = 9216;

jobServer({
  parse: parseEpisodeStart,
  run: (start) =>
    episodeSteps((script, args) => runScript(HEAP_MB, script, args), WORK, start, CATALOG_ORIGIN),
  out: join(WORK, "out"),
  serves: isEpisodeOutput,
}).listen(JOB_PORT);
