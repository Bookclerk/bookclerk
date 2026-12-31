// The Wikidata import object's steps over a job, against a fake job and
// bucket.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  ENTITY_MANIFEST_KEY,
  ENTITY_SETS,
  entityFilePath,
  parseEntityManifest,
} from "./entity-files.ts";
import { nameFiles, RECORD_LAYOUT } from "./name-files.ts";
import { buildNameRun } from "./name-runs.ts";
import { RECORD_KINDS } from "./records.ts";
import { factFilePath, FACTS_MANIFEST_KEY, parseFactManifest } from "./wikidata-facts.ts";
import {
  COPY_BATCH,
  importTick,
  MAX_ERRORS,
  MAX_FILE_BYTES,
  parseJobStart,
  readBounded,
  RETRY_SECONDS,
  runTick,
  TICK_SECONDS,
  type ImportState,
  type TickDeps,
  type TickHost,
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
    // Without a dump: what the last full pass kept.
    assert.deepEqual(parseJobStart('{"generation":"wd-1"}'), { generation: "wd-1" });
    for (const bad of [
      { generation: "WD" },
      { url },
      { entities: "wd-0", generation: "wd-1" },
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

  it("publishes the entities a full pass kept before the facts", async () => {
    const kept = {
      generation: "wd-1",
      files: ENTITY_SETS.map((set) => ({ path: entityFilePath("wd-1", set, 0), size: 3 })),
    };
    const base = fake({ state: "done", generation: "wd-1" });
    const deps = (manifestOf: unknown): TickDeps => ({
      ...base.deps,
      get: async (path) => {
        if (path === `/out/${ENTITY_MANIFEST_KEY}`) return Response.json(manifestOf);
        return path.startsWith("/out/entities/")
          ? new Response(new Uint8Array(3))
          : base.deps.get(path);
      },
    });
    const start: ImportState = { phase: "running", generation: "wd-1" };
    for (const bad of [
      { version: 2, ...kept },
      { version: 1, ...kept, generation: "wd-0" },
    ]) {
      const failed = await drive(start, deps(bad));
      assert.match(failed.phase === "failed" ? failed.error : "", /manifest of the kept entities/);
    }
    assert.deepEqual(base.order, []);
    const end = await drive(start, deps({ version: 1, ...kept }));
    assert.deepEqual(end, {
      phase: "published",
      generation: "wd-1",
      files: files.length + kept.files.length,
    });
    assert.deepEqual(
      base.order.slice(0, 4),
      kept.files.map(({ path }) => path),
    );
    assert.deepEqual(base.order.slice(-2), [ENTITY_MANIFEST_KEY, FACTS_MANIFEST_KEY]);
    const written = base.bucket.get(ENTITY_MANIFEST_KEY);
    assert.deepEqual(parseEntityManifest(JSON.parse(new TextDecoder().decode(written))), kept);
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
      records: [],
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
      manifest: { generation: "wd-1", files, records: [] },
      next: 0,
    };
    assert.equal((await importTick(copying, gone)).phase, "failed");
  });

  it("reads bodies only up to a limit and lets stream errors through", async () => {
    assert.deepEqual(await readBounded(new Response("abc"), 3), new TextEncoder().encode("abc"));
    assert.equal(await readBounded(new Response("abcd"), 3), undefined);
    assert.deepEqual(await readBounded(new Response(null), 3), new Uint8Array(0));
    // Many chunks, growing the buffer up to the facts-file limit exactly.
    const chunked = (count: number, size: number): Response =>
      new Response(
        new ReadableStream({
          start(controller) {
            for (let i = 0; i < count; i++) controller.enqueue(new Uint8Array(size).fill(i));
            controller.close();
          },
        }),
      );
    const mib = 1024 * 1024;
    const whole = await readBounded(chunked(MAX_FILE_BYTES / mib, mib), MAX_FILE_BYTES);
    assert.equal(whole?.length, MAX_FILE_BYTES);
    assert.equal(whole?.[MAX_FILE_BYTES - 1], MAX_FILE_BYTES / mib - 1);
    assert.equal(whole?.[mib], 1);
    assert.equal(
      await readBounded(chunked(MAX_FILE_BYTES / mib + 1, mib), MAX_FILE_BYTES),
      undefined,
    );
    const odd = await readBounded(chunked(1000, 777), 777_000);
    assert.equal(odd?.length, 777_000);
    assert.equal(odd?.[776_999], 999 % 256);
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
        records: [],
      },
      next: 0,
    };
    assert.equal((await importTick(huge, fake({}).deps)).phase, "failed");
  });
});

/** Which host call throws, and how many times. */
interface Faults {
  load?: number;
  step?: number;
  save?: number;
  errors?: number;
  setErrors?: number;
  end?: number;
}

/**
 * A fake Durable Object around a fake job, with injected throws.
 *
 * @param state - The saved state.
 * @param faults - Calls that throw, each the given number of times.
 * @param status - What the job's /status answers.
 * @returns The host and what it recorded.
 */
