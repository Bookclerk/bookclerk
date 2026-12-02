/**
 * Reads `plugin.toml` without losing the scalar detail the host keeps.
 *
 * `smol-toml` refuses integers outside the JavaScript safe range in its
 * default mode, keeps only milliseconds of a date-time, and hands `1` and
 * `1.0` over as the same number. The host (Rust `toml`) keeps 64-bit
 * integers, nanoseconds and the integer / float distinction. This module
 * parses with integers as `bigint`, swaps every date-time token for an
 * index-coded stand-in of the same kind before parsing, and puts the
 * original token back, written as the host writes it, afterwards.
 *
 * @module
 */

import { parse as parseToml, TomlDate } from "smol-toml";
import type { Manifest } from "./validate.js";

/**
 * A TOML date, time or date-time, kept as the canonical text the host's
 * formatter writes for it (see {@link canonicalDatetime}).
 */
export class TomlDatetime {
  /**
   * @param text - Canonical token text, for example `1979-05-27T07:32:00.999999999Z`.
   */
  constructor(readonly text: string) {}
}

/** A date-time token: optional date, optional time, optional offset. */
const DATETIME_RE =
  /^(?:(\d{4}-\d{2}-\d{2})(?:[Tt ](\d{2}):(\d{2})(?::(\d{2})(?:\.(\d+))?)?([Zz]|[+-]\d{2}:\d{2})?)?|(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d+))?)?)$/;

/** Most date-time tokens one manifest may hold (the stand-ins code the index in a year). */
const MAX_DATETIMES = 8999;

/**
 * Writes a time of day as Rust's `toml_datetime` does: seconds only when the
 * token had them (or a fraction), and the fraction as nanoseconds with
 * trailing zeros trimmed (`.0` when they are all zero).
 *
 * @param hh - Hours.
 * @param mm - Minutes.
 * @param ss - Seconds, if written.
 * @param frac - Fraction digits, if written.
 * @returns `HH:MM[:SS[.f]]`.
 */
function canonicalTime(hh: string, mm: string, ss?: string, frac?: string): string {
  let out = `${hh}:${mm}`;
  if (ss !== undefined || frac !== undefined) out += `:${ss ?? "00"}`;
  if (frac !== undefined) {
    const nanos = frac.slice(0, 9).padEnd(9, "0").replace(/0+$/, "");
    out += `.${nanos === "" ? "0" : nanos}`;
  }
  return out;
}

/**
 * Writes a date-time token the way the host's formatter does.
 *
 * The date and time are joined with `T`, an offset of `z` is written `Z`, a
 * numeric offset is written with its sign (`-00:00` becomes `+00:00`), and
 * the fraction keeps up to nine digits with trailing zeros trimmed.
 *
 * @param token - A date-time token as it appears in the source.
 * @returns The canonical text.
 * @throws Error if `token` is not a TOML date-time.
 */
export function canonicalDatetime(token: string): string {
  const m = DATETIME_RE.exec(token);
  if (!m) throw new Error(`plugin.toml: not a TOML date-time: ${token}`);
  if (m[7] !== undefined) return canonicalTime(m[7], m[8]!, m[9], m[10]);
  let out = m[1]!;
  if (m[2] !== undefined) out += `T${canonicalTime(m[2], m[3]!, m[4], m[5])}`;
  const offset = m[6];
  if (offset !== undefined) {
    out += offset === "Z" || offset === "z" ? "Z" : offset === "-00:00" ? "+00:00" : offset;
  }
  return out;
}

/**
 * An index-coded stand-in for a date-time token, of the same TOML kind.
 *
 * Dates carry the index in the year (`1000 + index`); a local time carries
 * it in its seconds of the day.
 *
 * @param token - Original token.
 * @param index - Position of the token in the source.
 * @returns Stand-in token text.
 */
function standIn(token: string, index: number): string {
  const m = DATETIME_RE.exec(token);
  if (!m) return token;
  if (m[7] !== undefined) {
    const two = (n: number) => String(n).padStart(2, "0");
    return `${two(Math.floor(index / 3600))}:${two(Math.floor(index / 60) % 60)}:${two(index % 60)}`;
  }
  const year = String(1000 + index);
  if (m[2] === undefined) return `${year}-06-15`;
  return m[6] === undefined ? `${year}-06-15T12:00:00` : `${year}-06-15T12:00:00Z`;
}

/**
 * Index of a stand-in, read back from its parsed value.
 *
 * @param d - A parsed stand-in.
 * @returns The token index.
 */
