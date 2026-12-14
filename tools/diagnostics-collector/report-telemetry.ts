/**
 * The `telemetry` section of a report: per-minute totals of the units of
 * work the client finished in its last 15 minutes (web requests, jobs, event
 * deliveries, scheduled passes and plugin calls), and the failed and
 * slowest of them with their trace ids. The client builds it in
 * `crates/bookclerk-config/src/report_telemetry.rs`.
 *
 * Sans-IO, so the fuzz test (`report-telemetry.fuzz.test.ts`) drives the
 * same code `/submit` does. {@link telemetryRefusal} checks the section as
 * it arrives; {@link telemetryOf} reads it back from storage for the
 * dashboard and triage, which treat stored reports as untrusted too.
 */

import { isObject, isSafeInteger, type JsonObject } from "./json.ts";

/** Most minute rows a section may hold (the client sends at most 15). */
export const MAX_TELEMETRY_MINUTES = 16;

/** Most series one minute row may hold (the client sends at most 96). */
export const MAX_TELEMETRY_SERIES = 128;

/** Most units in `failed` or in `slowest` (the client sends 30 and 20). */
export const MAX_TELEMETRY_UNITS = 64;

/** Longest `kind` or `outcome`, in UTF-16 units. */
export const MAX_TELEMETRY_NAME = 32;

/** Longest `plugin` or `op`, in UTF-16 units (the client cuts at 160 characters). */
export const MAX_TELEMETRY_LABEL = 400;

/**
 * Longest section, in UTF-16 units of its JSON (the client sends at most
 * 64 KiB), so it cannot crowd a report's events out of the MCP reply.
 */
export const MAX_TELEMETRY_CHARS = 128 * 1024;

/** Longest `interval_ms`: one hour. */
const MAX_INTERVAL_MS = 3_600_000;

/**
 * Largest count or duration: 2^48, so summing one series over at most
 * {@link MAX_TELEMETRY_MINUTES} minutes stays an exact integer.
 */
export const MAX_TELEMETRY_VALUE = 2 ** 48;

/** Latest instant a date can show (ECMAScript's limit), Unix ms. */
export const MAX_TELEMETRY_TIME = 8.64e15;

/** Totals of one series in one minute. */
export type TelemetrySeries = {
  /** What kind of unit (`request`, `job`, `event`, `scheduled`, `plugin_call`). */
  kind: string;
  /** How they ended (`ok`, `exception`, `canceled`, `exceededDeadline`). */
  outcome: string;
  /** The plugin key, when the units have one. */
  plugin?: string;
  /** What ran: `METHOD /route`, a plugin method, a job kind or a service. */
  op?: string;
  /** HTTP status of web requests. */
  status?: number;
  /** Units in the series, at least 1. */
  count: number;
  /** Their summed duration, ms. */
  total_ms: number;
  /** The longest, ms. */
  max_ms: number;
  /** Median, ms (bucket upper bound). */
  p50_ms: number;
  /** 95th percentile, ms (bucket upper bound). */
  p95_ms: number;
};

/** One minute row. */
export type TelemetryMinute = {
  /** Start of the minute, Unix ms. */
  start_unix_ms: number;
  /** Its series, most units first. */
  series: TelemetrySeries[];
  /** Units in no series because the minute had too many. */
  overflow?: number;
};

/** One unit of work. */
export type TelemetryUnit = {
  /** When it ended, Unix ms. */
  end_unix_ms: number;
  /** What kind of unit. */
  kind: string;
  /** How it ended. */
  outcome: string;
  /** The plugin key, when it has one. */
  plugin?: string;
  /** What ran. */
  op?: string;
  /** HTTP status of a web request. */
  status?: number;
  /** How long it took, ms. */
  duration_ms: number;
  /** 32 lower-case hex digits. */
  trace_id: string;
  /** 16 lower-case hex digits. */
  span_id: string;
};

/** A checked section. */
export type Telemetry = {
  /** Milliseconds one minute row covers. */
  interval_ms: number;
  /** Minute rows, oldest first. */
  minutes: TelemetryMinute[];
  /** Units that did not end `ok`, newest first. */
  failed: TelemetryUnit[];
  /** The slowest units, slowest first. */
  slowest: TelemetryUnit[];
  /** Whether failed or slowest rows were left out to fit the client's budget. */
  trimmed?: boolean;
};

/**
 * Whether a value is a count or a duration.
 *
 * @param v - Any value.
 * @returns True for whole numbers 0 through {@link MAX_TELEMETRY_VALUE}.
 */
function count(v: unknown): v is number {
  return isSafeInteger(v) && v >= 0 && v <= MAX_TELEMETRY_VALUE;
}

/**
 * Whether a value is an instant a date can show.
 *
 * @param v - Any value.
 * @returns True for whole numbers 0 through {@link MAX_TELEMETRY_TIME}.
 */
function instant(v: unknown): v is number {
  return isSafeInteger(v) && v >= 0 && v <= MAX_TELEMETRY_TIME;
}

