/**
 * What the Observability page asks the store and how it reads the answers:
 * the Query Builder's SQL, the built-in dashboards, time series for the
 * charts and a trace's spans as a waterfall. Plain functions, so the tests
 * check them without a browser.
 */

import type { ObservabilityAnswer, ObservabilityCell } from "@/lib/api";
import dashboards from "@/lib/observability-dashboards.json";
import {
  NO_PLUGIN_NAMES,
  pluginsNamed,
  encodedFolder,
  shortNameEndings,
  type PluginNames,
} from "@/lib/pluginNames";

/** One of the store's tables. */
export type ObservabilitySignal = "logs" | "spans" | "metrics" | "data_points";

/** The signals in the order the page offers them, with their labels. */
export const SIGNALS: { id: ObservabilitySignal; label: string }[] = [
  { id: "logs", label: "Logs" },
  { id: "spans", label: "Traces (spans)" },
  { id: "metrics", label: "Metrics" },
  { id: "data_points", label: "Custom data points" },
];

/** How far back the page reads. */
export type RangeKey = "15m" | "1h" | "6h" | "24h" | "7d";

/** A range the page offers, and the width of one chart bucket in it. */
export interface TimeRange {
  /** Its key. */
  key: RangeKey;
  /** What the picker shows. */
  label: string;
  /** How far back it reaches, in milliseconds. */
  ms: number;
  /** One bucket's width as an SQL interval. */
  bucket: string;
  /** One bucket's width, in milliseconds. */
  bucketMs: number;
}

/** Milliseconds in a minute. */
const MINUTE = 60_000;

/** The ranges the page offers, shortest first. */
export const RANGES: TimeRange[] = [
  { key: "15m", label: "15 min", ms: 15 * MINUTE, bucket: "30 seconds", bucketMs: MINUTE / 2 },
  { key: "1h", label: "1 hour", ms: 60 * MINUTE, bucket: "1 minute", bucketMs: MINUTE },
  { key: "6h", label: "6 hours", ms: 360 * MINUTE, bucket: "5 minutes", bucketMs: 5 * MINUTE },
  { key: "24h", label: "24 hours", ms: 1440 * MINUTE, bucket: "15 minutes", bucketMs: 15 * MINUTE },
  { key: "7d", label: "7 days", ms: 7 * 1440 * MINUTE, bucket: "2 hours", bucketMs: 120 * MINUTE },
];

/**
 * The range for a key.
 *
 * @param key - The range's key.
 * @returns Its range; the hour when the key is unknown.
 */
export function timeRange(key: RangeKey): TimeRange {
  return RANGES.find((range) => range.key === key) ?? (RANGES[1] as TimeRange);
}

/** What a field holds, which decides the comparisons it offers. */
export type FieldType = "text" | "number";

/** A column the Query Builder offers. */
export interface Field {
  /** The column's name. */
  name: string;
  /** What the builder calls it. */
  label: string;
  /** Text or a number. */
  type: FieldType;
}

/** The `blob<N>` and `double<N>` columns a data point carries. */
const DATA_POINT_COLUMNS = 20;

/**
 * A data point's numbered columns as fields.
 *
 * @param prefix - `blob` or `double`.
 * @param label - What the builder calls them, before the number.
 * @param type - What they hold.
 * @returns One field per column, from 1.
 */
function numberedFields(prefix: "blob" | "double", label: string, type: FieldType): Field[] {
  return Array.from({ length: DATA_POINT_COLUMNS }, (_, i) => ({
    name: `${prefix}${i + 1}`,
    label: `${label} ${i + 1}`,
    type,
  }));
}

/** The columns the Query Builder offers per table (every table has the shared ones). */
export const FIELDS: Record<ObservabilitySignal, Field[]> = {
  logs: [
    { name: "level", label: "Level", type: "text" },
    { name: "body", label: "Message", type: "text" },
    { name: "severity_number", label: "Severity number", type: "number" },
    { name: "trace_id", label: "Trace id", type: "text" },
  ],
  spans: [
    { name: "name", label: "Name", type: "text" },
    { name: "kind", label: "Kind", type: "text" },
    { name: "status_code", label: "Status", type: "text" },
    { name: "duration_ns", label: "Duration (ms)", type: "number" },
    { name: "trace_id", label: "Trace id", type: "text" },
  ],
  metrics: [
    { name: "name", label: "Metric", type: "text" },
    { name: "kind", label: "Kind", type: "text" },
    { name: "unit", label: "Unit", type: "text" },
    { name: "value", label: "Value", type: "number" },
    { name: "count", label: "Count", type: "number" },
  ],
  data_points: [
    { name: "dataset", label: "Dataset", type: "text" },
    { name: "index1", label: "Index", type: "text" },
    ...numberedFields("blob", "Blob", "text"),
    ...numberedFields("double", "Double", "number"),
  ],
};

