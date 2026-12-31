// Keeps the Wikidata filter's output for later runs, and brings it back
// (entity-files.ts, docs/adr/global-catalog.md#joining-wikidata-again).
//
// Usage: node scripts/kept-entities.ts <filter folder> <out folder> <generation>
//
// Run by hand, it cuts a workstation's filter output into the files a full
// pass would have left, under <out folder>/entities/. Copy that folder to
// the bucket, the manifest last.

import {
  appendFileSync,
  closeSync,
  existsSync,
  mkdirSync,
  openSync,
  readSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { gunzipSync, gzipSync } from "node:zlib";

import {
  ENTITY_MANIFEST_KEY,
  ENTITY_SETS,
  entityFilePath,
  parseEntityManifest,
  type EntityFile,
} from "../entity-files.ts";
import { FACTS_GENERATION_PATTERN } from "../wikidata-facts.ts";
import { download } from "./catalog-source.ts";

/**
 * Bytes of an output in one file. Even text that does not shrink stays under
 * the largest file the Worker copies.
 */
export const PART_BYTES = 24 * 1024 * 1024;

/**
 * Cuts the filter's outputs into files, and writes their manifest.
 *
 * @param folder - Holds `books.jsonl` and `linked.jsonl`, and `plots.jsonl`
 *   and `bios.jsonl` when articles were read.
 * @param out - A folder laid out like the bucket.
 * @param generation - The pass's facts generation.
 * @param partBytes - Bytes of an output in one file.
 * @throws Error when the filter's own outputs are missing, or the manifest
 *   would not be read back.
 */
export function keepEntities(
  folder: string,
  out: string,
  generation: string,
  partBytes = PART_BYTES,
): void {
  const files: EntityFile[] = [];
  mkdirSync(join(out, "entities", generation), { recursive: true });
  const buffer = Buffer.allocUnsafe(partBytes);
  for (const set of ENTITY_SETS) {
    const path = join(folder, `${set}.jsonl`);
    // Articles are extra: a pass goes on without them.
    const absent = !existsSync(path);
    if (absent && (set === "books" || set === "linked")) throw new Error(`${path} is missing`);
    const size = absent ? 0 : statSync(path).size;
    const input = absent ? undefined : openSync(path, "r");
    let at = 0;
    // An empty output still gets a file, so that it cannot be taken for a lost one.
    for (let part = 0; part === 0 || at < size; part++) {
      let length = 0;
      while (input !== undefined && length < partBytes) {
        const read = readSync(input, buffer, length, partBytes - length, at + length);
        if (read === 0) break;
        length += read;
      }
      if (length === 0 && part > 0) throw new Error(`${path} became shorter while it was read`);
      at += length;
      const bytes = gzipSync(buffer.subarray(0, length));
      const key = entityFilePath(generation, set, part);
      writeFileSync(join(out, key), bytes);
      files.push({ path: key, size: bytes.length });
    }
    if (input !== undefined) closeSync(input);
  }
  const manifest = { version: 1, generation, files };
  if (parseEntityManifest(manifest) === undefined)
    throw new Error("the manifest written would not be read back");
  const target = join(out, ENTITY_MANIFEST_KEY);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, JSON.stringify(manifest, null, 2) + "\n");
}

/**
 * Brings the kept outputs back to disk.
 *
 * @param origin - Serves the bucket's keys as paths (catalog-outbound.ts).
 * @param folder - Where the outputs go; anything of theirs there is replaced.
 * @param firstWait - Wait before a failed file's second attempt, in
 *   milliseconds; tests shorten it.
 * @throws Error when the manifest is malformed, or a file is missing, is not
 *   its listed size or unpacks to more than one part holds.
 */
export async function fetchEntities(
  origin: string,
  folder: string,
  firstWait?: number,
): Promise<void> {
  const text = new TextDecoder().decode(
    await download(`${origin}/${ENTITY_MANIFEST_KEY}`, firstWait),
  );
  const manifest = parseEntityManifest(JSON.parse(text));
  if (manifest === undefined) throw new Error("the manifest of the kept entities is malformed");
  mkdirSync(folder, { recursive: true });
  for (const set of ENTITY_SETS) writeFileSync(join(folder, `${set}.jsonl`), "");
  for (const { path, size } of manifest.files) {
    const bytes = await download(`${origin}/${path}`, firstWait);
    if (bytes.length !== size) throw new Error(`${path} is not its listed size`);
    const set = /\/([a-z]+)-\d+\.jsonl\.gz$/.exec(path)?.[1] ?? "";
    appendFileSync(
      join(folder, `${set}.jsonl`),
      gunzipSync(bytes, { maxOutputLength: PART_BYTES }),
    );
  }
}

if (import.meta.main) {
  const [folder, out, generation] = process.argv.slice(2);
  if (folder === undefined || out === undefined || generation === undefined)
    throw new Error("usage: kept-entities.ts <filter folder> <out folder> <generation>");
  if (!FACTS_GENERATION_PATTERN.test(generation))
    throw new Error("generation must be 1 to 40 lowercase letters, digits and dashes");
  keepEntities(folder, out, generation);
}
