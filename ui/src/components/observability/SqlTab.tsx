import { useState } from "react";
import { PartialNotice } from "@/components/observability/PartialNotice";
import { ResultsTable } from "@/components/observability/ResultsTable";
import { useStoreRead } from "@/components/observability/useStoreRead";
import { Button } from "@/components/ui/button";
import { queryObservability } from "@/lib/api";
import { useKeyChanged } from "@/lib/hooks";
import type { TimeRange } from "@/lib/observability";

/** Most rows the answer shows. */
const SQL_ROWS = 200;

/**
 * SQL: a query of the reader's own over the range.
 *
 * @param props - `sql` ran last, and is in the address (empty for none);
 *   `suggestion` is what the box starts with then (empty until it is known); `onRun` runs another;
 *   `active` is whether the tab shows.
 */
export function SqlTab({
  active,
  range,
  sql,
  suggestion,
  onRun,
  onOpenTrace,
  onExpired,
}: {
  active: boolean;
  range: TimeRange;
  sql: string;
  suggestion: string;
  onRun: (sql: string) => void;
  onOpenTrace: (traceId: string) => void;
  onExpired: () => void;
}) {
  const [typed, setTyped] = useState<string | null>(null);
  // Another query came from the address (Back, or a link).
  if (useKeyChanged(sql)) setTyped(null);
  const draft = typed ?? (sql || suggestion);
  const [runs, setRuns] = useState(0);
  const { value, error, busy } = useStoreRead(
    active && sql ? `${range.key} ${runs} ${sql}` : null,
    (signal) =>
      queryObservability(
        { sql, start: new Date(Date.now() - range.ms).toISOString(), max_rows: SQL_ROWS },
        signal,
      ),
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
        <p id="observability-sql-help" className="max-w-[75ch] text-ink/70">
          One <code>SELECT</code> over <code>logs</code>, <code>spans</code>, <code>metrics</code>,{" "}
          <code>data_points</code> or one dataset by its name, in the last {range.label}.{" "}
          <code>attribute(attributes, &apos;key&apos;)</code> reads one attribute. Plugins are shown
          by name here, but stored by key, so{" "}
          <code>strpos(plugin, &apos;audible&apos;) &gt; 0</code> finds one.
        </p>
        <textarea
          aria-label="SQL"
          aria-describedby="observability-sql-help"
          className="block h-32 w-full rounded-md border border-ink/15 bg-card-strong px-3.5 py-3 font-mono text-[0.9375rem]/6 text-ink shadow-sm focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30"
          spellCheck={false}
          value={draft}
          onChange={(event) => setTyped(event.target.value)}
        />
        <Button type="submit" className="min-h-10" disabled={busy || !draft.trim()}>
          {busy ? "Running…" : "Run SQL"}
        </Button>
      </form>
      {sql && error ? (
        <p role="alert" className="text-brick-text">
          {error}
        </p>
      ) : sql && value ? (
        <div className="space-y-5" aria-busy={busy}>
          <PartialNotice nodes={value.partial} />
          <ResultsTable answer={value} caption="Your query's rows" onOpenTrace={onOpenTrace} />
        </div>
      ) : null}
    </>
  );
}