/** The columns every table has. */
const SHARED: Field[] = [
  { name: "service", label: "Service", type: "text" },
  { name: "plugin", label: "Plugin", type: "text" },
  { name: "node", label: "Branch", type: "text" },
  { name: "scope", label: "Scope", type: "text" },
];

/** A field that names one key of a record's `attributes`. */
const ATTRIBUTE = "attribute:";

/**
 * The fields the builder offers for a table.
 *
 * @param signal - The table.
 * @returns Its own columns, then the shared ones.
 */
export function fieldsOf(signal: ObservabilitySignal): Field[] {
  return [...FIELDS[signal], ...SHARED];
}

/**
 * The field id that reads one attribute.
 *
 * @param key - The attribute's key, such as `http.route`.
 * @returns The field id the builder keeps.
 */
export function attributeField(key: string): string {
  return `${ATTRIBUTE}${key}`;
}

/**
 * The attribute key a field id reads, if it reads one.
 *
 * @param field - A field id.
 * @returns The key, or `null` for a column.
 */
export function attributeKey(field: string): string | null {
  return field.startsWith(ATTRIBUTE) ? field.slice(ATTRIBUTE.length) : null;
}

/**
 * Text as an SQL string literal.
 *
 * @param text - Any text.
 * @returns The text quoted, with its quotes doubled.
 */
export function sqlLiteral(text: string): string {
  return `'${text.replaceAll("'", "''")}'`;
}

/**
 * The SQL that reads a field, or `null` when the table has no such field.
 *
 * @param signal - The table.
 * @param field - A column name or an attribute field.
 * @returns A column name, or `attribute(attributes, '<key>')`.
 */
export function fieldSql(signal: ObservabilitySignal, field: string): string | null {
  const key = attributeKey(field);
  if (key !== null) return key.trim() ? `attribute(attributes, ${sqlLiteral(key.trim())})` : null;
  return fieldsOf(signal).some((f) => f.name === field) ? field : null;
}

/**
 * Whether a field holds numbers.
 *
 * @param signal - The table.
 * @param field - The field.
 * @returns True for a numeric column (attributes read as text).
 */
export function isNumberField(signal: ObservabilitySignal, field: string): boolean {
  return fieldsOf(signal).some((f) => f.name === field && f.type === "number");
}

/** How a filter compares. */
export type FilterOp = "is" | "is not" | "contains" | "at least" | "at most";

/** The comparisons a text field offers. */
export const TEXT_OPS: FilterOp[] = ["is", "is not", "contains"];

/** The comparisons a number field offers. */
export const NUMBER_OPS: FilterOp[] = ["is", "is not", "at least", "at most"];

/** One condition records must meet. */
export interface Filter {
  /** A column name or an attribute field. */
  field: string;
  /** How it compares. */
  op: FilterOp;
  /** The value, as typed. */
  value: string;
}

/**
 * The SQL value a number field compares with: durations are typed in
 * milliseconds and kept in nanoseconds.
 *
 * @param field - The field.
 * @param value - The number typed.
 * @returns The number to compare the column with.
 */
function storedNumber(field: string, value: number): number {
  return field === "duration_ns" ? Math.round(value * 1_000_000) : value;
}

/**
 * A filter on the plugin as an SQL condition: it finds the records whose
 * plugin the page shows by that name, whatever they refer to it by.
 *
 * @param column - The plugin column.
 * @param op - How it compares.
 * @param raw - The name, or what the store keeps; not empty.
 * @param names - The plugins' names.
 * @returns The condition, or `null` for a comparison of numbers.
 */
function pluginSql(column: string, op: FilterOp, raw: string, names: PluginNames): string | null {
  const listed = (references: string[]) =>
    `${column} IN (${[...new Set(references)].map(sqlLiteral).join(", ")})`;
  const named = pluginsNamed(raw, names, op !== "contains");
  switch (op) {
    case "is":
    case "is not": {
      const { packaged, folders, except } = shortNameEndings(raw, names);
      const endsIn = (ending: string) => `ends_with(lower(${column}), ${sqlLiteral(ending)})`;
      const inFolder = folders.length
        ? ` OR (strpos(${column}, '#') = 0 AND (${folders.map(endsIn).join(" OR ")}))`
        : "";
      const ends = `${endsIn(packaged)}${inFolder}`;
      const unnamed = except.length ? `((${ends}) AND NOT ${listed(except)})` : ends;
      const found = `(${listed([raw, ...named])} OR ${unnamed})`;
      return op === "is" ? found : `(${column} IS NULL OR NOT ${found})`;
    }
    case "contains": {
      // A folder's name is encoded in its key.
      const parts = [...new Set([raw, encodedFolder(raw)])].map(
        (part) => `strpos(${column}, ${sqlLiteral(part)}) > 0`,
      );
      if (named.length) parts.push(listed(named));
      return parts.length > 1 ? `(${parts.join(" OR ")})` : (parts[0] ?? null);
    }
    case "at least":
    case "at most":
      return null;
  }
}

