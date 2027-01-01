/** Seed replay and independent range checks for manifests, center addresses and posting groups. */
import assert from "node:assert/strict";
import { it } from "vitest";
import {
  leafLocations,
  parseRouting,
  routingKey,
  selection,
  splitLists,
} from "./search-routing.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Verify storage and allocation invariants independently of the parser's branches. */
function replay(text: string) {
  const data = new TextEncoder().encode(text);
  const parsed = parseRouting(data);
  if (!parsed) return false;
  assert.ok(data.length <= 2097152);
  assert.ok(parsed.dims >= 16 && parsed.dims <= 512);
  assert.ok(parsed.layers.length >= 1 && parsed.layers.length <= 3);
  assert.ok(parsed.layers[0]!.rows.length > 0);
  for (const layer of parsed.layers) {
    assert.ok(
      layer.replaces.length <= 16384 && layer.rows.length <= 2048 && layer.terms.length <= 2048,
    );
    const stride: number = parsed.dims + 256;
    for (const row of layer.rows) {
      assert.equal(row.bytes % stride, 0);
      assert.ok(row.bytes > 0 && row.bytes / stride <= 65536);
    }
    const router = layer.router;
    if (router) {
      const expected: number =
        4 * (router.clusters * 2 + router.sample + 1) +
        (router.clusters + router.sample) * parsed.dims;
      assert.equal(router.root.bytes, expected);
      assert.equal(router.leaves.bytes, router.works * (parsed.dims + 10));
    } else assert.equal(layer.rows.length, 0);
    for (const part of layer.terms) {
      assert.equal(part.pages % 4096, 0);
      assert.ok(part.pages > 0 && part.pages <= part.bytes);
    }
    for (const b of [
      ...layer.rows,
      ...layer.terms,
      ...(router ? [router.root, router.leaves] : []),
    ]) {
      assert.match(routingKey(b.id), /^search\/routed\/v1\/[a-f0-9]{64}$/);
      assert.ok(Number.isInteger(b.bytes) && b.bytes <= 67108864 && b.bytes > 0);
    }
  }
  return true;
}

it("only accepts bounded content-addressed routing selections", () => {
  const corpus = seeds("search_routing");
  for (const [name, text] of corpus) assert.equal(replay(text), name !== "path.json");
  const random = rng(204);
  for (let i = 0; i < 1000; i++)
    replay(
      mutate(random, choose(random, corpus)[1], [
        "/",
        "..",
        "[]",
        "65537",
        "4294967296",
        "-1",
        "0",
        "\u0000",
      ]),
    );
  for (const path of [
    "../a",
    "a".repeat(64) + ".00",
    "a".repeat(64) + ".2097153",
    "a".repeat(64) + ".9.x",
  ])
    assert.throws(() => selection(path));
});

/** Decode a little-endian integer by place value. */
function little(data: Uint8Array, at: number, n: number) {
  return data.subarray(at, at + n).reduceRight((sum, b) => sum * 256 + b, 0);
}

/** Independent validity check of an entire sorted sequence of posting groups. */
function valid(bytes: Uint8Array) {
  let next = 0;
  for (let at = 0; at < bytes.length;) {
    if (bytes.length - at < 8) return false;
    const index = little(bytes, at, 2),
      count = little(bytes, at + 2, 4);
    if (index < next || index > 1 || count < 2 || count > bytes.length - at - 6) return false;
    next = index + 1;
    at += 6 + count;
  }
  return true;
}

it("checks sorted shard-local postings and disjoint cluster windows against independent decoders", () => {
  const random = rng(109);
  const rows = [
    { bytes: 272, id: "0".repeat(64) },
    { bytes: 544, id: "1".repeat(64) },
  ];
  for (let i = 0; i < 1500; i++) {
    const post = Uint8Array.of(0, 0, 2, 0, 0, 0, 1, 50, 1, 0, 2, 0, 0, 0, 0, 20);
    post[Math.floor(random() * post.length)] = Math.floor(random() * 256);
    const bytes = post.subarray(0, i % 2 ? Math.floor(random() * 17) : post.length);
    const action = () => splitLists(bytes, 2, () => undefined);
    if (valid(bytes)) assert.doesNotThrow(action);
    else assert.throws(action);
    const leaf = new Uint8Array(26);
    leaf[0] = 1;
    leaf[6] = 2;
    leaf[Math.floor(random() * leaf.length)] = Math.floor(random() * 256);
    const slot = little(leaf, 0, 2),
      first = little(leaf, 2, 4),
      end = little(leaf, 6, 4);
    const decode = () => leafLocations(leaf, rows, 16);
    if (slot > 1 || end > slot + 1 || first >= end) assert.throws(decode);
    else
      assert.deepEqual(
        decode().map((r) => [r.shard, r.first, r.end]),
        [[slot, first, end]],
      );
  }
});
