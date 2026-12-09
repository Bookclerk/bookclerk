// The Open Library import as a Cloudflare Workflow
// (docs/adr/global-catalog.md#open-library-import).
//
// Started by hand (`wrangler workflows trigger`) with a generation name and
// the editions dump's URL; there is no route that starts it. The steps
// themselves live in ol-import.ts; this file binds them to R2 and to HTTP
// range requests for the dump.

import { WorkflowEntrypoint, type WorkflowEvent, type WorkflowStep } from "cloudflare:workers";

import {
  DEFAULT_LIMITS,
  parseImportParams,
  runImport,
  type ImportSummary,
  type Source,
  type Store,
} from "./ol-import.ts";

/** The Workflow's bindings. */
export interface ImportEnv {
  /** The private catalog bucket. */
  readonly CATALOG: R2Bucket;
}

/**
 * The bucket as a Store.
 *
 * @param bucket - The catalog bucket.
 * @returns The store.
 */
export function r2Store(bucket: R2Bucket): Store {
  return {
    async get(key, range) {
      const object = await bucket.get(key, range === undefined ? {} : { range });
      return object === null ? undefined : new Uint8Array(await object.arrayBuffer());
    },
    async put(key, bytes) {
      await bucket.put(key, bytes);
    },
    async putIfAbsent(key, bytes) {
      // R2 answers null when the condition fails: the object exists.
      const written = await bucket.put(key, bytes, {
        onlyIf: new Headers({ "if-none-match": "*" }),
      });
      return written !== null;
    },
    async list(prefix, cursor) {
      const listed = await bucket.list({
        prefix,
        limit: 1000,
        ...(cursor === undefined ? {} : { cursor }),
      });
      return {
        keys: listed.objects.map((o) => o.key),
        ...(listed.truncated ? { cursor: listed.cursor } : {}),
      };
    },
    async delete(keys) {
      await bucket.delete(keys);
    },
  };
}

/**
 * Parses a Content-Range header's first byte.
 *
 * @param header - The header, untrusted.
 * @returns The first byte, or undefined when the header is not `bytes A-B/N`.
 */
export function contentRangeStart(header: string | null): number | undefined {
  const m = header === null ? null : /^bytes (\d{1,15})-(\d{1,15})\/(\d{1,15}|\*)$/.exec(header);
  if (m === null) return undefined;
  const start = Number(m[1]);
  return start <= Number(m[2]) ? start : undefined;
}

/**
 * The dump over HTTP range requests. The URL names one dated dump
 * (parseImportParams refuses `latest`), so every range comes from the same
 * file.
 *
 * @param url - The dump's URL (parseImportParams checked it).
 * @param fetcher - fetch; tests replace it.
 * @returns The source.
 */
export function httpSource(url: string, fetcher: typeof fetch = fetch): Source {
  return async (offset, length) => {
    const response = await fetcher(url, {
      headers: { range: `bytes=${offset}-${offset + length - 1}` },
    });
    if (response.status === 416) {
      await response.body?.cancel();
      return new Uint8Array(0);
    }
    if (response.status !== 206) {
      await response.body?.cancel();
      throw new Error(`dump range request answered ${response.status}`);
    }
    if (contentRangeStart(response.headers.get("content-range")) !== offset) {
      await response.body?.cancel();
      throw new Error("dump range response starts at the wrong byte");
    }
    const bytes = new Uint8Array(await response.arrayBuffer());
    return bytes.length > length ? bytes.slice(0, length) : bytes;
  };
}

/** Retries and timeout for every step: network reads can fail and are retried. */
const STEP_CONFIG = {
  retries: { limit: 5, delay: "30 seconds", backoff: "exponential" },
  timeout: "10 minutes",
} as const;

/**
 * Runs an import from a Workflow event's payload.
 *
 * @param payload - The event's payload, checked here.
 * @param instanceId - The Workflow instance, which claims the generation.
 * @param step - The Workflow's step runner.
 * @param env - The bindings.
 * @param fetcher - fetch for the dump; tests replace it.
 * @returns A summary of what was imported.
 * @throws Error when the parameters are malformed.
 */
export function startImport(
  payload: unknown,
  instanceId: string,
  step: WorkflowStep,
  env: ImportEnv,
  fetcher: typeof fetch = fetch,
): Promise<ImportSummary> {
  const params = parseImportParams(payload);
  if (params === undefined) return Promise.reject(new Error("import parameters are malformed"));
  const runner = {
    do: <T>(name: string, callback: () => Promise<T>): Promise<T> =>
      step.do(name, STEP_CONFIG, callback as () => Promise<never>) as Promise<T>,
  };
  return runImport(
    params,
    runner,
    r2Store(env.CATALOG),
    httpSource(params.url, fetcher),
    DEFAULT_LIMITS,
    instanceId,
  );
}

/** Builds one generation of index files from an Open Library editions dump. */
export class OpenLibraryImport extends WorkflowEntrypoint<ImportEnv, unknown> {
  /**
   * Runs the import.
   *
   * @param event - Carries the import's parameters.
   * @param step - Runs the steps.
   * @returns A summary of what was imported.
   */
  override run(
    event: Readonly<WorkflowEvent<unknown>>,
    step: WorkflowStep,
  ): Promise<ImportSummary> {
    return startImport(event.payload, event.instanceId, step, this.env);
  }
}
