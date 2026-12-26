/**
 * Readers for the JSON LibriVox and the Internet Archive answer with. Both
 * are untrusted input: every field is checked for its type before it is
 * used. A field that only describes a book is left out when it has the
 * wrong type; one the caller cannot do without fails the read.
 */

import { PluginError } from "@bookclerk/plugin-sdk/workerd";

/** A JSON object, as `JSON.parse` returns one. */
export type JsonObject = Readonly<Record<string, unknown>>;

/**
 * The error for an answer that is not the shape its service documents.
 *
 * @param what - What was wrong, for the operator.
 * @returns An `unavailable` error, so the host retries later.
 */
export function shapeError(what: string): PluginError {
  return new PluginError("unavailable", `unexpected answer: ${what}`);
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
 * The objects of a list.
 *
 * @param value - Any JSON value.
 * @returns The list's objects; other items are left out, and anything but a
 *   list reads as empty.
 */
export function objects(value: unknown): JsonObject[] {
  if (!Array.isArray(value)) return [];
  return value.map(asObject).filter((item): item is JsonObject => item !== undefined);
}

/**
 * A text field, trimmed.
 *
 * @param object - The object.
 * @param key - The field.
 * @returns The text, or `undefined` when it is missing, blank or not a string.
 */
export function text(object: JsonObject, key: string): string | undefined {
  const value = object[key];
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed === "" ? undefined : trimmed;
}

/**
 * A count or length a service sends as a JSON number or as digits.
 *
 * @param object - The object.
 * @param key - The field.
 * @returns The whole number from 0, or `undefined` for anything else.
 */
export function whole(object: JsonObject, key: string): number | undefined {
  const value = object[key];
  const number =
    typeof value === "string" && /^\s*[0-9]{1,15}\s*$/.test(value) ? Number(value) : value;
  return typeof number === "number" && Number.isSafeInteger(number) && number >= 0
    ? number
    : undefined;
}

/**
 * A playing time as the Internet Archive writes one: seconds with an
 * optional fraction (`1179.53`), or `mm:ss` / `hh:mm:ss`.
 *
 * @param raw - The field.
 * @returns Whole milliseconds, or `undefined` when it is neither form or
 *   states no time.
 */
export function playingTimeMs(raw: string | undefined): number | undefined {
  if (raw === undefined) return undefined;
  let seconds: number;
  if (/^[0-9]{1,9}(\.[0-9]{1,9})?$/.test(raw)) {
    seconds = Number(raw);
  } else if (/^([0-9]{1,4}|[0-9]{1,4}:[0-5]?[0-9]):[0-5][0-9]$/.test(raw)) {
    seconds = raw.split(":").reduce((total, part) => total * 60 + Number(part), 0);
  } else {
    return undefined;
  }
  const ms = Math.round(seconds * 1000);
  return ms > 0 ? ms : undefined;
}