/**
 * Why an optional short string field is wrong, or null when it is absent
 * or fine.
 *
 * @param v - The field.
 * @param max - Longest allowed length.
 * @returns A reason, or null.
 */
function optionalLabel(v: unknown, max: number): string | null {
  return v === undefined || (typeof v === "string" && v.length <= max) ? null : "label";
}

/**
 * Why the fields a series and a unit share are wrong, or null.
 *
 * @param o - The row.
 * @returns A reason, or null.
 */
function dimensionsRefusal(o: JsonObject): string | null {
  for (const key of ["kind", "outcome"]) {
    const v = o[key];
    if (typeof v !== "string" || v.length === 0 || v.length > MAX_TELEMETRY_NAME) return key;
  }
  if (optionalLabel(o.plugin, MAX_TELEMETRY_LABEL) !== null) return "plugin";
  if (optionalLabel(o.op, MAX_TELEMETRY_LABEL) !== null) return "op";
  if (o.status !== undefined && !(isSafeInteger(o.status) && o.status >= 100 && o.status <= 599)) {
    return "status";
  }
  return null;
}

/**
 * The text that names a series by its dimensions.
 *
 * @param s - A series row whose dimensions were checked.
 * @returns Equal text for rows of the same series.
 */
function seriesKey(s: TelemetrySeries): string {
  return JSON.stringify([s.kind, s.outcome, s.plugin ?? null, s.op ?? null, s.status ?? null]);
}

/**
 * Why one series row is wrong, or null.
 *
 * @param s - The row.
 * @returns A reason, or null.
 */
function seriesRefusal(s: unknown): string | null {
  if (!isObject(s)) return "series";
  const dims = dimensionsRefusal(s);
  if (dims !== null) return dims;
  if (!count(s.count) || s.count === 0) return "count";
  for (const key of ["total_ms", "max_ms", "p50_ms", "p95_ms"]) {
    if (!count(s[key])) return key;
  }
  // A summary that contradicts itself (a p95 past the longest unit) would
  // show work slower than it was.
  const { p50_ms, p95_ms, max_ms, total_ms } = s as {
    p50_ms: number;
    p95_ms: number;
    max_ms: number;
    total_ms: number;
  };
  if (!(p50_ms <= p95_ms && p95_ms <= max_ms && max_ms <= total_ms)) return "durations";
  return null;
}

/**
 * Why one unit row is wrong, or null.
 *
 * @param u - The row.
 * @returns A reason, or null.
 */
function unitRefusal(u: unknown): string | null {
  if (!isObject(u)) return "unit";
  const dims = dimensionsRefusal(u);
  if (dims !== null) return dims;
  if (!instant(u.end_unix_ms)) return "end_unix_ms";
  if (!count(u.duration_ms)) return "duration_ms";
  if (typeof u.trace_id !== "string" || !/^[0-9a-f]{32}$/.test(u.trace_id)) return "trace_id";
  if (typeof u.span_id !== "string" || !/^[0-9a-f]{16}$/.test(u.span_id)) return "span_id";
  return null;
}

/**
 * Why a report's `telemetry` value is refused, or null when it is a
 * section. Fields beyond those named here are allowed and kept, so a newer
 * client's additions do not cost the report.
 *
 * @param t - The value under `telemetry` (untrusted).
 * @returns A short reason, or null.
 */
export function telemetryRefusal(t: unknown): string | null {
  if (!isObject(t)) return "not an object";
  if (!count(t.interval_ms) || t.interval_ms === 0 || t.interval_ms > MAX_INTERVAL_MS) {
    return "interval_ms";
  }
  const interval = t.interval_ms;
  if (!Array.isArray(t.minutes) || t.minutes.length > MAX_TELEMETRY_MINUTES) return "minutes";
  let nextStart = 0;
  for (const m of t.minutes as unknown[]) {
    if (!isObject(m)) return "minute";
    // Oldest first and never overlapping (each starts at or after the one
    // before it ends), and the minute's end must be a date too.
    if (
      !instant(m.start_unix_ms) ||
      m.start_unix_ms + interval > MAX_TELEMETRY_TIME ||
      m.start_unix_ms < nextStart
    ) {
      return "start_unix_ms";
    }
    nextStart = m.start_unix_ms + interval;
    if (m.overflow !== undefined && !count(m.overflow)) return "overflow";
    if (!Array.isArray(m.series) || m.series.length > MAX_TELEMETRY_SERIES) return "series";
    // One row per series in a minute, so a series sums at most one row
    // from each minute and its window total stays exact.
    const seen = new Set<string>();
    for (const s of m.series as unknown[]) {
      const why = seriesRefusal(s);
      if (why !== null) return why;
      const key = seriesKey(s as TelemetrySeries);
      if (seen.has(key)) return "series repeated";
      seen.add(key);
    }
  }
  // Failed units newest first, the slowest slowest first: readers take
  // the first rows.
  for (const [key, order] of [
    ["failed", "end_unix_ms"],
    ["slowest", "duration_ms"],
  ] as const) {
    const list = t[key];
    if (!Array.isArray(list) || list.length > MAX_TELEMETRY_UNITS) return key;
    let previous = Infinity;
    for (const u of list as unknown[]) {
      const why = unitRefusal(u);
      if (why !== null) return why;
      if (key === "failed" && (u as JsonObject).outcome === "ok") return "failed outcome";
      const v = (u as JsonObject)[order] as number;
      if (v > previous) return `${key} order`;
      previous = v;
    }
  }
  if (t.trimmed !== undefined && typeof t.trimmed !== "boolean") return "trimmed";
  // Checked last: the shape bounds above keep the serialization small, but
  // fields beyond them are not bounded, so a value too deep to serialize
  // is refused rather than thrown.
  let chars: number;
  try {
    chars = JSON.stringify(t).length;
  } catch {
    return "not serializable";
  }
  if (chars > MAX_TELEMETRY_CHARS) return "too large";
  return null;
}

