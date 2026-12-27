import { useContext, useState } from "react";
import { ChartCard } from "@/components/observability/Chart";
import { PartialNotice } from "@/components/observability/PartialNotice";
import { QueryBuilder } from "@/components/observability/QueryBuilder";
import { ResultsTable } from "@/components/observability/ResultsTable";
import {
  failure,
  missingFrom,
  useStoreRead,
  type ChartOutcome,
  type ListOutcome,
} from "@/components/observability/useStoreRead";
import { PluginNamesContext } from "@/components/usePluginNames";
import { Button } from "@/components/ui/button";
import { queryObservability, type ObservabilityPartialNode } from "@/lib/api";
import { useKeyChanged } from "@/lib/hooks";
import {
  chartSql,
  datasetNames,
  DATASETS_SQL,
  listSql,
  SIGNALS,
  toChart,
  withoutEmptyColumns,
  type BuilderState,
  type PanelUnit,
  type TimeRange,
} from "@/lib/observability";
import { NO_PLUGIN_NAMES, type PluginNames } from "@/lib/pluginNames";

/** Most records the list shows. */
const LIST_ROWS = 200;

/**
 * Most datasets the picker offers: the most rows any query answers. One past
 * them is reached with a filter on the dataset's name.
 */
const DATASET_ROWS = 10_000;

/** Most rows a chart query may answer (buckets × series). */
export const CHART_ROWS = 10_000;

/** What one run of the query shows. */
interface Explored {
  /** The records it read. */
  title: string;
  /** Its chart. */
  chart: ChartOutcome;
  /** Its newest records. */
  list: ListOutcome;
  /** The branches either lacks. */
  partial: ObservabilityPartialNode[];
}

/**
 * Runs a query: its chart and its newest records, each with its own failure.
 *
 * @param query - The query.
 * @param names - The plugins' names, for a filter on one.
 * @param range - How far back.
 * @param signal - Ends it.
 * @returns What it shows.
 */
async function explore(
  query: BuilderState,
  names: PluginNames,
  range: TimeRange,
  signal: AbortSignal,
): Promise<Explored> {
  const now = Date.now();
  const start = new Date(now - range.ms).toISOString();
  const additive = query.measure === "count" || query.measure === "sum";
  const unit: PanelUnit | "value" =
    query.measure === "count" ? "count" : query.measureField === "duration_ns" ? "ms" : "value";
  const [chart, rows] = await Promise.allSettled([
    queryObservability({ sql: chartSql(query, range, names), start, max_rows: CHART_ROWS }, signal),
    queryObservability({ sql: listSql(query, names), start, max_rows: LIST_ROWS }, signal),
  ]);
  return {
    title: `${SIGNALS.find((one) => one.id === query.signal)?.label ?? "Records"} over time`,
    chart:
      chart.status === "fulfilled"
        ? {
            chart: toChart(chart.value, now - range.ms, now, range.bucketMs, additive),
            unit,
            error: null,
          }
        : { chart: null, error: failure(chart.reason) },
    list:
      rows.status === "fulfilled"
        ? {
            answer: query.signal === "data_points" ? withoutEmptyColumns(rows.value) : rows.value,
            error: null,
          }
        : { answer: null, error: failure(rows.reason) },
    partial: missingFrom(
      [chart, rows].map((one) => (one.status === "fulfilled" ? one.value.partial : [])),
    ),
  };
}

/**
 * Explore: a query put together from choices, its chart and its newest
 * records. It reads when it is opened, when the range changes and on Run.
 *
 * @param props - `query` ran last, and is in the address; `onRun` runs
 *   another; `active` is whether the tab shows.
 */
export function ExploreTab({
  active,
  range,
  query,
  onRun,
  onOpenTrace,
  onExpired,
}: {
  active: boolean;
  range: TimeRange;
  query: BuilderState;
  onRun: (query: BuilderState) => void;
  onOpenTrace: (traceId: string) => void;
  onExpired: () => void;
}) {
  const asked = JSON.stringify(query);
  const [draft, setDraft] = useState(query);
  // Another query came from the address (Back, or a link).
  if (useKeyChanged(asked)) setDraft(query);
  const names = useContext(PluginNamesContext);
  // A filter on a plugin finds nothing by its name before the names are read.
  const waits = names === null && query.filters.some((filter) => filter.field === "plugin");
  // The same query run again still reads again.
  const [runs, setRuns] = useState(0);
  const { value, error, busy } = useStoreRead(
    active && !waits ? `${range.key} ${runs} ${asked}` : null,
    (signal) => explore(query, names ?? NO_PLUGIN_NAMES, range, signal),
    onExpired,
  );
  const datasets = useStoreRead(
    active && draft.signal === "data_points" ? `${range.key} ${runs}` : null,
    async (signal) => {
      const start = new Date(Date.now() - range.ms).toISOString();
      return datasetNames(
        await queryObservability({ sql: DATASETS_SQL, start, max_rows: DATASET_ROWS }, signal),
      );
    },
    onExpired,
  );
  return (
    <>
      <form
        className="space-y-3"
        onSubmit={(event) => {
          event.preventDefault();
          setRuns((n) => n + 1);
          onRun(draft);
        }}
      >
        <QueryBuilder state={draft} datasets={datasets.value ?? []} onChange={setDraft} />
        <div className="flex flex-wrap items-center gap-x-3.5 gap-y-2">
          <Button type="submit" className="min-h-10" disabled={busy}>
            {busy ? "Running…" : "Run"}
          </Button>
          <span className="text-ink/70">
            Reads the last {range.label}; each point is {range.bucket}.
          </span>
        </div>
      </form>
      <PartialNotice nodes={value?.partial ?? []} />
      <ChartCard
        title={value?.title ?? "Records over time"}
        outcome={error ? { chart: null, error } : (value?.chart ?? null)}
        busy={busy}
      />
      <section className="space-y-2" aria-busy={busy}>
        <h2 className="font-display text-xl font-semibold text-ink">Newest records</h2>
        {value?.list.answer ? (
          <ResultsTable
            answer={value.list.answer}
            caption="Newest records"
            onOpenTrace={onOpenTrace}
          />
        ) : value?.list.error ? (
          <p className="text-brick-text">{value.list.error}</p>
        ) : (
          <p className="text-ink/70">Loading…</p>
        )}
      </section>
    </>
  );
}
