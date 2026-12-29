// The import's bindings: the bucket store, HTTP range reads of the dump, and
// the Workflow entrypoint's parameter check.

import assert from "node:assert/strict";

import type { WorkflowStep } from "cloudflare:workers";
import { describe, it } from "vitest";

import { contentRangeStart, readAtMost } from "./bucket.ts";
import { bucketStore, httpSource, startImport } from "./import-workflow.ts";
import type { Store } from "./ol-import.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";

/**
 * A store over an in-memory bucket, with claims held in a map as the
 * claims object holds them.
 *
 * @returns The store and the bucket's objects.
 */
function memoryStore(): { store: Store; objects: Map<string, Uint8Array> } {
  const objects = new Map<string, Uint8Array>();
  const claims = new Map<string, string>();
  const store = bucketStore(
    memoryBucket(objects),
    async (key, bytes) => {
      const text = new TextDecoder().decode(bytes);
      const held = claims.get(key);
      if (held === undefined) claims.set(key, text);
      return held === undefined || held === text;
    },
    async () => true,
  );
  return { store, objects };
}

describe("bucketStore", () => {
  it("reads, writes, lists in pages and deletes", async () => {
    const { store } = memoryStore();
    assert.equal(await store.get("a"), undefined);
    for (const key of ["p/a", "p/b", "p/c", "q/a"]) await store.put(key, Uint8Array.of(1, 2, 3));
    assert.deepEqual(await store.get("p/a"), Uint8Array.of(1, 2, 3));
    assert.deepEqual(await store.get("p/a", { offset: 1, length: 1 }), Uint8Array.of(2));
    const first = await store.list("p/");
    assert.deepEqual(first, { keys: ["p/a", "p/b"], cursor: "2" });
    assert.deepEqual(await store.list("p/", first.cursor), { keys: ["p/c"] });
    await store.delete(["p/a", "p/b"]);
    assert.deepEqual((await store.list("p/")).keys, ["p/c"]);
  });

  it("claims through the claims object and copies the claim to the bucket", async () => {
    const { store, objects } = memoryStore();
    assert.equal(await store.putIfAbsent("claims/g.json", Uint8Array.of(1)), true);
    assert.deepEqual(objects.get("claims/g.json"), Uint8Array.of(1));
    // The holder retrying gets true again; another writer does not, and
    // the bucket copy keeps the holder's bytes.
    assert.equal(await store.putIfAbsent("claims/g.json", Uint8Array.of(1)), true);
    assert.equal(await store.putIfAbsent("claims/g.json", Uint8Array.of(2)), false);
    assert.deepEqual(objects.get("claims/g.json"), Uint8Array.of(1));
  });
});

describe("httpSource", () => {
  const url = "https://archive.org/x.gz";
  const file = Uint8Array.from({ length: 100 }, (_, i) => i);

  /**
   * A fetch double answering range requests over file, or with a fixed status.
   *
   * @param status - Status to answer instead, when given.
   * @param shift - Bytes to shift the Content-Range start by.
   */
  function fetcher(status?: number, shift = 0): typeof fetch {
    return (async (_input: RequestInfo | URL, init?: RequestInit) => {
      const range = new Headers(init?.headers).get("range") ?? "";
      const m = /^bytes=(\d+)-(\d+)$/.exec(range);
      assert.ok(m);
      const start = Number(m[1]);
      const end = Math.min(Number(m[2]), file.length - 1);
      if (status !== undefined) return new Response("no", { status });
      if (start >= file.length) return new Response(null, { status: 416 });
      // A server may send more than asked for; the source cuts it.
      return new Response(file.slice(start, end + 2), {
        status: 206,
        headers: { "content-range": `bytes ${start + shift}-${end}/${file.length}` },
      });
    }) as typeof fetch;
  }

  it("reads ranges and the end of the file", async () => {
    const source = httpSource(url, fetcher());
    assert.deepEqual(await source(10, 5), file.slice(10, 15));
    assert.deepEqual(await source(95, 10), file.slice(95));
    assert.deepEqual(await source(200, 10), new Uint8Array(0));
  });

  it("refuses answers that are not the range asked for", async () => {
    await assert.rejects(httpSource(url, fetcher(200))(0, 5), /answered 200/);
    await assert.rejects(httpSource(url, fetcher(undefined, 1))(0, 5), /wrong byte/);
  });

  it("parses Content-Range strictly", () => {
    assert.equal(contentRangeStart("bytes 5-9/100"), 5);
    assert.equal(contentRangeStart("bytes 5-9/*"), 5);
    for (const bad of [
      null,
      "",
      "bytes 9-5/100",
      "bytes=5-9/100",
      "bytes 5-9",
      "items 5-9/100",
      "bytes -5-9/100",
    ])
      assert.equal(contentRangeStart(bad), undefined);
  });
});

describe("readAtMost", () => {
  it("keeps the first bytes and cancels an endless body", async () => {
    let cancelled = false;
    let pulls = 0;
    const endless = new ReadableStream<Uint8Array>({
      pull(controller) {
        pulls++;
        controller.enqueue(new Uint8Array([1, 2, 3, 4]));
      },
      cancel() {
        cancelled = true;
      },
    });
    assert.deepEqual(await readAtMost(endless, 6), new Uint8Array([1, 2, 3, 4, 1, 2]));
    assert.ok(cancelled);
    assert.ok(pulls < 10);
  });

  it("returns a short body whole, and nothing for no body", async () => {
    assert.deepEqual(await readAtMost(new Response("ab").body, 5), new TextEncoder().encode("ab"));
    assert.deepEqual(await readAtMost(null, 5), new Uint8Array(0));
  });
});

describe("startImport", () => {
  it("refuses malformed parameters before any step", async () => {
    const { store } = memoryStore();
    let steps = 0;
    const step = { do: async () => steps++ } as unknown as WorkflowStep;
    await assert.rejects(startImport({ generation: "x" }, "i", step, store), /malformed/);
    assert.equal(steps, 0);
  });

  it("runs the steps with retries over the bucket and the dump", async () => {
    const { store } = memoryStore();
    const configs: unknown[] = [];
    const step = {
      do: async (_name: string, config: unknown, callback: () => Promise<unknown>) => {
        configs.push(config);
        return callback();
      },
    } as unknown as WorkflowStep;
    // A dump that is not gzip fails in the first step, after the config is passed.
    const fetcher = (async () =>
      new Response(new Uint8Array(10), {
        status: 206,
        headers: { "content-range": "bytes 0-9/10" },
      })) as unknown as typeof fetch;
    await assert.rejects(
      startImport({ generation: "g", url: "https://archive.org/x.gz" }, "i", step, store, fetcher),
      /not a gzip file/,
    );
    const config = {
      retries: { limit: 5, delay: "30 seconds", backoff: "exponential" },
      timeout: "10 minutes",
    };
    // The generation check, then the first decoding step.
    assert.deepEqual(configs, [config, config]);
  });
});
