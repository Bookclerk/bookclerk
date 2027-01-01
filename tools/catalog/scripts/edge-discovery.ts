/** Exercise selected public sources at the edge. Only fixed public examples and numeric telemetry. */
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import { connect, send, staging, timingsOf } from "./edge-connection.ts";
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
/** Evaluate the public answer and any available numeric timing counters together. */
type Check = (answer: Page, timings: ReturnType<typeof timingsOf>) => boolean;
const cases: {
  group: string;
  path: string;
  body: Record<string, unknown>;
  check: Check;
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
  const book = (text: string, check: Check, fields?: Record<string, string>) =>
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
    book(
      "Dune",
      (p) =>
        !!p.books?.some(
          (b) =>
            b.title.toLowerCase() === "dune" &&
            b.authors.some((name) => /frank herbert/i.test(name)),
        ) && p.books.every((b) => b.authors.some((name) => /herbert/i.test(name))),
      { author: "Frank Herbert" },
    );
    book(
      "a mystery aboard a spaceship",
      (p, timings) => {
        if (p.books?.length !== 0) return false;
        // An update can introduce the missing term and requires full retrieval.
        if (typeof selected.get("work") !== "string") return true;
        // At most the sizes map, a directory slice and its fallback. A warm
        // map and an empty directory can leave no Server-Timing header.
        const reads = (timings.cacheCount ?? 0) + (timings.bucketCount ?? 0);
        return p.meaning === false && !timings.embeddingMs && reads <= 3;
      },
      { title: "zxxabsenttermzzqk" },
    );
  }
}
assert.ok(selected.size || routed);
let round = 0;
try {
  await connect();
  let used = 0;
  const times = new Map<string, number[]>();
  let failed = 0;
  for (; round < 4; round++) {
    for (const [i, test] of cases.entries()) {
      if (!staging && used >= 26) {
        // Start the quiet period at the last response, even after a slow burst.
        await delay(62_000);
        used = 0;
      }
      used++;
      const start = performance.now();
      const response = await send("/catalog/v1/" + test.path, JSON.stringify(test.body));
      const data = await response.arrayBuffer();
      const ms = Math.round(performance.now() - start);
      const body: Page = response.ok ? (JSON.parse(new TextDecoder().decode(data)) as Page) : {};
      const timings = timingsOf(response);
      const ok =
        response.ok &&
        test.check(body, timings) &&
        (response.headers.get("cache-control") ?? "").includes("no-store");
      const phase = (round ? "warm-" : "initial-") + test.group;
      const key = test.path === "fields" ? (round ? "warm-fields" : "initial-fields") : phase;
      const held = times.get(key) ?? [];
      held.push(ms);
      times.set(key, held);
      console.log(
        JSON.stringify({
          i,
          phase,
          ok,
          status: response.status,
          ms,
          bytes: data.byteLength,
          count: body.results?.length ?? body.books?.length ?? body.entries?.length,
          ...timings,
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
