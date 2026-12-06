/**
 * Small readers shared by the GraphicAudio modules: white space the way the
 * Rust storefronts trimmed it, JSON object access, and the store's throttle
 * answer. GraphicAudio is untrusted: every reader accepts any value and
 * gives `undefined` for one of the wrong shape.
 */

import { PluginError } from "@bookclerk/plugin-sdk/workerd";

/** A JSON object, as `JSON.parse` returns one. */
export type JsonObject = Readonly<Record<string, unknown>>;

/** Rust's `White_Space` set (JavaScript's `\s` adds U+FEFF and leaves out U+0085). */
const WS =
  "\\t\\n\\v\\f\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000";

/** White space at either edge. */
const WS_EDGES = new RegExp(`^[${WS}]+|[${WS}]+$`, "g");

/** A run of white space. */
const WS_RUN = new RegExp(`[${WS}]+`, "g");

/**
 * Leading and trailing white space removed, the way the Rust storefronts trim.
 *
 * @param text - The input.
 * @returns The trimmed text.
 */
export function trim(text: string): string {
  return text.replace(WS_EDGES, "");
}

/**
 * The words of `text` joined by single spaces.
 *
 * @param text - The input.
 * @returns The text with white space runs collapsed and its edges trimmed.
 */
export function collapse(text: string): string {
  return trim(text.replace(WS_RUN, " "));
}

/**
 * ASCII letters lower-cased, everything else kept.
 *
 * @param text - The input.
 * @returns The text with `A`-`Z` lower-cased.
 */
export function asciiLower(text: string): string {
  return text.replace(/[A-Z]/g, (c) => String.fromCharCode(c.charCodeAt(0) + 32));
}

/**
 * `value` as an object.
 *
 * @param value - Any JSON value.
 * @returns The object, or `undefined` for anything else (`null` included).
 */
export function asObject(value: unknown): JsonObject | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as JsonObject)
    : undefined;
}

/**
 * The error for a store answer of the wrong shape or status.
 *
 * @param what - What was wrong, for the operator.
 * @returns An `unavailable` error, so the host retries later.
 */
export function storeError(what: string): PluginError {
  return new PluginError("unavailable", `graphicaudio ${what}`);
}

/**
 * The error for a store's `429`, with its `Retry-After` seconds when it sent
 * them.
 *
 * @param response - The answer.
 * @returns The error, or `undefined` for any other status.
 */
export function rateLimited(response: Response): PluginError | undefined {
  if (response.status !== 429) return undefined;
  const header = trim(response.headers.get("retry-after") ?? "");
  const seconds = /^[0-9]{1,9}$/.test(header) ? Number(header) : undefined;
  return new PluginError(
    "rate_limited",
    "GraphicAudio asked to slow down",
    seconds === undefined ? undefined : { retryAfterMs: seconds * 1000 },
  );
}

/**
 * Whether `err` is the store asking to slow down, which every caller passes
 * on instead of treating as a miss.
 *
 * @param err - Anything thrown.
 * @returns Whether it is a `rate_limited` plugin error.
 */
export function isRateLimited(err: unknown): err is PluginError {
  return err instanceof PluginError && err.code === "rate_limited";
}

/** A series page's path: letters, digits and dashes under the series shelf. */
const SERIES_PATH = /^our-productions\/series\/[a-z0-9-]+(?:\/[a-z0-9-]+)*\.html$/;

/**
 * The store's id for a series: its page's path under the store origin
 * (`our-productions/series/m-r/mistborn.html`), from a link or an id the
 * host hands back. Index pages (`series.html`, the letter shelves) are not
 * a series.
 *
 * @param href - A link (absolute or relative) or a path.
 * @returns The path without a leading slash, or `undefined` when it names no
 * series page.
 */
export function seriesPath(href: string): string | undefined {
  let path = trim(href);
  const scheme = /^https?:\/\/[^/]+/i.exec(path);
  if (scheme !== null) path = path.slice(scheme[0].length);
  path = path.split(/[?#]/)[0] ?? "";
  path = asciiLower(path.replace(/^\/+/, ""));
  if (!SERIES_PATH.test(path)) return undefined;
  // A letter shelf (`series/a-e.html`) is an index, not a series.
  if (/^our-productions\/series\/[a-z]-[a-z]\.html$/.test(path)) return undefined;
  return path;
}
