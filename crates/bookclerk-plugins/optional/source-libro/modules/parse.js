/**
 * Readers for the JSON Libro.fm's app API answers with. Libro.fm is
 * untrusted: envelopes must have the documented shape, and each row is read
 * on its own, so one row of the wrong shape is skipped instead of failing
 * the page.
 */
import { PluginError } from "@bookclerk/plugin-sdk/workerd";
/**
 * The error for an answer that is not the shape Libro.fm documents.
 *
 * @param what - What was wrong, for the operator.
 * @returns An `unavailable` error, so the host retries later.
 */
export function shapeError(what) {
    return new PluginError("unavailable", `libro answer: ${what}`);
}
/**
 * `value` as an object.
 *
 * @param value - Any JSON value.
 * @returns The object, or `undefined` for anything else (`null` included).
 */
export function asObject(value) {
    return typeof value === "object" && value !== null && !Array.isArray(value)
        ? value
        : undefined;
}
/**
 * The value at a path of object keys.
 *
 * @param value - Where to start.
 * @param keys - Keys to follow, in order.
 * @returns The value there, or `undefined` when a step is missing or not an object.
 */
export function pointer(value, ...keys) {
    let at = value;
    for (const key of keys) {
        const object = asObject(at);
        if (object === undefined)
            return undefined;
        at = object[key];
    }
    return at;
}
/**
 * Parses JSON text.
 *
 * @param text - The body.
 * @param what - What the body is, for the error.
 * @returns The parsed value.
 * @throws `unavailable` when the text is not JSON.
 */
export function parseJson(text, what) {
    try {
        return JSON.parse(text);
    }
    catch (err) {
        throw shapeError(`${what} is not JSON: ${err instanceof Error ? err.message : String(err)}`);
    }
}
/**
 * A list field of an envelope: absent is no rows.
 *
 * @param object - The envelope.
 * @param key - The field.
 * @returns The rows.
 * @throws `unavailable` when the field is present and not a list.
 */
export function rows(object, key) {
    const value = object[key];
    if (value === undefined)
        return [];
    if (!Array.isArray(value))
        throw shapeError(`${key} is not a list`);
    return value;
}
/** Rust's `White_Space` set (JavaScript's `\\s` adds U+FEFF and leaves out U+0085). */
const WS = "\\t\\n\\v\\f\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000";
/** White space at either edge. */
const WS_EDGES = new RegExp(`^[${WS}]+|[${WS}]+$`, "g");
/**
 * Leading and trailing white space removed, the way the Rust storefronts trim.
 *
 * @param text - The input.
 * @returns The trimmed text.
 */
export function trim(text) {
    return text.replace(WS_EDGES, "");
}
/**
 * A string value with its edges trimmed, when anything is left.
 *
 * @param value - Any JSON value.
 * @returns The trimmed text, or `undefined` for a blank string or another type.
 */
export function text(value) {
    if (typeof value !== "string")
        return undefined;
    const trimmed = trim(value);
    return trimmed === "" ? undefined : trimmed;
}
/**
 * The first of several fields that is present (not `undefined`).
 *
 * @param object - The object.
 * @param keys - Fields in order of preference.
 * @returns The first present value.
 */
export function firstField(object, ...keys) {
    for (const key of keys) {
        if (object[key] !== undefined)
            return object[key];
    }
    return undefined;
}
/**
 * A whole number JSON wrote as an integer, as its digits.
 *
 * @param value - Any JSON value.
 * @returns The digits, or `undefined` for a fraction, a number past the
 *   integers a double holds exactly (its digits would not be the ones the
 *   store sent), or another type.
 */
export function integerText(value) {
    return typeof value === "number" && Number.isSafeInteger(value) ? String(value) : undefined;
}
/**
 * A scheme-relative URL (`//covers.libro.fm/…`, as the app API sends
 * covers) made absolute over HTTPS; other values pass through.
 *
 * @param raw - The URL.
 * @returns The absolute URL.
 */
export function absoluteUrl(raw) {
    return raw.startsWith("//") ? `https:${raw}` : raw;
}
