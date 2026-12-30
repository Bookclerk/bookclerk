import { Fragment, useState } from "react";
import { AlertTriangle, ChevronDown, ChevronRight } from "lucide-react";
import { ResultsTable } from "@/components/observability/ResultsTable";
import { usePluginNames } from "@/components/usePluginNames";
import type { ObservabilityTraceResponse } from "@/lib/api";
import { attributeRows, formatMs, layoutTrace, project } from "@/lib/observability";
import { namePluginKeys, pluginLabel } from "@/lib/pluginNames";
import { cn } from "@/lib/utils";

/** The columns of a trace's log lines the page shows. */
const LOG_COLUMNS = ["time", "level", "body", "service", "plugin", "span_id"];

/**
 * One trace as a waterfall: every span on its own row, indented under its
 * parent and drawn where it ran in the trace, then the log lines written
 * inside it. A row opens to show the span's attributes.
 *
 * @param props - The trace and its id.
 */
export function TraceWaterfall({
  traceId,
  trace,
}: {
  traceId: string;
  trace: ObservabilityTraceResponse;
}) {
  const [open, setOpen] = useState<string | null>(null);
  const names = usePluginNames();
  const layout = layoutTrace(trace.spans);
  const errors = layout.spans.filter((span) => span.status === "error").length;
  return (
    <div className="space-y-5">
      <p className="flex flex-wrap items-baseline gap-x-4 gap-y-1 text-ink/70">
        <span className="font-mono text-[0.9375rem] text-ink [overflow-wrap:anywhere]">
          {traceId}
        </span>
        <span>
          {layout.spans.length} span{layout.spans.length === 1 ? "" : "s"},{" "}
          {formatMs(layout.totalMs)}
        </span>
        {errors ? (
          <span className="inline-flex items-center gap-1.5 font-semibold text-brick-text">
            <AlertTriangle aria-hidden="true" className="h-4 w-4" />
            {errors} failed
          </span>
        ) : null}
      </p>
      {layout.loops ? (
        <p
          role="note"
          className="flex items-start gap-2.5 rounded-xl bg-brick/10 px-4.5 py-3.5 text-ink"
        >
          <AlertTriangle aria-hidden="true" className="mt-0.5 h-4.5 w-4.5 shrink-0" />
          <span>
            {layout.loops === 1
              ? "Some spans name each other as parents, so they have no real root."
              : `${layout.loops} groups of spans name each other as parents, so they have no real root.`}{" "}
            Each group starts at its earliest span, marked “parent loop”, and its hierarchy may be
            incomplete.
          </span>
        </p>
      ) : null}
      {layout.spans.length === 0 ? (
        <p className="rounded-xl bg-card px-4 py-8 text-center text-ink/70 shadow-sm ring-1 ring-ink/5">
          The store holds no spans of this trace in the range. Traces may be off, or the trace is
          older than the range.
        </p>
      ) : (
        <ol
          className="divide-y divide-ink/10 rounded-xl bg-card py-1 shadow-sm ring-1 ring-ink/5"
          aria-label="Spans"
        >
          {layout.spans.map((span) => {
            const left = layout.totalMs ? (span.offsetMs / layout.totalMs) * 100 : 0;
            const width = layout.totalMs ? (span.durationMs / layout.totalMs) * 100 : 100;
            const failed = span.status === "error";
            const expanded = open === span.id;
            return (
              <li key={span.id}>
                <button
                  type="button"
                  aria-expanded={expanded}
                  onClick={() => setOpen(expanded ? null : span.id)}
                  className="grid min-h-11 w-full grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3.5 gap-y-1.5 px-3.5 py-2 text-left text-base/5 hover:bg-ink/5 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal sm:grid-cols-[minmax(12rem,2fr)_3fr_4.5rem] md:px-5"
                >
                  <span
                    className="flex min-w-0 items-center gap-1.5"
                    style={{ paddingLeft: `${Math.min(span.depth, 12) * 0.75}rem` }}
                  >
                    {expanded ? (
                      <ChevronDown aria-hidden="true" className="h-4 w-4 shrink-0 text-ink/70" />
                    ) : (
                      <ChevronRight aria-hidden="true" className="h-4 w-4 shrink-0 text-ink/70" />
                    )}
                    {failed ? (
                      <AlertTriangle
                        aria-label="Failed"
                        className="h-4 w-4 shrink-0 text-brick-text"
                      />
                    ) : null}
                    <span className="truncate font-semibold text-ink">{span.name}</span>
                    {span.loopStart ? (
                      <span className="shrink-0 rounded-sm bg-brick/10 px-1 text-sm text-brick-text">
                        parent loop
                      </span>
                    ) : null}
                  </span>
                  <span
                    className="relative col-span-full row-start-2 h-3.5 rounded-sm bg-ink/5 sm:col-span-1 sm:row-start-auto"
                    aria-hidden="true"
                  >
                    <span
                      className={cn(
                        "absolute inset-y-0 rounded-sm",
                        failed ? "bg-brick" : "bg-teal",
                      )}
                      style={{ left: `${left}%`, width: `max(2px, ${width}%)` }}
                    />
                  </span>
                  <span className="text-right tabular-nums text-ink/70">
                    {formatMs(span.durationMs)}
                  </span>
                </button>
                {expanded ? (
                  <dl className="grid grid-cols-[minmax(5rem,auto)_minmax(0,1fr)] gap-x-4 gap-y-1 px-3.5 pb-4 pt-1 text-[0.9375rem]/5.5 text-ink [overflow-wrap:anywhere] md:pl-11">
                    <dt className="text-ink/70">Started</dt>
                    <dd>{formatMs(span.offsetMs)} into the trace</dd>
                    {span.service || span.plugin ? (
                      <>
                        <dt className="text-ink/70">Ran in</dt>
                        <dd>
                          {[span.service, span.plugin && pluginLabel(span.plugin, names)]
                            .filter(Boolean)
                            .join(" · ")}
                        </dd>
                      </>
                    ) : null}
                    <dt className="text-ink/70">Status</dt>
                    <dd>
                      {span.status || "unset"}
                      {span.message ? `: ${namePluginKeys(span.message, names)}` : ""}
                    </dd>
                    <dt className="text-ink/70">Span id</dt>
                    <dd className="font-mono">{span.id}</dd>
                    {attributeRows(span.attributes).map(([key, value]) => (
                      <Fragment key={key}>
                        <dt className="font-mono text-ink/70">{key || "Attributes"}</dt>
                        <dd className="font-mono">{namePluginKeys(value, names)}</dd>
                      </Fragment>
                    ))}
                  </dl>
                ) : null}
              </li>
            );
          })}
        </ol>
      )}
      {trace.spans.truncated ? (
        <p className="text-ink/70">The trace has more spans than are shown.</p>
      ) : null}
      <section className="space-y-2">
        <h2 className="font-display text-xl font-semibold text-ink">Log lines in this trace</h2>
        <ResultsTable answer={project(trace.logs, LOG_COLUMNS)} caption="Log lines in this trace" />
      </section>
    </div>
  );
}
