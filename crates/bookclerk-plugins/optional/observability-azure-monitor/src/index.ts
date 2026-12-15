/**
 * Azure Monitor observability destination (workerd guest).
 *
 * Exports the `observabilityDestination` entrypoint `plugin.toml` declares.
 * The host hands each batch already encoded as one OTLP protobuf export
 * request; this module gzips it and posts it to the data collection rule's
 * stream for the signal, with a token from the app registration (or,
 * without one, the machine's managed identity). The token is kept in the
 * isolate until shortly before it expires. Nothing here logs: the secret
 * and tokens are secrets, and a batch is the library's own telemetry.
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
import {
  TokenCache,
  type TokenLease,
  afterTokenRefused,
  cachedSource,
  tokenOutcome,
} from "@bookclerk/cloud-telemetry/oauth";
import { ProtobufError, withResourceAttributes } from "@bookclerk/cloud-telemetry/resource";
import { postOtlp, unsupportedEncoding, type Fetcher } from "@bookclerk/cloud-telemetry/send";
import type { Env } from "../bookclerk-configuration.js";
import {
  SettingsError,
  resolveTarget,
  sendableSignals,
  signInOf,
  type Settings,
  type SignIn,
  type Signal,
} from "./azure.ts";
import { fetchToken } from "./token.ts";
import { VERSION } from "./version.ts";

/** The isolate's `fetch`. */
const isolateFetch: Fetcher = (input, init) => fetch(input, init);

/**
 * Token sources by sign-in, kept for the isolate so a token is reused
 * between batches.
 */
const sources = new Map<string, TokenCache>();

/**
 * The token cache for a sign-in.
 *
 * @param signIn - How to sign in.
 * @returns The cache.
 */
function tokensFor(signIn: SignIn): TokenCache {
  return cachedSource(
    sources,
    JSON.stringify(signIn),
    () => new TokenCache(() => fetchToken(signIn, isolateFetch)),
  );
}

/** `observabilityDestination` entrypoint: one `POST` per batch. */
export class ObservabilityDestination extends ObservabilityDestinationEntrypoint<Env> {
  /**
   * The instance's settings and secret.
   *
   * @returns The settings `azure.ts` reads.
   */
  private settings(): Settings {
    const config = this.env.CONFIG;
    return {
      logsEndpoint: config.logs_endpoint,
      metricsEndpoint: config.metrics_endpoint,
      dcrId: config.dcr_id,
      metricsStream: config.metrics_stream,
      applicationId: config.application_id,
      tenantId: config.tenant_id,
      clientId: config.client_id,
      clientSecret: this.env.SECRETS["client_secret"],
    };
  }

  /**
   * Checks the settings without a request, so a probe never sends.
   *
   * @returns Ready with the signals and sign-in it will use, or the first
   *   thing to fix.
   */
  override health(): Promise<HealthOk> {
    try {
      const settings = this.settings();
      const signals = sendableSignals(settings);
      const signIn = signInOf(settings);
      const how =
        signIn.kind === "clientSecret" ? "an app registration" : "the machine's managed identity";
      return Promise.resolve({ ok: true, detail: `sends ${signals.join(", ")} with ${how}` });
    } catch (err) {
      if (err instanceof SettingsError) return Promise.resolve({ ok: false, detail: err.message });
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
   * @returns `failed` for settings that cannot work, `retry` for a network
   *   failure or a token endpoint that is briefly unavailable, else what
   *   Azure Monitor's answer means.
   */
  private async send(signal: Signal, batch: ObservabilityBatch): Promise<ObservabilityOutcome> {
    const unsupported = unsupportedEncoding(batch);
    if (unsupported !== undefined) return unsupported;
    let target;
    let tokens: TokenCache;
    let body: Uint8Array;
    try {
      const settings = this.settings();
      target = resolveTarget(settings, signal, `bookclerk-azure-monitor/${VERSION}`);
      tokens = tokensFor(signInOf(settings));
      body =
        target.attributes.length === 0
          ? batch.body
          : withResourceAttributes(batch.body, target.attributes);
    } catch (err) {
      if (err instanceof SettingsError) return { kind: "failed", value: err.message };
      if (err instanceof ProtobufError) {
        return { kind: "failed", value: `the host's batch did not parse: ${err.message}` };
      }
      throw err;
    }
    let token: TokenLease;
    try {
      token = await tokens.take();
    } catch (err) {
      return tokenOutcome(err);
    }
    const outcome = await postOtlp({
      url: target.url,
      headers: [...target.headers, ["authorization", `Bearer ${token.value}`]],
      body,
    });
    return afterTokenRefused(outcome, token, tokens);
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class AzureMonitorPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "Azure Monitor" };
  }
}
