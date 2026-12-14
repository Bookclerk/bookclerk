// Oracle for the report `telemetry` section, written without
// report-telemetry.ts's own checks; shared by the section's fuzz test and
// the /submit fuzz test.

import {
  MAX_TELEMETRY_CHARS,
  MAX_TELEMETRY_LABEL,
  MAX_TELEMETRY_MINUTES,
  MAX_TELEMETRY_NAME,
  MAX_TELEMETRY_SERIES,
  MAX_TELEMETRY_TIME,
  MAX_TELEMETRY_UNITS,
  MAX_TELEMETRY_VALUE,
} from "../report-telemetry.ts";

/**
 * Whether a value is a whole number from 0 to 2^53 − 1.
 *
 * @param v - Candidate.
 * @returns True when it is one.
 */
function whole(v: unknown): boolean {
  return typeof v === "number" && Number.isInteger(v) && v >= 0 && v <= 2 ** 53 - 1;
}

/**
 * Whether a value is a count or duration the section allows.
 *
 * @param v - Candidate.
 * @returns True for whole numbers up to the value cap.
 */
function amount(v: unknown): boolean {
  return whole(v) && (v as number) <= MAX_TELEMETRY_VALUE;
}

/**
 * Whether a value is a time the section allows.
 *
 * @param v - Candidate.
 * @returns True for whole numbers up to the date limit.
 */
function time(v: unknown): boolean {
  return whole(v) && (v as number) <= MAX_TELEMETRY_TIME;
}

/**
 * Whether a value is a string of `min` to `max` UTF-16 units.
 *
 * @param v - Candidate.
 * @param min - Shortest allowed.
 * @param max - Longest allowed.
 * @returns True when it is one.
 */
function text(v: unknown, min: number, max: number): boolean {
  return typeof v === "string" && v.length >= min && v.length <= max;
}

/**
 * Whether a value is a string of exactly `n` lower-case hex digits.
 *
 * @param v - Candidate.
 * @param n - Digits.
 * @returns True when it is one.
 */
function hexOf(v: unknown, n: number): boolean {
  if (typeof v !== "string" || v.length !== n) return false;
  for (const c of v) if (!"0123456789abcdef".includes(c)) return false;
  return true;
}

/**
 * Oracle for the fields a series and a unit share.
 *
 * @param o - The row.
 * @returns True when they are fine.
 */
function dimsOk(o: Record<string, unknown>): boolean {
  if (!text(o["kind"], 1, MAX_TELEMETRY_NAME) || !text(o["outcome"], 1, MAX_TELEMETRY_NAME)) {
    return false;
  }
  for (const k of ["plugin", "op"]) {
    if (o[k] !== undefined && !text(o[k], 0, MAX_TELEMETRY_LABEL)) return false;
  }
  const status = o["status"];
  return (
    status === undefined ||
    (whole(status) && (status as number) >= 100 && (status as number) <= 599)
  );
}

/**
 * Whether a value is a plain object.
 *
 * @param v - Candidate.
 * @returns True when it is one.
 */
function plain(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === "object" && !Array.isArray(v);
}

/**
 * Oracle: whether a parsed value is a section.
 *
 * @param t - Parsed JSON.
 * @returns True when it should be admitted.
 */
export function admitsTelemetry(t: unknown): boolean {
  if (!plain(t)) return false;
  const interval = t["interval_ms"];
  if (!whole(interval) || interval === 0 || (interval as number) > 3_600_000) return false;
  const minutes = t["minutes"];
  if (!Array.isArray(minutes) || minutes.length > MAX_TELEMETRY_MINUTES) return false;
  const starts: number[] = [];
  for (const m of minutes) {
    if (!plain(m) || !time(m["start_unix_ms"])) return false;
    const start = m["start_unix_ms"] as number;
    if (start + (interval as number) > MAX_TELEMETRY_TIME) return false;
    starts.push(start);
    if (m["overflow"] !== undefined && !amount(m["overflow"])) return false;
    const series = m["series"];
    if (!Array.isArray(series) || series.length > MAX_TELEMETRY_SERIES) return false;
    for (const s of series) {
      if (!plain(s) || !dimsOk(s)) return false;
      if (!amount(s["count"]) || s["count"] === 0) return false;
      for (const k of ["total_ms", "max_ms", "p50_ms", "p95_ms"]) if (!amount(s[k])) return false;
      const d = [s["p50_ms"], s["p95_ms"], s["max_ms"], s["total_ms"]] as number[];
      if (d.some((v, i) => i > 0 && (d[i - 1] as number) > v)) return false;
    }
    // No two rows of one minute name the same series.
    for (let i = 0; i < series.length; i++) {
      for (let j = i + 1; j < series.length; j++) {
        const a = series[i] as Record<string, unknown>;
        const b = series[j] as Record<string, unknown>;
        if (["kind", "outcome", "plugin", "op", "status"].every((k) => a[k] === b[k])) return false;
      }
    }
  }
  // Buckets never overlap: each starts once the one before it has ended.
  if (!starts.every((v, i) => i === 0 || (starts[i - 1] as number) + (interval as number) <= v)) {
    return false;
  }
  for (const k of ["failed", "slowest"]) {
    const list = t[k];
    if (!Array.isArray(list) || list.length > MAX_TELEMETRY_UNITS) return false;
    for (const u of list) {
      if (!plain(u) || !dimsOk(u)) return false;
      if (!time(u["end_unix_ms"]) || !amount(u["duration_ms"])) return false;
      if (!hexOf(u["trace_id"], 32) || !hexOf(u["span_id"], 16)) return false;
      if (k === "failed" && u["outcome"] === "ok") return false;
    }
    const key = k === "failed" ? "end_unix_ms" : "duration_ms";
    const values = list.map((u) => (u as Record<string, unknown>)[key] as number);
    if (!values.every((v, i) => i === 0 || (values[i - 1] as number) >= v)) return false;
  }
  if (!(t["trimmed"] === undefined || t["trimmed"] === true || t["trimmed"] === false))
    return false;
  try {
    return JSON.stringify(t).length <= MAX_TELEMETRY_CHARS;
  } catch {
    return false;
  }
}
