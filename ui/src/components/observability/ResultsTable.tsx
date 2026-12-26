import { usePluginNames } from "@/components/usePluginNames";
import type { ObservabilityAnswer, ObservabilityCell } from "@/lib/api";
import { isTraceId, timeMs } from "@/lib/observability";
import { namePluginKeys, type PluginNames } from "@/lib/pluginNames";
import { cn } from "@/lib/utils";

/** Columns whose text is a time. */
const TIME_COLUMNS = new Set(["time", "start_time", "end_time", "bucket"]);

/**
 * A cell as text: times in local time with milliseconds, plugins by name,
 * the rest as sent.
 *
 * @param column - The cell's column.
 * @param value - The cell.
 * @param names - The plugins' names.
 * @returns What the table shows.
 */
function cellText(column: string, value: ObservabilityCell, names: PluginNames): string {
  if (value === null) return "—";
  if (typeof value === "string" && TIME_COLUMNS.has(column)) {
    const ms = timeMs(value);
    if (Number.isFinite(ms)) {
      const date = new Date(ms);
      return `${date.toLocaleString("en-US", {
        month: "short",
        day: "numeric",
        hour: "2-digit",
        minute: "2-digit",
        second: "2-digit",
        hour12: false,
      })}.${String(date.getMilliseconds()).padStart(3, "0")}`;
    }
  }
  if (typeof value === "number") {
    // Rounding must not turn a small value into 0: show it in full.
    const rounded = value.toLocaleString("en-US", { maximumFractionDigits: 3 });
    return value !== 0 && Math.abs(value) < 0.001 ? value.toExponential(3) : rounded;
  }
  return namePluginKeys(String(value), names);
}

/**
 * The rows a query answered, as a table. A trace id opens that trace.
 *
 * @param props - The answer, a caption, and what opens a trace.
 */
export function ResultsTable({
  answer,
  caption,
  onOpenTrace,
}: {
  answer: ObservabilityAnswer;
  caption: string;
  onOpenTrace?: (traceId: string) => void;
}) {
  const names = usePluginNames();
  if (!answer.rows.length) {
    return (
      <p className="rounded-xl bg-card px-4 py-8 text-center text-ink/70 shadow-sm ring-1 ring-ink/5">
        {answer.truncated
          ? "Records matched, but not even one fit in the answer's size limit. Choose fewer or smaller columns."
          : "No records match."}
      </p>
    );
  }
  return (
    <div className="space-y-2">
      {/* The table scrolls on narrow screens, so keyboards can reach it too. */}
      <div
        className="max-h-[min(36rem,85dvh)] overflow-auto rounded-xl bg-card shadow-sm ring-1 ring-ink/5 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
        tabIndex={0}
        role="region"
        aria-label={caption}
      >
        <table className="w-full text-left text-[0.9375rem]/5.5 text-ink">
          <caption className="sr-only">{caption}</caption>
          <thead className="sticky top-0 bg-card shadow-[0_1px_0] shadow-ink/10">
            <tr>
              {answer.columns.map((column, c) => (
                <th key={c} scope="col" className="whitespace-nowrap px-3.5 py-2.5 font-semibold">
                  {column}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {answer.rows.map((row, r) => (
              <tr key={r} className="border-t border-ink/5 align-top">
                {answer.columns.map((column, c) => {
                  const value = row[c] ?? null;
                  return (
                    <td
                      key={c}
                      className={cn(
                        "px-3.5 py-2",
                        typeof value === "number" && "tabular-nums",
                        column === "body" || column === "attributes"
                          ? "min-w-[18rem] [overflow-wrap:anywhere]"
                          : "whitespace-nowrap",
                      )}
                    >
                      {column.endsWith("trace_id") && isTraceId(value) && onOpenTrace ? (
                        <button
                          type="button"
                          className="font-mono text-teal-text underline decoration-teal/40 underline-offset-2 hover:decoration-teal focus-visible:outline focus-visible:outline-2 focus-visible:outline-teal"
                          onClick={() => onOpenTrace(value)}
                          title="Open this trace"
                        >
                          {value.slice(0, 8)}…
                        </button>
                      ) : (
                        <span className={cn(column.endsWith("_id") && "font-mono")}>
                          {cellText(column, value, names)}
                        </span>
                      )}
                    </td>
                  );
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {answer.truncated ? (
        <p className="text-ink/70">
          More records matched than are shown. Narrow the range or add filters.
        </p>
      ) : null}
    </div>
  );
}
