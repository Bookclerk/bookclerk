/**
 * Unit tests for request planning and the preset table.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  MAX_HEADERS,
  SettingsError,
  parseEndpoint,
  parseHeaders,
  resolveTarget,
  type Settings,
} from "../src/otlp.ts";
import { PRESETS } from "../src/presets.ts";
import { VERSION } from "../src/version.ts";

const UA = "bookclerk-otlp/test";

/**
 * Asserts `call` throws a `SettingsError` whose message matches `pattern`.
 *
 * @param call - The planning call.
 * @param pattern - What the message must say.
 */
function refuses(call: () => unknown, pattern: RegExp): void {
  assert.throws(call, (err: unknown) => {
    assert.ok(err instanceof SettingsError);
    assert.match(err.message, pattern);
    return true;
  });
}

test("the version matches plugin.toml", () => {
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  assert.match(manifest, new RegExp(`^version = "${VERSION.replaceAll(".", "\\.")}"$`, "m"));
});

test("every preset in plugin.toml has a row, and every row is offered", () => {
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  const offered = [...manifest.matchAll(/\{ id = "([a-z0-9-]+)", label = /g)].map((m) => m[1]);
  assert.deepEqual([...offered].sort(), Object.keys(PRESETS).sort());
});

test("custom posts to the standard paths, with a bearer token only when set", () => {
  const settings: Settings = { endpoint: "https://collector.example:4318/" };
  for (const signal of ["logs", "traces", "metrics"] as const) {
    const target = resolveTarget(settings, signal, UA);
    assert.equal(target.url, `https://collector.example:4318/v1/${signal}`);
    assert.deepEqual(target.headers, [["user-agent", UA]]);
    assert.equal(target.gzip, true);
  }
  const withToken = resolveTarget({ ...settings, token: "t0k", gzip: false }, "logs", UA);
  assert.deepEqual(withToken.headers, [
    ["user-agent", UA],
    ["authorization", "Bearer t0k"],
  ]);
  assert.equal(withToken.gzip, false);
  refuses(() => resolveTarget({}, "logs", UA), /needs the endpoint/);
});

test("presets fill in host, paths and the token header", () => {
  const honeycomb = resolveTarget(
    { preset: "honeycomb", token: "k", dataset: "lib" },
    "traces",
    UA,
  );
  assert.equal(honeycomb.url, "https://api.honeycomb.io/v1/traces");
  assert.deepEqual(honeycomb.headers.slice(1), [
    ["x-honeycomb-team", "k"],
    ["x-honeycomb-dataset", "lib"],
  ]);

  const eu = resolveTarget(
    { preset: "honeycomb", token: "k", endpoint: "https://api.eu1.honeycomb.io" },
    "logs",
    UA,
  );
  assert.equal(eu.url, "https://api.eu1.honeycomb.io/v1/logs");

  const axiom = resolveTarget({ preset: "axiom", token: "k", dataset: "d" }, "metrics", UA);
  assert.deepEqual(axiom.headers.slice(1), [
    ["authorization", "Bearer k"],
    ["x-axiom-metrics-dataset", "d"],
  ]);

  const grafana = resolveTarget(
    {
      preset: "grafana-cloud",
      endpoint: "https://otlp-gateway.grafana.net/otlp",
      instanceId: "123",
      token: "glc",
    },
    "logs",
    UA,
  );
  assert.equal(grafana.url, "https://otlp-gateway.grafana.net/otlp/v1/logs");
  assert.deepEqual(grafana.headers[1], ["authorization", `Basic ${btoa("123:glc")}`]);
  refuses(
    () =>
      resolveTarget(
        { preset: "grafana-cloud", endpoint: "https://g.example", token: "t" },
        "logs",
        UA,
      ),
    /instance_id/,
  );

  const dynatrace = resolveTarget(
    { preset: "dynatrace", endpoint: "https://abc.live.dynatrace.com/api/v2/otlp", token: "dt0c" },
    "logs",
    UA,
  );
  assert.deepEqual(dynatrace.headers[1], ["authorization", "Api-Token dt0c"]);

  const splunk = resolveTarget(
    {
      preset: "splunk-observability",
      endpoint: "https://ingest.us1.observability.splunkcloud.com",
      token: "sf",
    },
    "traces",
    UA,
  );
  assert.equal(splunk.url, "https://ingest.us1.observability.splunkcloud.com/v2/trace/otlp");
  refuses(
    () =>
      resolveTarget(
        { preset: "splunk-observability", endpoint: "https://x.example", token: "sf" },
        "logs",
        UA,
      ),
    /does not take logs/,
  );

  const prometheus = resolveTarget(
    { preset: "prometheus", endpoint: "http://prom:9090" },
    "metrics",
    UA,
  );
  assert.equal(prometheus.url, "http://prom:9090/api/v1/otlp/v1/metrics");
  refuses(
    () => resolveTarget({ preset: "prometheus", endpoint: "http://prom:9090" }, "logs", UA),
    /does not take logs/,
  );

  // A path override lets a preset reach a signal anyway.
  const loki = resolveTarget(
    { preset: "loki", endpoint: "http://loki:3100", paths: { traces: "/otlp/v1/traces" } },
    "traces",
    UA,
  );
  assert.equal(loki.url, "http://loki:3100/otlp/v1/traces");

  refuses(() => resolveTarget({ preset: "datadog" }, "logs", UA), /needs the token/);
  refuses(() => resolveTarget({ preset: "nope" }, "logs", UA), /not known/);
  refuses(() => resolveTarget({ preset: "toString" }, "logs", UA), /not known/);
});

test("every preset with a fixed host plans every signal it takes", () => {
  for (const [id, preset] of Object.entries(PRESETS)) {
    for (const signal of ["logs", "traces", "metrics"] as const) {
      if (preset.paths[signal] === undefined) continue;
      const target = resolveTarget(
        {
          preset: id,
          endpoint: preset.endpoint ?? "https://receiver.example",
          token: "t",
          instanceId: "1",
        },
        signal,
        UA,
      );
      assert.ok(target.url.startsWith("https://"), `${id} ${signal}`);
      assert.ok(target.url.endsWith(preset.paths[signal] ?? ""), `${id} ${signal}`);
    }
  }
});

test("extra headers are added last and may replace the preset's", () => {
  const target = resolveTarget(
    { preset: "new-relic", token: "k", headers: "X-Tenant: a\r\n\napi-key: other\n" },
    "logs",
    UA,
  );
  assert.deepEqual(target.headers, [
    ["user-agent", UA],
    ["x-tenant", "a"],
    ["api-key", "other"],
  ]);
  refuses(() => parseHeaders("no colon"), /line 1 must be 'Name: value'/);
  refuses(() => parseHeaders("ok: 1\nbad name: 2"), /line 2/);
  refuses(() => parseHeaders("x: a\u0000b"), /control character/);
  refuses(() => parseHeaders("Content-Type: text/plain"), /content-type/);
  refuses(
    () => parseHeaders(Array.from({ length: MAX_HEADERS + 1 }, (_, i) => `h${i}: v`).join("\n")),
    /more than/,
  );
  refuses(() => parseHeaders(`x: ${"a".repeat(9000)}`), /too long/);
  // A refused value never reaches the message.
  assert.throws(
    () => parseHeaders("x: sec\u0001ret"),
    (err: unknown) => err instanceof Error && !err.message.includes("sec"),
  );
});

test("endpoints are checked", () => {
  assert.equal(parseEndpoint("https://h.example/base///"), "https://h.example/base");
  refuses(() => parseEndpoint("ftp://h.example"), /https:\/\//);
  refuses(() => parseEndpoint("not a url"), /not a URL/);
  refuses(() => parseEndpoint("https://u:p@h.example"), /user name/);
  refuses(() => parseEndpoint("https://h.example/?k=v"), /query/);
  refuses(() => parseEndpoint(`https://h.example/${"a".repeat(3000)}`), /too long/);
  refuses(
    () =>
      resolveTarget({ endpoint: "https://h.example", paths: { logs: "/v1/logs?x" } }, "logs", UA),
    /logs_path/,
  );
  refuses(() => resolveTarget({ endpoint: 7 }, "logs", UA), /endpoint must be text/);
  refuses(
    () => resolveTarget({ endpoint: "https://h.example", token: "a\nb" }, "logs", UA),
    /control character/,
  );
});
