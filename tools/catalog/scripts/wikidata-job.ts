// The Wikidata import job inside its Container
// (docs/adr/global-catalog.md#wikidata-import).
//
// Usage: node scripts/wikidata-job.ts (listens on JOB_PORT)
//
// The Worker's WikidataImport object starts the Container and posts
// {"url", "generation"} to /start. The job then runs its steps
// (wikidata-steps.ts) on the Container's own disk: filter-wikidata.ts over
// the dump URL, fetch-plots.ts over the books and people it kept, and
// pack-wikidata.ts over all of it and the live catalog, which it reads
// through the Worker (catalog-outbound.ts). It reports its state at
// /status. Once it is done, the object reads the manifest and each facts
// file from /out/<key> and writes them to the bucket itself, so the
// Container holds no bucket credentials. Only keys isFactObjectKey accepts
// are served.

import { spawn } from "node:child_process";
import { createReadStream, statSync } from "node:fs";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { join } from "node:path";

import { isFactObjectKey } from "../wikidata-facts.ts";
import { parseJobStart, type JobStatus } from "../wikidata-job-protocol.ts";
import { wikidataSteps } from "./wikidata-steps.ts";

/** The port the object reaches the job on. */
export const JOB_PORT = 8080;

/** Where the job works: the filter's output and the packed files. */
const WORK = process.env["WIKIDATA_WORK"] ?? "/work";

/** Largest /start body accepted, in bytes. */
const MAX_START_BODY = 4096;

/**
 * Heap a script may use, in MB: the filter and the pack hold every linked
 * id in memory. Node would stop at half of the Container's 6 GiB; the rest
 * is for file buffers and this server.
 */
const HEAP_MB = 4608;

let status: JobStatus = { state: "idle" };

/**
 * Runs one script to its end.
 *
 * @param script - Path under scripts/.
 * @param args - Its arguments; none of them is a secret.
 * @throws Error when it exits with anything but 0.
 */
async function run(script: string, args: readonly string[]): Promise<void> {
  const child = spawn(
    process.execPath,
    [`--max-old-space-size=${HEAP_MB}`, join(import.meta.dirname, script), ...args],
    { stdio: "inherit" },
  );
  const code = await new Promise<number | null>((resolve) => child.on("exit", resolve));
  if (code !== 0) throw new Error(`${script} exited with ${code}`);
}

/**
 * Runs the job's steps, recording the outcome in `status`. The detail of
 * a failure goes to the Container's log; the status names only the step.
 *
 * @param url - The dump URL.
 * @param generation - The facts generation to write.
 */
async function job(url: string, generation: string): Promise<void> {
  const failed = await wikidataSteps(run, WORK, url, generation);
  status =
    failed === undefined
      ? { state: "done", generation }
      : { state: "failed", generation, error: `the ${failed} step failed` };
}

/**
 * Reads a request body up to a cap.
 *
 * @param request - The request.
 * @returns The body, or undefined when it is longer than the cap.
 */
async function body(request: IncomingMessage): Promise<string | undefined> {
  let text = "";
  for await (const chunk of request) {
    text += String(chunk);
    if (text.length > MAX_START_BODY) return undefined;
  }
  return text;
}

/**
 * Sends a JSON reply.
 *
 * @param response - The response.
 * @param code - HTTP status.
 * @param value - The JSON value.
 */
function reply(response: ServerResponse, code: number, value: unknown): void {
  response.writeHead(code, { "content-type": "application/json" });
  response.end(JSON.stringify(value));
}

createServer((request, response) => {
  void (async () => {
    const path = new URL(request.url ?? "/", "http://job").pathname;
    if (request.method === "GET" && path === "/status") return reply(response, 200, status);
    if (request.method === "POST" && path === "/start") {
      const text = await body(request);
      const parsed = text === undefined ? undefined : parseJobStart(text);
      if (parsed === undefined) return reply(response, 400, { error: "bad start" });
      // A second start while a run is going or done is answered with its status.
      if (status.state !== "idle") return reply(response, 200, status);
      status = { state: "running", generation: parsed.generation };
      void job(parsed.url, parsed.generation);
      return reply(response, 202, status);
    }
    const key = path.startsWith("/out/") ? path.slice("/out/".length) : "";
    if (request.method === "GET" && status.state === "done" && isFactObjectKey(key)) {
      const file = join(WORK, "out", key);
      let size: number;
      try {
        size = statSync(file).size;
      } catch {
        return reply(response, 404, { error: "not found" });
      }
      response.writeHead(200, { "content-length": String(size) });
      createReadStream(file).pipe(response);
      return;
    }
    reply(response, 404, { error: "not found" });
  })();
}).listen(JOB_PORT);
