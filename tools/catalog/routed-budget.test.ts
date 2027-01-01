/** Exercise full-size addresses inside workerd. Manufacture only the ranges actually requested. */
import assert from "node:assert/strict";
import { it } from "vitest";
import { routedSearch, RoutingCache } from "./routed-search.ts";
import { rowBytes, TermFile, writeCenters, writeSearchRow } from "./search-files.ts";
import { LOCATION_BYTES, routingKey } from "./search-routing.ts";
import { termHash } from "./search-terms.ts";
import type { RangeReader } from "./search.ts";

it("reaches the last of 1,024 logical files with 42,132,697 works under one Worker budget", async () => {
  const count = 42132697,
    shards = 1024,
    dims = 384,
    clusters = 81;
  const width = rowBytes(dims),
    stride = dims + LOCATION_BYTES;
  const revision = "1".repeat(32);
  const target = new Int8Array(dims);
  target[0] = 127;
  const unrelated = new Int8Array(dims);
  unrelated[1] = 127;
  const query = Float32Array.from(target, (x) => x / 127);
  const rows = Array.from({ length: shards }, (_, i) => ({
    id: i.toString(16).padStart(64, "0"),
    bytes: width * (Math.floor(count / shards) + Number(i < count % shards)),
  }));
  const centers = new Int8Array(shards * dims);
  rows.forEach((_, slot) => centers.set(slot === shards - 1 ? target : unrelated, slot * dims));
  const root = writeCenters({
    starts: Uint32Array.from({ length: shards + 1 }, (_, i) => i * clusters),
    centers,
    centerUnits: Float32Array.from({ length: shards }, () => 1 / 127),
    // A nonzero spread lets a semantic-only query score the target.
    sample: Int8Array.from([...target, ...unrelated, ...unrelated]),
    sampleUnits: Float32Array.of(1 / 127, 1 / 127, 1 / 127),
  });
  const file = new TermFile();
  // Atlas has only an indexed name. Its aliases have one ordinary stem too.
  const keys = ["=atlas", "=globe", "=globe sky", "=globe sky ocean", "globe"];
  keys.forEach((key, i) => file.add(termHash(key), { works: 1, length: 8, offset: i * 8 }));
  const pages = file.bytes();
  const dictionary = new Uint8Array(pages.length + keys.length * 8);
  dictionary.set(pages);
  keys.forEach((_, i) => dictionary.set([255, 3, 2, 0, 0, 0, 0, 255], pages.length + i * 8));
  const router = {
    root: { id: "a".repeat(64), bytes: root.length },
    leaves: { id: "b".repeat(64), bytes: shards * clusters * stride },
    clusters: shards,
    sample: 3,
    works: shards * clusters,
  };
  const terms = [{ id: "c".repeat(64), bytes: dictionary.length, pages: pages.length }];
  const manifest = new TextEncoder().encode(
    JSON.stringify({
      version: 1,
      model: "tiny",
      revision,
      dims,
      layers: [{ rows, terms, router, replaces: [] }],
    }),
  );
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", manifest));
  const id = Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
  const pin = id + "." + manifest.length;
  const cache = new RoutingCache();
  const run = async (meaning: boolean, text = "Atlas", limit = 10, narrow = false) => {
    let requests = 0,
      bytes = 0,
      workReads = 0,
      probes = 0;
    let release!: () => void;
    const probing = new Promise<void>((resolve) => {
      release = resolve;
    });
    if (!narrow) release();
    const read: RangeReader = async (path, offset, length, size) => {
      requests++;
      bytes += length;
      assert.ok(size && offset >= 0 && length > 0 && offset + length <= size);
      if (path === routingKey(id)) return manifest;
      if (path === routingKey(router.root.id)) return root;
      if (path === routingKey(terms[0]!.id)) {
        // Hold the two posting bodies until the first fine center read starts.
        if (offset >= pages.length) await probing;
        return dictionary.slice(offset, offset + length);
      }
      const data = new Uint8Array(length);
      if (path === routingKey(router.leaves.id)) {
        probes++;
        release();
        const slot = offset / (clusters * stride);
        const n = rows[slot]!.bytes / width;
        const view = new DataView(data.buffer);
        for (let i = 0; i < clusters; i++) {
          const at = i * stride;
          view.setUint16(at, slot, true);
          view.setUint32(at + 2, Math.floor((i * n) / clusters), true);
          view.setUint32(at + 6, Math.floor(((i + 1) * n) / clusters), true);
          data.set(slot === shards - 1 ? target : unrelated, at + LOCATION_BYTES);
        }
        return data;
      }
      workReads++;
      if (path === routingKey(rows.at(-1)!.id) && !offset)
        writeSearchRow(
          {
            title: "Atlas",
            authors: ["Ada"],
            id: new Uint8Array(16),
            vector: target,
          },
          data.subarray(0, width),
        );
      return data;
    };
    const answer = await routedSearch(
      text,
      limit,
      Promise.resolve(meaning ? { revision, vector: query } : undefined),
      pin,
      read,
      cache,
    );
    assert.equal(answer.books[0]?.title, "Atlas", text);
    assert.equal(answer.meaning, meaning);
    assert.equal(probes, narrow ? 2 : meaning ? 16 : 0);
    assert.ok(workReads <= (narrow ? 2 : meaning ? 24 : 1));
    assert.ok(requests < 50 && bytes < 7 * 1024 * 1024);
    return requests;
  };
  assert.equal(await run(false), 4);
  const cold = await run(true);
  const parallel = await Promise.all([run(true), run(true), run(true)]);
  assert.ok(parallel.every((requests) => requests === cold - 1));
  // A name and at least half of the ordinary terms trigger the short-page budget.
  // Interleave with larger pages and low evidence to catch leaking per-query caps.
  await Promise.all([
    run(true, "Globe", 1, true),
    run(true, "Globe Sky", 10, true),
    run(true, "Globe Sky Ocean"),
    run(true, "Globe", 11),
  ]);
  await run(true, "Globe Ocean");
  await run(true, "Missing");
  await assert.rejects(
    routedSearch(
      "Globe",
      10,
      Promise.resolve({ revision, vector: query }),
      pin,
      async (path) => {
        assert.equal(path, routingKey(terms[0]!.id));
        throw new Error("directory unavailable");
      },
      cache,
    ),
    /directory unavailable/,
  );
});
