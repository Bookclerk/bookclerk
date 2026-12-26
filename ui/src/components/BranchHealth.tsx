/**
 * How a branch does, for Settings, Branches and the Status page.
 *
 * @module
 */
import type { ReactNode } from "react";
import type { ConfigNodeView, NodeStatusView } from "@/lib/api";
import { branchDetails, branchMeters, type BranchMeter } from "@/lib/branches";
import { age } from "@/lib/nodeFormat";
import { cn } from "@/lib/utils";

/**
 * What running plugins have set aside on a branch, with a line where the
 * whole machine is now.
 *
 * @param props - See {@link BranchMeter}; `stale` for one that no longer
 *   answers, whose bar is only its last.
 */
function Meter({ label, text, fill, mark, over, stale }: BranchMeter & { stale: boolean }) {
  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3">
        <span className="font-semibold text-ink">{label}</span>
        <span className={cn("text-[0.9375rem]/5", over ? "text-brick-text" : "text-ink/70")}>
          {text}
        </span>
      </div>
      {/* The words above say the same as the bar. */}
      <div className={cn("relative h-2.5", stale && "opacity-50")} aria-hidden>
        <div className="absolute inset-0 overflow-hidden rounded-full bg-ink/10">
          <div
            className={cn("h-full", over ? "bg-brick" : "bg-teal")}
            style={{ width: `${fill}%` }}
          />
        </div>
        {mark === null ? null : (
          <div
            className="absolute -inset-y-0.5 w-0.75 -translate-x-1/2 rounded-full bg-ink ring-1 ring-card"
            style={{ left: `${mark}%` }}
          />
        )}
      </div>
    </div>
  );
}

/**
 * Whether a branch answers and takes work, with a dot to find it by.
 *
 * @param props - `live` is whether it answers, `heard` when it last did, if
 *   known, and `resting` whether it takes no new work.
 */
export function LiveState({
  live,
  heard,
  resting = false,
}: {
  live: boolean;
  heard: string | null | undefined;
  resting?: boolean;
}) {
  return (
    <span className="inline-flex items-center gap-2 text-ink">
      <span
        className={cn("h-2.5 w-2.5 rounded-full", live && !resting ? "bg-teal" : "bg-brick")}
        aria-hidden
      />
      {!live
        ? `Offline${heard ? `, last heard from ${age(heard)}` : ""}`
        : resting
          ? "Takes no new work"
          : "Live"}
    </span>
  );
}

/**
 * What kind of branch it is, beside its name.
 *
 * @param props - The kind in words.
 */
export function KindTag({ children }: { children: ReactNode }) {
  return (
    <span className="rounded-full bg-ink/5 px-2.5 py-0.5 text-sm font-semibold text-ink/80">
      {children}
    </span>
  );
}

/**
 * A branch's processor and memory bars, side by side where there is room.
 *
 * @param props - Its latest report, and whether it still answers.
 */
export function BranchMeters({ status, live }: { status: NodeStatusView; live: boolean }) {
  return (
    <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,16rem),1fr))] gap-x-8 gap-y-3.5">
      {branchMeters(status).map((meter) => (
        <Meter key={meter.label} {...meter} stale={!live} />
      ))}
    </div>
  );
}

/**
 * The rest of what a branch reports, as names and values.
 *
 * @param props - The branch.
 */
export function BranchDetails({ node }: { node: ConfigNodeView }) {
  return (
    <dl className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,9rem),1fr))] gap-x-5 gap-y-2.5">
      {branchDetails(node).map(([term, value]) => (
        <div key={term}>
          <dt className="text-[0.9375rem]/5 text-ink/70">{term}</dt>
          <dd className="text-ink [overflow-wrap:anywhere]">{value}</dd>
        </div>
      ))}
    </dl>
  );
}

/** What the bar and the line of {@link BranchMeters} mean. */
export function MetersNote() {
  return (
    <p className="text-ink/70">
      The bar is what running plugins have set aside. The line is what the branch uses now.
    </p>
  );
}
