// Run in a separate Node process so Playwright never bundles Workers globals or needs its dependencies.
// Use in-process V8 function coverage (no debugger port) to catch unpictured reply builders.
import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { URL } from "node:url";
import { Session } from "node:inspector/promises";
import { editionOf, validIsbn } from "../storefronts.ts";
import { gallery } from "./gallery.ts";

const root = new URL("../", import.meta.url);
const modules = readdirSync(root)
  .filter((file) => /^render(?:-[a-z0-9-]+)?\.ts$/.test(file))
  .sort();
const expected = new Map<string, string[]>();
const seen = new Set<unknown>([editionOf, validIsbn]);
for (const file of modules) {
  const url = new URL(file, root).href;
  const exports: Record<string, unknown> = await import(url);
  // A re-export is counted at the implementation, where V8 records the call.
  const names = Object.values(exports).flatMap((value) => {
    if (typeof value !== "function" || seen.has(value)) return [];
    seen.add(value);
    return [value.name];
  });
  assert.ok(names.length, "No renderers in " + file);
  expected.set(url, names);
}
for (const [file, names] of [
  ["podcasts.ts", ["podcastPage", "podcastResults"]],
  ["discovery-layout.ts", ["wireMessage", "layoutFallback", "readable"]],
  ["taste-radar.ts", ["radarImage"]],
] as const)
  expected.set(new URL(file, root).href, [...names]);

globalThis.fetch = async () => {
  throw new Error("No network in the visual gallery");
};
const session = new Session();
session.connect();
try {
  await session.post("Profiler.enable");
  await session.post("Profiler.startPreciseCoverage", { callCount: true, detailed: false });
  const responses = await gallery();
  const { result } = await session.post("Profiler.takePreciseCoverage");
  const missed: string[] = [];
  for (const [url, names] of expected) {
    const file = url.slice(root.href.length);
    const functions = result.find((entry) => entry.url === url)?.functions;
    assert.ok(functions, "Missing renderer module " + file);
    for (const name of names) {
      const fn = functions.find((entry) => entry.functionName === name);
      if (!fn?.ranges[0]?.count) missed.push(file + "#" + name);
    }
  }
  assert.deepEqual(missed, [], "Add visual examples for " + missed.join(", "));
  process.stdout.write(JSON.stringify(responses));
} finally {
  session.disconnect();
}
