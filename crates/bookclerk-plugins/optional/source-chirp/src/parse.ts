/**
 * Readers for the JSON Chirp's GraphQL API answers with. Chirp is untrusted:
 * every field is checked for its type, and a value of the wrong type fails
 * the read the way a typed decode would, rather than flowing on as
 * something else.
 */

import { PluginError } from "@bookclerk/plugin-sdk/workerd";

/** A JSON object, as `JSON.parse` returns one. */
export type JsonObject = Readonly<Record<string, unknown>>;

/**
 * The error for an answer that is not the shape Chirp documents.
 *
 * @param what - What was wrong, for the operator.
 * @returns An `unavailable` error, so the host retries later.
 */
export function shapeError(what: string): PluginError {
  return new PluginError("unavailable", `chirp answer: ${what}`);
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
 * The value at a path of object keys.
 *
 * @param value - Where to start.
 * @param keys - Keys to follow, in order.
 * @returns The value there, or `undefined` when a step is missing or not an object.
 */
export function pointer(value: unknown, ...keys: string[]): unknown {
  let at: unknown = value;
  for (const key of keys) {
    const object = asObject(at);
    if (object === undefined) return undefined;
    at = object[key];
  }
  return at;
}

/**
 * A field that must be a string.
 *
 * @param object - The object.
 * @param key - The field.
 * @returns The string.
 * @throws `unavailable` when it is missing or not a string.
 */
export function reqString(object: JsonObject, key: string): string {
  const value = object[key];
  if (typeof value !== "string") throw shapeError(`${key} is not a string`);
  return value;
}

/**
 * A field that may be absent or `null`, or else a string.
 *
 * @param object - The object.
 * @param key - The field.
 * @returns The string, or `undefined`.
 * @throws `unavailable` for a value of another type.
 */
export function optString(object: JsonObject, key: string): string | undefined {
  const value = object[key];
  if (value === undefined || value === null) return undefined;
  if (typeof value !== "string") throw shapeError(`${key} is not a string`);
  return value;
}

/**
 * A field that may be absent or `null`, or else a boolean.
 *
 * @param object - The object.
 * @param key - The field.
 * @returns The boolean, or `undefined`.
 * @throws `unavailable` for a value of another type.
 */
export function optBool(object: JsonObject, key: string): boolean | undefined {
  const value = object[key];
  if (value === undefined || value === null) return undefined;
  if (typeof value !== "boolean") throw shapeError(`${key} is not a boolean`);
  return value;
}

/**
 * A field that may be absent or `null`, or else a whole number.
 *
 * @param object - The object.
 * @param key - The field.
 * @param min - The smallest value accepted (`0` for a count or duration).
 * @returns The number, or `undefined`.
 * @throws `unavailable` for a fraction, a value below `min`, past the
 * integers a double holds exactly, or of another type.
 */
export function optInt(object: JsonObject, key: string, min: number): number | undefined {
  const value = object[key];
  if (value === undefined || value === null) return undefined;
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < min) {
    throw shapeError(`${key} is not a whole number`);
  }
  return value;
}

/**
 * An id Chirp sends as a string or a number.
 *
 * @param value - The id.
 * @returns Its text (a number as JSON writes it).
 */
export function idText(value: unknown): string {
  return typeof value === "string" ? value : (JSON.stringify(value) ?? "null");
}

/**
 * A field that may be absent or `null`, or else a list read item by item.
 *
 * @param object - The object.
 * @param key - The field.
 * @param read - Reads one item; throws when it is not the right shape.
 * @returns The items, or an empty list when absent.
 * @throws `unavailable` for a non-list value, or what `read` throws.
 */
export function optList<T>(object: JsonObject, key: string, read: (item: unknown) => T): T[] {
  const value = object[key];
  if (value === undefined || value === null) return [];
  if (!Array.isArray(value)) throw shapeError(`${key} is not a list`);
  return value.map(read);
}

/** Rust's `White_Space` set (JavaScript's `\\s` adds U+FEFF and leaves out U+0085). */
const WS =
  "\\t\\n\\v\\f\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000";

/** White space at either edge. */
const WS_EDGES = new RegExp(`^[${WS}]+|[${WS}]+$`, "g");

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
 * Text with its edges trimmed, when anything is left.
 *
 * @param text - The input, if any.
 * @returns The trimmed text, or `undefined` when blank or absent.
 */
export function nonBlank(text: string | undefined): string | undefined {
  if (text === undefined) return undefined;
  const trimmed = trim(text);
  return trimmed === "" ? undefined : trimmed;
}

/**
 * Text kept as it is when it holds anything but white space.
 *
 * @param text - The input, if any.
 * @returns The input unchanged, or `undefined` when blank or absent.
 */
export function ifNotBlank(text: string | undefined): string | undefined {
  return text === undefined || trim(text) === "" ? undefined : text;
}
