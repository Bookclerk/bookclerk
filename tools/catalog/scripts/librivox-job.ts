// The LibriVox import job inside its Container
// (docs/adr/global-catalog.md#librivox-import).
//
// Usage: node scripts/librivox-job.ts (listens on JOB_PORT)
//
// The Worker's LibrivoxImport object starts the Container and posts
// {"generation"} to /start (job-server.ts). The job reads LibriVox's feed and
// packs it (librivox-steps.ts). What it joins, the live catalog and the kept
// Wikidata entities, it reads through the Worker (catalog-outbound.ts).

import { join } from "node:path";

import { CATALOG_ORIGIN } from "../catalog-outbound.ts";
import { isLibrivoxObjectKey } from "../librivox-job.ts";
import { parseJobStart } from "../wikidata-job-protocol.ts";
import { JOB_PORT, jobServer, runScript } from "./job-server.ts";
import { fetchEntities } from "./kept-entities.ts";
import { librivoxSteps } from "./librivox-steps.ts";

/** Where the job works: the feed's pages, the entities and the packed files. */
const WORK = process.env["LIBRIVOX_WORK"] ?? "/work";

/** Heap a script may use, in MB: the pack holds every recording in memory. */
const HEAP_MB = 4608;

jobServer({
  // There is one feed, so a start that names an address is not this job's.
  parse: (text) => {
    const start = parseJobStart(text);
    return start?.url === undefined ? start : undefined;
  },
  run: ({ generation }) =>
    librivoxSteps(
      (script, args) => runScript(HEAP_MB, script, args),
      (folder) => fetchEntities(CATALOG_ORIGIN, folder),
      WORK,
      generation,
    ),
  out: join(WORK, "out"),
  serves: isLibrivoxObjectKey,
}).listen(JOB_PORT);
