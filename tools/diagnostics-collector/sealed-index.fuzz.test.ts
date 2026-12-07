// The sealed archive index (fuzzing ADR decision 6): archives built by hand
// from random files, read back through the index a random window at a time
// and checked against the files themselves, the oracle; plus mutated gzip
// streams, which must be refused or indexed but never throw, and tampered
// chunks, which must not decrypt.
//
// - buildIndex turns an uploaded .tar.gz (CI output holding contributor and
//   third-party input) into chunks and a member list at upload time.
// - readUnpacked serves every get_sealed_file window from those chunks.

import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { parseSealKey } from "./sealed-reports.ts";
import {
  CHUNK_BYTES,
  MAX_INDEXED_BYTES,
  buildIndex,
  openIndex,
  readUnpacked,
  type BuiltIndex,
  type IndexEntry,
} from "./sealed-index.ts";
import { rng } from "./test-support/fuzz.ts";
import { gzip, tar } from "./test-support/tar.ts";

const KEY = parseSealKey("q1Jt4m0v6M4tq0bWJ9p9mQ0n3h4Bq9cXr8G1aZ2kYfE=")!;
const ID = "22222222-2222-4222-8222-222222222222";

/** Sizes around the block and chunk edges. */
const SIZES = [0, 1, 511, 512, 513, CHUNK_BYTES - 1, CHUNK_BYTES, CHUNK_BYTES + 1, 150_000];

/**
 * Lowercase hex SHA-256.
 *
 * @param bytes - Bytes.
 * @returns The digest.
 */
async function sha256(bytes: Uint8Array): Promise<string> {
  return [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))]
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

/**
 * Reads a range of a built object, as B2 would.
 *
 * @param built - The built index.
 * @returns The reader.
 */
function reader(built: BuiltIndex): (start: number, length: number) => Promise<Uint8Array> {
  return async (start, length) => built.object.slice(start, start + length);
}

describe("sealed archive index", () => {
  it("serves every window of every file byte for byte", async () => {
    const rand = rng(20261214);
    for (let round = 0; round < 12; round++) {
      const files: [string, Uint8Array][] = [];
      for (let n = 1 + Math.floor(rand() * 5); n > 0; n--) {
        const size =
          rand() < 0.6
            ? (SIZES[Math.floor(rand() * SIZES.length)] ?? 0)
            : Math.floor(rand() * 200_000);
        const data = new Uint8Array(size);
        for (let i = 0; i < size; i++) data[i] = Math.floor(rand() * 256);
        files.push([`dir/file-${files.length}.bin`, data]);
      }
      const built = await buildIndex(KEY, ID, await gzip(tar(files)));
      assert.ok(typeof built === "object", `round ${round}`);
      const index = await openIndex(
        KEY,
        ID,
        built.object.slice(built.indexOffset, built.indexOffset + built.indexLength),
      );
      assert.deepEqual(index, built.index);
      assert.equal(index?.entries.length, files.length);
      // The oracle: where the hand-written archive put each file.
      let offset = 0;
      for (const [k, [name, data]] of files.entries()) {
        offset += 512;
        const entry: IndexEntry | undefined = index?.entries[k];
        assert.equal(entry?.path, name);
        assert.equal(entry?.size, data.length);
        assert.equal(entry?.offset, offset);
        assert.equal(entry?.sha256, await sha256(data));
        for (let w = 0; w < 6 && data.length > 0; w++) {
          const start = Math.floor(rand() * data.length);
          const length = 1 + Math.floor(rand() * Math.min(data.length - start, 3 * CHUNK_BYTES));
          const got = await readUnpacked(
            KEY,
            ID,
            built.index.unpacked,
            offset + start,
            length,
            reader(built),
          );
          assert.deepEqual(got, data.slice(start, start + length), `${name} ${start}+${length}`);
        }
        offset += Math.ceil(data.length / 512) * 512;
      }
    }
  });

  it("refuses or indexes mutated streams without throwing", async () => {
    const rand = rng(20261215);
    const base = await gzip(
      tar([
        ["a.txt", new TextEncoder().encode("hello ".repeat(400))],
        ["b.bin", new Uint8Array(3000).map((_, i) => i % 251)],
      ]),
    );
    let indexed = 0;
    for (let n = 0; n < 400; n++) {
      const bytes = base.slice();
      for (let k = 1 + Math.floor(rand() * 4); k > 0; k--) {
        bytes[Math.floor(rand() * bytes.length)] = Math.floor(rand() * 256);
      }
      const cut = rand() < 0.2 ? bytes.subarray(0, Math.floor(rand() * bytes.length)) : bytes;
      const built = await buildIndex(KEY, ID, cut);
      if (typeof built === "object") indexed++;
      else assert.ok(built === "unreadable" || built === "too_large", String(built));
    }
    assert.equal(await buildIndex(KEY, ID, new TextEncoder().encode("not gzip")), "unreadable");
    assert.equal(
      await buildIndex(KEY, ID, await gzip(new Uint8Array(700).fill(0x41))),
      "unreadable",
    );
    // Most single-byte changes break the gzip checksum; some land in the
    // header and still index.
    assert.ok(indexed < 400);
  });

  it("refuses archives past the member and size limits", async () => {
    const many = Array.from({ length: 1001 }, (_, i): [string, Uint8Array] => [
      `f${i}`,
      new Uint8Array(0),
    ]);
    assert.equal(await buildIndex(KEY, ID, await gzip(tar(many))), "too_large");
    const fits = await buildIndex(KEY, ID, await gzip(tar(many.slice(0, 1000))));
    assert.ok(typeof fits === "object");
    const big = await gzip(tar([["big", new Uint8Array(MAX_INDEXED_BYTES)]]));
    assert.equal(await buildIndex(KEY, ID, big), "too_large");
  });

  it("does not decrypt a tampered chunk, another report's chunks or another index", async () => {
    const data = new Uint8Array(2 * CHUNK_BYTES).map((_, i) => i % 256);
    const built = await buildIndex(KEY, ID, await gzip(tar([["x", data]])));
    assert.ok(typeof built === "object");
    const tampered = { ...built, object: built.object.slice() };
    tampered.object[4 + 12 + 100] = (tampered.object[4 + 12 + 100] ?? 0) ^ 1;
    assert.equal(
      await readUnpacked(KEY, ID, built.index.unpacked, 512, 10, reader(tampered)),
      null,
    );
    const other = "33333333-3333-4333-8333-333333333333";
    assert.equal(
      await readUnpacked(KEY, other, built.index.unpacked, 512, 10, reader(built)),
      null,
    );
    const indexBytes = built.object.slice(built.indexOffset, built.indexOffset + built.indexLength);
    assert.equal(await openIndex(KEY, other, indexBytes), null);
    // A short read (an object cut off in storage) is refused too.
    const short = async (start: number, length: number): Promise<Uint8Array> =>
      built.object.slice(start, start + length - 1);
    assert.equal(await readUnpacked(KEY, ID, built.index.unpacked, 512, 10, short), null);
  });
});
