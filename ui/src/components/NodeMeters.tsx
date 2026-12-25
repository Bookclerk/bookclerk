import type { NodeStatusView } from "@/lib/api";
import { cores, size } from "@/lib/nodeFormat";
import { cn } from "@/lib/utils";

/**
 * A committed-over-budget bar: the filled part is what running guests
 * reserve, the marker what the machine measures in use. `stale` fades the bar of a node that no longer answers.
 */
function Meter({
  label,
  committed,
  measured,
  budget,
  text,
  stale,
}: {
  label: string;
  committed: number;
  measured: number | null;
  budget: number | null;
  text: string;
  stale: boolean;
}) {
  const scale = budget && budget > 0 ? budget : 1;
  const fill = Math.min(100, (committed / scale) * 100);
  const mark = measured == null ? null : Math.min(100, (measured / scale) * 100);
  const over = budget != null && committed > budget;
  return (
    <div className="grid gap-1">
      <div className="flex items-baseline justify-between gap-2 text-xs">
        <span className="font-medium text-ink/70">{label}</span>
        <span className={cn("font-mono text-[11px]", over ? "text-brick-text" : "text-ink/70")}>
          {text}
        </span>
      </div>
      <div
        className={cn(
          "relative h-1.5 overflow-hidden rounded-full bg-ink/10",
          stale && "opacity-50",
        )}
      >
        <div
          className={cn("h-full rounded-full", over ? "bg-brick" : "bg-teal")}
          style={{ width: `${fill}%` }}
        />
        {mark != null ? (
          <div className="absolute inset-y-0 w-0.5 bg-ink/60" style={{ left: `${mark}%` }} />
        ) : null}
      </div>
    </div>
  );
}

/**
 * Capacity, budget, accounting, and availability from one heartbeat.
 *
 * @param props - The node's latest heartbeat, and whether it is only its last.
 */
export function NodeMeters({ status, stale }: { status: NodeStatusView; stale: boolean }) {
  const memoryUsed =
    status.memory_bytes != null && status.memory_available_bytes != null
      ? status.memory_bytes - status.memory_available_bytes
      : null;
  return (
    <div className="grid gap-3 sm:grid-cols-2">
      <Meter
        label="CPU"
        stale={stale}
        committed={status.reserved.cpu_millicores}
        measured={status.cpu_used_millicores}
        budget={status.cpu_budget_millicores}
        text={`${cores(status.reserved.cpu_millicores)} reserved / ${cores(
          status.cpu_budget_millicores,
        )} budget of ${cores(status.cpu_millicores)} ${status.cpu_millicores === 1000 ? "core" : "cores"}${
          status.cpu_used_millicores != null ? ` · ${cores(status.cpu_used_millicores)} in use` : ""
        }`}
      />
      <Meter
        label="Memory"
        stale={stale}
        committed={status.reserved.memory_bytes}
        measured={memoryUsed}
        budget={status.memory_budget_bytes}
        text={`${size(status.reserved.memory_bytes)} reserved / ${size(
          status.memory_budget_bytes,
        )} budget of ${size(status.memory_bytes)}${
          status.memory_available_bytes != null
            ? ` · ${size(status.memory_available_bytes)} free`
            : ""
        }`}
      />
    </div>
  );
}
