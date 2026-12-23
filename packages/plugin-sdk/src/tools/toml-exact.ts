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

/**
 * Most date-time tokens one manifest may hold: a date stand-in codes its
 * index as days after 1000-01-01, which stays inside year 9999.
 */
const MAX_DATETIMES = 3_000_000;

/** 1000-01-01 in milliseconds since the epoch: day 0 of a date stand-in. */
const STAND_IN_EPOCH = Date.UTC(1000, 0, 1);

/** Milliseconds in a day. */
const DAY_MS = 86_400_000;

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
 * Checks a date-time token's fields the way the host's date parser does.
 *
 * `smol-toml` builds dates with JavaScript `Date`, which rolls an
 * impossible day forward (`2023-02-29` becomes March 1), so the original
 * token is checked here before it is swapped for a stand-in.
 *
 * @param token - A token that matched {@link DATETIME_RE}.
 * @throws Error naming the token when a field is out of range.
 */
function checkDatetimeFields(token: string): void {
  const m = DATETIME_RE.exec(token);
  if (!m) return;
  const bad = (what: string) =>
    new Error(`plugin.toml: invalid date-time \`${token}\`: ${what} out of range`);
  if (m[1] !== undefined) {
    const [y, mo, d] = m[1].split("-").map(Number) as [number, number, number];
    if (mo < 1 || mo > 12) throw bad("month");
    const leap = (y % 4 === 0 && y % 100 !== 0) || y % 400 === 0;
    const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][mo - 1]!;
    if (d < 1 || d > days) throw bad("day");
  }
  const hh = m[2] ?? m[7];
  const mm = m[3] ?? m[8];
  const ss = m[4] ?? m[9];
  if (hh !== undefined && Number(hh) > 23) throw bad("hour");
  if (mm !== undefined && Number(mm) > 59) throw bad("minute");
  if (ss !== undefined && Number(ss) > 60) throw bad("second");
  const offset = m[6];
  if (offset !== undefined && offset.length === 6) {
    if (Number(offset.slice(1, 3)) > 23) throw bad("offset hour");
    if (Number(offset.slice(4, 6)) > 59) throw bad("offset minute");
  }
}

/**
 * An index-coded stand-in for a date-time token, of the same TOML kind.
 *
 * Dates carry the index as days after 1000-01-01; a local time carries it
 * as milliseconds of the day.
 *
 * @param token - Original token.
 * @param index - Position of the token in the source.
 * @returns Stand-in token text.
 */
function standIn(token: string, index: number): string {
  const m = DATETIME_RE.exec(token);
  if (!m) return token;
  const two = (n: number) => String(n).padStart(2, "0");
  if (m[7] !== undefined) {
    const secs = Math.floor(index / 1000);
    const ms = String(index % 1000).padStart(3, "0");
    return `${two(Math.floor(secs / 3600))}:${two(Math.floor(secs / 60) % 60)}:${two(secs % 60)}.${ms}`;
  }
  const d = new Date(STAND_IN_EPOCH + index * DAY_MS);
  const date = `${d.getUTCFullYear()}-${two(d.getUTCMonth() + 1)}-${two(d.getUTCDate())}`;
  if (m[2] === undefined) return date;
  return m[6] === undefined ? `${date}T12:00:00` : `${date}T12:00:00Z`;
}

/**
 * Index of a stand-in, read back from its parsed value.
 *
 * @param d - A parsed stand-in.
 * @returns The token index.
 */
function standInIndex(d: TomlDate): number {
  if (d.isTime()) {
    return (
      (d.getUTCHours() * 3600 + d.getUTCMinutes() * 60 + d.getUTCSeconds()) * 1000 +
      d.getUTCMilliseconds()
    );
  }
  const day = Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate());
  return Math.round((day - STAND_IN_EPOCH) / DAY_MS);
}

/**
 * The TOML kind of a date-time token or parsed value, as
 * `date|time|local` flags.
 *
 * @param token - Token text.
 * @returns The kind key.
 */
