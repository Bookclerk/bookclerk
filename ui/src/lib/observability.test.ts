import { describe, expect, it } from "vitest";
import {
  attributeField,
  attributeRows,
  axisFraction,
  axisGrid,
  chartSql,
  datasetNames,
  DASHBOARD_PANELS,
  filterSql,
  formatMs,
  formatValue,
  isTraceId,
  layoutTrace,
  listSql,
  MAX_SERIES,
  newBuilder,
  panelSql,
  project,
  seriesTone,
  sqlLiteral,
  timeMs,
  timeRange,
  toChart,
  valueAxis,
  withoutEmptyColumns,
  type BuilderState,
  type Filter,
} from "./observability";

describe("Query Builder SQL", () => {
  it("quotes text and escapes quotes", () => {
    expect(sqlLiteral("it's")).toBe("'it''s'");
  });

  it("filters text, numbers and attributes", () => {
    expect(filterSql("logs", { field: "level", op: "is", value: "ERROR" })).toBe("level = 'ERROR'");
    expect(filterSql("logs", { field: "body", op: "contains", value: "o'k" })).toBe(
      "strpos(body, 'o''k') > 0",
    );
    expect(filterSql("logs", { field: "service", op: "is not", value: "audible" })).toBe(
      "(service IS NULL OR service <> 'audible')",
    );
    expect(filterSql("spans", { field: "duration_ns", op: "at least", value: "1.5" })).toBe(
      "duration_ns >= 1500000",
    );
    expect(filterSql("metrics", { field: attributeField("outcome"), op: "is", value: "ok" })).toBe(
      "attribute(attributes, 'outcome') = 'ok'",
    );
  });

  it("drops filters it cannot write", () => {
    expect(filterSql("logs", { field: "users", op: "is", value: "x" })).toBeNull();
    expect(filterSql("spans", { field: "duration_ns", op: "is", value: "fast" })).toBeNull();
    expect(filterSql("spans", { field: "duration_ns", op: "contains", value: "1" })).toBeNull();
    expect(filterSql("logs", { field: "level", op: "at least", value: "x" })).toBeNull();
    expect(filterSql("logs", { field: "body", op: "contains", value: " " })).toBeNull();
    expect(filterSql("logs", { field: attributeField(" "), op: "is", value: "x" })).toBeNull();
  });

  it("charts a measure per bucket and series", () => {
    const state = {
      ...newBuilder("spans"),
      measure: "avg" as const,
      groupBy: attributeField("http.route"),
      filters: [{ field: "status_code", op: "is" as const, value: "error" }],
    };
    expect(chartSql(state, timeRange("1h"))).toBe(
      "SELECT date_bin(INTERVAL '1 minute', start_time) AS bucket, " +
        "coalesce(CAST(attribute(attributes, 'http.route') AS VARCHAR), '(none)') AS series, " +
        "avg(duration_ns / 1e6) AS value FROM spans WHERE status_code = 'error' " +
        "GROUP BY bucket, series ORDER BY bucket, series",
    );
    const counted = { ...newBuilder("logs"), groupBy: null };
    expect(chartSql(counted, timeRange("15m"))).toContain("'all' AS series, count(*) AS value");
  });

  it("starts every table's measure on a number field", () => {
    expect(newBuilder("logs").measureField).toBe("severity_number");
    expect(newBuilder("spans").measureField).toBe("duration_ns");
    expect(newBuilder("metrics").measureField).toBe("value");
    const highest = { ...newBuilder("logs"), measure: "max" as const, groupBy: null };
    expect(chartSql(highest, timeRange("15m"))).toContain(
      "max(CAST(severity_number AS DOUBLE)) AS value",
    );
  });

  it("lists the newest records", () => {
    expect(listSql(newBuilder("logs"))).toBe(
      "SELECT time, level, body, service, plugin, trace_id FROM logs ORDER BY time DESC",
    );
  });

  it("weighs custom data points by the points each stands for", () => {
    const points = { ...newBuilder("data_points"), dataset: "down'loads" };
    const range = timeRange("1h");
    expect(chartSql(points, range)).toBe(
      "SELECT date_bin(INTERVAL '1 minute', time) AS bucket, " +
        "coalesce(CAST(dataset AS VARCHAR), '(none)') AS series, " +
        "sum(_sample_interval) AS value FROM data_points WHERE dataset = 'down''loads' " +
        "GROUP BY bucket, series ORDER BY bucket, series",
    );
    const measured = (measure: "avg" | "max" | "sum") =>
      chartSql({ ...points, measure, measureField: "double2" }, range);
    expect(measured("sum")).toContain(" sum(double2 * _sample_interval) AS value ");
    expect(measured("max")).toContain(" max(double2) AS value ");
    expect(measured("avg")).toContain(
      " sum(double2 * _sample_interval) / " +
        "sum(CASE WHEN double2 IS NOT NULL THEN _sample_interval END) AS value ",
    );
    expect(chartSql({ ...points, measure: "sum", measureField: "blob1" }, range)).toContain(
      " sum(_sample_interval) AS value ",
    );
  });

  it("reads every dataset until one is picked, with filters beside it", () => {
    const every = newBuilder("data_points");
    expect(listSql(every)).toMatch(
      /^SELECT time, dataset, index1, blob1, .*FROM data_points ORDER/,
    );
    const filters = [
      { field: "blob1", op: "is" as const, value: "libro" },
      { field: "double20", op: "at least" as const, value: "5" },
    ];
    expect(listSql({ ...every, dataset: "downloads", filters })).toContain(
      " WHERE dataset = 'downloads' AND blob1 = 'libro' AND double20 >= 5 ORDER BY time DESC",
    );
    // A dataset left over never filters another table.
    expect(listSql({ ...newBuilder("logs"), dataset: "downloads" })).not.toContain("dataset");
  });

  it("names the datasets and lists only the columns they fill", () => {
    expect(datasetNames({ rows: [["downloads"], [null], ["plays"]] })).toEqual([
      "downloads",
      "plays",
    ]);
    const answer = {
      columns: ["time", "blob1", "blob2", "double1"],
      rows: [
        ["t1", null, null, 0],
        ["t2", "", null, null],
      ],
    };
    expect(withoutEmptyColumns(answer)).toEqual({
      columns: ["time", "blob1", "double1"],
      rows: [
        ["t1", null, 0],
        ["t2", "", null],
      ],
    });
    const none = { columns: ["time"], rows: [] };
    expect(withoutEmptyColumns(none)).toBe(none);
  });

  it("fills in the built-in dashboard queries", () => {
    expect(DASHBOARD_PANELS.length).toBeGreaterThan(0);
    for (const panel of DASHBOARD_PANELS) {
      const sql = panelSql(panel, timeRange("6h"), "2026-12-13T00:00:00Z");
      expect(sql).not.toMatch(/\{(bucket|start)\}/);
      expect(sql).toContain("INTERVAL '5 minutes'");
    }
  });
});

