/**
 * GELF observability destination (workerd guest).
 *
 * Exports the `observabilityDestination` entrypoint `plugin.toml` declares.
 * The host hands each batch of logs as a records document; this module
 * formats every record as a GELF 1.1 message and sends the batch in one
 * gzipped `POST` to a GELF HTTP input with bulk receiving, or over one
 * TCP (optionally TLS) connection to a GELF TCP input, opened with the
 * SDK's `connect()`. Nothing here logs: a batch is the library's own
 * telemetry and the header value is a secret.
 *
 * @module
 */

import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint,
  connect,
  gelfMessage,
  type HealthOk,
  type ObservabilityBatch,
  type ObservabilityOutcome,
  type PluginDescribe,
  type TcpConnect,
} from "@bookclerk/plugin-sdk/workerd";
import { SettingsError, isOutcome, recordsOf } from "@bookclerk/cloud-telemetry/destination";
import { httpOutcome, postBody } from "@bookclerk/cloud-telemetry/http";
import { sendStream } from "@bookclerk/cloud-telemetry/stream";
import type { Env } from "../bookclerk-configuration.js";
import { joinMessages, resolveTarget, type Settings, type Target } from "./gelf.ts";
import { VERSION } from "./version.ts";

/** `observabilityDestination` entrypoint: one send per batch. */
export class ObservabilityDestination extends ObservabilityDestinationEntrypoint<Env> {
  /** Where sockets come from; tests replace it. */
  static connect: TcpConnect = connect;

  /**
   * The instance's settings and secret.
   *
   * @returns The settings `gelf.ts` reads.
   */
  private settings(): Settings {
    const config = this.env.CONFIG;
    return {
      transport: config.transport,
      url: config.url,
      authHeader: config.auth_header,
      authValue: this.env.SECRETS["auth_value"],
      tls: config.tls,
      host: config.host,
    };
  }

  /**
   * The target, or the settings error.
   *
   * @returns The target or the error.
   */
  private target(): Target | SettingsError {
    try {
      return resolveTarget(this.settings(), this.env.NETWORK, `bookclerk-gelf/${VERSION}`);
    } catch (err) {
      if (err instanceof SettingsError) return err;
      throw err;
    }
  }

  /**
   * Checks the settings without a request, so a probe never sends.
   *
   * @returns Ready with the input, or the first thing to fix.
   */
  override health(): Promise<HealthOk> {
    const target = this.target();
    if (target instanceof SettingsError) {
      return Promise.resolve({ ok: false, detail: target.message });
    }
    if (target.transport === "http") {
      return Promise.resolve({ ok: true, detail: `posts logs to ${target.url}` });
    }
    const { hostname, port, tls } = target.stream;
    const where = hostname.includes(":") ? `[${hostname}]:${port}` : `${hostname}:${port}`;
    return Promise.resolve({
      ok: true,
      detail: `sends logs to ${where} over ${tls ? "TLS" : "plain TCP"}`,
    });
  }

  /**
   * Sends one batch of log records.
   *
   * @param batch - One records document.
   * @returns `failed` for settings that cannot work or a batch in another
   *   encoding, else what the input's answer or the connection means.
   */
  override async logs(batch: ObservabilityBatch): Promise<ObservabilityOutcome> {
    const target = this.target();
    if (target instanceof SettingsError) return { kind: "failed", value: target.message };
    const doc = recordsOf(batch);
    if (isOutcome(doc)) return doc;
    if (doc.records.length === 0) return { kind: "ok" };
    const messages = doc.records.map((record) =>
      JSON.stringify(gelfMessage(record, doc.resource, target.options)),
    );
    const payload = joinMessages(messages, target.transport);
    if (target.transport === "tcp") {
      return await sendStream(ObservabilityDestination.connect, target.stream, payload);
    }
    return await postBody(
      {
        url: target.url,
        headers: target.headers,
        body: payload,
        contentType: "application/json",
        gzip: true,
      },
      (answer) => httpOutcome(answer),
    );
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class GelfPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "GELF (Graylog)" };
  }
}
