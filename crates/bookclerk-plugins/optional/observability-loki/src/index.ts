/**
 * Grafana Loki observability destination (workerd guest).
 *
 * Exports the `observabilityDestination` entrypoint `plugin.toml` declares.
 * The host hands each batch of logs as a records document; this module
 * turns it into Loki streams (labels `service_name`, `level` and the
 * operator's extra labels; the rest as structured metadata) and pushes it,
 * gzipped, in one `POST`. Nothing here logs: a batch is the library's own
 * telemetry and the password is a secret.
 *
 * @module
 */

import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint,
  lokiPush,
  type HealthOk,
  type ObservabilityBatch,
  type ObservabilityOutcome,
  type PluginDescribe,
} from "@bookclerk/plugin-sdk/workerd";
import { SettingsError, isOutcome, recordsOf } from "@bookclerk/cloud-telemetry/destination";
import { httpOutcome, postBody } from "@bookclerk/cloud-telemetry/http";
import type { Env } from "../bookclerk-configuration.js";
import { resolveTarget, type Settings, type Target } from "./loki.ts";
import { VERSION } from "./version.ts";

/** `observabilityDestination` entrypoint: one `POST` per batch. */
export class ObservabilityDestination extends ObservabilityDestinationEntrypoint<Env> {
  /**
   * The instance's settings and secret.
   *
   * @returns The settings `loki.ts` reads.
   */
  private settings(): Settings {
    const config = this.env.CONFIG;
    return {
      url: config.url,
      username: config.username,
      password: this.env.SECRETS["password"],
      tenantId: config.tenant_id,
      labels: config.labels,
      structuredMetadata: config.structured_metadata,
    };
  }

  /**
   * The push target, or the settings error.
   *
   * @returns The target or the error.
   */
  private target(): Target | SettingsError {
    try {
      return resolveTarget(this.settings(), this.env.NETWORK, `bookclerk-loki/${VERSION}`);
    } catch (err) {
      if (err instanceof SettingsError) return err;
      throw err;
    }
  }

  /**
   * Checks the settings without a request, so a probe never sends.
   *
   * @returns Ready with the push URL, or the first thing to fix.
   */
  override health(): Promise<HealthOk> {
    const target = this.target();
    if (target instanceof SettingsError) {
      return Promise.resolve({ ok: false, detail: target.message });
    }
    return Promise.resolve({ ok: true, detail: `pushes logs to ${target.url}` });
  }

  /**
   * Pushes one batch of log records.
   *
   * @param batch - One records document.
   * @returns `failed` for settings that cannot work or a batch in another
   *   encoding, `retry` for a network failure, else what Loki's answer
   *   means.
   */
  override async logs(batch: ObservabilityBatch): Promise<ObservabilityOutcome> {
    const target = this.target();
    if (target instanceof SettingsError) return { kind: "failed", value: target.message };
    const doc = recordsOf(batch);
    if (isOutcome(doc)) return doc;
    const push = lokiPush(doc, {
      labels: target.labels,
      structuredMetadata: target.structuredMetadata,
    });
    return await postBody(
      {
        url: target.url,
        headers: target.headers,
        body: new TextEncoder().encode(JSON.stringify(push)),
        contentType: "application/json",
        gzip: true,
      },
      (answer) => httpOutcome(answer),
    );
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class LokiPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "Grafana Loki" };
  }
}
