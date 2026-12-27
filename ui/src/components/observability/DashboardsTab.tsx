import { ChartCard } from "@/components/observability/Chart";
import { CHART_ROWS } from "@/components/observability/ExploreTab";
import { PartialNotice } from "@/components/observability/PartialNotice";
import {
  failure,
  missingFrom,
  useStoreRead,
  type ChartOutcome,
} from "@/components/observability/useStoreRead";
import { queryObservability, type ObservabilityPartialNode } from "@/lib/api";
import { DASHBOARD_PANELS, panelSql, toChart, type TimeRange } from "@/lib/observability";

/** Every dashboard chart of one read. */
interface Dashboards {
  /** Each panel's chart, in the panels' order. */
  charts: ChartOutcome[];
  /** The branches any of them lacks. */
  partial: ObservabilityPartialNode[];
}

/**
 * Reads every built-in chart.
 *
 * @param range - How far back.
 * @param signal - Ends it.
 * @returns The charts, each with its own failure.
 */
async function readDashboards(range: TimeRange, signal: AbortSignal): Promise<Dashboards> {
  const now = Date.now();
  const start = new Date(now - range.ms).toISOString();
  const answers = await Promise.allSettled(
    DASHBOARD_PANELS.map((panel) =>
      queryObservability(
        { sql: panelSql(panel, range, start), start, max_rows: CHART_ROWS },
        signal,
      ),
    ),
  );
  return {
    charts: DASHBOARD_PANELS.map(({ unit }, i): ChartOutcome => {
      const answer = answers[i];
      if (answer?.status !== "fulfilled") return { chart: null, error: failure(answer?.reason) };
      const chart = toChart(answer.value, now - range.ms, now, range.bucketMs, unit === "count");
      return { chart, unit, error: null };
    }),
    partial: missingFrom(
      answers.map((one) => (one.status === "fulfilled" ? one.value.partial : [])),
    ),
  };
}

/**
 * Dashboards: the built-in charts of the library's own metrics.
 *
 * @param props - `active` is whether the tab shows.
 */
export function DashboardsTab({
  active,
  range,
  onExpired,
}: {
  active: boolean;
  range: TimeRange;
  onExpired: () => void;
}) {
  const { value, error, busy } = useStoreRead(
    active ? range.key : null,
    (signal) => readDashboards(range, signal),
    onExpired,
  );
  return (
    <>
      <PartialNotice nodes={value?.partial ?? []} />
      <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,29rem),1fr))] items-start gap-5">
        {DASHBOARD_PANELS.map((panel, i) => (
          <ChartCard
            key={panel.id}
            title={panel.title}
            sub={panel.description}
            outcome={error ? { chart: null, error } : (value?.charts[i] ?? null)}
            busy={busy}
          />
        ))}
      </div>
    </>
  );
}