/**
 * One filter as an SQL condition. The store keeps a plugin's key where the
 * page shows its name, so a filter on the plugin finds either.
 *
 * @param signal - The table.
 * @param filter - The filter.
 * @param names - The plugins' names.
 * @returns The condition, or `null` when the filter is incomplete or its
 *   value is not a number where one is needed.
 */
export function filterSql(
  signal: ObservabilitySignal,
  filter: Filter,
  names: PluginNames = NO_PLUGIN_NAMES,
): string | null {
  const column = fieldSql(signal, filter.field);
  if (column === null) return null;
  const raw = filter.value.trim();
  if (isNumberField(signal, filter.field)) {
    if (raw === "") return null;
    const typed = Number(raw);
    if (!Number.isFinite(typed)) return null;
    const value = storedNumber(filter.field, typed);
    switch (filter.op) {
      case "is":
        return `${column} = ${value}`;
      case "is not":
        return `${column} <> ${value}`;
      case "at least":
        return `${column} >= ${value}`;
      case "at most":
        return `${column} <= ${value}`;
      case "contains":
        return null;
    }
  }
  if (raw === "" && filter.op === "contains") return null;
  if (filter.field === "plugin" && raw !== "") return pluginSql(column, filter.op, raw, names);
  switch (filter.op) {
    case "is":
      return `${column} = ${sqlLiteral(raw)}`;
    case "is not":
      return `(${column} IS NULL OR ${column} <> ${sqlLiteral(raw)})`;
    case "contains":
      return `strpos(${column}, ${sqlLiteral(raw)}) > 0`;
    case "at least":
    case "at most":
      return null;
  }
}

/** What the chart counts or measures per bucket. */
export type MeasureKind = "count" | "avg" | "max" | "sum";

/** The measures the builder offers. */
export const MEASURES: { id: MeasureKind; label: string }[] = [
  { id: "count", label: "Count of records" },
  { id: "avg", label: "Average of" },
  { id: "max", label: "Highest" },
  { id: "sum", label: "Sum of" },
];

/** What the Query Builder holds. */
export interface BuilderState {
  /** The table it reads. */
  signal: ObservabilitySignal;
  /** The one dataset read (data points only); `null` reads every dataset. */
  dataset: string | null;
  /** Conditions every record must meet. */
  filters: Filter[];
  /** What the chart measures. */
  measure: MeasureKind;
  /** The number field `measure` reads (not for counts); always one of the table's number fields. */
  measureField: string;
  /** The field that splits the chart into series, if any. */
  groupBy: string | null;
}

/** What splits a fresh builder's chart, per table. */
const DEFAULT_GROUP: Record<ObservabilitySignal, string> = {
  logs: "level",
  spans: "name",
  metrics: "name",
  data_points: "dataset",
};

/**
 * A fresh builder for a table: everything counted, nothing filtered.
 *
 * @param signal - The table.
 * @returns The builder's state.
 */
export function newBuilder(signal: ObservabilitySignal): BuilderState {
  return {
    signal,
    dataset: null,
    filters: [],
    measure: "count",
    // The table's first number field, so an average reads something even
    // when the picker offers only one.
    measureField: FIELDS[signal].find((field) => field.type === "number")?.name ?? "",
    groupBy: DEFAULT_GROUP[signal],
  };
}

/**
 * The column a table's records are timed by.
 *
 * @param signal - The table.
 * @returns `start_time` for spans, `time` otherwise.
 */
export function timeColumn(signal: ObservabilitySignal): string {
  return signal === "spans" ? "start_time" : "time";
}

/**
 * The `WHERE` clause of a builder's filters.
 *
 * @param state - The builder.
 * @param names - The plugins' names.
 * @returns ` WHERE …`, or empty text when nothing filters.
 */
function whereSql(state: BuilderState, names: PluginNames): string {
  const conditions = state.filters
    .map((filter) => filterSql(state.signal, filter, names))
    .filter((sql): sql is string => sql !== null);
  if (state.signal === "data_points" && state.dataset !== null)
    conditions.unshift(`dataset = ${sqlLiteral(state.dataset)}`);
  return conditions.length ? ` WHERE ${conditions.join(" AND ")}` : "";
}

/**
 * The SQL of a data point measure. A kept point stands for
 * `_sample_interval` points, so counts, sums and averages weigh by it.
 *
 * @param measure - The measure.
 * @param field - The number column it reads, or `null` to count.
 * @returns An aggregate over `data_points`.
 */
function pointMeasureSql(measure: MeasureKind, field: string | null): string {
  if (field === null) return "sum(_sample_interval)";
  switch (measure) {
    case "count":
      return "sum(_sample_interval)";
    case "sum":
      return `sum(${field} * _sample_interval)`;
    case "avg":
      // Points without the number must not weigh on its average.
      return (
        `sum(${field} * _sample_interval) / ` +
        `sum(CASE WHEN ${field} IS NOT NULL THEN _sample_interval END)`
      );
    case "max":
      return `max(${field})`;
  }
}

