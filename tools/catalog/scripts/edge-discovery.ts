/** Exercise selected public sources at the edge. Only fixed public examples and numeric telemetry. */
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import { connect, send, staging } from "./edge-connection.ts";
import { selectedFields } from "./select-index.ts";
import type { Collection } from "../field-format.ts";

const selected = selectedFields(process.env["FIELD_SETS"] ?? "");
const routed = !!process.env["ROUTING"] && process.env["ROUTING"] !== "off";
const samples: Record<Collection, Record<string, string | number>> = {
  show: { title: "Huberman Lab" },
  series: { title: "Wheel of Time", position: 1 },
  episode: { title: "printing press" },
  work: { title: "Dune", author: "Herbert" },
  edition: { title: "Hobbit" },
  person: { name: "Herbert" },
};
const cases: {
  group: string;
  path: string;
  body: Record<string, unknown>;
  check: (answer: Page) => boolean;
}[] = [];
/** The result fields used for checks, excluding private intermediate rows. */
type Page = {
  generation?: string;
  collection?: string;
  entries?: unknown[];
  results?: { id: string; title: string }[];
  books?: { id: string; title: string; authors: string[] }[];
  meaning?: boolean;
};
for (const [collection, release] of selected) {
  const generation = typeof release === "string" ? release : release.base + "~" + release.update;
  cases.push({
    group: collection,
    path: "fields",
    body: { collection, fields: samples[collection], limit: 10 },
    check: (p) =>
      p.collection === collection &&
      p.generation === generation &&
      !!p.results?.length &&
      p.results.length <= 10 &&
      p.results.every((r) => !!r.id && !!r.title),
  });
}
for (const [kind, prefix] of [
  ["title", "the hobb"],
  ["person", "frank herb"],
] as const) {
  cases.push({
    group: "autocomplete",
    path: "names",
    body: { kind, prefix, limit: 10 },
    check: (p) => !!p.entries?.length,
  });
}
if (selected.has("work") || routed) {
  const book = (text: string, check: (p: Page) => boolean, fields?: Record<string, string>) =>
    cases.push({
      group: "ranked",
      path: "search",
      body: { text, limit: 10, ...(fields ? { fields } : {}) },
      check,
    });
  book("Dune", (p) => p.books?.[0]?.title.toLowerCase() === "dune");
  book("a murder mystery set aboard a spaceship", (p) => p.meaning === true && !!p.books?.length);
  if (selected.has("work")) {
    book(
      "author:herbert",
      (p) =>
        !!p.books?.length && p.books.every((b) => b.authors.some((name) => /herbert/i.test(name))),
    );
    book('series:"The Wheel of Time"', (p) => !!p.books?.length);
    book(
      'title:"Dune" -author:herbert',
      (p) => !!p.books && p.books.every((b) => !b.authors.some((name) => /herbert/i.test(name))),
    );
    book("Dune", (p) => !!p.books?.some((b) => b.title.toLowerCase() === "dune"), {
      author: "Frank Herbert",
    });
    book("a mystery aboard a spaceship", (p) => p.books?.length === 0, {
      title: "zxxabsenttermzzqk",
    });
  }
}
assert.ok(selected.size || routed);
let round = 0;
try {
  await connect();
  let used = 0,
    windowStart = performance.now();
  const times = new Map<string, number[]>();
  let failed = 0;
  for (; round < 4; round++) {
    for (const [i, test] of cases.entries()) {
      if (!staging && used >= 26) {
        await delay(Math.max(0, 62000 - (performance.now() - windowStart)));
        used = 0;
        windowStart = performance.now();
      }
      used++;
      const start = performance.now();
      const response = await send("/catalog/v1/" + test.path, JSON.stringify(test.body));
      const data = await response.arrayBuffer();
      const ms = Math.round(performance.now() - start);
      const body: Page = response.ok ? (JSON.parse(new TextDecoder().decode(data)) as Page) : {};
      const ok =
        response.ok &&
        test.check(body) &&
        (response.headers.get("cache-control") ?? "").includes("no-store");
      const phase = (round ? "warm-" : "initial-") + test.group;
      const key = test.path === "fields" ? (round ? "warm-fields" : "initial-fields") : phase;
      const held = times.get(key) ?? [];
      held.push(ms);
      times.set(key, held);
      const stats: Record<string, number> = {};
      for (const match of (response.headers.get("server-timing") ?? "").matchAll(
        /(\w+)(?:;dur=(\d+))?(?:;desc="(\d+)")?/g,
      )) {
        if (match[2]) stats[match[1] + "Ms"] = Number(match[2]);
        if (match[3]) stats[match[1] + "Count"] = Number(match[3]);
      }
      console.log(
        JSON.stringify({
          i,
          phase,
          ok,
          status: response.status,
          ms,
          bytes: data.byteLength,
          count: body.results?.length ?? body.books?.length ?? body.entries?.length,
          ...stats,
        }),
      );
      if (!ok) failed++;
      if (failed >= 3) throw new Error("repeated failures");
    }
  }
  for (const [phase, rows] of times) {
    rows.sort((a, b) => a - b);
    const at = (p: number) => rows[Math.ceil(rows.length * p) - 1];
    console.log(
      JSON.stringify({ phase, count: rows.length, p50: at(0.5), p95: at(0.95), p99: at(0.99) }),
    );
  }
  assert.equal(failed, 0);
} catch {
  throw new Error("Discovery verification failed during round " + round);
}
