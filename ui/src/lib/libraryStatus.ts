/**
 * The figures at the top of the Status page.
 *
 * @module
 */
import type { LibrarySummary } from "@/lib/api";
import { cores, size } from "@/lib/nodeFormat";

/** One headline figure of the library. */
export interface LibraryFigure {
  /** The figure itself, such as `2 of 3`. */
  value: string;
  /** What it counts. */
  label: string;
  /** The rest of the story; empty when there is none. */
  detail: string;
  /** Something needs a person. */
  alarm: boolean;
}

/**
 * A share of a whole in whole percent.
 *
 * @param part - The share.
 * @param whole - The whole.
 * @returns Such as `34%`; `0%` of nothing. A share that would round to
 *   nothing says so.
 */
function share(part: number, whole: number): string {
  if (part <= 0 || whole <= 0) return "0%";
  const percent = Math.round((part / whole) * 100);
  return percent === 0 ? "under 1%" : `${percent}%`;
}

/**
 * A count with its noun.
 *
 * @param n - How many.
 * @param one - The noun for one.
 * @param many - The noun for any other number.
 * @returns Such as `1 job` or `3 jobs`.
 */
function count(n: number, one: string, many: string): string {
  return `${n} ${n === 1 ? one : many}`;
}

/**
 * How the whole library does, in four figures.
 *
 * @param library - The library's counters.
 * @returns Branches, processor, memory and work, in that order.
 */
export function libraryFigures(library: LibrarySummary): LibraryFigure[] {
  const { deliveries } = library;
  const cpu = library.cpu_budget_millicores;
  // Zero when no branch could read its memory: nothing is a share of it.
  const memory = library.memory_budget_bytes;
  const kinds = [
    library.branch_nodes > 0
      ? `${count(library.branch_nodes, "keeps its", "keep their")} own database`
      : "",
    library.drained > 0 ? `${count(library.drained, "takes", "take")} no new work` : "",
  ];
  const messages = [
    deliveries.pending > 0 ? `${deliveries.pending} waiting` : "",
    deliveries.running > 0 ? `${deliveries.running} on the way` : "",
    deliveries.dead_letter > 0 ? `${deliveries.dead_letter} stopped after too many tries` : "",
  ].filter(Boolean);
  return [
    {
      value: `${library.live} of ${library.nodes}`,
      label: library.nodes === 1 ? "branch live" : "branches live",
      detail: kinds.filter(Boolean).join(", "),
      alarm: library.live < library.nodes,
    },
    {
      value: share(library.cpu_reserved_millicores, cpu),
      label: "of the processor set aside",
      detail: `${cores(library.cpu_reserved_millicores)} of ${cores(cpu)} ${
        cpu === 1000 ? "core" : "cores"
      }, ${count(library.running_guests, "plugin", "plugins")} running`,
      alarm: library.cpu_reserved_millicores > cpu,
    },
    {
      value: memory > 0 ? share(library.memory_reserved_bytes, memory) : "?",
      label: "of the memory set aside",
      detail: `${size(library.memory_reserved_bytes)} of ${size(memory || null)}`,
      alarm: memory > 0 && library.memory_reserved_bytes > memory,
    },
    {
      value: String(library.active_jobs),
      label: library.active_jobs === 1 ? "job waiting or running" : "jobs waiting or running",
      detail: `Messages to plugins: ${messages.length ? messages.join(", ") : "none waiting"}`,
      alarm: deliveries.dead_letter > 0,
    },
  ];
}