/**
 * The SQL of a builder's measure.
 *
 * @param state - The builder.
 * @returns An aggregate; durations in milliseconds, data points weighted by
 *   the points each stands for.
 */
function measureSql(state: BuilderState): string {
  if (state.signal === "data_points") {
    const number = isNumberField(state.signal, state.measureField) ? state.measureField : null;
    return pointMeasureSql(state.measure, number);
  }
  if (state.measure === "count") return "count(*)";
  const field = fieldSql(state.signal, state.measureField);
  if (field === null || !isNumberField(state.signal, state.measureField)) return "count(*)";
  const read = state.measureField === "duration_ns" ? `${field} / 1e6` : `CAST(${field} AS DOUBLE)`;
  return `${state.measure}(${read})`;
}

/**
 * The query that draws the builder's chart: one value per bucket and series.
 *
 * @param state - The builder.
 * @param range - The range read, which sets the bucket width.
 * @param names - The plugins' names, for a filter on one.
 * @returns SQL answering `bucket`, `series` and `value`.
 */
export function chartSql(
  state: BuilderState,
  range: TimeRange,
  names: PluginNames = NO_PLUGIN_NAMES,
): string {
  const time = timeColumn(state.signal);
  const group = state.groupBy ? fieldSql(state.signal, state.groupBy) : null;
  const series = group ? `coalesce(CAST(${group} AS VARCHAR), '(none)')` : "'all'";
  return (
    `SELECT date_bin(INTERVAL ${sqlLiteral(range.bucket)}, ${time}) AS bucket, ${series} AS series, ` +
    `${measureSql(state)} AS value FROM ${state.signal}${whereSql(state, names)} ` +
    "GROUP BY bucket, series ORDER BY bucket, series"
  );
}

/** The columns the records list shows per table. */
const LIST_COLUMNS: Record<ObservabilitySignal, string> = {
  logs: "time, level, body, service, plugin, trace_id",
  spans:
    "start_time, name, duration_ns / 1e6 AS duration_ms, status_code, service, plugin, trace_id",
  metrics: "time, name, kind, value, count, unit, attributes",
  // Every column a point can fill; `withoutEmptyColumns` drops the unused.
  data_points: [
    "time",
    ...FIELDS.data_points.map((field) => field.name),
    "_sample_interval",
    "plugin",
  ].join(", "),
};

/**
 * The query that lists the builder's newest matching records.
 *
 * @param state - The builder.
 * @param names - The plugins' names, for a filter on one.
 * @returns SQL answering the table's main columns, newest first.
 */
export function listSql(state: BuilderState, names: PluginNames = NO_PLUGIN_NAMES): string {
  const time = timeColumn(state.signal);
  return `SELECT ${LIST_COLUMNS[state.signal]} FROM ${state.signal}${whereSql(state, names)} ORDER BY ${time} DESC`;
}

/** The query that lists the datasets with points in a range, by name. */
export const DATASETS_SQL = "SELECT DISTINCT dataset FROM data_points ORDER BY dataset";

/**
 * The dataset names in an answer to {@link DATASETS_SQL}.
 *
 * @param answer - The store's answer.
 * @returns The names, in the answer's order.
 */
export function datasetNames(answer: Pick<ObservabilityAnswer, "rows">): string[] {
  return answer.rows
    .map((row) => row[0])
    .filter((name): name is string => typeof name === "string");
}

/**
 * An answer without the columns no row fills, so a dataset's list shows
 * only the blobs and doubles it writes.
 *
 * @param answer - The store's answer.
 * @returns The answer with the empty columns left out; unchanged when it
 *   has no rows.
 */
export function withoutEmptyColumns<T extends Pick<ObservabilityAnswer, "columns" | "rows">>(
  answer: T,
): T {
  if (!answer.rows.length) return answer;
  const used = answer.columns.map((_, i) =>
    answer.rows.some((row) => row[i] !== null && row[i] !== undefined),
  );
  return {
    ...answer,
    columns: answer.columns.filter((_, i) => used[i]),
    rows: answer.rows.map((row) => row.filter((_, i) => used[i])),
  };
}

/** What a built-in dashboard panel shows. */
export type PanelUnit = "count" | "ms";

/** One chart of the built-in dashboard. */
export interface DashboardPanel {
  /** Its id. */
  id: string;
  /** Its heading. */
  title: string;
  /** What it shows, in a sentence. */
  description: string;
  /** What its values count. */
  unit: PanelUnit;
  /** Its query, with `{bucket}` and `{start}` to fill in. */
  sql: string;
}

/** The built-in dashboard: charts of the built-in metrics. */
export const DASHBOARD_PANELS: DashboardPanel[] = dashboards.panels.map((panel) => ({
  ...panel,
  unit: panel.unit === "ms" ? "ms" : "count",
}));

