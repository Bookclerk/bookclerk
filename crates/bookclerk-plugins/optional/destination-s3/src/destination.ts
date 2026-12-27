/**
 * Builds the S3 destination from an instance's settings, secrets and the
 * host values the operator approved.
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

import { credentialChain } from "@bookclerk/bucket-store/aws-credentials";
import { fnv1a64Hex } from "@bookclerk/bucket-store/hash";
import { parseS3Event } from "./s3-events.ts";
import { SqsQueue, parseQueueUrl } from "./sqs.ts";
import {
  BucketStore,
  normalizePrefix,
  type Addressing,
  type Fetcher,
} from "@bookclerk/bucket-store/store";

/**
 * What every S3 destination does natively, whatever its settings. The
 * version-checked delete is declared for all of them and answers
 * `unsupported` on an endpoint found not to enforce it.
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
 * A boolean setting, accepting `true` / `false` text too.
 *
 * @param value - The raw value.
 * @returns The flag (`false` when unset).
 */
function flag(value: unknown): boolean {
  if (typeof value === "boolean") return value;
  return typeof value === "string" && value.trim().toLowerCase() === "true";
}

/**
 * The isolate's own `fetch`.
 *
 * @param url - Where to.
 * @param init - The request.
 * @returns The reply.
 */
const isolateFetch: Fetcher = (url, init) => fetch(url, init);

/** Where requests go, and how the store treats the service. */
export interface Endpoint {
  /** The endpoint origin. */
  origin: string;
  /** Whether it is a custom (S3-compatible) endpoint rather than Amazon S3. */
  custom: boolean;
}

/**
 * The endpoint an instance names: its `endpoint` setting (a bare host
 * means `https://`), or Amazon S3 in its region.
 *
 * @param endpoint - The setting, or `undefined`.
 * @param region - The region.
 * @returns The endpoint.
 * @throws {PluginError} `invalid_params` for a region or endpoint that is
 *   not usable.
 */
export function endpointFor(endpoint: string | undefined, region: string): Endpoint {
  if (endpoint === undefined) {
    if (!/^[a-z0-9-]{1,32}$/.test(region)) {
      throw PluginError.fromWire("invalid_params", "s3 destination: region is not an AWS region");
    }
    const domain = region.startsWith("cn-") ? "amazonaws.com.cn" : "amazonaws.com";
    return { origin: `https://s3.${region}.${domain}`, custom: false };
  }
  const raw = /^[a-z][a-z0-9+.-]*:\/\//i.test(endpoint) ? endpoint : `https://${endpoint}`;
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    throw PluginError.fromWire("invalid_params", "s3 destination: endpoint is not a URL");
  }
  if (
    (url.protocol !== "https:" && url.protocol !== "http:") ||
    url.username !== "" ||
    url.password !== "" ||
    url.search !== "" ||
    url.hash !== "" ||
    (url.pathname !== "/" && url.pathname !== "")
  ) {
    throw PluginError.fromWire(
      "invalid_params",
      "s3 destination: endpoint must be an http(s) origin with no path",
    );
  }
  return { origin: url.origin, custom: true };
}

/**
 * Builds the destination from the instance's `CONFIG`, `SECRETS`,
 * `HOST_ENV` and `HOST_FILES`. Nothing is sent until the first storage
 * call.
 *
 * @param env - The instance's bindings.
 * @param fetcher - How requests are sent (tests replace it).
 * @returns The destination.
 * @throws {PluginError} `invalid_params` for a missing or malformed setting,
 *   or credentials that are broken or missing.
 */
export function destinationFrom(env: Env, fetcher: Fetcher = isolateFetch): ObjectStoreDestination {
  const invalid = (what: string): PluginError =>
    PluginError.fromWire("invalid_params", `s3 destination: ${what}`);
  const config = env.CONFIG ?? {};
  const bucket = text(config["bucket"]);
  if (bucket === undefined) throw invalid("the bucket is not set");
  const region = text(config["region"]) ?? "us-east-1";
  const prefix = typeof config["prefix"] === "string" ? config["prefix"] : "";
  const queueUrl = text(config["notification_queue_url"]);
  // The queue URL is checked before the credentials, so a bad URL is always
  // reported as such.
  const queue = queueUrl === undefined ? undefined : parseQueueUrl(queueUrl);
  const endpoint = endpointFor(text(config["endpoint"]), region);
  const credentials = credentialChain({
    secrets: env.SECRETS ?? {},
    hostEnv: env.HOST_ENV ?? {},
    hostFiles: env.HOST_FILES ?? {},
    fetch: fetcher,
    label: "s3 destination",
  });
  // A custom endpoint is always addressed path style: its network grant
  // is exactly the host the setting names, which `<bucket>.<host>` is not.
  const addressing: Addressing =
    endpoint.custom || flag(config["force_path_style"]) ? "path" : "virtual";
  let store: BucketStore;
  try {
    store = new BucketStore(
      {
        endpoint: endpoint.origin,
        bucket,
        prefix,
        credentials,
        region,
        addressing,
        // Amazon S3 enforces write conditions; a compatible store is
        // checked first, since some accept the headers and ignore them.
        conditions: endpoint.custom ? "probe" : "enforced",
        deleteConditions: endpoint.custom ? "probe" : "enforced",
        label: "S3",
        allowHttp: endpoint.custom,
      },
      { fetch: fetcher },
    );
  } catch (err) {
    if (err instanceof PluginError) throw invalid(err.message);
    throw err;
  }
  // Without a queue, or without KV to keep the feed's state, the feed is
  // off and the host lists.
  if (queue === undefined || env.KV === undefined) {
    return new ObjectStoreDestination(store, null);
  }
  const scope = { bucket: store.bucket, prefix: normalizePrefix(prefix) };
  const feed = new QueueFeed({
    queue: new SqsQueue(queue, credentials, fetcher),
    parse: (body) => parseS3Event(body, scope),
    kv: env.KV,
    // The queue URL and prefix may be long and KV keys stop at 512 bytes,
    // so they go in as a fixed-length hash.
    stateKey: `s3-feed:${fnv1a64Hex(`${queue.url}\u0000${store.bucket}\u0000${scope.prefix}`)}`,
  });
  return new ObjectStoreDestination(store, feed);
}