describe("a filter on a plugin", () => {
  const key = "path:file:///opt/plugins/graphicaudio";
  const names = new Map([
    [key, "GraphicAudio"],
    ["6e1d2c3b", "GraphicAudio"],
  ]);
  const sql = (op: Filter["op"], value: string) =>
    filterSql("logs", { field: "plugin", op, value }, names);

  it("finds by its name what is stored by its key", () => {
    expect(sql("is", "GraphicAudio")).toContain(
      `(plugin IN ('GraphicAudio', '${key}', '6e1d2c3b') OR `,
    );
    expect(sql("is not", "graphicaudio")).toContain(
      `(plugin IS NULL OR NOT (plugin IN ('graphicaudio', '${key}', '6e1d2c3b') OR `,
    );
    expect(sql("contains", "Graphic")).toBe(
      `(strpos(plugin, 'Graphic') > 0 OR plugin IN ('${key}', '6e1d2c3b'))`,
    );
    expect(sql("contains", "libro")).toBe("strpos(plugin, 'libro') > 0");
    expect(sql("at least", "libro")).toBeNull();
    expect(sql("is", " ")).toBe("plugin = ''");
  });

  it("finds a plugin the server gives no name for by its short name", () => {
    const ends =
      "ends_with(lower(plugin), '#echo') OR " +
      "(strpos(plugin, '#') = 0 AND (ends_with(lower(plugin), '/echo')))";
    expect(sql("is", "Echo")).toBe(`(plugin IN ('Echo') OR ${ends})`);
    expect(sql("is not", "Echo")).toBe(`(plugin IS NULL OR NOT (plugin IN ('Echo') OR ${ends}))`);
    expect(sql("is", "My Echo")).toContain("ends_with(lower(plugin), '/my%20echo')");
    expect(sql("is", "shop#1")).toContain("ends_with(lower(plugin), '/shop%231')");
    expect(sql("contains", "My Echo")).toBe(
      "(strpos(plugin, 'My Echo') > 0 OR strpos(plugin, 'My%20Echo') > 0)",
    );
    // A scoped package is named whole.
    expect(sql("is", "@me/shop")).toBe(
      "(plugin IN ('@me/shop') OR ends_with(lower(plugin), '#@me/shop'))",
    );
  });

  it("leaves out a plugin whose folder has that name but goes by another", () => {
    const copy = "path:file:///opt/plugins/vendor-copy";
    const found = filterSql(
      "logs",
      { field: "plugin", op: "is", value: "vendor-copy" },
      new Map([[copy, "GraphicAudio"]]),
    );
    expect(found).toContain(`AND NOT plugin IN ('${copy}'))`);
  });

  it("reaches the chart and the list, and only the plugin column", () => {
    const state: BuilderState = {
      ...newBuilder("logs"),
      filters: [{ field: "plugin", op: "is", value: "GraphicAudio" }],
    };
    expect(listSql(state, names)).toContain(`'${key}'`);
    expect(chartSql(state, timeRange("24h"), names)).toContain(`'${key}'`);
    expect(filterSql("logs", { field: "body", op: "is", value: "GraphicAudio" }, names)).toBe(
      "body = 'GraphicAudio'",
    );
  });
});

