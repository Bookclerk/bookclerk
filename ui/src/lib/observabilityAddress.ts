/**
 * What the Observability page shows, as its address: the tab, how far back
 * it reads, and the query, SQL or trace that is open. A link, a reload and
 * the browser's Back button then all lead to the same view.
 *
 * @module
 */
import {
  attributeKey,
  fieldsOf,
  isNumberField,
  isTraceId,
  MEASURES,
  newBuilder,
  NUMBER_OPS,
  RANGES,
  SIGNALS,
  TEXT_OPS,
  type BuilderState,
  type Filter,
  type ObservabilitySignal,
  type RangeKey,
} from "@/lib/observability";

/** One of the page's tabs. */
export type ObservabilityTab = "explore" | "dashboards" | "trace" | "sql";

/** The tabs in order, with their labels. */
export const TABS: { id: ObservabilityTab; label: string }[] = [
  { id: "explore", label: "Explore" },
  { id: "dashboards", label: "Dashboards" },
  { id: "trace", label: "Trace" },
  { id: "sql", label: "SQL" },
];

/** The range a fresh page reads. */
const DEFAULT_RANGE: RangeKey = "1h";

/** Everything the page's address says. */
export interface ObservabilityView {
  /** The open tab. */
  tab: ObservabilityTab;
  /** How far back every tab reads. */
  range: RangeKey;
  /** The query Explore ran last. */
  builder: BuilderState;
  /** The SQL that ran last; empty before the first. */
  sql: string;
  /** The open trace, 32 lower-case hex digits; empty for none. */
  trace: string;
}

/**
 * The page as it opens without an address of its own.
 *
 * @returns Explore over the last hour's logs.
 */
export function newView(): ObservabilityView {
  return { tab: "explore", range: DEFAULT_RANGE, builder: newBuilder("logs"), sql: "", trace: "" };
}

/**
 * The item of a list an address names.
 *
 * @param items - The list.
 * @param id - What the address says.
 * @returns The item, or `undefined` for anything not on the list.
 */
function named<T extends { id: string }>(items: readonly T[], id: string | null): T | undefined {
  return items.find((item) => item.id === id);
}

/**
 * Whether the builder offers a field for a table.
 *
 * @param signal - The table.
 * @param field - The field from the address.
 * @returns True for one of its columns or an attribute.
 */
function offered(signal: ObservabilitySignal, field: string): boolean {
  return attributeKey(field) !== null || fieldsOf(signal).some((f) => f.name === field);
}

/**
 * The query in an address. What the builder does not offer falls back to
 * what a fresh one shows, so an edited address never reads as something
 * else than the builder says.
 *
 * @param params - The address's parameters.
 * @returns The query.
 */
function readBuilder(params: URLSearchParams): BuilderState {
  const signal = named(SIGNALS, params.get("signal"))?.id ?? "logs";
  const fresh = newBuilder(signal);
  const of = params.get("of");
  const split = params.get("split");
  const ops = params.getAll("op");
  const values = params.getAll("value");
  const filters = params.getAll("where").flatMap((field, i): Filter[] => {
    const allowed = isNumberField(signal, field) ? NUMBER_OPS : TEXT_OPS;
    const op = allowed.find((one) => one === ops[i]);
    return op && offered(signal, field) ? [{ field, op, value: values[i] ?? "" }] : [];
  });
  return {
    signal,
    dataset: signal === "data_points" ? params.get("dataset") : null,
    filters,
    measure: named(MEASURES, params.get("measure"))?.id ?? "count",
    measureField: of !== null && isNumberField(signal, of) ? of : fresh.measureField,
    groupBy: split === null ? fresh.groupBy : split !== "" && offered(signal, split) ? split : null,
  };
}

/**
 * Reads the page's address.
 *
 * @param search - The query string.
 * @param before - What the page showed, if it was open: the address says
 *   nothing about the tabs it does not show, so they keep theirs.
 * @returns What to show.
 */
export function readView(search: string, before: ObservabilityView = newView()): ObservabilityView {
  const params = new URLSearchParams(search);
  const trace = params.get("trace")?.toLowerCase() ?? "";
  const opensTrace = isTraceId(trace);
  // A bare `?trace=<id>` is the address other pages and the logs link to.
  const tab = named(TABS, params.get("view"))?.id ?? (opensTrace ? "trace" : "explore");
  return {
    tab,
    range: RANGES.find((range) => range.key === params.get("range"))?.key ?? DEFAULT_RANGE,
    builder: tab === "explore" ? readBuilder(params) : before.builder,
    sql: tab === "sql" ? (params.get("sql") ?? "") : before.sql,
    trace: tab !== "trace" ? before.trace : opensTrace ? trace : "",
  };
}

/**
 * The address of what the page shows. What a fresh page would show anyway
 * is left out.
 *
 * @param view - What it shows.
 * @returns The query string, with its `?`, or empty.
 */
export function viewSearch(view: ObservabilityView): string {
  const params = new URLSearchParams();
  const { builder } = view;
  if (view.tab !== "explore" && !(view.tab === "trace" && view.trace)) params.set("view", view.tab);
  if (view.range !== DEFAULT_RANGE) params.set("range", view.range);
  if (view.tab === "trace" && view.trace) params.set("trace", view.trace);
  if (view.tab === "sql" && view.sql) params.set("sql", view.sql);
  if (view.tab === "explore") {
    const fresh = newBuilder(builder.signal);
    if (builder.signal !== "logs") params.set("signal", builder.signal);
    if (builder.dataset !== null) params.set("dataset", builder.dataset);
    if (builder.measure !== "count") {
      params.set("measure", builder.measure);
      params.set("of", builder.measureField);
    }
    if (builder.groupBy !== fresh.groupBy) params.set("split", builder.groupBy ?? "");
    for (const filter of builder.filters) {
      params.append("where", filter.field);
      params.append("op", filter.op);
      params.append("value", filter.value);
    }
  }
  const search = params.toString();
  return search ? `?${search}` : "";
}