function standInIndex(d: TomlDate): number {
  if (d.isTime()) return d.getUTCHours() * 3600 + d.getUTCMinutes() * 60 + d.getUTCSeconds();
  return d.getUTCFullYear() - 1000;
}

/** Characters of a bare key or bare value. */
const BARE = /[A-Za-z0-9_:.+-]/;

/**
 * Reads one quoted string starting at `i`.
 *
 * @param text - Source.
 * @param i - Index of the opening quote.
 * @returns Index just past the closing quote (or the end of the text).
 */
function skipString(text: string, i: number): number {
  const q = text[i]!;
  const triple = text.startsWith(q.repeat(3), i);
  const close = triple ? q.repeat(3) : q;
  let j = i + close.length;
  while (j < text.length) {
    if (q === '"' && text[j] === "\\") {
      j += 2;
      continue;
    }
    if (text.startsWith(close, j)) {
      let end = j + close.length;
      // A multi-line string's text may end with up to two of its quotes.
      for (let extra = 0; triple && extra < 2 && text[end] === q; extra += 1) end += 1;
      return end;
    }
    if (!triple && text[j] === "\n") return j;
    j += 1;
  }
  return j;
}

/**
 * Finds every date-time value token and swaps it for an index-coded
 * stand-in of the same kind.
 *
 * Strings, comments, keys and table headers are left alone, so the parse
 * of the result has the same shape as the parse of `text`.
 *
 * @param text - `plugin.toml` source that already parsed.
 * @returns The rewritten source and the original tokens, by index.
 * @throws Error if the source holds more than 8999 date-time values.
 */
export function swapDatetimes(text: string): { text: string; tokens: string[] } {
  const tokens: string[] = [];
  const stack: Array<"array" | "inline"> = [];
  let out = "";
  let i = 0;
  // `key` before `=`, `value` after it; top-level lines start in `key`.
  let mode: "key" | "value" = "key";
  let lineStart = true;
  while (i < text.length) {
    const c = text[i]!;
    if (c === "#") {
      const end = text.indexOf("\n", i);
      const stop = end < 0 ? text.length : end;
      out += text.slice(i, stop);
      i = stop;
      continue;
    }
    if (c === "\n") {
      out += c;
      i += 1;
      if (stack.length === 0) {
        mode = "key";
        lineStart = true;
      }
      continue;
    }
    if (c === " " || c === "\t" || c === "\r") {
      out += c;
      i += 1;
      continue;
    }
    if (c === '"' || c === "'") {
      const end = skipString(text, i);
      out += text.slice(i, end);
      i = end;
      lineStart = false;
      continue;
    }
    if (stack.length === 0 && lineStart && c === "[") {
      // A table header: copy it through, strings and all.
      let j = i;
      while (j < text.length && text[j] !== "\n") {
        if (text[j] === '"' || text[j] === "'") j = skipString(text, j);
        else if (text[j] === "#") break;
        else j += 1;
      }
      out += text.slice(i, j);
      i = j;
      lineStart = false;
      continue;
    }
    lineStart = false;
    if (c === "=") {
      mode = "value";
      out += c;
      i += 1;
      continue;
    }
    if (mode === "value" && c === "[") {
      stack.push("array");
      out += c;
      i += 1;
      continue;
    }
    if (mode === "value" && c === "{") {
      stack.push("inline");
      mode = "key";
      out += c;
      i += 1;
      continue;
    }
    if (c === "]" || c === "}") {
      stack.pop();
      mode = "value";
      out += c;
      i += 1;
      continue;
    }
    if (c === ",") {
      mode = stack[stack.length - 1] === "inline" ? "key" : "value";
      out += c;
      i += 1;
      continue;
    }
    if (BARE.test(c)) {
      let j = i;
      while (j < text.length && BARE.test(text[j]!)) j += 1;
      // A date and a time may be joined by one space.
      if (
        mode === "value" &&
        /^\d{4}-\d{2}-\d{2}$/.test(text.slice(i, j)) &&
        text[j] === " " &&
        /^\d{2}:\d{2}/.test(text.slice(j + 1, j + 6))
      ) {
        j += 1;
        while (j < text.length && BARE.test(text[j]!)) j += 1;
      }
      const token = text.slice(i, j);
      if (mode === "value" && DATETIME_RE.test(token)) {
        if (tokens.length >= MAX_DATETIMES) {
          throw new Error(`plugin.toml: more than ${MAX_DATETIMES} date-time values`);
        }
        out += standIn(token, tokens.length);
        tokens.push(token);
      } else {
        out += token;
      }
      i = j;
      continue;
    }
    out += c;
    i += 1;
  }
  return { text: out, tokens };
}