/**
 * A panel's query for a range.
 *
 * @param panel - The panel.
 * @param range - The range read.
 * @param start - The range's start, RFC 3339.
 * @returns The SQL to send.
 */
export function panelSql(panel: DashboardPanel, range: TimeRange, start: string): string {
  return panel.sql.replaceAll("{bucket}", range.bucket).replaceAll("{start}", start);
}

/**
 * An RFC 3339 time as milliseconds since the epoch, keeping fractions of
 * a millisecond (the store writes nanoseconds).
 *
 * @param text - An RFC 3339 time.
 * @returns Milliseconds, or `NaN` when it does not parse.
 */
export function timeMs(text: string): number {
  const match = /^(.*T\d{2}:\d{2}:\d{2})(?:\.(\d+))?(Z|[+-]\d{2}:\d{2})$/.exec(text);
  if (!match) return Number.NaN;
  const whole = Date.parse(`${match[1]}${match[3]}`);
  const fraction = match[2] ? Number(`0.${match[2]}`) * 1000 : 0;
  return whole + fraction;
}

/**
 * What a series' name says about its records, when it names a log level,
 * an outcome, a span status or an HTTP status class: its colour then
 * follows that meaning instead of a categorical slot.
 */
export type SeriesTone = "critical" | "warning" | "good" | "info" | "debug" | "trace";

/** Names that carry a meaning, lower case, by tone. */
const TONES: Record<SeriesTone, string[]> = {
  critical: [
    "error",
    "errors",
    "err",
    "exception",
    "exceptions",
    "fatal",
    "critical",
    "crit",
    "alert",
    "emergency",
    "panic",
    "failed",
    "failure",
    "fail",
    "5xx",
  ],
  warning: [
    "warn",
    "warning",
    "warnings",
    "4xx",
    "timeout",
    "exceededdeadline",
    "deadline_exceeded",
    "timed out",
    "timed_out",
    "rejected",
    "denied",
    "aborted",
    "degraded",
    "retry",
    "retried",
  ],
  good: [
    "ok",
    "success",
    "succeeded",
    "successful",
    "completed",
    "complete",
    "done",
    "passed",
    "2xx",
  ],
  info: ["info", "information", "notice", "1xx", "3xx"],
  debug: ["debug", "unset", "cancelled", "canceled", "skipped"],
  trace: ["trace"],
};

/** Each meaningful name's tone. */
const TONE_OF = new Map<string, SeriesTone>(
  (Object.entries(TONES) as [SeriesTone, string[]][]).flatMap(([tone, names]) =>
    names.map((name) => [name, tone] as const),
  ),
);

/**
 * The tone a series name carries, if any: `ERROR` is critical, `WARN` and
 * `4xx` are warnings, `ok` and `2xx` are good, `INFO` is info, `DEBUG`
 * and `TRACE` are quiet. Case and surrounding spaces don't matter.
 *
 * @param label - A series name.
 * @returns Its tone, or `null` for a name with no fixed meaning.
 */
export function seriesTone(label: string): SeriesTone | null {
  return TONE_OF.get(label.trim().toLowerCase()) ?? null;
}

/**
 * Slots for series without a tone, in the order they are handed out:
 * only colours no tone uses (pink, green, plum, lime, cyan, raspberry),
 * so a plugin or a job kind is never read as an error, a warning, a
 * success or a log level, whether or not the chart has toned series.
 */
const IDENTITY_SLOTS = [5, 6, 9, 10, 11, 12];

/** One line of a chart. */
export interface ChartSeries {
  /** A key no other series of the chart has, even one with the same label. */
  key: string;
  /** What it is called. */
  label: string;
  /**
   * Its colour slot (one of the identity slots 5, 6 and 9 to 12), kept by
   * name; 0 for the folded "Other" and for a series drawn in its tone's
   * colour.
   */
  slot: number;
  /** The meaning its name carries, which sets its colour; `null` for none. */
  tone: SeriesTone | null;
  /** One value per bucket; `null` where it has none. */
  values: (number | null)[];
}

/** A time series chart: buckets along the bottom, one line per series. */
export interface Chart {
  /** Each bucket's start, in milliseconds since the epoch. */
  buckets: number[];
  /** The lines, largest first. */
  series: ChartSeries[];
  /** Series left out because there were too many (only when values can't be added up). */
  hidden: number;
  /**
   * Whether the answer stopped at a row or size cap. Rows come oldest
   * first, so the buckets after the last one answered are gaps, never 0.
   */
  truncated: boolean;
}

/** Most lines a chart draws; the rest fold into "Other". */
export const MAX_SERIES = 6;

/**
 * Turns `bucket`, `series`, `value` rows into chart lines over a range.
 *
 * @param answer - Rows of `[bucket, series, value]`.
 * @param start - The range's start, in milliseconds.
 * @param end - The range's end, in milliseconds.
 * @param bucketMs - One bucket's width.
 * @param additive - Whether values add up (counts and sums): empty buckets
 *   are then 0 and the smallest series fold into "Other"; otherwise empty
 *   buckets stay gaps and the smallest series are left out.
 * @returns The chart.
 */
