/**
 * Amazon CloudWatch observability destination (workerd guest).
 *
 * Exports the `observabilityDestination` entrypoint `plugin.toml` declares.
 * The host hands each batch already encoded as one OTLP protobuf export
 * request; this module gzips it and posts it to the signal's CloudWatch
 * OTLP endpoint, signed with SigV4 by the AWS default credential chain (the
 * one the S3 destination uses), or with the signal's API key as a Bearer
 * token when one is set. Nothing here logs: keys and tokens are secrets,
 * and a batch is the library's own telemetry.
 *
 * @module
 */

import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint,
  PluginError,
  type HealthOk,
  type ObservabilityBatch,
  type ObservabilityOutcome,
  type PluginDescribe,
} from "@bookclerk/plugin-sdk/workerd";
import { credentialChain, type ChainInputs } from "@bookclerk/bucket-store/aws-credentials";
import { sha256Hex } from "@bookclerk/bucket-store/hash";
import { signRequest, type S3Credentials } from "@bookclerk/bucket-store/sigv4";
import { postOtlp, unsupportedEncoding, type Fetcher } from "@bookclerk/cloud-telemetry/send";
import type { Env } from "../bookclerk-configuration.js";
import {
  SettingsError,
  regionOf,
  resolveTarget,
  type Settings,
  type Signal,
} from "./cloudwatch.ts";
import { VERSION } from "./version.ts";

/** What every credential error starts with. */
const LABEL = "cloudwatch destination";

/** The isolate's `fetch`, as the credential chain and the send take it. */
const isolateFetch: Fetcher = (input, init) => fetch(input, init);

/**
 * The credential chain, kept for the isolate so temporary keys are reused
 * between batches; rebuilt when what it reads changes.
 */
let chain: { inputs: string; credentials: () => Promise<S3Credentials> } | null = null;

/**
 * The credential source for these bindings.
 *
 * @param env - The instance's bindings.
 * @returns The source.
 * @throws {PluginError} `invalid_params` for broken or missing credentials.
 */
function credentialsFor(env: Env): () => Promise<S3Credentials> {
  const inputs: ChainInputs = {
    secrets: env.SECRETS,
    hostEnv: env.HOST_ENV ?? {},
    hostFiles: env.HOST_FILES ?? {},
    fetch: isolateFetch,
    label: LABEL,
  };
  const key = JSON.stringify([inputs.secrets, inputs.hostEnv, inputs.hostFiles]);
  if (chain === null || chain.inputs !== key) {
    chain = { inputs: key, credentials: credentialChain(inputs) };
  }
  return chain.credentials;
}

/**
 * The outcome for a credential failure.
 *
 * @param err - What the chain threw.
 * @returns `retry` for an unreachable metadata service, else `failed`.
 * @throws {unknown} `err` when it is not a plugin error.
 */
function credentialOutcome(err: unknown): ObservabilityOutcome {
  if (!(err instanceof PluginError)) throw err;
  return err.code === "unavailable"
    ? { kind: "retry", value: { message: err.message } }
    : { kind: "failed", value: err.message };
}

/** `observabilityDestination` entrypoint: one `POST` per batch. */
export class ObservabilityDestination extends ObservabilityDestinationEntrypoint<Env> {
  /**
   * The instance's settings, from its configuration and secrets.
   *
   * @returns The settings `cloudwatch.ts` reads.
   */
  private settings(): Settings {
    const config = this.env.CONFIG;
    const secrets = this.env.SECRETS;
    return {
      region: config.region,
      logGroup: config.log_group,
      logStream: config.log_stream,
      tracesLogGroup: config.traces_log_group,
      tracesLogStream: config.traces_log_stream,
      apiKeys: {
        logs: secrets["logs_api_key"],
        traces: secrets["traces_api_key"],
        metrics: secrets["metrics_api_key"],
      },
    };
  }

  /**
   * Checks the settings and picks the credential source, without a
   * request, so a probe never sends.
   *
   * @returns Ready, or the first setting to fix.
   */
  override health(): Promise<HealthOk> {
    const settings = this.settings();
    try {
      regionOf(settings);
      const ready: Signal[] = [];
      let signing = false;
      for (const signal of ["logs", "traces", "metrics"] as const) {
        try {
          const target = resolveTarget(settings, signal, "");
          if (target.apiKey === undefined) signing = true;
          ready.push(signal);
        } catch (err) {
          // Only logs need a setting of their own (the log group).
          if (!(err instanceof SettingsError) || signal !== "logs") throw err;
        }
      }
      if (signing) credentialsFor(this.env);
      return Promise.resolve({ ok: true, detail: `takes ${ready.join(", ")}` });
    } catch (err) {
      if (err instanceof SettingsError || err instanceof PluginError) {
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
   * @returns `failed` for settings or credentials that cannot work,
   *   `retry` for a network failure or an unreachable metadata service,
   *   else what CloudWatch's answer means.
   */
  private async send(signal: Signal, batch: ObservabilityBatch): Promise<ObservabilityOutcome> {
    let target;
    try {
      target = resolveTarget(this.settings(), signal, `bookclerk-cloudwatch/${VERSION}`);
    } catch (err) {
      if (err instanceof SettingsError) return { kind: "failed", value: err.message };
      throw err;
    }
    const unsupported = unsupportedEncoding(batch);
    if (unsupported !== undefined) return unsupported;
    if (target.apiKey !== undefined) {
      return postOtlp({
        url: target.url,
        headers: [...target.headers, ["authorization", `Bearer ${target.apiKey}`]],
        body: batch.body,
      });
    }
    let credentials: S3Credentials;
    try {
      credentials = await credentialsFor(this.env)();
    } catch (err) {
      return credentialOutcome(err);
    }
    const { url, region, service } = target;
    return postOtlp({
      url,
      headers: target.headers,
      body: batch.body,
      sign: async (headers, body) =>
        Object.entries(
          await signRequest(
            {
              method: "POST",
              url: new URL(url),
              headers: Object.fromEntries(headers),
              payloadSha256: await sha256Hex(body),
              region,
              service,
              now: new Date(),
            },
            credentials,
          ),
        ),
    });
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class CloudWatchPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "Amazon CloudWatch" };
  }
}
