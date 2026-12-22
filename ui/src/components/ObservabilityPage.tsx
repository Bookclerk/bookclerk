import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { Plus, X } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { TimeSeriesChart } from "@/components/ObservabilityChart";
import { ResultsTable } from "@/components/ObservabilityResults";
import { TraceWaterfall } from "@/components/ObservabilityTrace";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  fetchObservabilityTrace,
  isApiError,
  queryObservability,
  signOut,
  type AuthRole,
  type ObservabilityAnswer,
  type ObservabilityPartialNode,
  type ObservabilityTraceResponse,
} from "@/lib/api";
import {
  attributeField,
  attributeKey,
  chartSql,
  DASHBOARD_PANELS,
  datasetNames,
  DATASETS_SQL,
  fieldsOf,
  isNumberField,
  isTraceId,
  listSql,
  MEASURES,
  newBuilder,
  NUMBER_OPS,
  panelSql,
  RANGES,
  SIGNALS,
  TEXT_OPS,
  timeRange,
  toChart,
  withoutEmptyColumns,
  type BuilderState,
  type Chart,
  type Filter,
  type FilterOp,
  type MeasureKind,
  type ObservabilitySignal,
  type PanelUnit,
  type RangeKey,
  type TimeRange,
} from "@/lib/observability";
import { cn, pageWidthClass } from "@/lib/utils";
import { useLoadOn } from "@/lib/hooks";

/** The page's tabs. */
type Tab = "explore" | "dashboards" | "trace";

/** The page's lookups: one per tab, and the custom SQL on Explore. */
type Lookup = Tab | "sql";

/** Every request the page may have in flight: its lookups, and the datasets to pick from. */
type Request = Lookup | "datasets";

/** The tabs in order, with their labels. */
const TABS: { id: Tab; label: string }[] = [
  { id: "explore", label: "Explore" },
  { id: "dashboards", label: "Dashboards" },
  { id: "trace", label: "Trace" },
];

/** Most records the Explore list shows. */
const LIST_ROWS = 200;

/**
 * Most datasets the picker offers: the most rows any query answers. One past
 * them is reached with a filter on the dataset's name.
 */
const DATASET_ROWS = 10_000;

/** Most rows a chart query may answer (buckets × series). */
const CHART_ROWS = 10_000;

/** The select style shared with the rest of Settings. */
const SELECT =
  "rounded-md border border-ink/15 bg-card-strong px-2.5 py-2 text-sm text-ink shadow-sm focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30";

/** The value a group-by or filter select keeps for "an attribute". */
const ATTRIBUTE_CHOICE = "attribute:";

/** One chart's answer. */
interface ChartResult {
  /** The chart, or `null` while it loads. */
  chart: Chart | null;
  /** What its values count. */
  unit: PanelUnit | "value";
  /** Why it failed, if it did. */
  error: string | null;
  /** The chart's title, from the query that drew it (Explore only). */
  title?: string;
}

/**
 * Words for a failed request.
 *
 * @param err - What was thrown.
 * @returns A sentence for the page.
 */
function failure(err: unknown): string {
  if (isApiError(err) && err.status === 404) return "No observability store runs on this node.";
  return err instanceof Error ? err.message : "The store did not answer.";
}

/** The nodes whose last minutes an answer lacks, as a notice. */
function PartialNotice({ nodes }: { nodes: ObservabilityPartialNode[] }) {
  if (!nodes.length) return null;
  return (
    <div
      role="status"
      className="rounded-lg border border-brick/30 bg-brick/5 px-4 py-3 text-sm text-ink"
    >
      <p className="font-medium">Some nodes' last few minutes are missing.</p>
      <ul className="mt-1 list-disc pl-5 text-xs text-ink/80">
        {nodes.map((node) => (
          <li key={node.node}>
            {node.node === "*" ? "Other nodes" : <span className="font-mono">{node.node}</span>}:{" "}
            {node.reason}
          </li>
        ))}
      </ul>
    </div>
  );
}

/**
 * The field choice behind a select value, asking for an attribute key when
 * the user picks "Attribute".
 *
 * @param props - The table, the field, and what changes it.
 */