export function toChart(
  answer: ObservabilityAnswer,
  start: number,
  end: number,
  bucketMs: number,
  additive: boolean,
): Chart {
  const first = Math.floor(start / bucketMs) * bucketMs;
  const buckets: number[] = [];
  for (let at = first; at < end && buckets.length < 2000; at += bucketMs) buckets.push(at);
  const index = new Map(buckets.map((at, i) => [at, i]));
  const bySeries = new Map<string, (number | null)[]>();
  let last = -1;
  // The series the last bucket answered so far; rows come oldest first.
  let atLast = new Set<string>();
  for (const row of answer.rows) {
    const [when, name, value] = row;
    if (typeof when !== "string" || (typeof value !== "number" && value !== null)) continue;
    const at = index.get(Math.floor(timeMs(when) / bucketMs) * bucketMs);
    if (at === undefined) continue;
    const label = name === null || name === undefined ? "(none)" : String(name);
    let values = bySeries.get(label);
    if (!values) {
      values = buckets.map(() => (additive ? 0 : null));
      bySeries.set(label, values);
    }
    // A row whose value is null is a bucket the query could not tell
    // (a cumulative stream's first sample, say): a gap, never 0.
    if (value === null) values[at] = null;
    else values[at] = (additive ? (values[at] ?? 0) : 0) + value;
    if (at > last) {
      last = at;
      atLast = new Set();
    }
    if (at === last) atLast.add(label);
  }
  if (answer.truncated && last >= 0) {
    // What the cap cut off is unknown, not zero: every later bucket, and
    // the series the last bucket did not reach.
    for (const [label, values] of bySeries) {
      values.fill(null, last + 1);
      if (!atLast.has(label)) values[last] = null;
    }
  }
  const total = (values: (number | null)[]) =>
    values.reduce<number>((sum, v) => sum + Math.abs(v ?? 0), 0);
  const ranked = [...bySeries.entries()].sort(
    (a, b) => total(b[1]) - total(a[1]) || a[0].localeCompare(b[0]),
  );
  const keep = ranked.length > MAX_SERIES ? MAX_SERIES - (additive ? 1 : 0) : ranked.length;
  const kept = ranked.slice(0, keep);
  // Colour follows the name, never the rank: a name with a meaning gets
  // its tone's colour, and the rest get identity slots in name order.
  const plain = kept.map(([label]) => label).filter((label) => !seriesTone(label));
  const slots = new Map(
    plain.sort((a, b) => a.localeCompare(b)).map((label, i) => [label, IDENTITY_SLOTS[i] ?? 0]),
  );
  const series: ChartSeries[] = kept.map(([label, values]) => ({
    key: `series:${label}`,
    label,
    slot: slots.get(label) ?? 0,
    tone: seriesTone(label),
    values,
  }));
  const rest = ranked.slice(keep);
  if (additive && rest.length) {
    series.push({
      key: "other",
      label: `${rest.length} smaller groups combined`,
      slot: 0,
      tone: null,
      // A folded series whose value is unknown makes the sum unknown; an
      // absent one is already 0.
      values: buckets.map((_, i) =>
        rest.some(([, values]) => values[i] === null)
          ? null
          : rest.reduce((sum, [, values]) => sum + (values[i] ?? 0), 0),
      ),
    });
  }
  return { buckets, series, hidden: additive ? 0 : rest.length, truncated: answer.truncated };
}

/** A value axis: its round bottom and top, and the gap between grid lines. */
export interface ValueAxis {
  /** The lowest value the axis shows: 0, or below the smallest negative value. */
  bottom: number;
  /** The highest value the axis shows: 0, or above the largest value. */
  top: number;
  /** The gap between grid lines; `bottom` and `top` are multiples of it. */
  step: number;
}

/**
 * A round value axis that holds every value and 0, about four steps tall.
 *
 * @param values - The values the chart draws.
 * @returns The axis; `0` to `1` when every value is 0.
 */
export function valueAxis(values: number[]): ValueAxis {
  const low = Math.min(0, ...values);
  const high = Math.max(0, ...values);
  if (!(high > low)) return { bottom: 0, top: 1, step: 0.25 };
  // Halved before subtracting, so a span past the largest double stays
  // finite (halving a double is exact).
  const rough = (high / 2 - low / 2) / 2;
  const power = 10 ** Math.floor(Math.log10(rough));
  const step = ([1, 2, 2.5, 5, 10].find((m) => m * power >= rough) ?? 10) * power;
  const axis = { bottom: Math.floor(low / step) * step, top: Math.ceil(high / step) * step, step };
  if (Number.isFinite(axis.bottom) && Number.isFinite(axis.top) && axis.step > 0) return axis;
  // Values near the largest double do not round: span them as they are,
  // in four plain steps (quartered first, so the step stays finite).
  return { bottom: low, top: high, step: high / 4 - low / 4 };
}

