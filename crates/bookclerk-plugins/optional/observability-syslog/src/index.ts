/**
 * Syslog observability destination (workerd guest).
 *
 * Exports the `observabilityDestination` entrypoint `plugin.toml` declares.
 * The host hands each batch of logs as a records document; this module
 * formats every record as an RFC 5424 message, frames it by octet counting
 * and writes the batch over one TLS (RFC 5425) or TCP (RFC 6587)
 * connection opened with the SDK's `connect()`. Nothing here logs: a batch
 * is the library's own telemetry.
 *
 * @module
 */

import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint,
  connect,
  syslogFrame,
  syslogLine,
  type HealthOk,
  type ObservabilityBatch,
  type ObservabilityOutcome,
  type PluginDescribe,
  type TcpConnect,
} from "@bookclerk/plugin-sdk/workerd";
import { SettingsError, isOutcome, recordsOf } from "@bookclerk/cloud-telemetry/destination";
import { concat, sendStream } from "@bookclerk/cloud-telemetry/stream";
import type { Env } from "../bookclerk-configuration.js";
import { resolveTarget, type Settings, type Target } from "./syslog.ts";

/** `observabilityDestination` entrypoint: one connection per batch. */
export class ObservabilityDestination extends ObservabilityDestinationEntrypoint<Env> {
  /** Where sockets come from; tests replace it. */
  static connect: TcpConnect = connect;

  /**
   * The instance's settings.
   *
   * @returns The settings `syslog.ts` reads.
   */
  private settings(): Settings {
    const config = this.env.CONFIG;
    return {
      tls: config.tls,
      facility: config.facility,
      hostname: config.hostname,
      appName: config.app_name,
      msgid: config.msgid,
      maxBytes: config.max_bytes,
    };
  }

  /**
   * The receiver and message options, or the settings error.
   *
   * @returns The target or the error.
   */
  private target(): Target | SettingsError {
    try {
      return resolveTarget(this.settings(), this.env.NETWORK);
    } catch (err) {
      if (err instanceof SettingsError) return err;
      throw err;
    }
  }

  /**
   * Checks the settings without connecting, so a probe never sends.
   *
   * @returns Ready with the receiver, or the first thing to fix.
   */
  override health(): Promise<HealthOk> {
    const target = this.target();
    if (target instanceof SettingsError) {
      return Promise.resolve({ ok: false, detail: target.message });
    }
    const { hostname, port, tls } = target.stream;
    const where = hostname.includes(":") ? `[${hostname}]:${port}` : `${hostname}:${port}`;
    return Promise.resolve({
      ok: true,
      detail: `sends logs to ${where} over ${tls ? "TLS" : "plain TCP"}`,
    });
  }

  /**
   * Writes one batch of log records.
   *
   * @param batch - One records document.
   * @returns `failed` for settings that cannot work, a batch in another
   *   encoding or a receiver the host refused; `retry` for a connection
   *   that failed or broke; `ok` once every message was written.
   */
  override async logs(batch: ObservabilityBatch): Promise<ObservabilityOutcome> {
    const target = this.target();
    if (target instanceof SettingsError) return { kind: "failed", value: target.message };
    const doc = recordsOf(batch);
    if (isOutcome(doc)) return doc;
    if (doc.records.length === 0) return { kind: "ok" };
    const frames = doc.records.map((record) =>
      syslogFrame(syslogLine(record, doc.resource, target.options)),
    );
    return await sendStream(ObservabilityDestination.connect, target.stream, concat(frames));
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class SyslogPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "Syslog" };
  }
}
