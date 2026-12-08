/**
 * Plans the OTLP/HTTP request for one batch from the instance's settings.
 *
 * Pure and sans-IO: {@link resolveTarget} turns the settings into a URL and
 * headers per signal (or a typed failure), so tests drive the same code the
 * entrypoint runs. Nothing here sees a batch body.
 */

import { PRESETS, type Preset, type Signal } from "./presets.ts";

/** Longest a send may take, in milliseconds; the host's call deadline is 30 s. */
export const SEND_TIMEOUT_MS = 25_000;

/** Longest `endpoint` accepted, in characters. */
export const MAX_URL_CHARS = 2048;

/** Longest `headers` secret accepted, in UTF-8 bytes. */
export const MAX_HEADERS_BYTES = 8192;

/** Most extra headers accepted. */
export const MAX_HEADERS = 32;

/** A setting the operator must fix; the batch cannot be sent. */
export class SettingsError extends Error {
  override readonly name = "SettingsError";
}

/** The instance's settings, as `env.CONFIG` and `env.SECRETS` carry them. */
export interface Settings {
  /** `preset`: a key of {@link PRESETS}; absent means `custom`. */
  preset?: unknown;
  /** `endpoint`: the base URL. */
  endpoint?: unknown;
  /** `token` secret. */
  token?: unknown;
  /** `instance_id`. */
  instanceId?: unknown;
  /** `dataset`. */
  dataset?: unknown;
  /** `headers` secret: `Name: value` lines. */
  headers?: unknown;
  /** Path overrides per signal. */
  paths?: Partial<Record<Signal, unknown>>;
  /** `gzip`; absent means on. */
  gzip?: unknown;
}

/** Where and how one signal is sent. */
export interface Target {
  /** The full URL to `POST` to. */
  url: string;
  /** Request headers other than `content-type` and `content-encoding`. */
  headers: [string, string][];
  /** Whether to gzip the body. */
  gzip: boolean;
}

/** HTTP header name characters (RFC 9110 `token`). */
const HEADER_NAME = /^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/;

/** Visible ASCII, spaces and tabs: what a header value may hold here. */
const HEADER_VALUE = /^[\t\x20-\x7e\x80-\xff]*$/;

/** Headers the plugin itself sets per request; settings may not replace them. */
const RESERVED = new Set(["content-type", "content-encoding", "content-length", "host"]);

/**
 * Reads an optional string setting, trimmed; empty means absent.
 *
 * @param value - The setting's value.
 * @param key - The setting key, for errors.
 * @returns The trimmed string, or `undefined`.
 * @throws {SettingsError} When the value is not a string.
 */
function text(value: unknown, key: string): string | undefined {
  if (value === undefined || value === null) return undefined;
  if (typeof value !== "string") throw new SettingsError(`${key} must be text`);
  const trimmed = value.trim();
  return trimmed === "" ? undefined : trimmed;
}

/**
 * Checks and normalises the base URL.
 *
 * @param raw - The `endpoint` setting, or the preset's host.
 * @returns The URL without a trailing slash, query or fragment.
 * @throws {SettingsError} When it is not an `http(s)` URL without credentials.
 */
export function parseEndpoint(raw: string): string {
  if (raw.length > MAX_URL_CHARS) throw new SettingsError("endpoint is too long");
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    throw new SettingsError("endpoint is not a URL");
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") {
    throw new SettingsError("endpoint must start with https:// or http://");
  }
  if (url.username !== "" || url.password !== "") {
    throw new SettingsError(
      "endpoint must not hold a user name or password; use the token setting",
    );
  }
  if (url.search !== "" || url.hash !== "") {
    throw new SettingsError("endpoint must not hold a query or fragment");
  }
  return `${url.origin}${url.pathname.replace(/\/+$/, "")}`;
}

/**
 * Checks a path setting or a preset path.
 *
 * @param raw - The path.
 * @param key - The setting key, for errors.
 * @returns The path, starting with `/`.
 * @throws {SettingsError} When it holds a scheme, query, fragment or space.
 */