/**
 * Where a value sits on an axis, from 0 at its bottom to 1 at its top.
 * Works in halves, so an axis wider than the largest double still answers.
 *
 * @param axis - The axis from {@link valueAxis}.
 * @param value - Any value on it.
 * @returns The value's share of the axis's height.
 */
export function axisFraction(axis: ValueAxis, value: number): number {
  return (value / 2 - axis.bottom / 2) / (axis.top / 2 - axis.bottom / 2);
}

/**
 * The values an axis draws grid lines at: from its bottom, one step
 * apart, up to its top or `most` + 1 lines, whichever is fewer. Works in
 * halves, so an axis wider than the largest double stays finite.
 *
 * @param axis - The axis from {@link valueAxis}.
 * @param most - The most steps to draw.
 * @returns The grid values, bottom first.
 */
export function axisGrid(axis: ValueAxis, most: number): number[] {
  const half = axis.step / 2;
  const lines = Math.min(Math.round((axis.top / 2 - axis.bottom / 2) / half), most);
  return Array.from({ length: lines + 1 }, (_, i) => 2 * (axis.bottom / 2 + i * half));
}

/**
 * The rows of an answer as objects keyed by column.
 *
 * @param answer - Any answer.
 * @returns One object per row.
 */
export function records(answer: ObservabilityAnswer): Record<string, ObservabilityCell>[] {
  return answer.rows.map((row) =>
    Object.fromEntries(answer.columns.map((column, i) => [column, row[i] ?? null])),
  );
}

/**
 * The named columns of an answer, in that order; columns it lacks are left out.
 *
 * @param answer - Any answer.
 * @param columns - The columns to keep.
 * @returns The same rows with only those columns.
 */
export function project(answer: ObservabilityAnswer, columns: string[]): ObservabilityAnswer {
  const keep = columns
    .map((column) => [column, answer.columns.indexOf(column)] as const)
    .filter(([, i]) => i >= 0);
  return {
    columns: keep.map(([column]) => column),
    rows: answer.rows.map((row) => keep.map(([, i]) => row[i] ?? null)),
    truncated: answer.truncated,
  };
}

/**
 * Whether a value is a trace id.
 *
 * @param value - A cell.
 * @returns True for 32 lower- or upper-case hex digits, not all zero.
 */
export function isTraceId(value: ObservabilityCell): value is string {
  return typeof value === "string" && /^[0-9a-f]{32}$/i.test(value) && !/^0+$/.test(value);
}

/** One span of a trace, placed on the waterfall. */
export interface TraceSpan {
  /** The span's id. */
  id: string;
  /** Its parent's id, if the trace holds the parent. */
  parent: string | null;
  /** What the span did. */
  name: string;
  /** The service it ran in. */
  service: string;
  /** The plugin it ran in, as the store refers to it. */
  plugin: string;
  /** `ok`, `error` or unset. */
  status: string;
  /** Its status message, if any. */
  message: string;
  /** How deep it sits below a root span. */
  depth: number;
  /** When it started, in milliseconds after the trace began. */
  offsetMs: number;
  /** How long it took, in milliseconds. */
  durationMs: number;
  /** Its other attributes, as JSON text. */
  attributes: string;
  /**
   * Whether it is drawn as a root only because its parents loop back to
   * it: the stored hierarchy has no real root for it.
   */
  loopStart: boolean;
}

/** A trace laid out as a waterfall. */
export interface TraceLayout {
  /** The spans, each parent followed by its children in start order. */
  spans: TraceSpan[];
  /** From the first start to the last end, in milliseconds. */
  totalMs: number;
  /** When the trace began, in milliseconds since the epoch. */
  startMs: number;
  /** How many spans are drawn as roots because their parents loop. */
  loops: number;
}

/**
 * Lays out a trace's spans: parents before children, siblings by start,
 * and a span whose parent the trace lacks as a root.
 *
 * @param answer - Every column of the trace's spans.
 * @returns The waterfall.
 */
