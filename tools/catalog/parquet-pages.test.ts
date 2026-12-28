// Every Parquet reader of the Worker unpacks pages with its own bounded
// Snappy decoder (snappy.ts), not the Parquet library's: a file whose pages
// say one length too many is refused with SnappyError by each of them.

import assert from "node:assert/strict";
import { parquetMetadataAsync, type AsyncBuffer } from "hyparquet";
import { parquetWriteBuffer } from "hyparquet-writer";
import { snappyCompress } from "hyparquet-writer/src/snappy.js";
import { describe, it } from "vitest";

import { readNamePrefix } from "./name-files.ts";
import { lookupIndex, lookupPrefix } from "./parquet-index.ts";
import { BOUNDED, MAX_PAGE_BYTES, SnappyError } from "./snappy.ts";
import { readVectorPrefix } from "./vector-files.ts";

/** What the writer takes as one column. */
type Column = Parameters<typeof parquetWriteBuffer>[0]["columnData"][number];

/**
 * Compresses a page, then makes its stream claim one byte more than it holds.
 *
 * @param page - The page's plain bytes.
 * @returns The damaged stream.
 */
function oneTooMany(page: Uint8Array): Uint8Array {
  const packed = snappyCompress(page);
  let at = 0;
  while (((packed[at] ?? 0) & 0x80) !== 0) at++;
  const preamble: number[] = [];
  for (let n = page.length + 1; ; n >>>= 7) {
    if (n < 0x80) {
      preamble.push(n);
      break;
    }
    preamble.push((n & 0x7f) | 0x80);
  }
  return Uint8Array.from([...preamble, ...packed.subarray(at + 1)]);
}

/**
 * A file of the given columns whose every page is damaged.
 *
 * @param columnData - The columns.
 * @returns The file, and its footer.
 */
async function damaged(
  columnData: Column[],
): Promise<{ file: AsyncBuffer; metadata: Awaited<ReturnType<typeof parquetMetadataAsync>> }> {
  const bytes = parquetWriteBuffer({
    codec: "SNAPPY",
    compressors: { SNAPPY: oneTooMany },
    statisticsTruncateLength: Infinity,
    columnData,
  });
  const file = {
    byteLength: bytes.byteLength,
    slice: (start: number, end?: number): ArrayBuffer => bytes.slice(start, end),
  };
  return { file, metadata: await parquetMetadataAsync(file) };
}

describe("pages of files read back", () => {
  it("are unpacked by the bounded decoder in the identifier index", async () => {
    const key = new Uint8Array(16).fill(1);
    const { file, metadata } = await damaged([
      { name: "key", data: [key], type: "BYTE_ARRAY", nullable: false },
      { name: "scheme", data: [1], type: "INT32", nullable: false },
      { name: "cid", data: [new Uint8Array(16)], type: "BYTE_ARRAY", nullable: false },
    ]);
    await assert.rejects(lookupIndex(file, metadata, key), SnappyError);
    await assert.rejects(lookupPrefix(file, metadata, 0x01010), SnappyError);
  });

  it("are unpacked by the bounded decoder in name and record files", async () => {
    const { file, metadata } = await damaged([
      { name: "key", data: ["ab"], type: "STRING", nullable: false },
      { name: "name", data: [""], type: "STRING", nullable: false },
      { name: "kind", data: [1], type: "INT32", nullable: false },
      { name: "cid", data: [new Uint8Array(16)], type: "BYTE_ARRAY", nullable: false },
    ]);
    await assert.rejects(readNamePrefix(file, metadata, "a", 10, { groups: 4 }), SnappyError);
  });

  it("are unpacked by the bounded decoder in vector files", async () => {
    const { file, metadata } = await damaged([
      { name: "key", data: ["12345".padEnd(32, "0")], type: "STRING", nullable: false },
      {
        name: "vector",
        data: [new Uint8Array(16)],
        type: "BYTE_ARRAY",
        nullable: false,
        statistics: false,
      },
      { name: "scale", data: [1], type: "FLOAT", nullable: false },
    ]);
    await assert.rejects(readVectorPrefix(file, metadata, "12345", 16, { groups: 4 }), SnappyError);
  });

  it("refuses a page that claims more than a page may hold", () => {
    const unpack = BOUNDED.SNAPPY;
    assert.ok(unpack);
    // The stream is refused for its claim alone, before it is looked at.
    assert.throws(
      () => unpack(new Uint8Array(1), MAX_PAGE_BYTES + 1),
      (error: unknown) =>
        error instanceof SnappyError && /claims too many bytes/.test(error.message),
    );
    assert.throws(
      () => unpack(new Uint8Array(1), MAX_PAGE_BYTES),
      (error: unknown) => error instanceof SnappyError && !/claims too many/.test(error.message),
    );
  });
});
