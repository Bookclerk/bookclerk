// The Wikidata import object's steps over a job, against a fake job and
// bucket.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { nameFiles, RECORD_LAYOUT } from "./name-files.ts";
import { buildNameRun } from "./name-runs.ts";
import { RECORD_KINDS } from "./records.ts";
import { factFilePath, FACTS_MANIFEST_KEY, parseFactManifest } from "./wikidata-facts.ts";
import {
  COPY_BATCH,
  importTick,
  MAX_FILE_BYTES,
  parseJobStart,
  readBounded,
  type ImportState,
  type TickDeps,
} from "./wikidata-job-protocol.ts";

/** Facts files the fake job serves: more than one copy batch. */
const served = new Map<string, Uint8Array>();
const run = buildNameRun(
  Array.from({ length: (COPY_BATCH + 3) * 2 }, (_, i) => ({
    key: i.toString(16).padStart(32, "0"),
    name: `{"qid":"Q${i}"}`,
    kind: RECORD_KINDS.edition,
    cid: new Uint8Array(16),
  })),
);
const files = [...nameFiles(run, 2, undefined, RECORD_LAYOUT)].map(({ first, bytes }, i) => {
  const path = factFilePath("wd-1", i);
  served.set(path, bytes);
  return { path, first, size: bytes.length };
});
const manifest = { version: 1, generation: "wd-1", files };

/**
 * A fake job and bucket.
 *
 * @param status - What /status answers.
 * @param tamper - Changes a served file's bytes.
 * @returns The deps and the bucket's objects.
 */
function fake(
  status: unknown,
  tamper?: (key: string, bytes: Uint8Array) => Uint8Array,
): { deps: TickDeps; bucket: Map<string, Uint8Array>; order: string[] } {
  const bucket = new Map<string, Uint8Array>();
  const order: string[] = [];
  return {
    bucket,
    order,
    deps: {
      get: async (path) => {
        if (path === "/status") return Response.json(status);
        const key = path.slice("/out/".length);
        if (key === FACTS_MANIFEST_KEY) return Response.json(manifest);
        const bytes = served.get(key);
        if (bytes === undefined) return new Response("no", { status: 404 });
        return new Response(tamper === undefined ? bytes : tamper(key, bytes));
      },
      put: async (key, bytes) => {
        bucket.set(key, bytes);
        order.push(key);
      },
    },
  };
}

/**
 * Ticks until the run is final.
 *
 * @param state - Start.
 * @param deps - Fakes.
 * @returns The final state.
 */
async function drive(state: ImportState, deps: TickDeps): Promise<ImportState> {
  for (let i = 0; i < 100; i++) {
    const next = await importTick(state, deps);
    if (next.phase === "published" || next.phase === "failed") return next;
    if (next === state) return next;
    state = next;
  }
  throw new Error("no end");
}

