/**
 * Builds the R2 destination from an instance's settings and secrets.
 *
 * Kept out of `index.ts` because workerd treats every named export of the
 * main module as an entrypoint, so that module exports only entrypoint
 * classes.
 */

import {
  FEATURE_SCALAR_LIMITS,
  FEATURE_STORAGE_DELETE_IF_MATCH,
  FEATURE_STREAMS,
  ObjectStoreDestination,
  PluginError,
  QueueFeed,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";

import { fnv1a64Hex } from "@bookclerk/bucket-store/hash";
import { R2Provisioning, endpointFor, parseJurisdiction } from "./provision.ts";
import { CloudflareQueue, isApiToken, isHexId } from "./queue.ts";
import { parseR2Event } from "./r2-events.ts";
import { BucketStore, normalizePrefix, type Fetcher } from "@bookclerk/bucket-store/store";

/**
 * What every R2 destination does natively, whatever its settings. The
 * version-checked delete answers `unsupported` while R2 does not enforce
 * `If-Match` on `DeleteObject`.
 */
export const RPC_FEATURES: string[] = [
  FEATURE_SCALAR_LIMITS,
  FEATURE_STORAGE_DELETE_IF_MATCH,
  FEATURE_STREAMS,
  ...ObjectStoreDestination.features({ conditionalWrites: "atomic" }, { changes: true }),
];

/**
 * A setting or secret's text, trimmed, when it is set and not empty.
 *
 * @param value - The raw value.
 * @returns The text, or `undefined`.
 */
function text(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed === "" ? undefined : trimmed;
}

/**
 * The isolate's own `fetch`.
 *
 * @param url - Where to.
 * @param init - The request.
 * @returns The reply.
 */
const isolateFetch: Fetcher = (url, init) => fetch(url, init);

/**
 * Builds the destination from the instance's `CONFIG` and `SECRETS`.
 * Nothing is sent to R2 until the first storage call.
 *
 * @param env - The instance's bindings.
 * @param fetcher - How requests are sent (tests replace it).
 * @returns The destination.
 * @throws {PluginError} `invalid_params` for a missing or malformed setting
 *   or secret.
 */
export function destinationFrom(env: Env, fetcher: Fetcher = isolateFetch): ObjectStoreDestination {
  const invalid = (what: string): PluginError =>
    PluginError.fromWire("invalid_params", `r2 destination: ${what}`);
  const config = env.CONFIG ?? {};
  const secrets = env.SECRETS ?? {};
  const account = text(config["account_id"]);
  if (account === undefined || !isHexId(account)) {
    throw invalid("Cloudflare account id must be 32 hex digits");
  }
  const jurisdiction = parseJurisdiction(config["jurisdiction"]);
  if (jurisdiction === null) throw invalid("unknown jurisdiction");
  const bucket = text(config["bucket"]);
  if (bucket === undefined) throw invalid("the bucket is not set");
  const prefix = typeof config["prefix"] === "string" ? config["prefix"] : "";
  const queueId = text(config["notification_queue_id"]);
  if (queueId !== undefined && !isHexId(queueId)) {
    throw invalid("notification queue id must be the queue's 32-hex-digit id");
  }
  const accessKeyId = text(secrets["access_key_id"]);
  const secretAccessKey = text(secrets["secret_access_key"]);
  if (accessKeyId === undefined || secretAccessKey === undefined) {
    throw invalid("the access key ID and secret access key are required");
  }
  const queueToken = text(secrets["queue_api_token"]);
  if (queueId !== undefined && queueToken === undefined) {
    throw invalid("a notification queue needs the queue API token");
  }
  if (queueId !== undefined && queueToken !== undefined && !isApiToken(queueToken)) {
    throw invalid("Cloudflare API token is not valid");
  }
  const lowerAccount = account.toLowerCase();
  let store: BucketStore;
  try {
    store = new BucketStore(
      {
        endpoint: endpointFor(lowerAccount, jurisdiction),
        bucket,
        prefix,
        credentials: { accessKeyId, secretAccessKey },
        // R2 enforces write conditions but documents no conditional delete,
        // so the store checks before it trusts one.
        conditions: "enforced",
        deleteConditions: "probe",
        label: "R2",
      },
      { fetch: fetcher },
    );
  } catch (err) {
    if (err instanceof PluginError) throw invalid(err.message);
    throw err;
  }
  // Without a queue, or without KV to keep the feed's state, the feed is
  // off and the host lists.
  if (queueId === undefined || queueToken === undefined || env.KV === undefined) {
    return new ObjectStoreDestination(store, null);
  }
  const scope = { account: lowerAccount, bucket: store.bucket, prefix: normalizePrefix(prefix) };
  const feed = new QueueFeed({
    queue: new CloudflareQueue(
      { account: lowerAccount, queue: queueId.toLowerCase(), token: queueToken },
      fetcher,
    ),
    parse: (body) => parseR2Event(body, scope),
    kv: env.KV,
    // The prefix may run to hundreds of bytes and KV keys stop at 512, so
    // the bucket and prefix go in as a fixed-length hash.
    stateKey: `r2-feed:${queueId.toLowerCase()}:${fnv1a64Hex(`${store.bucket}\u0000${scope.prefix}`)}`,
  });
  return new ObjectStoreDestination(store, feed);
}

/**
 * Builds the guided setup from what the instance stores so far (it may not
 * be configured yet).
 *
 * @param env - The instance's bindings.
 * @param fetcher - How requests are sent (tests replace it).
 * @returns The setup.
 */
export function provisioningFrom(env: Env, fetcher: Fetcher = isolateFetch): R2Provisioning {
  return new R2Provisioning({ config: env.CONFIG ?? {}, secrets: env.SECRETS ?? {} }, fetcher);
}