function parsePath(raw: string, key: string): string {
  const path = raw.startsWith("/") ? raw : `/${raw}`;
  if (path.length > MAX_URL_CHARS || !/^\/[A-Za-z0-9\-._~!$&'()*+,;=:@%/]*$/.test(path)) {
    throw new SettingsError(`${key} must be a URL path such as /v1/logs`);
  }
  return path;
}

/**
 * Parses the `headers` secret.
 *
 * @param raw - `Name: value` lines.
 * @returns The headers in order.
 * @throws {SettingsError} When a line is malformed, a name is reserved or
 *   the list is too long. The message never repeats a value.
 */
export function parseHeaders(raw: string): [string, string][] {
  if (new TextEncoder().encode(raw).length > MAX_HEADERS_BYTES) {
    throw new SettingsError("headers is too long");
  }
  const out: [string, string][] = [];
  const lines = raw.split(/\r?\n/);
  for (const [index, line] of lines.entries()) {
    if (line.trim() === "") continue;
    const colon = line.indexOf(":");
    const name = colon < 0 ? "" : line.slice(0, colon).trim();
    const value = colon < 0 ? "" : line.slice(colon + 1).trim();
    if (!HEADER_NAME.test(name)) {
      throw new SettingsError(`headers line ${index + 1} must be 'Name: value'`);
    }
    if (!HEADER_VALUE.test(value)) {
      throw new SettingsError(`headers line ${index + 1} has a control character in its value`);
    }
    if (RESERVED.has(name.toLowerCase())) {
      throw new SettingsError(
        `headers line ${index + 1} sets ${name.toLowerCase()}, which the plugin sets`,
      );
    }
    out.push([name.toLowerCase(), value]);
    if (out.length > MAX_HEADERS)
      throw new SettingsError(`headers holds more than ${MAX_HEADERS} lines`);
  }
  return out;
}

/**
 * Builds the header that carries the token.
 *
 * @param preset - The preset.
 * @param token - The token, if set.
 * @param instanceId - The instance ID, if set.
 * @returns The header, or `undefined` when none is sent.
 * @throws {SettingsError} When a required value is missing.
 */
function authHeader(
  preset: Preset,
  token: string | undefined,
  instanceId: string | undefined,
): [string, string] | undefined {
  if (token === undefined) {
    if (preset.tokenRequired) throw new SettingsError(`${preset.label} needs the token setting`);
    return undefined;
  }
  if (!HEADER_VALUE.test(token)) throw new SettingsError("token has a control character");
  switch (preset.auth.kind) {
    case "none":
      return undefined;
    case "bearer":
      return ["authorization", `Bearer ${token}`];
    case "header":
      return [preset.auth.name, `${preset.auth.prefix ?? ""}${token}`];
    case "basic": {
      if (instanceId === undefined)
        throw new SettingsError(`${preset.label} needs the instance_id setting`);
      const pair = new TextEncoder().encode(`${instanceId}:${token}`);
      let binary = "";
      for (const byte of pair) binary += String.fromCharCode(byte);
      return ["authorization", `Basic ${btoa(binary)}`];
    }
  }
}

/**
 * Plans where and how one signal is sent.
 *
 * @param settings - The instance's settings.
 * @param signal - The batch's signal.
 * @param userAgent - The `User-Agent` to send.
 * @returns The target.
 * @throws {SettingsError} When the settings cannot reach a receiver for
 *   this signal.
 */
export function resolveTarget(settings: Settings, signal: Signal, userAgent: string): Target {
  const presetId = text(settings.preset, "preset") ?? "custom";
  const preset = Object.hasOwn(PRESETS, presetId) ? PRESETS[presetId] : undefined;
  if (preset === undefined)
    throw new SettingsError(`preset ${JSON.stringify(presetId)} is not known`);

  const override = text(settings.paths?.[signal], `${signal}_path`);
  const presetPath = preset.paths[signal];
  if (override === undefined && presetPath === undefined) {
    throw new SettingsError(
      `${preset.label} does not take ${signal}; leave this destination out of ${signal}`,
    );
  }
  const path = parsePath(override ?? presetPath ?? "", `${signal}_path`);

  const base = text(settings.endpoint, "endpoint") ?? preset.endpoint;
  if (base === undefined) throw new SettingsError(`${preset.label} needs the endpoint setting`);
  const url = `${parseEndpoint(base)}${path}`;

  const headers: [string, string][] = [["user-agent", userAgent]];
  const instanceId = text(settings.instanceId, "instance_id");
  if (preset.instanceIdRequired === true && instanceId === undefined) {
    throw new SettingsError(`${preset.label} needs the instance_id setting`);
  }
  const auth = authHeader(preset, text(settings.token, "token"), instanceId);
  if (auth !== undefined) headers.push(auth);
  const dataset = text(settings.dataset, "dataset");
  const datasetHeader = preset.datasetHeader?.[signal];
  if (dataset !== undefined && datasetHeader !== undefined) {
    if (!HEADER_VALUE.test(dataset)) throw new SettingsError("dataset has a control character");
    headers.push([datasetHeader, dataset]);
  }
  const extra = text(settings.headers, "headers");
  for (const [name, value] of extra === undefined ? [] : parseHeaders(extra)) {
    const at = headers.findIndex(([existing]) => existing === name);
    if (at >= 0) headers.splice(at, 1);
    headers.push([name, value]);
  }
  const gzip =
    settings.gzip === undefined || settings.gzip === null ? true : settings.gzip === true;
  return { url, headers, gzip };
}