describe("charts", () => {
  const start = Date.parse("2026-12-13T10:00:00Z");
  const end = start + 3 * 60_000;
  const at = (minute: number) => `2026-12-13T10:0${minute}:00.000000000Z`;

  it("reads nanosecond times", () => {
    expect(timeMs("2026-12-13T10:00:00.000500000Z")).toBeCloseTo(start + 0.5);
    expect(timeMs("2026-12-13T10:00:00Z")).toBe(start);
    expect(timeMs("yesterday")).toBeNaN();
  });

  it("fills empty buckets of counts with zero", () => {
    const chart = toChart(
      { columns: ["bucket", "series", "value"], rows: [[at(1), "ok", 4]], truncated: false },
      start,
      end,
      60_000,
      true,
    );
    expect(chart.buckets).toHaveLength(3);
    expect(chart.series).toEqual([
      { key: "series:ok", label: "ok", slot: 0, tone: "good", values: [0, 4, 0] },
    ]);
    expect(chart.truncated).toBe(false);
  });

  it("leaves what a cut answer did not reach as gaps", () => {
    const chart = toChart(
      {
        columns: ["bucket", "series", "value"],
        rows: [[at(0), "ok", 4], ...Array.from({ length: 7 }, (_, i) => [at(1), `s${i}`, 1])],
        truncated: true,
      },
      start,
      end,
      60_000,
      true,
    );
    expect(chart.truncated).toBe(true);
    for (const series of chart.series) expect(series.values[2]).toBeNull();
    expect(chart.series.find((s) => s.label === "ok")?.values).toEqual([4, null, null]);
  });

  it("leaves the series the last answered bucket did not reach unknown", () => {
    const chart = toChart(
      {
        columns: ["bucket", "series", "value"],
        rows: [
          [at(0), "a", 1],
          [at(0), "z", 2],
          [at(1), "a", 3],
        ],
        truncated: true,
      },
      start,
      end,
      60_000,
      true,
    );
    expect(chart.series.find((s) => s.label === "a")?.values).toEqual([1, 3, null]);
    expect(chart.series.find((s) => s.label === "z")?.values).toEqual([2, null, null]);
  });

  it("makes Other unknown where a folded series is", () => {
    const rows = [
      ...Array.from({ length: MAX_SERIES + 1 }, (_, i) => [at(1), `s${i}`, 10 - i]),
      [at(0), `s${MAX_SERIES}`, null],
    ];
    const chart = toChart(
      { columns: ["bucket", "series", "value"], rows, truncated: false },
      start,
      end,
      60_000,
      true,
    );
    expect(chart.series.at(-1)?.values).toEqual([null, 5 + 4, 0]);
  });

  it("scales the value axis to negative values too", () => {
    expect(valueAxis([0, 0])).toEqual({ bottom: 0, top: 1, step: 0.25 });
    expect(valueAxis([3, 7])).toEqual({ bottom: 0, top: 8, step: 2 });
    expect(valueAxis([-3, 7])).toEqual({ bottom: -5, top: 7.5, step: 2.5 });
    expect(valueAxis([-40, -10])).toEqual({ bottom: -40, top: 0, step: 10 });
    const huge = valueAxis([0, Number.MAX_VALUE]);
    expect(Number.isFinite(huge.top - huge.bottom) && huge.step > 0).toBe(true);
  });

  it("draws an axis wider than the largest double", () => {
    const axis = valueAxis([-Number.MAX_VALUE, Number.MAX_VALUE]);
    expect(Number.isFinite(axis.bottom) && Number.isFinite(axis.top) && axis.step > 0).toBe(true);
    expect(axisFraction(axis, axis.bottom)).toBe(0);
    expect(axisFraction(axis, 0)).toBeCloseTo(0.5);
    expect(axisFraction(axis, axis.top)).toBe(1);
    const grid = axisGrid(axis, 20);
    expect(grid.length).toBeGreaterThan(1);
    expect(grid.every(Number.isFinite)).toBe(true);
    expect(grid[0]).toBe(axis.bottom);
    expect(grid.at(-1)).toBe(axis.top);
  });

  it("puts grid lines on round values", () => {
    const axis = valueAxis([-3, 7]);
    expect(axisGrid(axis, 20)).toEqual([-5, -2.5, 0, 2.5, 5, 7.5]);
    expect(axisGrid(axis, 2)).toEqual([-5, -2.5, 0]);
    expect(axisFraction(axis, 0)).toBeCloseTo(5 / 12.5);
  });

  it("keeps a bucket the query could not tell as a gap", () => {
    const chart = toChart(
      {
        columns: ["bucket", "series", "value"],
        rows: [
          [at(0), "ok", null],
          [at(1), "ok", 4],
        ],
        truncated: false,
      },
      start,
      end,
      60_000,
      true,
    );
    expect(chart.series).toEqual([
      { key: "series:ok", label: "ok", slot: 0, tone: "good", values: [null, 4, 0] },
    ]);
  });

  it("colours series by what their names mean", () => {
    expect(seriesTone("ERROR")).toBe("critical");
    expect(seriesTone(" warn ")).toBe("warning");
    expect(seriesTone("5xx")).toBe("critical");
    // The host's own outcomes.
    expect(seriesTone("exception")).toBe("critical");
    expect(seriesTone("exceededDeadline")).toBe("warning");
    expect(seriesTone("canceled")).toBe("debug");
    expect(seriesTone("4xx")).toBe("warning");
    expect(seriesTone("2xx")).toBe("good");
    // Drawn together, so never in one colour.
    expect(seriesTone("3xx")).toBe("info");
    expect(seriesTone("1xx")).toBe("debug");
    expect(seriesTone("Info")).toBe("info");
    expect(seriesTone("DEBUG")).toBe("debug");
    expect(seriesTone("TRACE")).toBe("trace");
    expect(seriesTone("libro")).toBeNull();
    const chart = toChart(
      {
        columns: ["bucket", "series", "value"],
        rows: [
          [at(0), "INFO", 9],
          [at(0), "ERROR", 1],
          [at(0), "libro", 3],
          [at(0), "audible", 2],
        ],
        truncated: false,
      },
      start,
      end,
      60_000,
      true,
    );
    expect(chart.series.map((s) => [s.label, s.tone, s.slot])).toEqual([
      ["INFO", "info", 0],
      ["libro", null, 6],
      ["audible", null, 5],
      ["ERROR", "critical", 0],
    ]);
  });

  it("leaves gaps in averages", () => {
    const chart = toChart(
      { columns: ["bucket", "series", "value"], rows: [[at(2), "job", 12.5]], truncated: false },
      start,
      end,
      60_000,
      false,
    );
    expect(chart.series[0]?.values).toEqual([null, null, 12.5]);
  });

  it("folds the smallest series into Other and keeps colours by name", () => {
    const rows = Array.from({ length: MAX_SERIES + 2 }, (_, i) => [at(0), `s${i}`, i + 1]);
    const chart = toChart(
      { columns: ["bucket", "series", "value"], rows, truncated: false },
      start,
      end,
      60_000,
      true,
    );
    expect(chart.series).toHaveLength(MAX_SERIES);
    expect(chart.series[MAX_SERIES - 1]).toMatchObject({
      key: "other",
      label: "3 smaller groups combined",
      slot: 0,
    });
    expect(chart.series[MAX_SERIES - 1]?.values[0]).toBe(1 + 2 + 3);
    expect(chart.series.find((s) => s.label === "s3")?.slot).toBe(5);
    const averages = toChart(
      { columns: ["bucket", "series", "value"], rows, truncated: false },
      start,
      end,
      60_000,
      false,
    );
    expect(averages.series).toHaveLength(MAX_SERIES);
    expect(averages.hidden).toBe(2);
  });
});

