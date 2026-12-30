// The server an import job answers its Durable Object with, inside its
// Container (docs/adr/global-catalog.md#wikidata-import).
//
// The object posts a start to /start and polls /status. Once the job is
// done, the object reads its files from /out/<key> and writes them to the
// bucket itself, so the Container holds no bucket credentials.

import { spawn } from "node:child_process";
import { createReadStream, statSync } from "node:fs";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import { join } from "node:path";

import type { JobStatus } from "../wikidata-job-protocol.ts";

/** The port the object reaches the job on. */
export const JOB_PORT = 8080;

/** Largest /start body accepted, in bytes. */
const MAX_START_BODY = 4096;

/**
 * Runs one script to its end.
 *
 * @param heap - Heap it may use, in MB. Node would stop at half of the
 *   Container's memory.
 * @param script - Path under scripts/.
 * @param args - Its arguments; none of them is a secret.
 * @throws Error when it exits with anything but 0.
 */
export async function runScript(
  heap: number,
  script: string,
  args: readonly string[],
): Promise<void> {
  const child = spawn(
    process.execPath,
    [`--max-old-space-size=${heap}`, join(import.meta.dirname, script), ...args],
    { stdio: "inherit" },
  );
  const code = await new Promise<number | null>((resolve) => child.on("exit", resolve));
  if (code !== 0) throw new Error(`${script} exited with ${code}`);
}

/** A job the server runs once. */
export interface Job<Start extends { readonly generation: string }> {
  /** Parses a start body; undefined when malformed. */
  readonly parse: (text: string) => Start | undefined;
  /** Runs the job; returns the step that failed, or undefined when it is done. */
  readonly run: (start: Start) => Promise<string | undefined>;
  /** The folder `/out/` serves from once the job is done. */
  readonly out: string;
  /** Whether a key under it may be served. */
  readonly serves: (key: string) => boolean;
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

/**
 * Makes a job's server. The detail of a failure goes to the Container's
 * log; the status names only the step.
 *
 * @param job - The job.
 * @returns The server, not listening yet.
 */
export function jobServer<Start extends { readonly generation: string }>(job: Job<Start>): Server {
  let status: JobStatus = { state: "idle" };
  const begin = async (start: Start): Promise<void> => {
    const { generation } = start;
    const failed = await job.run(start).catch((error: unknown) => {
      console.error(error);
      return "job";
    });
    status =
      failed === undefined
        ? { state: "done", generation }
        : { state: "failed", generation, error: `the ${failed} step failed` };
  };
  return createServer((request, response) => {
    void (async () => {
      const path = new URL(request.url ?? "/", "http://job").pathname;
      if (request.method === "GET" && path === "/status") return reply(response, 200, status);
      if (request.method === "POST" && path === "/start") {
        const text = await body(request);
        const parsed = text === undefined ? undefined : job.parse(text);
        if (parsed === undefined) return reply(response, 400, { error: "bad start" });
        // A second start while a run is going or done is answered with its status.
        if (status.state !== "idle") return reply(response, 200, status);
        status = { state: "running", generation: parsed.generation };
        void begin(parsed);
        return reply(response, 202, status);
      }
      const key = path.startsWith("/out/") ? path.slice("/out/".length) : "";
      if (request.method === "GET" && status.state === "done" && job.serves(key)) {
        const file = join(job.out, key);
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
  });
}
