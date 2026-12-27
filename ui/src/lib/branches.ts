/**
 * The branches of this library as one list, from the three routes that know
 * a part of them, and how each reads.
 *
 * @module
 */
import type { ConfigNodeView, NodeRuntimeView, NodeStatusView } from "@/lib/api";
import type { BranchRowView } from "@/lib/join";
import { age, cores, relationshipLabel, size } from "@/lib/nodeFormat";

/** One branch with everything this session may see of it. */
export interface Branch {
  /** Its id. */
  id: string;
  /**
   * How it does; `null` for one that left and only left books behind, and for
   * one whose reports this session may not see.
   */
  node: ConfigNodeView | null;
  /** The books it brings; `null` for one that shares the database, and where they may not be seen. */
  books: BranchRowView | null;
  /** Whether this session may change its name, budget and work. */
  editable: boolean;
}

/**
 * Puts the lists together: this server first, then those running, then by name.
 *
 * @param managed - Branches this session may change.
 * @param shared - Branches that share the database, seen by an Owner who may not change them.
 * @param rows - The books of the branches that keep their own database.
 * @returns Every branch once.
 */
export function mergeBranches(
  managed: readonly ConfigNodeView[],
  shared: readonly ConfigNodeView[],
  rows: readonly BranchRowView[],
): Branch[] {
  const merged = new Map<string, Branch>();
  for (const node of shared) {
    merged.set(node.node_id, { id: node.node_id, node, books: null, editable: false });
  }
  for (const node of managed) {
    merged.set(node.node_id, { id: node.node_id, node, books: null, editable: true });
  }
  for (const row of rows) {
    const known = merged.get(row.node_id);
    if (known) known.books = row;
    // One that left without leaving books behind has nothing to show.
    else if (row.joined || row.titles.detached > 0) {
      merged.set(row.node_id, { id: row.node_id, node: null, books: row, editable: false });
    }
  }
  const rank = (branch: Branch) => (branch.node?.this_node ? 0 : branch.node?.live ? 1 : 2);
  return [...merged.values()].sort(
    (a, b) => rank(a) - rank(b) || branchName(a).localeCompare(branchName(b)),
  );
}

/**
 * What to call a branch.
 *
 * @param branch - The branch.
 * @returns The name it was given, whose it is, `This server` for the one that
 *   answers, or its id.
 */
export function branchName(branch: Branch): string {
  const label = branch.node?.runtime.label.trim();
  if (label) return label;
  const owner = branch.node?.owner?.display_name?.trim() || branch.books?.owner_name?.trim();
  if (owner) return `${owner}'s branch`;
  return branch.node?.this_node ? "This server" : branch.id;
}

/** The systems a branch can run on, by a part of the name it was built for. */
const SYSTEMS: readonly (readonly [part: string, name: string])[] = [
  ["apple", "macOS"],
  ["windows", "Windows"],
  ["linux", "Linux"],
  ["freebsd", "FreeBSD"],
];

/**
 * What kind of branch it is, beside its name.
 *
 * @param branch - The branch.
 * @returns `This branch` for the server that answers, or how it relates to
 *   the library; `null` for one that only left books behind.
 */
export function branchKind(branch: Branch): string | null {
  if (!branch.node) return null;
  return branch.node.this_node ? "This branch" : relationshipLabel(branch.node.relationship);
}

/**
 * The line under a branch's name.
 *
 * @param branch - The branch.
 * @returns Such as `Sam's branch. macOS, 88 GiB free`.
 */
export function branchFacts(branch: Branch): string {
  const { node, books } = branch;
  if (!node)
    return books?.joined
      ? "In this library. Only its owner and the operator see how it runs"
      : "Left this library";
  const sentences: string[] = [];
  const owner = node.owner?.display_name?.trim();
  if (node.kind === "shared" && !node.this_node) {
    sentences.push("Uses this library's own database and keys");
  } else if (owner && !node.this_node && node.runtime.label.trim()) {
    sentences.push(`${owner}'s branch`);
  }
  const system = SYSTEMS.find(([part]) => node.target.includes(part))?.[1] ?? node.target;
  const free = node.status?.files_dir_free_bytes;
  const machine = [system, free == null ? "" : `${size(free)} free`].filter(Boolean).join(", ");
  if (machine) sentences.push(machine);
  return sentences.join(". ");
}

