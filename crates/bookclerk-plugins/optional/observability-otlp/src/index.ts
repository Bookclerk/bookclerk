/**
 * OTLP/HTTP observability destination (workerd guest).
 *
 * Exports the `observabilityDestination` entrypoint `plugin.toml` declares.
 * The host hands each batch already encoded as one OTLP protobuf export
 * request; this module posts it to the URL `otlp.ts` plans from the
 * settings and maps the answer with the SDK's OTLP helpers. Nothing here
 * logs: the token and extra headers are secrets, and a batch is the
 * library's own telemetry.
 */

import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint,
  gzip,
  outcomeFromNetworkError,
  outcomeFromOtlpResponse,
  type HealthOk,
  type ObservabilityBatch,
  type ObservabilityOutcome,
  type PluginDescribe,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";
import { SEND_TIMEOUT_MS, SettingsError, resolveTarget, type Settings } from "./otlp.ts";
import type { Signal } from "./presets.ts";
import { VERSION } from "./version.ts";

/** Content type of every body this plugin sends. */
const PROTOBUF = "application/x-protobuf";

/** `observabilityDestination` entrypoint: one `POST` per batch. */
export class ObservabilityDestination extends ObservabilityDestinationEntrypoint<Env> {
  /**
   * The instance's settings, from its configuration and secrets.
   *
   * @returns The settings `otlp.ts` reads.
   */
  private settings(): Settings {
    const config = this.env.CONFIG;
    const secrets = this.env.SECRETS;
    return {
      preset: config.preset,
      endpoint: config.endpoint,
      instanceId: config.instance_id,
      dataset: config.dataset,
      paths: { logs: config.logs_path, traces: config.traces_path, metrics: config.metrics_path },
      gzip: config.gzip,
      token: secrets["token"],
      headers: secrets["headers"],
    };
  }

  /**
   * Checks the settings for every signal the preset takes, without a
   * request, so a probe never sends.
   *
   * @returns Ready, or the first setting to fix.
   */
  override health(): Promise<HealthOk> {
    const settings = this.settings();
    const reachable: Signal[] = [];
    for (const signal of ["logs", "traces", "metrics"] as const) {
      try {
        resolveTarget(settings, signal, "");
        reachable.push(signal);
      } catch (err) {
        if (!(err instanceof SettingsError)) throw err;
        if (!err.message.includes("does not take"))
          return Promise.resolve({ ok: false, detail: err.message });
      }
    }
    return Promise.resolve({ ok: true, detail: `takes ${reachable.join(", ")}` });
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
   *   failure, else what the receiver's answer means.
   */
  private async send(signal: Signal, batch: ObservabilityBatch): Promise<ObservabilityOutcome> {
    let target;
    try {
      target = resolveTarget(this.settings(), signal, `bookclerk-otlp/${VERSION}`);
    } catch (err) {
      if (err instanceof SettingsError) return { kind: "failed", value: err.message };
      throw err;
    }
    if (batch.encoding !== "otlpProtobuf") {
      return {
        kind: "failed",
        value: `the host sent ${batch.encoding}; this plugin sends protobuf`,
      };
    }
    const headers = new Headers(target.headers);
    headers.set("content-type", PROTOBUF);
    let payload = batch.body;
    if (target.gzip) {
      payload = await gzip(payload);
      headers.set("content-encoding", "gzip");
    }
    // A copy owns a plain ArrayBuffer, which `fetch` takes as a body.
    const body = new Uint8Array(payload);
    // Reading the answer's body is part of the exchange: a body that stalls
    // past the timeout or breaks off is a network failure, worth retrying.
    try {
      const response = await fetch(target.url, {
        method: "POST",
        headers,
        body,
        redirect: "manual",
        signal: AbortSignal.timeout(SEND_TIMEOUT_MS),
      });
      return await outcomeFromOtlpResponse(response);
    } catch (err) {
      return outcomeFromNetworkError(err);
    }
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class OtlpPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "OTLP" };
  }
}
