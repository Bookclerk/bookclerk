/** Pack an immutable work-to-cover projection from an Open Library monthly dump. */
import { createHash } from "node:crypto";
import { openLibraryWorkId } from "../ids.ts";
import { parseDumpLine } from "../ol-dump.ts";
import {
  COVER_HEADER,
  COVER_PAGE,
  COVER_PAYLOAD,
  COVER_VERSION,
  COVER_ROW,
  COVER_CAPACITY,
  coverPrefix,
} from "../work-covers.ts";

/**
 * Build fixed pages with no loss on collisions, failing on overflow or duplicate work keys.
 *
 * @param lines - Lines of a single monthly works snapshot in source order.
 * @returns The packed binary and number of work jackets.
 */
export async function packCovers(lines: AsyncIterable<string>) {
  const bytes = Buffer.alloc(65536 * COVER_PAGE);
  const pending: { olid: string; cover: number }[] = [];
  let count = 0;
  async function flush() {
    const works = await Promise.all(pending.map(({ olid }) => openLibraryWorkId(olid)));
    for (const [index, work] of works.entries()) {
      const prefix = coverPrefix(work.bytes);
      const start = prefix * COVER_PAGE;
      const n = bytes.readUInt16BE(start + 6);
      if (n >= COVER_CAPACITY) throw new Error("Jacket page overflow at " + prefix);
      const offset = start + COVER_HEADER + n * COVER_ROW;
      bytes.set(work.bytes.subarray(2), offset);
      bytes.writeUInt32BE(pending[index]!.cover, offset + COVER_ROW - 4);
      bytes.writeUInt16BE(n + 1, start + 6);
      count++;
    }
    pending.length = 0;
  }
  for await (const line of lines) {
    if (!line.includes('"covers"')) continue;
    const parsed = parseDumpLine(line);
    if (!parsed.ok || parsed.record.type !== "work" || !parsed.record.coverId) continue;
    pending.push({ olid: parsed.record.olid, cover: parsed.record.coverId });
    if (pending.length === 512) await flush();
  }
  await flush();
  if (!count) throw new Error("No work covers found");
  let largest = 0;
  for (let start = 0; start < bytes.length; start += COVER_PAGE) {
    bytes.writeUInt32BE(COVER_VERSION, start);
    bytes.writeUInt16BE(start / COVER_PAGE, start + 4);
    const n = bytes.readUInt16BE(start + 6);
    largest = Math.max(largest, n);
    const seen = new Set<string>();
    for (let i = 0; i < n; i++) {
      const offset = start + COVER_HEADER + i * COVER_ROW;
      const key = bytes.toString("hex", offset, offset + COVER_ROW - 4);
      if (seen.has(key)) throw new Error("Repeated work in monthly snapshot");
      seen.add(key);
    }
    bytes.set(
      createHash("sha256")
        .update(bytes.subarray(start, start + COVER_PAYLOAD))
        .digest(),
      start + COVER_PAYLOAD,
    );
  }
  return { bytes, count, largest };
}
