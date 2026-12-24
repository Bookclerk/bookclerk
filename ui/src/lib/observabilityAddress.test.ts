import { describe, expect, it } from "vitest";
import { attributeField, newBuilder } from "@/lib/observability";
import { newView, readView, viewSearch, type ObservabilityView } from "@/lib/observabilityAddress";
import { OBSERVABILITY_PARAMS } from "@/lib/routes";

const TRACE = "4bf92f3577b34da6a3ce929d0e0e4736";

const view = (over: Partial<ObservabilityView> = {}): ObservabilityView => ({
  ...newView(),
  ...over,
});

describe("the Observability page's address", () => {
  it("is bare for a fresh page", () => {
    expect(viewSearch(newView())).toBe("");
    expect(readView("")).toEqual(newView());
  });

  it("brings every view back", () => {
    const views = [
      view({ range: "7d" }),
      view({ tab: "dashboards", range: "6h" }),
      view({ tab: "trace" }),
      view({ tab: "trace", trace: TRACE }),
      view({ tab: "sql" }),
      view({ tab: "sql", sql: "SELECT level FROM logs WHERE body = 'a & b'" }),
      view({ builder: { ...newBuilder("logs"), groupBy: null } }),
      view({
        builder: {
          signal: "spans",
          dataset: null,
          measure: "avg",
          measureField: "duration_ns",
          groupBy: attributeField("http.route"),
          filters: [
            { field: "duration_ns", op: "at least", value: "1.5" },
            { field: attributeField("a.b"), op: "is not", value: "" },
            { field: "name", op: "contains", value: "x&y=z" },
          ],
        },
      }),
      view({ builder: { ...newBuilder("data_points"), dataset: "downloads", groupBy: "blob1" } }),
    ];
    for (const one of views) {
      expect(readView(viewSearch(one))).toEqual(one);
      for (const name of new URLSearchParams(viewSearch(one)).keys()) {
        expect(OBSERVABILITY_PARAMS).toContain(name);
      }
    }
  });

  it("opens the trace a plain link names", () => {
    expect(viewSearch(view({ tab: "trace", trace: TRACE }))).toBe(`?trace=${TRACE}`);
    expect(readView(`?trace=${TRACE.toUpperCase()}`)).toEqual(view({ tab: "trace", trace: TRACE }));
    expect(readView("?trace=nonsense").tab).toBe("explore");
  });

  it("falls back from what the builder does not offer", () => {
    expect(
      readView("?view=x&range=1y&signal=users&measure=median&of=level&split=nope&where=nope&op=is"),
    ).toEqual(view({ builder: { ...newBuilder("logs"), groupBy: null } }));
    // Text is not compared as a number, and logs come from no dataset.
    const odd = readView("?dataset=x&where=level&op=at+least&value=1&where=level&op=is");
    expect(odd.builder).toEqual({
      ...newBuilder("logs"),
      filters: [{ field: "level", op: "is", value: "" }],
    });
  });

  it("keeps what the other tabs showed", () => {
    const before = view({
      tab: "trace",
      trace: TRACE,
      sql: "SELECT 1",
      builder: newBuilder("spans"),
    });
    expect(readView("?view=dashboards", before)).toEqual({ ...before, tab: "dashboards" });
    // The open tab shows what the address says, so Back undoes the first query.
    expect(readView("?view=sql", before)).toEqual({ ...before, tab: "sql", sql: "" });
    expect(readView("?view=trace", before)).toEqual({ ...before, trace: "" });
    expect(readView("", before)).toEqual({
      ...before,
      tab: "explore",
      builder: newBuilder("logs"),
    });
  });
});