export function layoutTrace(answer: ObservabilityAnswer): TraceLayout {
  const rows = records(answer)
    .map((row) => {
      const start = timeMs(String(row.start_time ?? ""));
      const duration = typeof row.duration_ns === "number" ? row.duration_ns / 1e6 : 0;
      return { row, start, duration };
    })
    .filter((span) => Number.isFinite(span.start) && typeof span.row.span_id === "string");
  if (!rows.length) return { spans: [], totalMs: 0, startMs: 0, loops: 0 };
  const startMs = Math.min(...rows.map((span) => span.start));
  const endMs = Math.max(...rows.map((span) => span.start + span.duration));
  const ids = new Set(rows.map((span) => String(span.row.span_id)));
  const children = new Map<string | null, typeof rows>();
  for (const span of rows) {
    const parent = typeof span.row.parent_span_id === "string" ? span.row.parent_span_id : null;
    const key = parent && ids.has(parent) && parent !== span.row.span_id ? parent : null;
    const list = children.get(key) ?? [];
    list.push(span);
    children.set(key, list);
  }
  const spans: TraceSpan[] = [];
  const seen = new Set<string>();
  const visit = (parent: string | null, depth: number) => {
    const list = [...(children.get(parent) ?? [])].sort((a, b) => a.start - b.start);
    for (const span of list) {
      const id = String(span.row.span_id);
      if (seen.has(id)) continue;
      seen.add(id);
      const text = (column: string) => {
        const value = span.row[column];
        return value === null || value === undefined ? "" : String(value);
      };
      spans.push({
        id,
        // A loop's first span is drawn as a root (span ids are hex, so
        // the `root:` keys never clash with them).
        parent: parent?.startsWith("root:") ? null : parent,
        name: text("name") || "(unnamed)",
        service: text("service"),
        plugin: text("plugin"),
        status: text("status_code"),
        message: text("status_message"),
        depth,
        offsetMs: span.start - startMs,
        durationMs: span.duration,
        attributes: text("attributes"),
        loopStart: parent?.startsWith("root:") ?? false,
      });
      visit(id, depth + 1);
    }
  };
  visit(null, 0);
  // Spans that name each other as parents are no one's children: start
  // each loop at its earliest span, so every stored span is shown.
  // Every span left is in, or hangs below, a loop: follow its parents to
  // the loop and break it at the loop's earliest span, so spans hanging
  // below the loop stay under their parents.
  const byId = new Map(rows.map((span) => [String(span.row.span_id), span]));
  const parentOf = (id: string) => {
    const parent = byId.get(id)?.row.parent_span_id;
    return typeof parent === "string" && byId.has(parent) ? parent : null;
  };
  for (const span of [...rows].sort((a, b) => a.start - b.start)) {
    if (seen.has(String(span.row.span_id))) continue;
    const path: string[] = [];
    let at: string | null = String(span.row.span_id);
    while (at !== null && !path.includes(at)) {
      path.push(at);
      at = parentOf(at);
    }
    const loop = at === null ? path : path.slice(path.indexOf(at));
    const first = loop.map((id) => byId.get(id)!).reduce((a, b) => (b.start < a.start ? b : a));
    const id = String(first.row.span_id);
    children.set(`root:${id}`, [first]);
    visit(`root:${id}`, 0);
  }
  const loops = spans.filter((span) => span.loopStart).length;
  return { spans, totalMs: Math.max(endMs - startMs, 0), startMs, loops };
}

/**
 * A duration for people: microseconds, milliseconds or seconds.
 *
 * @param ms - Milliseconds.
 * @returns Such as `850 µs`, `12.4 ms` or `3.2 s`.
 */
export function formatMs(ms: number): string {
  if (ms === 0) return "0 ms";
  if (ms < 1) return `${Math.round(ms * 1000)} µs`;
  if (ms < 1000) return `${ms < 10 ? ms.toFixed(1) : Math.round(ms)} ms`;
  return `${(ms / 1000).toFixed(ms < 10_000 ? 2 : 1)} s`;
}

/**
 * A chart value for people.
 *
 * @param value - The value.
 * @param unit - What it counts.
 * @returns Such as `1,204` or `12.4 ms`.
 */
export function formatValue(value: number, unit: PanelUnit | "value"): string {
  if (unit === "ms") return formatMs(value);
  const digits = Number.isInteger(value) ? 0 : Math.abs(value) < 10 ? 2 : 1;
  // A value that would round to 0 keeps two significant digits instead,
  // in exponent form once it is too small to read as a decimal.
  if (value !== 0 && Math.abs(value) < 0.005) {
    return Math.abs(value) < 1e-4
      ? value.toExponential(1)
      : value.toLocaleString("en-US", { maximumSignificantDigits: 2 });
  }
  return value.toLocaleString("en-US", { maximumFractionDigits: digits });
}

/**
 * A span's other attributes, one per line.
 *
 * @param text - The JSON object the store keeps.
 * @returns Each key with its value as text; one line without a key when the
 *   store sent something else, so nothing it said is lost.
 */
export function attributeRows(text: string): [key: string, value: string][] {
  if (!text) return [];
  try {
    const value: unknown = JSON.parse(text, (_, one: unknown) => {
      // Read as a number it would lose digits, and an id must not.
      if (typeof one === "number" && Number.isInteger(one) && !Number.isSafeInteger(one)) {
        throw new RangeError("an integer too large to read");
      }
      return one;
    });
    if (typeof value === "object" && value !== null && !Array.isArray(value)) {
      return Object.entries(value).map(([key, one]) => [
        key,
        typeof one === "string" ? one : JSON.stringify(one),
      ]);
    }
  } catch {
    // Not JSON, or not safely read: shown as it is.
  }
  return [["", text]];
}
