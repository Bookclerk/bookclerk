// The Wikidata import job inside its Container
// (docs/adr/global-catalog.md#wikidata-import).
//
// Usage: node scripts/wikidata-job.ts (listens on JOB_PORT)
//
// The Worker's WikidataImport object starts the Container and posts
// {"url", "generation"} to /start (job-server.ts). The job then runs its
// steps (wikidata-steps.ts) on the Container's own disk: filter-wikidata.ts
// over the dump URL, fetch-plots.ts over the books and people it kept, and
// pack-wikidata.ts over all of it and the live catalog, which it reads
// through the Worker (catalog-outbound.ts). A start without a URL packs what
// the last full pass kept (kept-entities.ts) instead of a dump. Only keys
// isFactObjectKey or isEntityObjectKey accepts are served.

import { join } from "node:path";

import { CATALOG_ORIGIN } from "../catalog-outbound.ts";
import { isEntityObjectKey } from "../entity-files.ts";
import { isFactObjectKey } from "../wikidata-facts.ts";
import { parseJobStart } from "../wikidata-job-protocol.ts";
import { JOB_PORT, jobServer, runScript } from "./job-server.ts";
import { fetchEntities, keepEntities } from "./kept-entities.ts";
import { wikidataSteps } from "./wikidata-steps.ts";

/** Where the job works: the filter's output and the packed files. */
const WORK = process.env["WIKIDATA_WORK"] ?? "/work";

/**
 * Heap a script may use, in MB: the filter and the pack hold every linked
 * id in memory. The rest of the Container's 6 GiB is for file buffers and
 * this server.
 */
const HEAP_MB = 4608;

jobServer({
  parse: parseJobStart,
  run: ({ url, generation }) =>
    wikidataSteps(
      (script, args) => runScript(HEAP_MB, script, args),
      { keep: keepEntities, load: (folder) => fetchEntities(CATALOG_ORIGIN, folder) },
      WORK,
      url,
      generation,
    ),
  out: join(WORK, "out"),
  serves: (key) => isFactObjectKey(key) || isEntityObjectKey(key),
}).listen(JOB_PORT);
