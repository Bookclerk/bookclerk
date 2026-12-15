/**
 * Google Cloud observability destination (workerd guest).
 *
 * Exports the `observabilityDestination` entrypoint `plugin.toml` declares.
 * The host hands each batch already encoded as one OTLP protobuf export
 * request; this module adds the resource attributes the Telemetry API files
 * data by, gzips the request and posts it with an access token from the
 * service account key (or, without a key, the metadata server). The token
 * is kept in the isolate until shortly before it expires. Nothing here
 * logs: the key and tokens are secrets, and a batch is the library's own
 * telemetry.
 *
 * @module
 */

import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint,
  type HealthOk,
  type ObservabilityBatch,
  type ObservabilityOutcome,
  type PluginDescribe,
} from "@bookclerk/plugin-sdk/workerd";
import { TokenCache, tokenOutcome } from "@bookclerk/cloud-telemetry/oauth";
import { postOtlp, unsupportedEncoding, type Fetcher } from "@bookclerk/cloud-telemetry/send";
import type { Env } from "../bookclerk-configuration.js";
import {
  KeyError,
  keyToken,
  metadataToken,
  parseServiceAccountKey,
  type ServiceAccountKey,
} from "./account.ts";
import { SettingsError, resolveTarget, type Settings, type Signal } from "./google.ts";
import { ProtobufError, withResourceAttributes } from "./resource.ts";
import { VERSION } from "./version.ts";

/** The isolate's `fetch`. */
const isolateFetch: Fetcher = (input, init) => fetch(input, init);

/**
 * The token source, kept for the isolate so the token is reused between
 * batches; rebuilt when the key changes.
 */
let source: { credentials: string; tokens: TokenCache } | null = null;

/**
 * The token cache for a key, or for the metadata server.
 *
 * @param credentials - The key's text, or empty for the metadata server.
 * @param key - The parsed key, when set.
 * @returns The cache.
 */
function tokensFor(credentials: string, key: ServiceAccountKey | undefined): TokenCache {
  if (source === null || source.credentials !== credentials) {
    const fetchToken =
      key === undefined ? () => metadataToken(isolateFetch) : () => keyToken(key, isolateFetch);
    source = { credentials, tokens: new TokenCache(fetchToken) };
  }
  return source.tokens;
}

/** `observabilityDestination` entrypoint: one `POST` per batch. */
export class ObservabilityDestination extends ObservabilityDestinationEntrypoint<Env> {
  /**
   * The instance's settings.
   *
   * @returns The settings `google.ts` reads.
   */
  private settings(): Settings {
    const config = this.env.CONFIG;
    return {
      projectId: config.project_id,
      quotaProject: config.quota_project,
      region: config.region,
    };
  }

  /**
   * The service account key, when one is set.
   *
   * @returns The key's text and its parsed parts, or empty and `undefined`.
   * @throws {KeyError} When the key is set but unusable.
   */
  private key(): { credentials: string; key: ServiceAccountKey | undefined } {
    const credentials = (this.env.SECRETS["credentials"] ?? "").trim();
    return {
      credentials,
      key: credentials === "" ? undefined : parseServiceAccountKey(credentials),
    };
  }

  /**
   * Checks the key and settings without a request, so a probe never sends.
   *
   * @returns Ready, or the first thing to fix.
   */
  override health(): Promise<HealthOk> {
    try {
      const { key } = this.key();
      resolveTarget(this.settings(), key?.projectId, "metrics", "");
      return Promise.resolve({
        ok: true,
        detail:
          key === undefined
            ? "uses the instance's service account"
            : `signs in as ${key.clientEmail}`,
      });
    } catch (err) {
      if (err instanceof SettingsError || err instanceof KeyError) {
        return Promise.resolve({ ok: false, detail: err.message });
      }
      throw err;
    }
  }

  /**
   * Sends one batch of log records.
   *
   * @param batch - One `ExportLogsServiceRequest`.
   * @returns What became of it.
   */
  override logs(batch: ObservabilityBatch): Promise<ObservabilityOutcome> {
    return this.send("logs", batch);
  }

  /**
   * Sends one batch of spans.
   *
   * @param batch - One `ExportTraceServiceRequest`.
   * @returns What became of it.
   */
  override traces(batch: ObservabilityBatch): Promise<ObservabilityOutcome> {
    return this.send("traces", batch);
  }

  /**
   * Sends one batch of metric data points.
   *
   * @param batch - One `ExportMetricsServiceRequest`.
   * @returns What became of it.
   */
  override metrics(batch: ObservabilityBatch): Promise<ObservabilityOutcome> {
    return this.send("metrics", batch);
  }

  /**
   * Posts one batch.
   *
   * @param signal - The batch's signal.
   * @param batch - The batch.
   * @returns `failed` for a key or settings that cannot work, `retry` for
   *   a network failure or a token endpoint that is briefly unavailable,
   *   else what the Telemetry API's answer means.
   */
  private async send(signal: Signal, batch: ObservabilityBatch): Promise<ObservabilityOutcome> {
    const unsupported = unsupportedEncoding(batch);
    if (unsupported !== undefined) return unsupported;
    let target;
    let tokens: TokenCache;
    let body: Uint8Array;
    try {
      const { credentials, key } = this.key();
      target = resolveTarget(
        this.settings(),
        key?.projectId,
        signal,
        `bookclerk-google-cloud/${VERSION}`,
      );
      tokens = tokensFor(credentials, key);
      body = withResourceAttributes(batch.body, target.attributes);
    } catch (err) {
      if (err instanceof SettingsError || err instanceof KeyError) {
        return { kind: "failed", value: err.message };
      }
      if (err instanceof ProtobufError) {
        return { kind: "failed", value: `the host's batch did not parse: ${err.message}` };
      }
      throw err;
    }
    let token: string;
    try {
      token = await tokens.get();
    } catch (err) {
      if (err instanceof KeyError) return { kind: "failed", value: err.message };
      return tokenOutcome(err);
    }
    const outcome = await postOtlp({
      url: target.url,
      headers: [...target.headers, ["authorization", `Bearer ${token}`]],
      body,
    });
    // A refused token is not reused: the next batch asks for a new one.
    if (outcome.kind === "failed" && /^HTTP 401\b/.test(outcome.value)) tokens.clear();
    return outcome;
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class GoogleCloudPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "Google Cloud Observability" };
  }
}