function objectHost(
  state: ImportState | undefined,
  faults: Faults = {},
  status: unknown = { state: "done", generation: "wd-1" },
): {
  host: TickHost;
  saved: () => ImportState | undefined;
  schedules: number[];
  ended: ImportState[];
  count: () => number;
} {
  let current = state;
  let count = 0;
  const left = { ...faults };
  const fault = (name: keyof Faults): void => {
    const n = left[name] ?? 0;
    if (n > 0) {
      left[name] = n - 1;
      throw new Error(`${name} failed`);
    }
  };
  const schedules: number[] = [];
  const ended: ImportState[] = [];
  const { deps } = fake(status);
  const host: TickHost = {
    get: async (path) => {
      fault("step");
      return deps.get(path);
    },
    put: deps.put,
    load: async () => {
      fault("load");
      return current;
    },
    save: async (next) => {
      fault("save");
      current = next;
    },
    schedule: async (seconds) => {
      schedules.push(seconds);
    },
    errors: async () => {
      fault("errors");
      return count;
    },
    setErrors: async (n) => {
      fault("setErrors");
      count = n;
    },
    end: async (final) => {
      fault("end");
      ended.push(final);
    },
  };
  return { host, saved: () => current, schedules, ended, count: () => count };
}

describe("Wikidata import ticks", () => {
  const running: ImportState = { phase: "running", generation: "wd-1" };

  it("does nothing before a run or after one ended", async () => {
    for (const state of [
      undefined,
      { phase: "failed", generation: "wd-1", error: "x", ended: true },
      { phase: "published", generation: "wd-1", files: 1, ended: true },
    ] satisfies (ImportState | undefined)[]) {
      const o = objectHost(state);
      await runTick(o.host);
      assert.deepEqual(o.schedules, []);
      assert.deepEqual(o.ended, []);
    }
  });

  it("runs to published, scheduling each next tick", async () => {
    const o = objectHost(running);
    for (let i = 0; i < 100 && o.ended.length === 0; i++) await runTick(o.host);
    assert.equal(o.saved()?.phase, "published");
    assert.equal(o.ended.length, 1);
    assert.ok(o.schedules.every((s) => s === 1));
  });

  it("waits TICK_SECONDS while the job runs", async () => {
    const o = objectHost(running, {}, { state: "running", generation: "wd-1" });
    await runTick(o.host);
    assert.deepEqual(o.schedules, [TICK_SECONDS]);
  });

  it("keeps a next tick when the step, checkpoint or count write throws", async () => {
    for (const faults of [
      { load: 1 },
      { step: 1 },
      { save: 1 },
      { step: 1, setErrors: 1 },
      { step: 1, errors: 1 },
    ]) {
      const o = objectHost(running, faults);
      await runTick(o.host).catch(() => undefined);
      assert.equal(o.schedules.at(-1), RETRY_SECONDS, JSON.stringify(faults));
      for (let i = 0; i < 100 && o.ended.length === 0; i++)
        await runTick(o.host).catch(() => undefined);
      assert.equal(o.saved()?.phase, "published", JSON.stringify(faults));
      assert.equal(o.count(), 0);
    }
  });

  it("fails the run after MAX_ERRORS throws in a row", async () => {
    const o = objectHost(running, { step: MAX_ERRORS });
    for (let i = 0; i < MAX_ERRORS; i++) await runTick(o.host);
    const state = o.saved();
    assert.equal(state?.phase, "failed");
    assert.equal(o.ended.length, 1);
    assert.equal(o.schedules.filter((s) => s === RETRY_SECONDS).length, MAX_ERRORS);
    await runTick(o.host);
    assert.equal(o.ended.length, 1);
  });

  it("still has a retry when saving the failed state throws", async () => {
    const o = objectHost(running, { step: MAX_ERRORS, save: 1 });
    for (let i = 0; i < MAX_ERRORS - 1; i++) await runTick(o.host);
    await assert.rejects(runTick(o.host));
    assert.equal(o.saved()?.phase, "running");
    assert.equal(o.schedules.at(-1), RETRY_SECONDS);
    for (let i = 0; i < 100 && o.ended.length === 0; i++) await runTick(o.host);
    assert.equal(o.saved()?.phase, "published");
  });

  it("keeps a published run published when finishing it fails, and retries the finish", async () => {
    {
      const faults = { end: 1 };
      const o = objectHost(running, faults);
      for (let i = 0; i < 100 && o.saved()?.phase !== "published"; i++)
        await runTick(o.host).catch(() => undefined);
      // The tick that published threw while finishing, after scheduling a retry.
      assert.equal(o.saved()?.phase, "published", JSON.stringify(faults));
      assert.equal(o.schedules.at(-1), RETRY_SECONDS);
      assert.equal(o.ended.length, 0);
      await runTick(o.host);
      assert.equal(o.ended.length, 1);
      assert.deepEqual(o.saved(), { ...o.ended[0], ended: true });
      await runTick(o.host);
      assert.equal(o.ended.length, 1);
    }
  });
});
