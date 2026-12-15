/** The request planner: endpoints, services, log group headers and keys. */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { SettingsError, resolveTarget, type Settings } from "../src/cloudwatch.ts";
import { VERSION } from "../src/version.ts";

/** Asserts planning fails with a message matching `match`. */
function fails(settings: Settings, signal: "logs" | "traces" | "metrics", match: RegExp): void {
  assert.throws(
    () => resolveTarget(settings, signal, "ua"),
    (err: unknown) => err instanceof SettingsError && match.test(err.message),
  );
}

test("each signal goes to its own service in the region", () => {
  const settings: Settings = { region: " us-west-2 ", logGroup: "/bookclerk/library" };
  assert.deepEqual(resolveTarget(settings, "logs", "ua"), {
    url: "https://logs.us-west-2.amazonaws.com/v1/logs",
    region: "us-west-2",
    service: "logs",
    headers: [
      ["user-agent", "ua"],
      ["x-aws-log-group", "/bookclerk/library"],
      ["x-aws-log-stream", "bookclerk"],
    ],
  });
  assert.deepEqual(resolveTarget(settings, "traces", "ua"), {
    url: "https://xray.us-west-2.amazonaws.com/v1/traces",
    region: "us-west-2",
    service: "xray",
    headers: [["user-agent", "ua"]],
  });
  assert.deepEqual(resolveTarget(settings, "metrics", "ua"), {
    url: "https://monitoring.us-west-2.amazonaws.com/v1/metrics",
    region: "us-west-2",
    service: "monitoring",
    headers: [["user-agent", "ua"]],
  });
});

test("China regions use amazonaws.com.cn", () => {
  assert.equal(
    resolveTarget({ region: "cn-north-1" }, "metrics", "ua").url,
    "https://monitoring.cn-north-1.amazonaws.com.cn/v1/metrics",
  );
  assert.equal(
    resolveTarget({ region: "us-gov-west-1" }, "traces", "ua").url,
    "https://xray.us-gov-west-1.amazonaws.com/v1/traces",
  );
});

test("spans name a log group of the operator's own only when one is set", () => {
  const target = resolveTarget(
    { region: "eu-west-1", tracesLogGroup: "spans", tracesLogStream: "node 1" },
    "traces",
    "ua",
  );
  assert.deepEqual(target.headers.slice(1), [
    ["x-aws-log-group", "spans"],
    ["x-aws-log-stream", "node 1"],
  ]);
  fails({ region: "eu-west-1", tracesLogGroup: "aws/spans" }, "traces", /aws\/spans/);
});

test("a signal's API key is sent instead of signing", () => {
  const settings: Settings = { region: "us-east-1", apiKeys: { metrics: " key-1 " } };
  assert.equal(resolveTarget(settings, "metrics", "ua").apiKey, "key-1");
  assert.equal(resolveTarget(settings, "traces", "ua").apiKey, undefined);
  fails({ region: "us-east-1", apiKeys: { metrics: "a b" } }, "metrics", /metrics_api_key/);
});

test("broken settings name the one to fix", () => {
  fails({}, "metrics", /set the region/);
  fails({ region: "us east 1" }, "metrics", /not an AWS region/);
  fails({ region: 5 }, "metrics", /region must be text/);
  fails({ region: "us-east-1" }, "logs", /set log_group/);
  fails({ region: "us-east-1", logGroup: "a:b" }, "logs", /log_group may hold/);
  fails({ region: "us-east-1", logGroup: "g", logStream: "a*b" }, "logs", /log_stream/);
  fails({ region: "us-east-1", logGroup: "g".repeat(513) }, "logs", /log_group may hold/);
});

test("the version matches plugin.toml", () => {
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  // The package's own table ends at the first [table] header.
  const top = manifest.split(/^\[/m)[0] ?? "";
  assert.equal(/^version\s*=\s*"([^"]*)"\s*$/m.exec(top)?.[1], VERSION);
});
