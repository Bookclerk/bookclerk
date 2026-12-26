import { describe, expect, it } from "vitest";
import type { LibrarySummary } from "@/lib/api";
import { libraryFigures } from "@/lib/libraryStatus";

const GIB = 2 ** 30;

const library: LibrarySummary = {
  nodes: 3,
  live: 3,
  drained: 0,
  branch_nodes: 1,
  cpu_budget_millicores: 4000,
  cpu_reserved_millicores: 1000,
  memory_budget_bytes: 8 * GIB,
  memory_reserved_bytes: 2 * GIB,
  running_guests: 4,
  active_jobs: 2,
  deliveries: { pending: 0, running: 0, dead_letter: 0, oldest_pending_age_secs: null },
};

const lines = (over: Partial<LibrarySummary> = {}) =>
  libraryFigures({ ...library, ...over }).map(
    ({ value, label, detail }) => `${value} ${label}${detail && `. ${detail}`}`,
  );

describe("libraryFigures", () => {
  it("says how the library does", () => {
    expect(lines()).toEqual([
      "3 of 3 branches live. 1 keeps its own database",
      "25% of the processor set aside. 1 of 4 cores, 4 plugins running",
      "25% of the memory set aside. 2.0 GiB of 8.0 GiB",
      "2 jobs waiting or running. Messages to plugins: none waiting",
    ]);
    expect(libraryFigures(library).some((figure) => figure.alarm)).toBe(false);
  });

  it("counts one of a thing", () => {
    expect(
      lines({
        nodes: 1,
        live: 1,
        branch_nodes: 0,
        cpu_budget_millicores: 1000,
        cpu_reserved_millicores: 2,
        running_guests: 1,
        active_jobs: 1,
      }),
    ).toEqual([
      "1 of 1 branch live",
      "under 1% of the processor set aside. 0.0 of 1 core, 1 plugin running",
      "25% of the memory set aside. 2.0 GiB of 8.0 GiB",
      "1 job waiting or running. Messages to plugins: none waiting",
    ]);
  });

  it("says what needs someone", () => {
    const over = {
      live: 0,
      drained: 2,
      cpu_budget_millicores: 0,
      cpu_reserved_millicores: 0,
      memory_reserved_bytes: 9 * GIB,
      deliveries: { pending: 3, running: 1, dead_letter: 2, oldest_pending_age_secs: 60 },
    };
    expect(lines(over)[0]).toBe(
      "0 of 3 branches live. 1 keeps its own database, 2 take no new work",
    );
    expect(lines(over)[1]).toContain("0% of the processor");
    expect(lines(over)[3]).toContain(
      "Messages to plugins: 3 waiting, 1 on the way, 2 stopped after too many tries",
    );
    expect(libraryFigures({ ...library, ...over }).map((figure) => figure.alarm)).toEqual([
      true,
      false,
      true,
      true,
    ]);
  });

  it("explains a machine smaller than its plugins' limits", () => {
    const small = {
      cpu_budget_millicores: 800,
      cpu_reserved_millicores: 6400,
      memory_budget_bytes: 910 * 2 ** 20,
      memory_reserved_bytes: 4 * GIB,
      running_guests: 8,
    };
    expect(lines(small).slice(1, 3)).toEqual([
      "All of the processor set aside. 8 plugins running. Their limits add up to 6.4 cores and they share 0.8 cores, so they are slower when busy together",
      "All of the memory set aside. The plugins' limits add up to 4.0 GiB and they share 910 MiB, so one can be stopped when all are busy",
    ]);
    expect(libraryFigures({ ...library, ...small }).map((figure) => figure.alarm)).toEqual([
      false,
      false,
      true,
      false,
    ]);
  });

  it("raises no alarm over memory no branch could read", () => {
    const memory = libraryFigures({ ...library, memory_budget_bytes: 0 })[2];
    expect(memory).toEqual({
      value: "?",
      label: "of the memory set aside",
      detail: "2.0 GiB of ?",
      alarm: false,
    });
  });
});