function FieldPicker({
  signal,
  value,
  onChange,
  label,
  allowNone,
}: {
  signal: ObservabilitySignal;
  value: string | null;
  onChange: (field: string | null) => void;
  label: string;
  allowNone?: boolean;
}) {
  const key = value === null ? null : attributeKey(value);
  return (
    <span className="inline-flex flex-wrap items-center gap-1.5">
      <select
        aria-label={label}
        className={SELECT}
        value={value === null ? "" : key !== null ? ATTRIBUTE_CHOICE : value}
        onChange={(e) => {
          const next = e.target.value;
          onChange(next === "" ? null : next === ATTRIBUTE_CHOICE ? attributeField("") : next);
        }}
      >
        {allowNone ? <option value="">Nothing</option> : null}
        {fieldsOf(signal).map((field) => (
          <option key={field.name} value={field.name}>
            {field.label}
          </option>
        ))}
        <option value={ATTRIBUTE_CHOICE}>Attribute…</option>
      </select>
      {key !== null ? (
        <Input
          aria-label={`${label}: attribute key`}
          className="w-40"
          placeholder="http.route"
          value={key}
          onChange={(e) => onChange(attributeField(e.target.value))}
        />
      ) : null}
    </span>
  );
}

/** The value the dataset select keeps for "every dataset"; no dataset's name is empty. */
const EVERY_DATASET = "";

/**
 * Which plugin dataset the data points come from. The one picked stays
 * offered when the range read holds none of its points.
 *
 * @param props - The dataset picked, the ones the store holds, and what
 *   changes the choice.
 */
function DatasetPicker({
  value,
  datasets,
  onChange,
}: {
  value: string | null;
  datasets: string[];
  onChange: (dataset: string | null) => void;
}) {
  const offered = value === null || datasets.includes(value) ? datasets : [value, ...datasets];
  return (
    <>
      <span className="text-ink/70">of</span>
      <select
        aria-label="Dataset"
        className={SELECT}
        value={value ?? EVERY_DATASET}
        onChange={(e) => onChange(e.target.value === EVERY_DATASET ? null : e.target.value)}
      >
        <option value={EVERY_DATASET}>Every dataset</option>
        {offered.map((dataset) => (
          <option key={dataset} value={dataset}>
            {dataset}
          </option>
        ))}
      </select>
    </>
  );
}

/**
 * The Query Builder: a table, filters, a measure and what splits it.
 *
 * @param props - The builder, the datasets to pick from, and what changes it.
 */