/**
 * Deep-copies a parsed value, mapping each leaf with `leaf`.
 *
 * @param value - Parsed value.
 * @param leaf - Mapping for non-container values.
 * @returns The copy.
 */
function mapLeaves(value: unknown, leaf: (v: unknown) => unknown): unknown {
  if (Array.isArray(value)) return value.map((item) => mapLeaves(item, leaf));
  if (value !== null && typeof value === "object" && !(value instanceof Date)) {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value)) {
      Object.defineProperty(out, k, {
        value: mapLeaves(v, leaf),
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
    return out;
  }
  return leaf(value);
}

/**
 * Whether a dotted path lies in a free-form value the host keeps as written
 * (`[vars]`, an event consumer's `filter`, a setting's `default`).
 *
 * @param path - Keys and array indexes from the root.
 * @returns `true` inside a free-form value.
 */
function freeForm(path: Array<string | number>): boolean {
  if (path[0] === "vars") return path.length > 1;
  if (path[0] === "events" && path[1] === "consumers" && path[3] === "filter") return true;
  if (path[0] === "settings") {
    // settings[i].default, settings[i].columns[j].default, ...
    for (let k = 1; k + 1 < path.length; k += 1) {
      if (typeof path[k] === "number" && path[k + 1] === "default") return true;
    }
  }
  return false;
}

/**
 * Refuses a float anywhere the host does not keep free-form values: every
 * numeric manifest field is an integer, so the host's parse fails there.
 *
 * @param value - Exact parse (integers are `bigint`, floats are `number`).
 * @param path - Path of `value` from the root.
 * @throws Error naming the first float outside a free-form value.
 */
function refuseFloats(value: unknown, path: Array<string | number>): void {
  if (freeForm(path)) return;
  if (typeof value === "number") {
    const at = path
      .map((p, k) => (typeof p === "number" ? `[${p}]` : k === 0 ? p : `.${p}`))
      .join("");
    throw new Error(`plugin.toml: \`${at}\` must be an integer, not a float`);
  }
  if (Array.isArray(value)) {
    value.forEach((item, k) => refuseFloats(item, [...path, k]));
  } else if (value !== null && typeof value === "object" && !(value instanceof Date)) {
    for (const [k, v] of Object.entries(value)) refuseFloats(v, [...path, k]);
  }
}

/** The two reads of one manifest {@link readManifestText} returns. */
export interface ManifestReads {
  /**
   * What `validateManifest` reads: integers as numbers (64-bit values lose
   * precision only here) and date-times as `TomlDate` stand-ins of the
   * right kind.
   */
  view: Manifest;
  /**
   * What `formatManifest` writes, with `{ integersAsBigInt: true }`:
   * integers as `bigint`, floats as numbers, date-times as
   * {@link TomlDatetime} with their full precision.
   */
  exact: Manifest;
}

/**
 * Parses `plugin.toml` text the way the host does.
 *
 * Syntax errors come from parsing the source as written, so their line and
 * column point into it. A float in a field the host reads as an integer is
 * refused next, as the host's parse refuses it before any manifest rule.
 *
 * @param text - `plugin.toml` source.
 * @returns The validator's view and the formatter's exact read.
 * @throws Error on a TOML syntax error or a float in an integer field.
 *
 * @example
 * ```ts
 * const { view, exact } = readManifestText(fs.readFileSync("plugin.toml", "utf8"));
 * validateManifest(view);
 * const text = formatManifest(exact, { integersAsBigInt: true });
 * ```
 */
export function readManifestText(text: string): ManifestReads {
  parseToml(text, { integersAsBigInt: true });
  const swapped = swapDatetimes(text);
  const raw = parseToml(swapped.text, { integersAsBigInt: true });
  refuseFloats(raw, []);
  const exact = mapLeaves(raw, (v) => {
    if (v instanceof TomlDate) {
      const token = swapped.tokens[standInIndex(v)];
      if (token === undefined) throw new Error("plugin.toml: lost a date-time value");
      return new TomlDatetime(canonicalDatetime(token));
    }
    return v;
  }) as Manifest;
  const view = mapLeaves(raw, (v) => (typeof v === "bigint" ? Number(v) : v)) as Manifest;
  return { view, exact };
}
