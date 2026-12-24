import { useState } from "react";
import { PartialNotice } from "@/components/observability/PartialNotice";
import { TraceWaterfall } from "@/components/observability/TraceWaterfall";
import { useStoreRead } from "@/components/observability/useStoreRead";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { fetchObservabilityTrace } from "@/lib/api";
import { useKeyChanged, useStoredDraft } from "@/lib/hooks";
import { isTraceId, type TimeRange } from "@/lib/observability";

/** How far back a trace is looked for when the page reads less, in milliseconds. */
const DAY_MS = 86_400_000;

/**
 * Trace: one trace as a waterfall, opened from a record's trace id, a link
 * or an id typed here.
 *
 * @param props - `traceId` is the open trace (empty for none) and `onOpen`
 *   opens another; `active` is whether the tab shows.
 */
export function TraceTab({
  active,
  range,
  traceId,
  onOpen,
  onExpired,
}: {
  active: boolean;
  range: TimeRange;
  traceId: string;
  onOpen: (traceId: string) => void;
  onExpired: () => void;
}) {
  const [draft, setDraft] = useStoredDraft(traceId);
  const [refused, setRefused] = useState(false);
  if (useKeyChanged(traceId)) setRefused(false);
  const [asks, setAsks] = useState(0);
  // A trace is looked for a day back unless the page reads further.
  const reach = range.ms > DAY_MS ? range.ms : null;
  const { value, error, busy } = useStoreRead(
    active && traceId ? `${traceId} ${reach} ${asks}` : null,
    async (signal) => {
      const start = reach === null ? undefined : new Date(Date.now() - reach).toISOString();
      return { traceId, trace: await fetchObservabilityTrace(traceId, start, signal) };
    },
    onExpired,
  );
  // The last trace stays while a newer one of the same id is read, no other.
  const shown = value?.traceId === traceId ? value : null;
  return (
    <>
      <form
        className="flex flex-wrap items-center gap-2.5"
        onSubmit={(event) => {
          event.preventDefault();
          const wanted = draft.trim().toLowerCase();
          setRefused(!isTraceId(wanted));
          if (!isTraceId(wanted)) return;
          setDraft(wanted);
          setAsks((n) => n + 1);
          onOpen(wanted);
        }}
      >
        <Input
          aria-label="Trace id"
          aria-invalid={refused || undefined}
          aria-describedby={refused ? "trace-id-problem" : undefined}
          className="min-h-10 max-w-[27rem] flex-1 basis-64 font-mono text-[0.9375rem]"
          placeholder="4bf92f3577b34da6a3ce929d0e0e4736"
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
        />
        <Button type="submit" variant="secondary" className="min-h-10">
          Open trace
        </Button>
      </form>
      {refused ? (
        <p id="trace-id-problem" role="alert" className="font-semibold text-brick-text">
          A trace id is 32 hex digits.
        </p>
      ) : null}
      {!traceId ? (
        <p className="text-ink/70">
          Open a trace from a record&apos;s trace id, or paste one from a log line or a diagnostics
          report.
        </p>
      ) : error ? (
        <p role="alert" className="text-brick-text">
          {error}
        </p>
      ) : shown ? (
        <div className="space-y-5" aria-busy={busy}>
          <PartialNotice nodes={shown.trace.partial} />
          <TraceWaterfall traceId={traceId} trace={shown.trace} />
        </div>
      ) : (
        <p role="status" className="text-ink/70">
          Loading…
        </p>
      )}
    </>
  );
}