function QueryBuilder({
  state,
  datasets,
  onChange,
}: {
  state: BuilderState;
  datasets: string[];
  onChange: (state: BuilderState) => void;
}) {
  const numbers = fieldsOf(state.signal).filter((f) => f.type === "number");
  const setFilter = (i: number, filter: Filter) =>
    onChange({ ...state, filters: state.filters.map((f, j) => (j === i ? filter : f)) });
  return (
    <div className="space-y-3 rounded-lg border border-ink/10 bg-card px-4 py-3 text-sm text-ink">
      <div className="flex flex-wrap items-center gap-2">
        <label className="font-medium" htmlFor="observability-signal">
          Show
        </label>
        <select
          id="observability-signal"
          className={SELECT}
          value={state.signal}
          onChange={(e) => onChange(newBuilder(e.target.value as ObservabilitySignal))}
        >
          {SIGNALS.map((signal) => (
            <option key={signal.id} value={signal.id}>
              {signal.label}
            </option>
          ))}
        </select>
        {state.signal === "data_points" ? (
          <DatasetPicker
            value={state.dataset}
            datasets={datasets}
            onChange={(dataset) => onChange({ ...state, dataset })}
          />
        ) : null}
        <span className="text-ink/70">measured as</span>
        <select
          aria-label="Measure"
          className={SELECT}
          value={state.measure}
          onChange={(e) => onChange({ ...state, measure: e.target.value as MeasureKind })}
        >
          {MEASURES.filter((m) => m.id === "count" || numbers.length).map((m) => (
            <option key={m.id} value={m.id}>
              {m.label}
            </option>
          ))}
        </select>
        {state.measure !== "count" ? (
          <select
            aria-label="Measured field"
            className={SELECT}
            value={state.measureField}
            onChange={(e) => onChange({ ...state, measureField: e.target.value })}
          >
            {numbers.map((field) => (
              <option key={field.name} value={field.name}>
                {field.label}
              </option>
            ))}
          </select>
        ) : null}
        <span className="text-ink/70">split by</span>
        <FieldPicker
          signal={state.signal}
          label="Split by"
          allowNone
          value={state.groupBy}
          onChange={(groupBy) => onChange({ ...state, groupBy })}
        />
      </div>
      {state.filters.map((filter, i) => {
        const ops = isNumberField(state.signal, filter.field) ? NUMBER_OPS : TEXT_OPS;
        return (
          <div key={i} className="flex flex-wrap items-center gap-2">
            <span className="w-10 text-ink/70">{i === 0 ? "where" : "and"}</span>
            <FieldPicker
              signal={state.signal}
              label={`Filter ${i + 1} field`}
              value={filter.field}
              onChange={(field) => {
                const next = field ?? "level";
                const nextOps = isNumberField(state.signal, next) ? NUMBER_OPS : TEXT_OPS;
                setFilter(i, {
                  ...filter,
                  field: next,
                  op: nextOps.includes(filter.op) ? filter.op : "is",
                });
              }}
            />
            <select
              aria-label={`Filter ${i + 1} comparison`}
              className={SELECT}
              value={filter.op}
              onChange={(e) => setFilter(i, { ...filter, op: e.target.value as FilterOp })}
            >
              {ops.map((op) => (
                <option key={op} value={op}>
                  {op}
                </option>
              ))}
            </select>
            <Input
              aria-label={`Filter ${i + 1} value`}
              className="w-48"
              inputMode={isNumberField(state.signal, filter.field) ? "decimal" : undefined}
              placeholder={filter.field === "duration_ns" ? "milliseconds" : "value"}
              value={filter.value}
              onChange={(e) => setFilter(i, { ...filter, value: e.target.value })}
            />
            <Button
              type="button"
              variant="ghost"
              className="px-2"
              aria-label={`Remove filter ${i + 1}`}
              onClick={() =>
                onChange({ ...state, filters: state.filters.filter((_, j) => j !== i) })
              }
            >
              <X aria-hidden="true" className="h-4 w-4" />
            </Button>
          </div>
        );
      })}
      <Button
        type="button"
        variant="ghost"
        className="px-2"
        onClick={() =>
          onChange({
            ...state,
            filters: [
              ...state.filters,
              { field: fieldsOf(state.signal)[0]?.name ?? "service", op: "is", value: "" },
            ],
          })
        }
      >
        <Plus aria-hidden="true" className="h-4 w-4" />
        Add a filter
      </Button>
    </div>
  );
}

/**
 * The Observability page: a Query Builder that charts and lists the
 * store's logs, spans, metrics and custom data points; built-in dashboards of the host's own
 * metrics; and a trace view that opens from any trace id. Only the
 * operator, Owners and Administrators reach it.
 *
 * @param props - Sign-out callback, navigation, and the session role.
 */