/** One bar of a branch: what is set aside, what is used, and of how much. */
export interface BranchMeter {
  /** `Processor` or `Memory`. */
  label: string;
  /** The bar in words. */
  text: string;
  /** Set aside by running plugins, as a percentage of the most they may use. */
  fill: number;
  /** In use on the machine now, on the same scale; `null` when not measured. */
  mark: number | null;
  /**
   * The plugins' limits pass the memory they share, so one can be stopped
   * when all are busy. Too little processor only makes them slower.
   */
  over: boolean;
}

/**
 * A share of a whole as a percentage no bar runs past.
 *
 * @param part - The share.
 * @param whole - The whole; nothing is a share of zero.
 * @returns 0 to 100.
 */
function percent(part: number, whole: number): number {
  return whole > 0 ? Math.min(100, (part / whole) * 100) : 0;
}

/**
 * A branch's two bars.
 *
 * @param status - Its latest report.
 * @returns Processor, then memory.
 */
export function branchMeters(status: NodeStatusView): BranchMeter[] {
  const cpu = status.cpu_budget_millicores;
  // Zero when the machine's memory could not be read: nothing to fill a bar of.
  const memory = status.memory_budget_bytes ?? status.memory_bytes ?? 0;
  const cpuShared = `${cores(cpu)} ${cpu === 1000 ? "core" : "cores"}`;
  const over = memory > 0 && status.reserved.memory_bytes > memory;
  const used =
    status.memory_bytes != null && status.memory_available_bytes != null
      ? status.memory_bytes - status.memory_available_bytes
      : null;
  return [
    {
      label: "Processor",
      text:
        status.reserved.cpu_millicores > cpu
          ? `Limits add up to ${cores(status.reserved.cpu_millicores)} cores, sharing ${cpuShared}`
          : `${cores(status.reserved.cpu_millicores)} of ${cpuShared} set aside`,
      fill: percent(status.reserved.cpu_millicores, cpu),
      mark: status.cpu_used_millicores == null ? null : percent(status.cpu_used_millicores, cpu),
      over: false,
    },
    {
      label: "Memory",
      text: over
        ? `Limits add up to ${size(status.reserved.memory_bytes)}, sharing ${size(memory)}`
        : `${size(status.reserved.memory_bytes)} of ${size(memory || null)} set aside`,
      fill: percent(status.reserved.memory_bytes, memory),
      mark: used === null ? null : percent(used, memory),
      over,
    },
  ];
}

/**
 * The rest of what a branch reports, for whoever opens it.
 *
 * @param node - The branch.
 * @returns A name and a value for each fact, without those it never sent.
 */
export function branchDetails(node: ConfigNodeView): [name: string, value: string][] {
  const { status } = node;
  const details: [string, string | null | undefined][] = [
    ["Identifier", node.node_id],
    ["Address", status?.public_origin],
    ["Built for", node.target],
    ["Version", node.software_version],
  ];
  if (status) {
    const inUse = (value: string | null) => (value === null ? "" : `, ${value} in use`);
    const memoryUsed =
      status.memory_bytes != null && status.memory_available_bytes != null
        ? size(status.memory_bytes - status.memory_available_bytes)
        : null;
    details.push(
      ["Last heard from", age(status.heartbeat_at)],
      ["Plugins running", String(status.running_guests)],
      ["Reachable lately", `${(status.availability_ppm / 10_000).toFixed(1)}% of the time`],
      [
        "Whole processor",
        `${cores(status.cpu_millicores)} ${status.cpu_millicores === 1000 ? "core" : "cores"}${inUse(
          status.cpu_used_millicores == null ? null : cores(status.cpu_used_millicores),
        )}`,
      ],
      ["Whole memory", `${size(status.memory_bytes)}${inUse(memoryUsed)}`],
    );
  }
  return details.filter((detail): detail is [string, string] => Boolean(detail[1]));
}

/**
 * What is wrong with a share of the machine.
 *
 * @param text - The percentage as typed.
 * @returns The problem, or `null` for a whole number from 1 to 100.
 */
export function budgetProblem(text: string): string | null {
  const percentage = /^\d{1,3}$/.test(text.trim()) ? Number(text) : 0;
  return percentage >= 1 && percentage <= 100 ? null : "Give a whole number from 1 to 100.";
}

/**
 * How much of the machine plugins may use.
 *
 * @param runtime - The branch's settings.
 * @returns `75% of each`, or both shares when they differ.
 */
export function budgetSummary(runtime: NodeRuntimeView): string {
  const { cpu_budget_percent: cpu, memory_budget_percent: memory } = runtime;
  return cpu === memory ? `${cpu}% of each` : `${cpu}% processor, ${memory}% memory`;
}
