// The Wikidata import job inside its Container
// (docs/adr/global-catalog.md#wikidata-import).
//
// Usage: node scripts/wikidata-job.ts (listens on JOB_PORT)
//
// The Worker's WikidataImport object starts the Container and posts
// {"url", "generation"} to /start. The job then runs filter-wikidata.ts
// over the dump URL, fetch-plots.ts over the books it kept and
// pack-wikidata.ts over both, on the Container's own disk, and reports its state at /status. Once it is
// done, the object reads the manifest and each facts file from /out/<key>
// and writes them to the bucket itself, so the Container holds no bucket
// credentials. Only keys isFactObjectKey accepts are served.

import { spawn } from "node:child_process";
import { createReadStream, statSync } from "node:fs";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { join } from "node:path";

import { isFactObjectKey } from "../wikidata-facts.ts";
import { parseJobStart, type JobStatus } from "../wikidata-job-protocol.ts";

/** The port the object reaches the job on. */
export const JOB_PORT = 8080;

/** Where the job works: the filter's output and the packed files. */
const WORK = process.env["WIKIDATA_WORK"] ?? "/work";

/** Largest /start body accepted, in bytes. */
const MAX_START_BODY = 4096;

let status: JobStatus = { state: "idle" };

/**
 * Runs one script to its end.
 *
 * @param script - Path under scripts/.
 * @param args - Its arguments; none of them is a secret.
 * @throws Error when it exits with anything but 0.
 */
async function run(script: string, args: readonly string[]): Promise<void> {
  const child = spawn(process.execPath, [join(import.meta.dirname, script), ...args], {
    stdio: "inherit",
  });
  const code = await new Promise<number | null>((resolve) => child.on("exit", resolve));
  if (code !== 0) throw new Error(`${script} exited with ${code}`);
}

/**
 * Runs both passes and the pack, recording the outcome in `status`.
 *
 * @param url - The dump URL.
 * @param generation - The facts generation to write.
 */
async function job(url: string, generation: string): Promise<void> {
  const filtered = join(WORK, "filtered");
  let stage = "filter";
  try {
    await run("filter-wikidata.ts", [url, filtered]);
    const plots = join(filtered, "plots.jsonl");
    try {
      await run("fetch-plots.ts", [join(filtered, "books.jsonl"), plots]);
    } catch (error) {
      // Plots are extra: the facts are packed with the plots read so far.
      console.error(error);
    }
    stage = "pack";
    await run("pack-wikidata.ts", [
      join(filtered, "books.jsonl"),
      join(filtered, "linked.jsonl"),
      join(WORK, "out"),
      generation,
      plots,
    ]);
    status = { state: "done", generation };
  } catch (error) {
    // The detail goes to the Container's log; the status names only the stage.
    console.error(error);
    status = { state: "failed", generation, error: `the ${stage} step failed` };
  }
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