/**
 * A stored report's section, checked again, or null when it has none or
 * it is malformed.
 *
 * @param payload - The stored report body (untrusted).
 * @returns The section, or null.
 */
export function telemetryOf(payload: JsonObject): Telemetry | null {
  const t = payload.telemetry;
  if (t === undefined || telemetryRefusal(t) !== null) return null;
  return t as Telemetry;
}

/** One series totalled over the whole window. */
export type WindowSeries = Omit<TelemetrySeries, "p50_ms" | "p95_ms"> & {
  /** The worst minute's 95th percentile, ms. */
  worst_p95_ms: number;
  /** Minutes the series had units in. */
  minutes: number;
};

/**
 * Totals each series over every minute of the section.
 *
 * @param t - A checked section.
 * @param limit - Most series returned.
 * @returns Series with the most summed time first (then the most units).
 */
export function windowSeries(t: Telemetry, limit: number): WindowSeries[] {
  const byKey = new Map<string, WindowSeries>();
  for (const m of t.minutes) {
    for (const s of m.series) {
      const key = seriesKey(s);
      const row = byKey.get(key);
      if (row === undefined) {
        const fresh: WindowSeries = {
          kind: s.kind,
          outcome: s.outcome,
          count: s.count,
          total_ms: s.total_ms,
          max_ms: s.max_ms,
          worst_p95_ms: s.p95_ms,
          minutes: 1,
        };
        if (s.plugin !== undefined) fresh.plugin = s.plugin;
        if (s.op !== undefined) fresh.op = s.op;
        if (s.status !== undefined) fresh.status = s.status;
        byKey.set(key, fresh);
      } else {
        row.count += s.count;
        row.total_ms += s.total_ms;
        row.max_ms = Math.max(row.max_ms, s.max_ms);
        row.worst_p95_ms = Math.max(row.worst_p95_ms, s.p95_ms);
        row.minutes += 1;
      }
    }
  }
  return [...byKey.values()]
    .sort((a, b) => b.total_ms - a.total_ms || b.count - a.count)
    .slice(0, Math.max(0, limit));
}

/** Longest operation name the triage model sees. */
const TRIAGE_OP_CHARS = 200;

/** A unit as the triage model sees it. */
export type TriageUnit = {
  /** What kind of unit. */
  kind: string;
  /** How it ended. */
  outcome: string;
  /** The plugin key, when it has one. */
  plugin?: string;
  /** What ran, cut to 200 characters. */
  op?: string;
  /** HTTP status of a web request. */
  status?: number;
  /** How long it took, ms. */
  duration_ms: number;
};

/** The section as the triage model sees it (what `triage-and-file.sh` builds too). */
export type TriageTelemetry = {
  /** The ten series with the most summed time. */
  busiest: Omit<WindowSeries, "minutes">[];
  /** The ten newest failed units. */
  failed: TriageUnit[];
  /** The five slowest units. */
  slowest: TriageUnit[];
};

/**
 * The section cut down for the triage prompt.
 *
 * @param t - A checked section.
 * @returns The busiest series, the newest failed units and the slowest.
 */
export function triageTelemetry(t: Telemetry): TriageTelemetry {
  // Cut by code point, as jq's string slices do.
  const cut = (v: string): string => Array.from(v).slice(0, TRIAGE_OP_CHARS).join("");
  const unit = (u: TelemetryUnit): TriageUnit => {
    const out: TriageUnit = { kind: u.kind, outcome: u.outcome, duration_ms: u.duration_ms };
    if (u.plugin !== undefined) out.plugin = u.plugin;
    if (u.op !== undefined) out.op = cut(u.op);
    if (u.status !== undefined) out.status = u.status;
    return out;
  };
  return {
    busiest: windowSeries(t, 10).map(({ minutes: _minutes, ...rest }) =>
      rest.op === undefined ? rest : { ...rest, op: cut(rest.op) },
    ),
    failed: t.failed.slice(0, 10).map(unit),
    slowest: t.slowest.slice(0, 5).map(unit),
  };
}