describe("traces", () => {
  const columns = [
    "start_time",
    "duration_ns",
    "span_id",
    "parent_span_id",
    "name",
    "service",
    "plugin",
    "status_code",
    "status_message",
    "attributes",
  ];
  const span = (start: string, ms: number, id: string, parent: string | null, name: string) => [
    `2026-12-13T10:00:00.${start}Z`,
    ms * 1e6,
    id,
    parent,
    name,
    "bookclerk",
    null,
    "unset",
    null,
    "{}",
  ];

  it("puts children under their parent in start order", () => {
    const layout = layoutTrace({
      columns,
      rows: [
        span("000", 100, "a", null, "request"),
        span("050", 20, "c", "a", "second"),
        span("010", 30, "b", "a", "first"),
        span("020", 5, "d", "b", "inner"),
        span("090", 40, "e", "gone", "orphan"),
      ],
      truncated: false,
    });
    expect(layout.spans.map((s) => [s.name, s.depth])).toEqual([
      ["request", 0],
      ["first", 1],
      ["inner", 2],
      ["second", 1],
      ["orphan", 0],
    ]);
    expect(layout.totalMs).toBeCloseTo(130);
    expect(layout.spans[1]?.offsetMs).toBeCloseTo(10);
    expect(layout.spans[0]?.service).toBe("bookclerk");
  });

  it("shows spans that name each other as parents", () => {
    const layout = layoutTrace({
      columns,
      rows: [span("010", 5, "x", "y", "loop one"), span("020", 5, "y", "x", "loop two")],
      truncated: false,
    });
    expect(layout.spans.map((s) => [s.name, s.depth, s.parent])).toEqual([
      ["loop one", 0, null],
      ["loop two", 1, "x"],
    ]);
    expect(layout.spans.map((s) => s.loopStart)).toEqual([true, false]);
    expect(layout.loops).toBe(1);
  });

  it("breaks a loop inside it, keeping spans that hang below the loop", () => {
    const layout = layoutTrace({
      columns,
      rows: [
        span("000", 1, "c", "a", "below"),
        span("010", 5, "a", "b", "loop a"),
        span("020", 5, "b", "a", "loop b"),
      ],
      truncated: false,
    });
    expect(layout.spans.map((s) => [s.name, s.depth, s.parent])).toEqual([
      ["loop a", 0, null],
      ["below", 1, "a"],
      ["loop b", 1, "a"],
    ]);
    expect(layout.loops).toBe(1);
  });

  it("lays out nothing for an empty trace", () => {
    expect(layoutTrace({ columns, rows: [], truncated: false }).spans).toEqual([]);
  });

  it("keeps the columns it is asked for", () => {
    expect(
      project({ columns: ["a", "b", "c"], rows: [[1, 2, 3]], truncated: true }, ["c", "x", "a"]),
    ).toEqual({ columns: ["c", "a"], rows: [[3, 1]], truncated: true });
  });

  it("knows a trace id", () => {
    expect(isTraceId("4bf92f3577b34da6a3ce929d0e0e4736")).toBe(true);
    expect(isTraceId("0".repeat(32))).toBe(false);
    expect(isTraceId("4bf92f35")).toBe(false);
    expect(isTraceId(7)).toBe(false);
  });
});

