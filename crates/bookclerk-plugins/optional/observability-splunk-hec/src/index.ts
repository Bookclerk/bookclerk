/**
 * Splunk HTTP Event Collector observability destination (workerd guest).
 *
 * Exports the `observabilityDestination` entrypoint `plugin.toml` declares.
 * The host hands each batch of logs as a records document; this module
 * turns each record into a HEC event (the body as the event, the level,
 * ids, scope and attributes as indexed fields) and posts them, gzipped and
 * one per line, in one `POST`. Nothing here logs: a batch is the library's
 * own telemetry and the token is a secret.
 *
 * @module
 */

import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint,
  hecBody,
  hecEvents,
  type HealthOk,
  type ObservabilityBatch,
  type ObservabilityOutcome,
  type PluginDescribe,
} from "@bookclerk/plugin-sdk/workerd";
import { SettingsError, isOutcome, recordsOf } from "@bookclerk/cloud-telemetry/destination";
import { postBody } from "@bookclerk/cloud-telemetry/http";
import type { Env } from "../bookclerk-configuration.js";
import { hecOutcome, resolveTarget, type Settings, type Target } from "./hec.ts";
import { VERSION } from "./version.ts";

/** `observabilityDestination` entrypoint: one `POST` per batch. */
export class ObservabilityDestination extends ObservabilityDestinationEntrypoint<Env> {
  /**
   * The instance's settings and secret.
   *
   * @returns The settings `hec.ts` reads.
   */
  private settings(): Settings {
    const config = this.env.CONFIG;
    return {
      url: config.url,
      token: this.env.SECRETS["token"],
      index: config.index,
      source: config.source,
      sourcetype: config.sourcetype,
      host: config.host,
    };
  }

  /**
   * The send target, or the settings error.
   *
   * @returns The target or the error.
   */
  private target(): Target | SettingsError {
    try {
      return resolveTarget(this.settings(), this.env.NETWORK, `bookclerk-splunk-hec/${VERSION}`);
    } catch (err) {
      if (err instanceof SettingsError) return err;
      throw err;
    }
  }

  /**
   * Checks the settings without a request, so a probe never sends.
   *
   * @returns Ready with the collector URL, or the first thing to fix.
   */
  override health(): Promise<HealthOk> {
    const target = this.target();
    if (target instanceof SettingsError) {
      return Promise.resolve({ ok: false, detail: target.message });
    }
    return Promise.resolve({ ok: true, detail: `sends logs to ${target.url}` });
  }

  /**
   * Sends one batch of log records.
   *
   * @param batch - One records document.
   * @returns `failed` for settings that cannot work or a batch in another
   *   encoding, `retry` for a network failure, else what the collector's
   *   answer means.
   */
  override async logs(batch: ObservabilityBatch): Promise<ObservabilityOutcome> {
    const target = this.target();
    if (target instanceof SettingsError) return { kind: "failed", value: target.message };
    const doc = recordsOf(batch);
    if (isOutcome(doc)) return doc;
    if (doc.records.length === 0) return { kind: "ok" };
    const events = hecEvents(doc, target.event);
    return await postBody(
      {
        url: target.url,
        headers: target.headers,
        body: new TextEncoder().encode(hecBody(events)),
        contentType: "application/json",
        gzip: true,
      },
      (answer) => hecOutcome(answer, events.length),
    );
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class SplunkHecPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "Splunk HTTP Event Collector" };
  }
}
