/**
 * Settings and batches of the records destinations (Loki, Splunk HEC,
 * syslog, GELF): the server a network setting names, and a host batch
 * read as a records document.
 *
 * @module
 */

import {
  parseRecords,
  type NetworkGrant,
  type ObservabilityBatch,
  type ObservabilityOutcome,
  type RecordsDocument,
} from "@bookclerk/plugin-sdk/workerd";

/** A setting that cannot work; its message names what to fix. */
export class SettingsError extends Error {
  /** @param message - What to fix. */
  constructor(message: string) {
    super(message);
    this.name = "SettingsError";
  }
}

/**
 * The destination a network setting names, once the operator approved it.
 *
 * @param network - The plugin's `env.NETWORK`.
 * @param key - The setting's key.
 * @returns The destination as the grant states it: `scheme://host:port`
 *   for a fetch setting, `host:port` (IPv6 in brackets) for a TCP one.
 * @throws {SettingsError} When the setting is empty, names no usable
 *   destination, or awaits approval.
 */
export function approvedDestination(network: NetworkGrant | undefined, key: string): string {
  const grant = network?.settings.find((setting) => setting.key === key);
  if (grant === undefined || grant.state === "unset") throw new SettingsError(`set ${key}`);
  if (grant.state === "invalid") {
    throw new SettingsError(
      `${key} names no usable server${grant.error ? `: ${grant.error}` : ""}`,
    );
  }
  if (grant.state === "pending") {
    throw new SettingsError(
      `${key}'s destination awaits approval in the plugin's network settings`,
    );
  }
  return grant.destination ?? "";
}

/**
 * The URL a fetch setting names, with `path` when it names none.
 *
 * @param value - The setting's value: a URL, or `host[:port]` for HTTPS.
 * @param key - The setting's key, for the error.
 * @param path - The path to use when the URL has none (`/` or empty).
 * @returns The URL to post to, without user name, password or fragment.
 * @throws {SettingsError} When the value is not an `http` or `https` URL.
 */
export function endpointUrl(value: string, key: string, path: string): string {
  const text = value.trim();
  let url: URL;
  try {
    url = new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(text) ? text : `https://${text}`);
  } catch {
    throw new SettingsError(`${key} is not a URL`);
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") {
    throw new SettingsError(`${key} must be an http:// or https:// URL`);
  }
  if (url.username !== "" || url.password !== "") {
    throw new SettingsError(`${key} must not hold a user name or password`);
  }
  url.hash = "";
  if (url.pathname === "/" || url.pathname === "") url.pathname = path;
  return url.toString();
}

/** A TCP destination. */
export interface HostPort {
  /** Host name or address, without brackets. */
  hostname: string;
  /** Port, 1 to 65535. */
  port: number;
}

/**
 * Splits a granted TCP destination, `host:port` or `[v6]:port`.
 *
 * @param destination - The destination.
 * @returns Host and port.
 * @throws {SettingsError} When it has no usable host or port.
 */
export function splitHostPort(destination: string): HostPort {
  const bad = (): SettingsError => new SettingsError("the server has no usable host and port");
  const colon = destination.lastIndexOf(":");
  if (colon < 0) throw bad();
  const host = destination.slice(0, colon);
  const port = destination.slice(colon + 1);
  let hostname: string;
  if (host.startsWith("[") && host.endsWith("]")) {
    hostname = host.slice(1, -1);
    if (!/^[0-9A-Fa-f:.]+$/.test(hostname)) throw bad();
  } else if (host !== "" && !/[:[\]]/.test(host)) {
    hostname = host;
  } else {
    throw bad();
  }
  if (!/^[0-9]{1,5}$/.test(port)) throw bad();
  const n = Number(port);
  if (n < 1 || n > 65535) throw bad();
  return { hostname, port: n };
}

/**
 * Reads a host batch as a records document.
 *
 * @param batch - The batch.
 * @returns The document, or the `failed` outcome for a batch in another
 *   encoding or one that does not parse (neither would succeed later).
 */
export function recordsOf(batch: ObservabilityBatch): RecordsDocument | ObservabilityOutcome {
  if (batch.encoding !== "records") {
    return { kind: "failed", value: `the host sent ${batch.encoding}; this plugin takes records` };
  }
  try {
    return parseRecords(batch.body);
  } catch (err) {
    return {
      kind: "failed",
      value: `the host's batch did not parse: ${err instanceof Error ? err.message : String(err)}`,
    };
  }
}

/**
 * Whether a value from {@link recordsOf} is an outcome.
 *
 * @param value - The value.
 * @returns `true` for an outcome.
 */
export function isOutcome(
  value: RecordsDocument | ObservabilityOutcome,
): value is ObservabilityOutcome {
  return "kind" in value;
}

/**
 * A comma-separated list setting, trimmed, without empty entries.
 *
 * @param value - The setting's value, or `undefined`.
 * @returns The entries.
 */
export function listSetting(value: string | undefined): string[] {
  return (value ?? "")
    .split(",")
    .map((entry) => entry.trim())
    .filter((entry) => entry !== "");
}

/**
 * The `Authorization` value for HTTP basic authentication.
 *
 * @param username - The user name (no colon).
 * @param password - The password.
 * @returns `Basic` and the base64 of `username:password` in UTF-8.
 */
export function basicAuth(username: string, password: string): string {
  const bytes = new TextEncoder().encode(`${username}:${password}`);
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return `Basic ${btoa(binary)}`;
}
