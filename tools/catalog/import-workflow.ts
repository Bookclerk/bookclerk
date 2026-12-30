// The Open Library import as a Cloudflare Workflow
// (docs/adr/global-catalog.md#open-library-import).
//
// Started by the schedule (ol-schedule.ts) or by hand (`wrangler workflows
// trigger`) with a generation name and the dumps' URLs; there is no route
// that starts it. The steps
// themselves live in ol-import.ts; this file binds them to the B2 bucket
// (bucket.ts), the claims object (claims.ts) and HTTP range requests for
// the dump.

import { WorkflowEntrypoint, type WorkflowEvent, type WorkflowStep } from "cloudflare:workers";

import {
  b2Bucket,
  bucketConfig,
  contentRangeStart,
  readAtMost,
  type BucketEnv,
  type CatalogBucket,
} from "./bucket.ts";
import type { CatalogClaims } from "./claims.ts";
import {
  DEFAULT_LIMITS,
  parseImportParams,
  runImport,
  type ImportSummary,
  type Source,
  type Store,
} from "./ol-import.ts";

/** The Workflow's bindings. */
export interface ImportEnv extends BucketEnv {
  /** The object that holds generation claims (B2 has no conditional writes). */
  readonly CLAIMS: DurableObjectNamespace<CatalogClaims>;
}

/**
 * The bucket as a Store, with claims held by the CatalogClaims object.
 *
 * @param bucket - The catalog bucket.
 * @param claim - Records a claim atomically; true when this call made it or
 *   the same bytes were already claimed.
 * @param lease - Takes, renews or (for 0 seconds) gives up a lease
 *   atomically; false when another holder has it.
 * @returns The store.
 */
export function bucketStore(
  bucket: CatalogBucket,
  claim: (key: string, bytes: Uint8Array) => Promise<boolean>,
  lease: Store["lease"],
): Store {
  return {
    get: (key, range) => bucket.get(key, range),
    put: (key, bytes) => bucket.put(key, bytes),
    async putIfAbsent(key, bytes) {
      if (!(await claim(key, bytes))) return false;
      // The bucket copy is what other imports read to name the holder.
      await bucket.put(key, bytes);
      return true;
    },
    lease,
    list: (prefix, cursor) => bucket.list(prefix, cursor),
    delete: (keys) => bucket.delete(keys),
  };
}

/**
 * The deployed import's store: the B2 bucket, with claims in the
 * CatalogClaims object named `claims`.
 *
 * @param env - The bindings.
 * @returns The store.
 * @throws Error when a bucket setting is missing or malformed.
 */
export function importStore(env: ImportEnv): Store {
  const claims = env.CLAIMS.getByName("claims");
  return bucketStore(
    b2Bucket(bucketConfig(env)),
    (key, bytes) => claims.putIfAbsent(key, bytes),
    (key, holder, seconds) => claims.lease(key, holder, Math.floor(Date.now() / 1000), seconds),
  );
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
    return readAtMost(response.body, length);
  };
}

/** Retries and timeout for every step: network reads can fail and are retried. */
export const STEP_CONFIG = {
  retries: { limit: 5, delay: "30 seconds", backoff: "exponential" },
  timeout: "10 minutes",
} as const;

/**
 * Runs an import from a Workflow event's payload.
 *
 * @param payload - The event's payload, checked here.
 * @param instanceId - The Workflow instance, which claims the generation.
 * @param step - The Workflow's step runner.
 * @param store - The bucket and claims (importStore).
 * @param fetcher - fetch for the dump; tests replace it.
 * @returns A summary of what was imported.
 * @throws Error when the parameters are malformed.
 */
export function startImport(
  payload: unknown,
  instanceId: string,
  step: WorkflowStep,
  store: Store,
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
    store,
    httpSource(params.url, fetcher),
    DEFAULT_LIMITS,
    instanceId,
    params.authorsUrl === undefined ? undefined : httpSource(params.authorsUrl, fetcher),
    params.worksUrl === undefined ? undefined : httpSource(params.worksUrl, fetcher),
    [params.deletesUrl, params.redirectsUrl].flatMap((url) =>
      url === undefined ? [] : [httpSource(url, fetcher)],
    ),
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
    return startImport(event.payload, event.instanceId, step, importStore(this.env));
  }
}
