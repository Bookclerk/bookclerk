// The report `telemetry` section boundary (fuzzing ADR decision 6): seed
// corpus replay (`corpus/report_telemetry/`) and seeded mutation against an
// oracle written without report-telemetry.ts's own checks.
//
// The section arrives in a body anyone can POST to /submit and is stored;
// the dashboard and triage read it back. An admitted section must have
// exactly the shape they read, and windowSeries must total it faithfully.

import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { telemetryOf, telemetryRefusal, windowSeries, type Telemetry } from "./report-telemetry.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";
import { admitsTelemetry as admits } from "./test-support/telemetry-oracle.ts";

/**
 * Checks the parser and the window totals against the oracle.
 *
 * @param raw - Section text.
 * @param label - Input name for failure messages.
 */
function check(raw: string, label: string): void {
  let data: unknown;
  try {
    data = JSON.parse(raw);
  } catch {
    return;
  }
  const want = admits(data);
  const why = telemetryRefusal(data);
  assert.equal(
    why === null,
    want,
    `${label}: oracle ${want ? "admits" : "refuses"}, parser ${String(why)}`,
  );
  const read = telemetryOf({ telemetry: data });
  assert.equal(read !== null, want, label);
  if (read === null) return;
  // Every series total adds up to the minutes' sums, whatever the limit.
  const all = windowSeries(read, Number.MAX_SAFE_INTEGER);
  const units = (t: Telemetry): number =>
    t.minutes.reduce((n, m) => n + m.series.reduce((k, s) => k + s.count, 0), 0);
  assert.equal(
    all.reduce((n, s) => n + s.count, 0),
    units(read),
    label,
  );
  for (let i = 1; i < all.length; i++) {
    const a = all[i - 1];
    const b = all[i];
    assert.ok(a !== undefined && b !== undefined && a.total_ms >= b.total_ms, label);
  }
  assert.ok(windowSeries(read, 3).length <= 3, label);
}

const FRAGMENTS = [
  "{",
  "}",
  "[",
  "]",
  ",",
  ":",
  '"',
  "null",
  "0",
  "-1",
  "1.5",
  "1e400",
  "600",
  '"interval_ms":',
  '"minutes":',
  '"series":',
  '"failed":',
  '"slowest":',
  '"count":',
  '"status":',
  '"trimmed":',
  '"outcome":"ok"',
  '"p95_ms":',
  '"trace_id":',
  '"span_id":"0123456789abcdeF"',
  '"kind":"' + "k".repeat(33) + '"',
  '"op":"' + "o".repeat(401) + '"',
  '"__proto__":{}',
  "é",
  "\\u0000",
];

describe("telemetryRefusal", () => {
  it("replays the seed corpus", () => {
    for (const [name, raw] of seeds("report_telemetry")) check(raw, name);
    for (const ok of ["section.json", "empty.json", "extra_fields.json", "trimmed.json"]) {
      assert.equal(telemetryRefusal(JSON.parse(seed("report_telemetry", ok))), null, ok);
    }
    for (const off of [
      "bad_trace_id.json",
      "durations_contradict.json",
      "end_past_dates.json",
      "failed_ok.json",
      "fractional_duration.json",
      "interval_zero.json",
      "long_kind.json",
      "minutes_out_of_order.json",
      "minutes_overlap.json",
      "minutes_same_start.json",
      "negative_total.json",
      "not_object.json",
      "series_repeated.json",
      "slowest_out_of_order.json",
      "status_out_of_range.json",
      "too_many_minutes.json",
      "total_past_cap.json",
      "trimmed_not_boolean.json",
      "zero_count.json",
    ]) {
      assert.notEqual(telemetryRefusal(JSON.parse(seed("report_telemetry", off))), null, off);
    }
  });

  it("refuses a section it cannot serialize instead of throwing", () => {
    // JSON.stringify throws on a BigInt, as on a value nested past the
    // engine's limit.
    const t = { ...JSON.parse(seed("report_telemetry", "empty.json")), extension: 1n };
    assert.equal(telemetryRefusal(t), "not serializable");
  });

  it("totals series over the window", () => {
    const t = telemetryOf({ telemetry: JSON.parse(seed("report_telemetry", "section.json")) });
    assert.ok(t !== null);
    const rows = windowSeries(t, 10);
    assert.equal(rows[0]?.op, "GET /api/covers/{id}");
    assert.equal(rows[0]?.worst_p95_ms, 4500);
    assert.equal(rows.length, 3);
    // The same series in two minutes is summed into one row.
    const twice = structuredClone(t);
    const first = twice.minutes[0];
    const last = twice.minutes[twice.minutes.length - 1];
    assert.ok(first !== undefined && last !== undefined);
    twice.minutes.push({ ...first, start_unix_ms: last.start_unix_ms + twice.interval_ms });
    assert.equal(telemetryRefusal(twice), null);
    const summed = windowSeries(twice, 10);
    const top = summed[0];
    const once = rows.find((r) => r.op === top?.op && r.kind === top?.kind);
    assert.ok(top !== undefined && once !== undefined);
    assert.equal(top.count, once.count + (first.series.find((x) => x.op === top.op)?.count ?? 0));
    assert.equal(top.minutes, once.minutes + 1);
  });

  it("holds the oracle under seeded mutation", () => {
    const all = seeds("report_telemetry").map(([, raw]) => raw);
    const rand = rng(20261214);
    for (let n = 0; n < 6000; n++) {
      const input = mutate(rand, choose(rand, all), FRAGMENTS);
      check(input, `iteration ${n}: ${JSON.stringify(input).slice(0, 300)}`);
    }
  });
});
