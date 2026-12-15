/**
 * Settings of the GELF destination: the HTTP input or TCP input the
 * operator approved, and how messages are joined for each.
 *
 * @module
 */

import type { GelfOptions, NetworkGrant } from "@bookclerk/plugin-sdk/workerd";
import {
  SettingsError,
  approvedDestination,
  endpointUrl,
  splitHostPort,
} from "@bookclerk/cloud-telemetry/destination";
import type { StreamTarget } from "@bookclerk/cloud-telemetry/stream";

/** The HTTP input's path, used when the URL names none. */
export const GELF_PATH = "/gelf";

/** Headers the plugin sets itself, which `auth_header` may not name. */
const RESERVED_HEADERS = new Set([
  "content-type",
  "content-encoding",
  "content-length",
  "host",
  "transfer-encoding",
  "user-agent",
  "connection",
]);

/** The instance's settings, as `env` holds them. */
export interface Settings {
  /** `transport`. */
  transport: "http" | "tcp";
  /** `url`. */
  url: string | undefined;
  /** `auth_header`. */
  authHeader: string | undefined;
  /** `auth_value` (a secret). */
  authValue: string | undefined;
  /** `tls`. */
  tls: boolean;
  /** `host`. */
  host: string | undefined;
}

/** A GELF HTTP input. */
export interface HttpTarget {
  /** Discriminant. */
  transport: "http";
  /** The input's URL. */
  url: string;
  /** Request headers. */
  headers: [string, string][];
  /** Options for the SDK's `gelfMessage`. */
  options: GelfOptions;
}

/** A GELF TCP input. */
export interface TcpTarget {
  /** Discriminant. */
  transport: "tcp";
  /** The input. */
  stream: StreamTarget;
  /** Options for the SDK's `gelfMessage`. */
  options: GelfOptions;
}

/** Where and how to send. */
export type Target = HttpTarget | TcpTarget;

/**
 * A setting's trimmed value, or `undefined` when empty.
 *
 * @param value - The value.
 * @returns The trimmed value.
 */
function optional(value: string | undefined): string | undefined {
  const text = (value ?? "").trim();
  return text === "" ? undefined : text;
}

/**
 * Plans the send from the settings.
 *
 * @param settings - The settings.
 * @param network - `env.NETWORK`.
 * @param userAgent - The `User-Agent` to send over HTTP.
 * @returns The target.
 * @throws {SettingsError} When a setting cannot work.
 */
export function resolveTarget(
  settings: Settings,
  network: NetworkGrant | undefined,
  userAgent: string,
): Target {
  const options: GelfOptions = {};
  const host = optional(settings.host);
  if (host !== undefined) options.host = host;
  switch (settings.transport) {
    case "tcp": {
      const { hostname, port } = splitHostPort(approvedDestination(network, "server"));
      return { transport: "tcp", stream: { hostname, port, tls: settings.tls }, options };
    }
    case "http": {
      approvedDestination(network, "url");
      const url = endpointUrl(settings.url ?? "", "url", GELF_PATH);
      const headers: [string, string][] = [["user-agent", userAgent]];
      const value = optional(settings.authValue);
      if (value !== undefined) {
        const name = optional(settings.authHeader) ?? "Authorization";
        if (!/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(name)) {
          throw new SettingsError("auth_header is not a header name");
        }
        if (RESERVED_HEADERS.has(name.toLowerCase())) {
          throw new SettingsError(`auth_header may not be ${name}`);
        }
        if (!/^[\x20-\x7e]+$/.test(value)) {
          throw new SettingsError("auth_value must be printable ASCII");
        }
        headers.push([name, value]);
      }
      return { transport: "http", url, headers, options };
    }
    default:
      throw new SettingsError("transport must be http or tcp");
  }
}

/** Separates messages in an HTTP bulk body. */
const NEWLINE = 0x0a;

/** Ends each message on a TCP stream. */
const NUL = 0x00;

/**
 * Joins JSON messages for the transport: newline-separated for an HTTP
 * bulk body, each followed by a null byte for TCP. `JSON.stringify`
 * escapes both bytes inside a message.
 *
 * @param messages - Each message as JSON text.
 * @param transport - The transport.
 * @returns The bytes to send.
 */
export function joinMessages(
  messages: readonly string[],
  transport: Target["transport"],
): Uint8Array {
  const encoder = new TextEncoder();
  const parts = messages.map((message) => encoder.encode(message));
  let length = 0;
  for (const part of parts) length += part.length + 1;
  if (transport === "http" && length > 0) length -= 1;
  const out = new Uint8Array(length);
  let at = 0;
  parts.forEach((part, index) => {
    out.set(part, at);
    at += part.length;
    if (transport === "tcp") {
      out[at++] = NUL;
    } else if (index < parts.length - 1) {
      out[at++] = NEWLINE;
    }
  });
  return out;
}
