/**
 * Settings of the syslog destination: the receiver the operator approved
 * and the header fields each message carries.
 *
 * @module
 */

import {
  SYSLOG_MIN_MAX_BYTES,
  type NetworkGrant,
  type SyslogOptions,
} from "@bookclerk/plugin-sdk/workerd";
import {
  SettingsError,
  approvedDestination,
  splitHostPort,
} from "@bookclerk/cloud-telemetry/destination";
import type { StreamTarget } from "@bookclerk/cloud-telemetry/stream";

/** Facility names the `facility` setting offers, and their numbers. */
export const FACILITIES = {
  user: 1,
  daemon: 3,
  local0: 16,
  local1: 17,
  local2: 18,
  local3: 19,
  local4: 20,
  local5: 21,
  local6: 22,
  local7: 23,
} as const;

/** A facility name. */
export type Facility = keyof typeof FACILITIES;

/** Largest `max_bytes` (the manifest's `max_record_bytes`). */
export const MAX_MESSAGE_BYTES = 65536;

/** The instance's settings, as `env.CONFIG` holds them. */
export interface Settings {
  /** Whether to speak TLS. */
  tls: boolean;
  /** The facility name. */
  facility: Facility;
  /** HOSTNAME, when set. */
  hostname: string | undefined;
  /** APP-NAME, when set. */
  appName: string | undefined;
  /** MSGID, when set. */
  msgid: string | undefined;
  /** Longest message in bytes. */
  maxBytes: number;
}

/** Where to send and how to format. */
export interface Target {
  /** The receiver. */
  stream: StreamTarget;
  /** Options for the SDK's `syslogLine`. */
  options: SyslogOptions;
}

/**
 * An optional text setting, trimmed; `undefined` when empty.
 *
 * @param value - The setting's value.
 * @returns The text, or `undefined`.
 */
function optional(value: string | undefined): string | undefined {
  const text = (value ?? "").trim();
  return text === "" ? undefined : text;
}

/**
 * Resolves the settings into a target.
 *
 * @param settings - The instance's settings.
 * @param network - The plugin's `env.NETWORK`.
 * @returns The receiver and the message options.
 * @throws {SettingsError} When the server is unset, unusable or awaits
 *   approval, the facility is unknown, or `max_bytes` is out of range.
 */
export function resolveTarget(settings: Settings, network: NetworkGrant | undefined): Target {
  const { hostname, port } = splitHostPort(approvedDestination(network, "server"));
  const facility: number | undefined = Object.hasOwn(FACILITIES, settings.facility)
    ? FACILITIES[settings.facility]
    : undefined;
  if (facility === undefined) throw new SettingsError("facility is not one the plugin knows");
  const maxBytes = settings.maxBytes;
  if (
    !Number.isInteger(maxBytes) ||
    maxBytes < SYSLOG_MIN_MAX_BYTES ||
    maxBytes > MAX_MESSAGE_BYTES
  ) {
    throw new SettingsError(`max_bytes must be ${SYSLOG_MIN_MAX_BYTES} to ${MAX_MESSAGE_BYTES}`);
  }
  const options: SyslogOptions = { facility, maxBytes };
  const host = optional(settings.hostname);
  if (host !== undefined) options.hostname = host;
  const appName = optional(settings.appName);
  if (appName !== undefined) options.appName = appName;
  const msgid = optional(settings.msgid);
  if (msgid !== undefined) options.msgid = msgid;
  return { stream: { hostname, port, tls: settings.tls }, options };
}