describe("Wikidata import steps", () => {
  it("parses starts", () => {
    const url = "https://dumps.wikimedia.org/wikidatawiki/entities/latest-all.json.gz";
    assert.deepEqual(parseJobStart(JSON.stringify({ url, generation: "wd-1" })), {
      url,
      generation: "wd-1",
    });
    for (const bad of [
      { url: "https://example.org/x", generation: "wd-1" },
      { url: "https://dumps.wikimedia.org/../x", generation: "wd-1" },
      { url: url + "?a", generation: "wd-1" },
      { url, generation: "WD" },
      { url, generation: "wd-1", extra: 1 },
    ])
      assert.equal(parseJobStart(JSON.stringify(bad)), undefined);
    assert.equal(parseJobStart("{"), undefined);
    assert.equal(parseJobStart("[]"), undefined);
  });

  it("waits while the job runs", async () => {
    const state: ImportState = { phase: "running", generation: "wd-1" };
    const { deps } = fake({ state: "running", generation: "wd-1" });
    assert.equal(await importTick(state, deps), state);
  });

  it("copies every file in batches and publishes the manifest last", async () => {
    assert.ok(files.length > COPY_BATCH);
    const { deps, bucket, order } = fake({ state: "done", generation: "wd-1" });
    const final = await drive({ phase: "running", generation: "wd-1" }, deps);
    assert.deepEqual(final, { phase: "published", generation: "wd-1", files: files.length });
    assert.equal(order[order.length - 1], FACTS_MANIFEST_KEY);
    for (const [key, bytes] of served) assert.deepEqual(bucket.get(key), bytes);
    const published = bucket.get(FACTS_MANIFEST_KEY);
    assert.ok(published !== undefined);
    assert.deepEqual(parseFactManifest(JSON.parse(new TextDecoder().decode(published))), {
      generation: "wd-1",
      files,
    });
    // A final state stays put.
    assert.equal(await importTick(final, deps), final);
  });

  it("fails without publishing on a wrong file, status or generation", async () => {
    const short = fake({ state: "done", generation: "wd-1" }, (_, b) => b.subarray(1));
    const failed = await drive({ phase: "running", generation: "wd-1" }, short.deps);
    assert.equal(failed.phase, "failed");
    assert.equal(short.bucket.has(FACTS_MANIFEST_KEY), false);
    for (const [status, error] of [
      [{ state: "failed", generation: "wd-1", error: "x".repeat(5000) }, "x".repeat(2000)],
      [{ state: "idle" }, "the job restarted and lost its run"],
      [{ state: "done", generation: "wd-2" }, "the job runs another generation"],
      [{ state: "done" }, "the job sent a malformed status"],
    ] as const) {
      const { deps } = fake(status);
      assert.deepEqual(await importTick({ phase: "running", generation: "wd-1" }, deps), {
        phase: "failed",
        generation: "wd-1",
        error,
      });
    }
    const missing: TickDeps = {
      get: async (path) =>
        path === "/status"
          ? Response.json({ state: "done", generation: "wd-1" })
          : new Response("{", { status: 200 }),
      put: async () => {},
    };
    assert.deepEqual(await importTick({ phase: "running", generation: "wd-1" }, missing), {
      phase: "failed",
      generation: "wd-1",
      error: "the job wrote a malformed manifest",
    });
    const gone: TickDeps = {
      get: async () => new Response("", { status: 404 }),
      put: async () => {},
    };
    const copying: ImportState = {
      phase: "copying",
      generation: "wd-1",
      manifest: { generation: "wd-1", files },
      next: 0,
    };
    assert.equal((await importTick(copying, gone)).phase, "failed");
  });

  it("reads bodies only up to a limit and lets stream errors through", async () => {
    assert.deepEqual(await readBounded(new Response("abc"), 3), new TextEncoder().encode("abc"));
    assert.equal(await readBounded(new Response("abcd"), 3), undefined);
    assert.deepEqual(await readBounded(new Response(null), 3), new Uint8Array(0));
    const broken = new Response(
      new ReadableStream({
        pull(controller) {
          controller.error(new Error("reset"));
        },
      }),
    );
    await assert.rejects(readBounded(broken, 10), /reset/);
    // A status body that breaks off throws, for the object to retry.
    const deps: TickDeps = {
      get: async () =>
        new Response(
          new ReadableStream({
            pull(controller) {
              controller.error(new Error("reset"));
            },
          }),
        ),
      put: async () => {},
    };
    await assert.rejects(importTick({ phase: "running", generation: "wd-1" }, deps), /reset/);
    // A listed size past any facts file fails before anything is read.
    const huge: ImportState = {
      phase: "copying",
      generation: "wd-1",
      manifest: {
        generation: "wd-1",
        files: [{ path: factFilePath("wd-1", 0), first: "0", size: MAX_FILE_BYTES + 1 }],
      },
      next: 0,
    };
    assert.equal((await importTick(huge, fake({}).deps)).phase, "failed");
  });
});
