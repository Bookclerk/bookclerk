import { describe, expect, it } from "vitest";
import type { ConfigNodeView, NodeStatusView } from "@/lib/api";
import {
  branchDetails,
  branchFacts,
  branchKind,
  branchMeters,
  branchName,
  budgetProblem,
  budgetSummary,
  mergeBranches,
} from "@/lib/branches";
import type { BranchRowView } from "@/lib/join";

const GIB = 2 ** 30;

const status: NodeStatusView = {
  heartbeat_at: "2026-01-15T12:00:00Z",
  started_at: "2026-01-14T12:00:00Z",
  interval_ms: 15_000,
  cpu_millicores: 4000,
  memory_bytes: 8 * GIB,
  cpu_budget_millicores: 3000,
  memory_budget_bytes: 4 * GIB,
  schedulable: true,
  cpu_used_millicores: 1500,
  memory_available_bytes: 6 * GIB,
  files_dir_free_bytes: 420 * GIB,
  reserved: { memory_bytes: GIB, cpu_millicores: 600 },
  running_guests: 3,
  availability_ppm: 999_200,
};

function node(id: string, over: Partial<ConfigNodeView> = {}): ConfigNodeView {
  return {
    node_id: id,
    target: "x86_64-unknown-linux-gnu",
    labels: [],
    implicit_labels: [],
    live: true,
    runtime: {
      label: "",
      cpu_budget_percent: 75,
      memory_budget_percent: 75,
      schedulable: true,
    },
    status,
    this_node: false,
    kind: "branch",
    relationship: "local_branch",
    needs_confirmation: false,
    owner: null,
    ...over,
  };
}

function books(id: string, over: Partial<BranchRowView> = {}): BranchRowView {
  return {
    node_id: id,
    created_at: "2026-01-01T00:00:00Z",
    owner_user_id: 2,
    owner_name: "Sam Shelver",
    joined: true,
    share_books: true,
    include_branches: false,
    titles: { shared: 0, delivered: 0, detached: 0 },
    ...over,
  };
}

const alone = (one: ConfigNodeView) => ({
  id: one.node_id,
  node: one,
  books: null,
  editable: true,
});

describe("mergeBranches", () => {
  it("shows each branch once, this server first and those offline last", () => {
    const merged = mergeBranches(
      [node("quiet", { live: false }), node("away"), node("here", { this_node: true })],
      [node("here", { this_node: true }), node("other", { kind: "shared" })],
      [books("away")],
    );
    expect(merged.map((branch) => branch.id)).toEqual(["here", "other", "away", "quiet"]);
    expect(merged.map((branch) => branch.editable)).toEqual([true, false, true, true]);
    expect(merged.find((branch) => branch.id === "away")?.books?.owner_name).toBe("Sam Shelver");
  });

  it("keeps one that left only while it has entries to remove", () => {
    const left = { joined: false };
    const merged = mergeBranches(
      [],
      [],
      [
        books("gone", left),
        books("left-books", { ...left, titles: { shared: 0, delivered: 0, detached: 2 } }),
        books("new"),
      ],
    );
    expect(merged.map((branch) => branch.id).sort()).toEqual(["left-books", "new"]);
  });
});

describe("how a branch reads", () => {
  it("is called by its name, whose it is, or its id", () => {
    const named = node("a", { runtime: { ...node("a").runtime, label: " Den PC " } });
    expect(branchName(alone(named))).toBe("Den PC");
    expect(branchName({ id: "a", node: node("a"), books: books("a"), editable: true })).toBe(
      "Sam Shelver's branch",
    );
    expect(branchName(alone(node("a")))).toBe("a");
    expect(branchName(alone(node("a", { this_node: true })))).toBe("This server");
  });

  it("says what kind it is and where it runs", () => {
    const here = alone(node("a", { this_node: true, kind: "shared" }));
    expect(branchKind(here)).toBe("This branch");
    expect(branchFacts(here)).toBe("Linux, 420.0 GiB free");
    const den = alone(
      node("b", {
        target: "aarch64-apple-darwin",
        status: null,
        runtime: { ...node("b").runtime, label: "Den PC" },
        owner: { user_id: 2, display_name: "Sam Shelver", role: "member" },
      }),
    );
    expect(branchKind(den)).toBe("Local branch");
    expect(branchFacts(den)).toBe("Sam Shelver's branch. macOS");
    const garage = alone(node("c", { kind: "shared", relationship: "shared_branch" }));
    expect(branchFacts(garage)).toContain("Uses this library's own database and keys");
    const left = { id: "d", node: null, books: books("d", { joined: false }), editable: false };
    expect(branchKind(left)).toBeNull();
    expect(branchFacts(left)).toBe("Left this library");
    // An Owner sees the books of a branch, but not how it runs.
    const unseen = { id: "e", node: null, books: books("e"), editable: false };
    expect(branchFacts(unseen)).toContain("Only its owner and the operator see how it runs");
  });
});

describe("branchMeters", () => {
  it("measures what is set aside and used against the most plugins may use", () => {
    expect(branchMeters(status)).toEqual([
      { label: "Processor", text: "0.6 of 3 cores set aside", fill: 20, mark: 50, over: false },
      { label: "Memory", text: "1.0 GiB of 4.0 GiB set aside", fill: 25, mark: 50, over: false },
    ]);
  });

  it("says so when the plugins' limits pass what they share", () => {
    const [processor, memory] = branchMeters({
      ...status,
      cpu_budget_millicores: 500,
      memory_budget_bytes: GIB / 2,
    });
    expect(processor).toMatchObject({
      text: "Limits add up to 0.6 cores, sharing 0.5 cores",
      fill: 100,
      mark: 100,
      over: false,
    });
    expect(memory).toMatchObject({
      text: "Limits add up to 1.0 GiB, sharing 512 MiB",
      fill: 100,
      over: true,
    });
  });

  it("draws no line for what was not measured", () => {
    const [processor, memory] = branchMeters({
      ...status,
      cpu_used_millicores: null,
      memory_bytes: null,
      memory_budget_bytes: null,
    });
    expect(processor?.mark).toBeNull();
    expect(memory).toMatchObject({ mark: null, fill: 0, over: false });
  });
});

describe("branchDetails", () => {
  it("leaves out what the branch never sent", () => {
    const names = branchDetails(node("a", { status: null })).map(([name]) => name);
    expect(names).toEqual(["Identifier", "Built for"]);
  });

  it("gives the whole machine and what is in use", () => {
    const details = Object.fromEntries(branchDetails(node("a")));
    expect(details["Whole processor"]).toBe("4 cores, 1.5 in use");
    expect(details["Whole memory"]).toBe("8.0 GiB, 2.0 GiB in use");
    expect(details["Reachable lately"]).toBe("99.9% of the time");
  });
});

describe("budgets", () => {
  it("takes whole numbers from 1 to 100", () => {
    for (const text of ["1", "100", " 75 "]) expect(budgetProblem(text), text).toBeNull();
    for (const text of ["0", "101", "7.5", "", "-1"]) {
      expect(budgetProblem(text), text).not.toBeNull();
    }
  });

  it("names both shares only when they differ", () => {
    const { runtime } = node("a");
    expect(budgetSummary(runtime)).toBe("75% of each");
    expect(budgetSummary({ ...runtime, memory_budget_percent: 50 })).toBe(
      "75% processor, 50% memory",
    );
  });
});