describe("formatting", () => {
  it("writes durations and values", () => {
    expect(formatMs(0)).toBe("0 ms");
    expect(formatMs(0.25)).toBe("250 µs");
    expect(formatMs(3.25)).toBe("3.3 ms");
    expect(formatMs(250)).toBe("250 ms");
    expect(formatMs(3200)).toBe("3.20 s");
    expect(formatValue(1204, "count")).toBe("1,204");
    expect(formatValue(2.5, "value")).toBe("2.5");
    expect(formatValue(0, "value")).toBe("0");
    expect(formatValue(0.004, "value")).toBe("0.004");
    expect(formatValue(-0.0042, "value")).toBe("-0.0042");
    expect(formatValue(3e-7, "value")).toBe("3.0e-7");
    expect(formatValue(12.4, "ms")).toBe("12 ms");
  });
});

describe("attributeRows", () => {
  it("lists a span's attributes and keeps what it cannot read", () => {
    expect(attributeRows('{"http.route":"/api/x","tries":2,"tags":["a"],"ok":null}')).toEqual([
      ["http.route", "/api/x"],
      ["tries", "2"],
      ["tags", '["a"]'],
      ["ok", "null"],
    ]);
    expect(attributeRows("{}")).toEqual([]);
    expect(attributeRows("")).toEqual([]);
    expect(attributeRows("{cut")).toEqual([["", "{cut"]]);
    expect(attributeRows('{"id":9007199254740993}')).toEqual([["", '{"id":9007199254740993}']]);
    expect(attributeRows("[1]")).toEqual([["", "[1]"]]);
  });
});