function tokenKind(token: string): string {
  const m = DATETIME_RE.exec(token);
  if (!m) return "";
  if (m[7] !== undefined) return "false|true|true";
  if (m[2] === undefined) return "true|false|true";
  return `false|false|${m[6] === undefined}`;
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
        checkDatetimeFields(token);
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
    // smol-toml's tables have no prototype; keep it that way, so a table
    // where a string belongs never coerces to "[object Object]".
    const out = (Object.getPrototypeOf(value) === null ? Object.create(null) : {}) as Record<
      string,
      unknown
    >;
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

/** The host's Rust type for an integer manifest field. */
type IntegerType = "u16" | "u32" | "i64";

/** Inclusive bounds of each {@link IntegerType}. */
const INTEGER_RANGES: Record<IntegerType, readonly [bigint, bigint]> = {
  u16: [0n, 65535n],
  u32: [0n, 4294967295n],
  i64: [-(2n ** 63n), 2n ** 63n - 1n],
};

/**
 * Manifest fields the host reads as integers, as dotted patterns where `*`
 * stands for any array index or table key. A float here fails the host's
 * parse; a float anywhere else is either free-form data the host keeps
 * (`[vars]`, an event `filter`, a setting `default`), a key the host
 * ignores, or a type error the validator reports. An integer here must fit
 * the field's Rust type, or the host's parse fails.
 */
const INTEGER_FIELDS: ReadonlyArray<readonly [ReadonlyArray<string>, IntegerType]> = (
  [
    ["api_version", "u32"],
    ["capabilities.network.tcp.*.ports.*", "u16"],
    ["kv_namespaces.*.max_value_bytes", "u32"],
    ["kv_namespaces.*.max_keys", "u32"],
    ["events.consumers.*.schema_versions.*", "u32"],
    ["events.consumers.*.max_retries", "u32"],
    ["events.consumers.*.message_retention_period", "u32"],
    ["queues.consumers.*.max_batch_size", "u32"],
    ["queues.consumers.*.max_batch_timeout", "u32"],
    ["queues.consumers.*.max_retries", "u32"],
    ["queues.consumers.*.retry_delay", "u32"],
    ["queues.consumers.*.max_concurrency", "u32"],
    ["queues.consumers.*.message_retention_period", "u32"],
    ["workerd.limits.cpu_ms", "u32"],
    ["workerd.limits.subrequests", "u32"],
    ["webhooks.*.max_body_bytes", "u32"],
    ["webhooks.*.rate_per_minute", "u32"],
    ["webhooks.*.retention_secs", "u32"],
    ["webhooks.*.response_timeout_ms", "u32"],
    ["webhooks.*.signature.timestamp_tolerance_secs", "u32"],
    ["acquire.downloads_per_day", "i64"],
    ["acquire.min_gap_seconds", "i64"],
    ["acquire.cooldown_seconds", "i64"],
    ["settings.*.default_port", "u16"],
    ["settings.*.columns.*.default_port", "u16"],
  ] as const
).map(([pattern, type]) => [pattern.split("."), type] as const);

/** Smallest signed 64-bit integer. */
const I64_MIN = -(2n ** 63n);
/** Largest signed 64-bit integer. */
const I64_MAX = 2n ** 63n - 1n;
/** Largest unsigned 64-bit integer (a JSON value may hold up to this). */
const U64_MAX = 2n ** 64n - 1n;

/**
 * How the host stores the value at a path: `"toml"` inside `[vars]` (a TOML
 * value, signed 64-bit integers), `"json"` inside an event consumer's
 * `filter` or a setting's `default` (a JSON value, integers from the signed
 * 64-bit minimum to the unsigned 64-bit maximum), otherwise `null`.
 *
 * @param path - Keys and array indexes from the root.
 * @returns The free-form zone, or `null` outside one.
 */
function freeFormZone(path: ReadonlyArray<string | number>): "toml" | "json" | null {
  if (path[0] === "vars") return path.length > 1 ? "toml" : null;
  if (path[0] === "events" && path[1] === "consumers" && path[3] === "filter") return "json";
  if (path[0] === "settings") {
    // settings[i].default, settings[i].columns[j].default, ...
    for (let k = 1; k + 1 < path.length; k += 1) {
      if (typeof path[k] === "number" && path[k + 1] === "default") return "json";
    }
  }
  return null;
}

/**
 * The host's integer type for `path`, if it is one of {@link INTEGER_FIELDS}.
 *
 * @param path - Keys and array indexes from the root.
 * @returns The field's type, or `null` for any other path.
 */
function integerField(path: ReadonlyArray<string | number>): IntegerType | null {
  const hit = INTEGER_FIELDS.find(
    ([pattern]) =>
      pattern.length === path.length &&
      pattern.every((part, k) => part === "*" || part === String(path[k])),
  );
  return hit ? hit[1] : null;
}

/**
 * Writes a path the way manifest errors name it (`settings[0].default`).
 *
 * @param path - Keys and array indexes from the root.
 * @returns Dotted text.
 */
function pathText(path: ReadonlyArray<string | number>): string {
  return path.map((p, k) => (typeof p === "number" ? `[${p}]` : k === 0 ? p : `.${p}`)).join("");
}

/**
 * Refuses the numbers the host's parse refuses: a float in a field it reads
 * as an integer, an integer outside that field's Rust type, and an integer
 * outside the range a free-form value can hold.
 *
 * @param value - Exact parse (integers are `bigint`, floats are `number`).
 * @param path - Path of `value` from the root.
 * @throws Error naming the first such number.
 */
function refuseNumbers(value: unknown, path: Array<string | number>): void {
  if (typeof value === "number") {
    if (integerField(path) !== null) {
      throw new Error(`plugin.toml: \`${pathText(path)}\` must be an integer, not a float`);
    }
    return;
  }
  if (typeof value === "bigint") {
    const type = integerField(path);
    if (type !== null) {
      const [lo, hi] = INTEGER_RANGES[type];
      if (value < lo || value > hi) {
        throw new Error(`plugin.toml: \`${pathText(path)}\` must be between ${lo} and ${hi}`);
      }
      return;
    }
    const zone = freeFormZone(path);
    if (zone === "toml" && (value < I64_MIN || value > I64_MAX)) {
      throw new Error(
        `plugin.toml: \`${pathText(path)}\` is outside the signed 64-bit integer range`,
      );
    }
    if (zone === "json" && (value < I64_MIN || value > U64_MAX)) {
      throw new Error(`plugin.toml: \`${pathText(path)}\` is outside the 64-bit integer range`);
    }
    return;
  }
  if (Array.isArray(value)) {
    value.forEach((item, k) => refuseNumbers(item, [...path, k]));
  } else if (value !== null && typeof value === "object" && !(value instanceof Date)) {
    for (const [k, v] of Object.entries(value)) refuseNumbers(v, [...path, k]);
  }
}

/**
 * A float inside a setting's `default`, kept apart from numbers in the
 * validator's view: `1.0` and `1` read as the same JavaScript number, but
 * the host refuses a float as an integer setting's default.
 */
export class TomlFloat {
  /**
   * @param value - The float as parsed.
   */
  constructor(readonly value: number) {}

  /**
   * Serializes as the plain number.
   *
   * @returns {@link TomlFloat.value}.
   */
  toJSON(): number {
    return this.value;
  }
}

/**
 * Builds the validator's view: integers become numbers, except a setting
 * default past the safe range, which stays a `bigint`; floats inside a
 * setting's `default` become {@link TomlFloat} so no integer rule accepts
 * them.
 *
 * @param value - Exact parse.
 * @param path - Path of `value` from the root.
 * @returns The view of `value`.
 */
function viewOf(value: unknown, path: Array<string | number>): unknown {
  if (typeof value === "bigint") {
    // A setting default past the safe range stays a bigint, so the
    // validator can hold an integer setting to the host's signed 64 bits.
    const keep =
      path[0] === "settings" &&
      freeFormZone(path) === "json" &&
      !Number.isSafeInteger(Number(value));
    return keep ? value : Number(value);
  }
  if (typeof value === "number") {
    return path[0] === "settings" && freeFormZone(path) === "json" ? new TomlFloat(value) : value;
  }
  if (Array.isArray(value)) return value.map((item, k) => viewOf(item, [...path, k]));
  if (value !== null && typeof value === "object" && !(value instanceof Date)) {
    const out = (Object.getPrototypeOf(value) === null ? Object.create(null) : {}) as Record<
      string,
      unknown
    >;
    for (const [k, v] of Object.entries(value)) {
      Object.defineProperty(out, k, {
        value: viewOf(v, [...path, k]),
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
    return out;
  }
  return value;
}

/** The two reads of one manifest {@link readManifestText} returns. */
export interface ManifestReads {
  /**
   * What `validateManifest` reads: integers as numbers (64-bit values lose
   * precision only here; a setting default past the safe range stays a
   * `bigint`), floats inside a setting's `default` as
   * {@link TomlFloat}, and date-times as `TomlDate` stand-ins of the right
   * kind.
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
 * column point into it. What else the host's parse refuses, before any
 * manifest rule, is refused next: an impossible calendar date or time, a
 * float in a field the host reads as an integer, and an integer outside
 * the range a free-form value (`[vars]`, an event `filter`, a setting
 * `default`) can hold.
 *
 * @param text - `plugin.toml` source.
 * @returns The validator's view and the formatter's exact read.
 * @throws Error on a TOML syntax error, an impossible date-time, a float in
 *   an integer field or an out-of-range integer.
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
  refuseNumbers(raw, []);
  // Each stand-in maps back to the one token it replaced, of the same kind.
  // A date the scanner did not replace (smol-toml reads some malformed
  // dates the host refuses) cannot claim a token by its year alone.
  const restored = new Set<number>();
  const exact = mapLeaves(raw, (v) => {
    if (v instanceof TomlDate) {
      const index = standInIndex(v);
      const token = swapped.tokens[index];
      const kind = [v.isDate(), v.isTime(), v.isLocal()].join("|");
      if (token === undefined || restored.has(index) || tokenKind(token) !== kind) {
        throw new Error("plugin.toml: a date-time value is not one the host reads");
      }
      restored.add(index);
      return new TomlDatetime(canonicalDatetime(token));
    }
    return v;
  }) as Manifest;
  const view = viewOf(raw, []) as Manifest;
  return { view, exact };
}