export function ObservabilityPage({
  onLogout,
  nav,
  role,
}: {
  onLogout: () => void;
  nav: AppNavProps;
  role?: AuthRole;
}) {
  const initialTrace = new URLSearchParams(window.location.search).get("trace") ?? "";
  const [tab, setTab] = useState<Tab>(isTraceId(initialTrace) ? "trace" : "explore");
  const [rangeKey, setRangeKey] = useState<RangeKey>("1h");
  const [builder, setBuilder] = useState<BuilderState>(() => newBuilder("logs"));
  const [datasets, setDatasets] = useState<string[]>([]);
  const [explore, setExplore] = useState<ChartResult>({ chart: null, unit: "count", error: null });
  const [list, setList] = useState<ObservabilityAnswer | null>(null);
  const [listError, setListError] = useState<string | null>(null);
  // Each lookup keeps its own missing nodes, so the notice matches what is shown.
  const [partials, setPartials] = useState<Record<Lookup, ObservabilityPartialNode[]>>({
    explore: [],
    dashboards: [],
    trace: [],
    sql: [],
  });
  const setPartial = useCallback(
    (lookup: Lookup, nodes: ObservabilityPartialNode[]) =>
      setPartials((prev) => ({ ...prev, [lookup]: nodes })),
    [],
  );
  const shownPartial =
    tab === "explore"
      ? [
          ...partials.explore,
          ...partials.sql.filter((n) => !partials.explore.some((m) => m.node === n.node)),
        ]
      : partials[tab];
  const [sql, setSql] = useState("");
  const [custom, setCustom] = useState<ObservabilityAnswer | null>(null);
  const [customError, setCustomError] = useState<string | null>(null);
  const [panels, setPanels] = useState<Record<string, ChartResult>>({});
  const [traceInput, setTraceInput] = useState(initialTrace);
  const [traceId, setTraceId] = useState(isTraceId(initialTrace) ? initialTrace.toLowerCase() : "");
  const [trace, setTrace] = useState<ObservabilityTraceResponse | null>(null);
  const [traceError, setTraceError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const logout = useRef(onLogout);
  /** The range the open trace was read over. */
  const traceRange = useRef<string | null>(null);
  const builderRef = useRef(builder);
  useEffect(() => {
    logout.current = onLogout;
    builderRef.current = builder;
  });
  /** The lookup in flight per tab; a newer one aborts it, so a late answer never lands. */
  const lookups = useRef<Record<Request, AbortController | null>>({
    explore: null,
    dashboards: null,
    trace: null,
    sql: null,
    datasets: null,
  });
  /** Aborts the tab's lookup in flight and starts the next one's. */
  const nextLookup = useCallback((kind: Request): AbortSignal => {
    lookups.current[kind]?.abort();
    const controller = new AbortController();
    lookups.current[kind] = controller;
    return controller.signal;
  }, []);
  useEffect(() => {
    const inFlight = lookups.current;
    return () => {
      for (const controller of Object.values(inFlight)) controller?.abort();
    };
  }, []);
  const range = timeRange(rangeKey);

  /** Signs out on 401; otherwise answers the failure's words. */
  const failed = useCallback((err: unknown): string | null => {
    if (isApiError(err) && err.status === 401) {
      logout.current();
      return null;
    }
    return failure(err);
  }, []);

  /**
   * Reads which datasets have points over `range`. When it fails the picker
   * keeps what it offers; Run shows why the store does not answer.
   */
  const loadDatasets = useCallback(
    async (range: TimeRange) => {
      const signal = nextLookup("datasets");
      try {
        const start = new Date(Date.now() - range.ms).toISOString();
        const answer = await queryObservability(
          { sql: DATASETS_SQL, start, max_rows: DATASET_ROWS },
          signal,
        );
        if (!signal.aborted) setDatasets(datasetNames(answer));
      } catch (err) {
        if (!signal.aborted) failed(err);
      }
    },
    [failed, nextLookup],
  );

  /** Keeps the builder's new state, reading the datasets once it needs them. */
  function changeBuilder(next: BuilderState) {
    if (next.signal === "data_points" && builder.signal !== "data_points") void loadDatasets(range);
    setBuilder(next);
  }

  const runExplore = useCallback(
    async (range: TimeRange) => {
      const state = builderRef.current;
      const now = Date.now();
      const start = new Date(now - range.ms).toISOString();
      const additive = state.measure === "count" || state.measure === "sum";
      const unit: PanelUnit | "value" =
        state.measure === "count" ? "count" : state.measureField === "duration_ns" ? "ms" : "value";
      if (state.signal === "data_points") void loadDatasets(range);
      const signal = nextLookup("explore");
      setBusy(true);
      setExplore((prev) => ({ ...prev, error: null }));
      setListError(null);
      const [chart, rows] = await Promise.allSettled([
        queryObservability({ sql: chartSql(state, range), start, max_rows: CHART_ROWS }, signal),
        queryObservability({ sql: listSql(state), start, max_rows: LIST_ROWS }, signal),
      ]);
      if (signal.aborted) return;
      setBusy(false);
      const missing: ObservabilityPartialNode[] = [];
      if (chart.status === "fulfilled") {
        missing.push(...chart.value.partial);
        setExplore({
          chart: toChart(chart.value, now - range.ms, now, range.bucketMs, additive),
          unit,
          error: null,
          title: `${SIGNALS.find((s) => s.id === state.signal)?.label ?? "Records"} over time`,
        });
      } else {
        setExplore({ chart: null, unit, error: failed(chart.reason) });
      }
      if (rows.status === "fulfilled") {
        setList(state.signal === "data_points" ? withoutEmptyColumns(rows.value) : rows.value);
        for (const node of rows.value.partial)
          if (!missing.some((m) => m.node === node.node)) missing.push(node);
      } else {
        setList(null);
        setListError(failed(rows.reason));
      }
      setPartial("explore", missing);
    },
    [failed, loadDatasets, nextLookup, setPartial],
  );

  const runDashboards = useCallback(
    async (range: TimeRange) => {
      const now = Date.now();
      const start = new Date(now - range.ms).toISOString();
      const signal = nextLookup("dashboards");
      setPanels({});
      const answers = await Promise.allSettled(
        DASHBOARD_PANELS.map((panel) =>
          queryObservability(
            { sql: panelSql(panel, range, start), start, max_rows: CHART_ROWS },
            signal,
          ),
        ),
      );
      if (signal.aborted) return;
      const next: Record<string, ChartResult> = {};
      const missing: ObservabilityPartialNode[] = [];
      DASHBOARD_PANELS.forEach((panel, i) => {
        const answer = answers[i];
        if (answer?.status === "fulfilled") {
          for (const node of answer.value.partial)
            if (!missing.some((m) => m.node === node.node)) missing.push(node);
          next[panel.id] = {
            chart: toChart(
              answer.value,
              now - range.ms,
              now,
              range.bucketMs,
              panel.unit === "count",
            ),
            unit: panel.unit,
            error: null,
          };
        } else {
          next[panel.id] = { chart: null, unit: panel.unit, error: failed(answer?.reason) };
        }
      });
      setPanels(next);
      setPartial("dashboards", missing);
    },
    [failed, nextLookup, setPartial],
  );

  const openTrace = useCallback(
    async (id: string, key: RangeKey) => {
      const range = timeRange(key);
      const wanted = id.trim().toLowerCase();
      setTab("trace");
      setTraceInput(wanted);
      const signal = nextLookup("trace");
      if (!isTraceId(wanted)) {
        setTraceError("A trace id is 32 hex digits.");
        return;
      }
      setTraceId(wanted);
      traceRange.current = key;
      setTrace(null);
      setPartial("trace", []);
      setTraceError(null);
      const url = new URL(window.location.href);
      url.searchParams.set("trace", wanted);
      window.history.replaceState(window.history.state, "", url);
      try {
        // A trace lookup reads a day back unless the page reads further.
        const start =
          range.ms > 86_400_000 ? new Date(Date.now() - range.ms).toISOString() : undefined;
        const answer = await fetchObservabilityTrace(wanted, start, signal);
        if (signal.aborted) return;
        setTrace(answer);
        setPartial("trace", answer.partial);
      } catch (err) {
        if (signal.aborted) return;
        setTraceError(failed(err));
      }
    },
    [failed, nextLookup, setPartial],
  );

  /** Reads what `nextTab` shows over the range `key`. */
  const readTab = useCallback(
    (nextTab: Tab, key: RangeKey) => {
      if (nextTab === "explore") void runExplore(timeRange(key));
      if (nextTab === "dashboards") void runDashboards(timeRange(key));
      // A trace read over another range is read again over this one (an
      // older trace may only now be in range). The trace tab reads
      // nothing else until a trace is opened.
      if (
        nextTab === "trace" &&
        traceId &&
        traceRange.current !== null &&
        traceRange.current !== key
      ) {
        void openTrace(traceId, key);
      }
    },
    [runExplore, runDashboards, openTrace, traceId],
  );

  function selectTab(next: Tab) {
    if (next === tab) return;
    setTab(next);
    readTab(next, rangeKey);
  }

  function selectRange(next: RangeKey) {
    if (next === rangeKey) return;
    setRangeKey(next);
    readTab(tab, next);
  }

  // The first tab's read, and a trace opened from the address, as the page
  // mounts.
  useLoadOn(null, async () => {
    readTab(tab, rangeKey);
    if (traceId) await openTrace(traceId, rangeKey);
  });

  async function runSql(event: FormEvent) {
    event.preventDefault();
    const signal = nextLookup("sql");
    setCustomError(null);
    try {
      const answer = await queryObservability(
        {
          sql,
          start: new Date(Date.now() - range.ms).toISOString(),
          max_rows: LIST_ROWS,
        },
        signal,
      );
      if (signal.aborted) return;
      setCustom(answer);
      setPartial("sql", answer.partial);
    } catch (err) {
      if (signal.aborted) return;
      setCustom(null);
      setPartial("sql", []);
      setCustomError(failed(err));
    }
  }

  async function onSignOut() {
    await signOut(role);
    onLogout();
  }

  return (
    <div className="flex h-full flex-col">
      <header className="sticky top-0 z-10 border-b border-ink/10 bg-paper/85 px-3 py-3 backdrop-blur-md sm:px-5">
        <div className={pageWidthClass}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
        </div>
      </header>
      {/* Focusable, so the page scrolls from the keyboard when nothing in it takes focus. */}
      <div
        className="flex-1 overflow-y-auto px-3 py-5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-teal/40 sm:px-5"
        tabIndex={0}
      >
        <main className={cn("space-y-5", pageWidthClass)}>
          <div className="flex flex-wrap items-end justify-between gap-3">
            <div className="space-y-1">
              <h1 className="font-display text-2xl font-semibold tracking-tight text-ink">
                Observability
              </h1>
              <p className="text-sm text-ink/70">
                The logs, traces and metrics this library's store keeps. Records can name people,
                books and paths, so only Administrators and the Owner see them.
              </p>
            </div>
            <div
              role="group"
              aria-label="Time range"
              className="flex rounded-md border border-ink/15 bg-card p-0.5"
            >
              {RANGES.map((r) => (
                <button
                  key={r.key}
                  type="button"
                  aria-pressed={r.key === rangeKey}
                  onClick={() => selectRange(r.key)}
                  className={cn(
                    "rounded px-2.5 py-1 text-xs font-medium focus-visible:outline focus-visible:outline-2 focus-visible:outline-teal",
                    r.key === rangeKey ? "bg-ink text-paper" : "text-ink/80 hover:bg-ink/5",
                  )}
                >
                  {r.label}
                </button>
              ))}
            </div>
          </div>
          <div
            role="tablist"
            aria-label="Observability views"
            className="flex gap-1 border-b border-ink/10"
          >
            {TABS.map((t) => (
              <button
                key={t.id}
                type="button"
                role="tab"
                id={`observability-tab-${t.id}`}
                aria-selected={tab === t.id}
                aria-controls="observability-panel"
                onClick={() => selectTab(t.id)}
                className={cn(
                  "-mb-px border-b-2 px-3 py-2 text-sm font-medium focus-visible:outline focus-visible:outline-2 focus-visible:outline-teal",
                  tab === t.id
                    ? "border-teal text-ink"
                    : "border-transparent text-ink/70 hover:text-ink",
                )}
              >
                {t.label}
              </button>
            ))}
          </div>
          <PartialNotice nodes={shownPartial} />
          <section
            id="observability-panel"
            role="tabpanel"
            aria-labelledby={`observability-tab-${tab}`}
            className="space-y-5"
          >
            {tab === "explore" ? (
              <>
                <QueryBuilder state={builder} datasets={datasets} onChange={changeBuilder} />
                <div className="flex items-center gap-3">
                  <Button type="button" onClick={() => void runExplore(range)} disabled={busy}>
                    {busy ? "Running…" : "Run"}
                  </Button>
                  <span className="text-xs text-ink/70">
                    Reads the last {range.label}; each point is {range.bucket}.
                  </span>
                </div>
                {explore.error ? (
                  <p className="text-sm text-brick-text">{explore.error}</p>
                ) : explore.chart ? (
                  <TimeSeriesChart
                    chart={explore.chart}
                    unit={explore.unit}
                    title={explore.title ?? "Records over time"}
                  />
                ) : (
                  <p className="text-sm text-ink/70">Loading…</p>
                )}
                <section className="space-y-2">
                  <h2 className="text-lg font-semibold text-ink">Newest records</h2>
                  {listError ? (
                    <p className="text-sm text-brick-text">{listError}</p>
                  ) : list ? (
                    <ResultsTable
                      answer={list}
                      caption="Newest records"
                      onOpenTrace={(id) => void openTrace(id, rangeKey)}
                    />
                  ) : (
                    <p className="text-sm text-ink/70">Loading…</p>
                  )}
                </section>
                <details className="space-y-2">
                  <summary
                    className="cursor-pointer text-sm font-medium text-ink"
                    onClick={() => {
                      if (!sql) setSql(listSql(builder));
                    }}
                  >
                    Write your own SQL
                  </summary>
                  <form onSubmit={(e) => void runSql(e)} className="mt-2 space-y-2">
                    <p className="text-xs text-ink/70">
                      One <code>SELECT</code> over <code>logs</code>, <code>spans</code>,{" "}
                      <code>metrics</code>, <code>data_points</code> or one dataset by its name, in
                      the last {range.label}. <code>attribute(attributes, 'key')</code> reads one
                      attribute.
                    </p>
                    <textarea
                      aria-label="SQL"
                      className="h-28 w-full rounded-md border border-ink/15 bg-card-strong px-3 py-2 font-mono text-xs text-ink shadow-sm focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30"
                      spellCheck={false}
                      value={sql}
                      onChange={(e) => setSql(e.target.value)}
                    />
                    <Button type="submit" variant="secondary" disabled={!sql.trim()}>
                      Run SQL
                    </Button>
                    {customError ? <p className="text-sm text-brick-text">{customError}</p> : null}
                    {custom ? (
                      <ResultsTable
                        answer={custom}
                        caption="Your query's rows"
                        onOpenTrace={(id) => void openTrace(id, rangeKey)}
                      />
                    ) : null}
                  </form>
                </details>
              </>
            ) : null}
            {tab === "dashboards" ? (
              <div className="grid gap-5 lg:grid-cols-2">
                {DASHBOARD_PANELS.map((panel) => {
                  const result = panels[panel.id];
                  return (
                    <section key={panel.id} className="space-y-2">
                      <div>
                        <h2 className="text-base font-semibold text-ink">{panel.title}</h2>
                        <p className="text-xs text-ink/70">{panel.description}</p>
                      </div>
                      {result?.error ? (
                        <p className="text-sm text-brick-text">{result.error}</p>
                      ) : result?.chart ? (
                        <TimeSeriesChart
                          chart={result.chart}
                          unit={panel.unit}
                          title={panel.title}
                        />
                      ) : (
                        <p className="text-sm text-ink/70">Loading…</p>
                      )}
                    </section>
                  );
                })}
              </div>
            ) : null}
            {tab === "trace" ? (
              <>
                <form
                  className="flex flex-wrap items-center gap-2"
                  onSubmit={(e) => {
                    e.preventDefault();
                    void openTrace(traceInput, rangeKey);
                  }}
                >
                  <Input
                    aria-label="Trace id"
                    className="w-[24rem] max-w-full font-mono"
                    placeholder="4bf92f3577b34da6a3ce929d0e0e4736"
                    value={traceInput}
                    onChange={(e) => setTraceInput(e.target.value)}
                  />
                  <Button type="submit">Open trace</Button>
                </form>
                {traceError ? (
                  <p className="text-sm text-brick-text">{traceError}</p>
                ) : trace && traceId ? (
                  <TraceWaterfall traceId={traceId} trace={trace} />
                ) : traceId ? (
                  <p className="text-sm text-ink/70">Loading…</p>
                ) : (
                  <p className="text-sm text-ink/70">
                    Open a trace from a record's trace id, or paste one from a log line or a
                    diagnostics report.
                  </p>
                )}
              </>
            ) : null}
          </section>
        </main>
      </div>
    </div>
  );
}
