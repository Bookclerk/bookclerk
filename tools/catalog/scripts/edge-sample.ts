/** Profile public requests in separate time windows. No credentials, titles or identifiers are logged. */
import assert from "node:assert/strict";
import { appendFileSync, readFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { URL } from "node:url";
import {
  catalogIdHex,
  prefixOf,
  titleKey,
  PATHS,
} from "../../../crates/bookclerk-plugins/optional/metadata-catalog/src/protocol.ts";
import { connect, send, staging } from "./edge-connection.ts";

const reference = JSON.parse(
  readFileSync(new URL("./book-replay.json", import.meta.url), "utf8"),
) as [string, string[]][];
const windows = [];
const perPhase = 24;
const phases = ["title", "records", "hybrid"] as const;
assert.equal(staging, false);
await connect();
let next = Date.now() + 2500;
for (const name of phases) {
  await delay(Math.max(2500, next - Date.now()));
  const start = Date.now();
  const timings: number[] = [];
  for (let i = 0; i < perPhase; i++) {
    // Repeat four titles, sample eight work prefixes per record read and repeat twelve themes.
    const [text, ids] =
      reference[name === "title" ? i % 4 : name === "records" ? i : 44 + (i % 12)]!;
    const path =
      name === "title" ? PATHS.lookup : name === "records" ? PATHS.records : PATHS.search;
    const payload =
      name === "hybrid"
        ? { text, limit: 10 }
        : {
            prefixes:
              name === "title"
                ? [prefixOf((await titleKey(text))!)]
                : ids
                    .slice(0, 8)
                    .map((id) => prefixOf(catalogIdHex(id, "W")!))
                    .sort(),
          };
    const t = performance.now();
    const response = await send(path, JSON.stringify(payload), undefined, name === "title");
    const bytes = await response.arrayBuffer();
    const ms = Math.round(performance.now() - t);
    assert.equal(response.status, 200);
    assert.ok(response.headers.get("cache-control")?.includes("no-store"));
    const result = JSON.parse(new TextDecoder().decode(bytes));
    if (name === "hybrid") assert.ok(result.meaning === true && result.books?.length > 0);
    if (name === "title") assert.ok(Array.isArray(result.titles));
    if (name === "records") assert.ok(result.records && typeof result.records === "object");
    timings.push(ms);
    const metrics: Record<string, number> = {};
    for (const m of (response.headers.get("server-timing") ?? "").matchAll(
      /(\w+)(?:;dur=(\d+))?(?:;desc="(\d+)")?/g,
    )) {
      if (m[2]) metrics[m[1] + "Ms"] = Number(m[2]);
      if (m[3]) metrics[m[1] + "Count"] = Number(m[3]);
    }
    console.log(JSON.stringify({ name, i, ms, bytes: bytes.byteLength, ...metrics }));
  }
  const range = {
    name,
    count: timings.length,
    since: new Date(Math.floor(start / 1000) * 1000).toISOString(),
    until: new Date(Math.ceil(Date.now() / 1000) * 1000).toISOString(),
  };
  windows.push(range);
  timings.sort((a, b) => a - b);
  const at = (q: number) => timings[Math.ceil(timings.length * q) - 1];
  console.log(JSON.stringify({ ...range, p50: at(0.5), p95: at(0.95), p99: at(0.99) }));
  // Keep calls from consecutive phases outside any shared 60-second rate window.
  next = Date.now() + 62000;
}
if (process.env["GITHUB_OUTPUT"])
  appendFileSync(process.env["GITHUB_OUTPUT"], "windows=" + JSON.stringify(windows) + "\n");
