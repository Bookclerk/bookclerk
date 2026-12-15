/** The request planner: endpoints, quota project and resource attributes. */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { SettingsError, resolveTarget, type Settings } from "../src/google.ts";
import { VERSION } from "../src/version.ts";

/** Asserts planning fails with a message matching `match`. */
function fails(settings: Settings, keyProject: string | undefined, match: RegExp): void {
  assert.throws(
    () => resolveTarget(settings, keyProject, "logs", "ua"),
    (err: unknown) => err instanceof SettingsError && match.test(err.message),
  );
}

test("the global endpoint and the key's project by default", () => {
  assert.deepEqual(resolveTarget({}, "key-project", "logs", "ua"), {
    url: "https://telemetry.googleapis.com/v1/logs",
    headers: [
      ["user-agent", "ua"],
      ["x-goog-user-project", "key-project"],
    ],
    attributes: [["gcp.project_id", "key-project"]],
  });
});

test("metrics carry a location and an instance", () => {
  assert.deepEqual(resolveTarget({}, "key-project", "metrics", "ua").attributes, [
    ["gcp.project_id", "key-project"],
    ["cloud.region", "global"],
    ["service.instance.id", "bookclerkd"],
  ]);
});

test("a region picks the regional endpoint and labels metrics", () => {
  const settings: Settings = {
    region: " europe-west1 ",
    projectId: "own-project",
    quotaProject: "billing-project",
  };
  const target = resolveTarget(settings, "key-project", "metrics", "ua");
  assert.equal(target.url, "https://telemetry.europe-west1.rep.googleapis.com/v1/metrics");
  assert.deepEqual(target.headers[1], ["x-goog-user-project", "billing-project"]);
  assert.deepEqual(target.attributes.slice(0, 2), [
    ["gcp.project_id", "own-project"],
    ["cloud.region", "europe-west1"],
  ]);
  assert.equal(
    resolveTarget(settings, undefined, "traces", "ua").url,
    "https://telemetry.europe-west1.rep.googleapis.com/v1/traces",
  );
});

test("broken settings name the one to fix", () => {
  fails({}, undefined, /set project_id/);
  fails({ projectId: "Bad_Project" }, undefined, /project_id is not/);
  fails({ quotaProject: "x" }, "key-project", /quota_project is not/);
  fails({ region: "Europe West" }, "key-project", /region is not/);
  fails({ region: 7 }, "key-project", /region must be text/);
});

test("the version matches plugin.toml", () => {
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  // The package's own table ends at the first [table] header.
  const top = manifest.split(/^\[/m)[0] ?? "";
  assert.equal(/^version\s*=\s*"([^"]*)"\s*$/m.exec(top)?.[1], VERSION);
});
