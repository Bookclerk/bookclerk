// Runs the Open Library import on a workstation, from downloaded dumps into
// a folder laid out like the bucket
// (docs/adr/global-catalog.md#open-library-import).
//
// Usage: node scripts/import-local.ts <generation> <dump folder> <out folder>
//
// The dump folder holds one ol_dump_editions_<date>.txt.gz and, optionally,
// the authors and works dumps of the same date. The steps are the
// Workflow's own (ol-import.ts), so the files are the ones it would write;
// the first generation is built this way and copied to the bucket. Each
// finished step's result is kept under <out folder>/steps/<generation>/, so
// a run that stops goes on from the step it stopped at. That folder and
// anything under import/ are not part of the generation. The runs a merge
// step read are deleted once its result is kept, which halves the scratch
// space: about 70 GB for the November 2026 dumps, beside 50 GB of output.

import { closeSync, openSync, readdirSync, readSync } from "node:fs";
import { mkdir, open, readdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";

import {
  DEFAULT_LIMITS,
  runImport,
  type ImportParams,
  type Source,
  type StepRunner,
  type Store,
} from "../ol-import.ts";

/** Most keys one listing returns, as the bucket's does. */
const LIST_PAGE = 1000;

/** Seconds between progress lines. */
const PROGRESS_SECONDS = 60;

/**
 * Whether an error says a file or folder does not exist.
 *
 * @param error - What was thrown.
 * @returns True when it does.
 */
function missing(error: unknown): boolean {
  return (error as NodeJS.ErrnoException).code === "ENOENT";
}

/**
 * Writes a file whole or not at all: a stopped run leaves no short file.
 *
 * @param path - The file.
 * @param bytes - Its contents.
 */
async function writeWhole(path: string, bytes: Uint8Array | string): Promise<void> {
  await mkdir(dirname(path), { recursive: true });
  await writeFile(`${path}.part`, bytes);
  await rename(`${path}.part`, path);
}

/**
 * A folder as the import's store.
 *
 * @param root - The folder.
 * @param reads - Gets the key of every object read whole.
 * @returns The store; object keys are paths under the folder.
 */
function folderStore(root: string, reads: Set<string>): Store {
  return {
    async get(key, range) {
      try {
        if (range === undefined) {
          const bytes = new Uint8Array(await readFile(join(root, key)));
          reads.add(key);
          return bytes;
        }
        const file = await open(join(root, key), "r");
        try {
          const bytes = new Uint8Array(range.length);
          const { bytesRead } = await file.read(bytes, 0, range.length, range.offset);
          return bytes.subarray(0, bytesRead);
        } finally {
          await file.close();
        }
      } catch (error) {
        if (missing(error)) return undefined;
        throw error;
      }
    },
    put: (key, bytes) => writeWhole(join(root, key), bytes),
    async putIfAbsent(key, bytes) {
      const held = await this.get(key);
      if (held !== undefined) return Buffer.compare(held, bytes) === 0;
      await this.put(key, bytes);
      return true;
    },
    // One import runs over the folder at a time.
    lease: async () => true,
    async list(prefix) {
      try {
        const found = await readdir(join(root, prefix), { recursive: true, withFileTypes: true });
        const keys = found
          .filter((entry) => entry.isFile())
          .map((entry) => join(entry.parentPath, entry.name).slice(join(root, "/").length));
        return { keys: keys.slice(0, LIST_PAGE) };
      } catch (error) {
        if (missing(error)) return { keys: [] };
        throw error;
      }
    },
    async delete(keys) {
      await Promise.all(keys.map((key) => rm(join(root, key), { force: true })));
    },
  };
}

/**
 * A local dump read by ranges.
 *
 * @param path - The dump.
 * @returns The dump's byte ranges; the file stays open until the process ends.
 */
function localDump(path: string): Source {
  const fd = openSync(path, "r");
  process.on("exit", () => closeSync(fd));
  return (offset, length) => {
    const bytes = new Uint8Array(length);
    let filled = 0;
    while (filled < length) {
      const read = readSync(fd, bytes, filled, length - filled, offset + filled);
      if (read === 0) break;
      filled += read;
    }
    return Promise.resolve(bytes.subarray(0, filled));
  };
}

/**
 * Runs steps in order and keeps each one's result in a file, so a later run
 * with the same folder skips the finished ones. Once a merge step's result
 * is kept, the runs it read are deleted: no other step reads them.
 *
 * @param folder - Where the results are kept.
 * @param store - The import's store.
 * @param reads - The keys the store read whole; emptied before each step.
 * @returns The runner.
 */
function resumableSteps(folder: string, store: Store, reads: Set<string>): StepRunner {
  let done = 0;
  let shown = Date.now();
  return {
    async do<T>(name: string, callback: () => Promise<T>): Promise<T> {
      const path = join(folder, `${name.replaceAll(" ", "-")}.json`);
      let result: T;
      try {
        result = (JSON.parse(await readFile(path, "utf8")) as { result: T }).result;
      } catch (error) {
        if (!missing(error)) throw error;
        reads.clear();
        result = await callback();
        await writeWhole(path, JSON.stringify({ result }));
        if (name.startsWith("merge ")) await store.delete([...reads]);
      }
      done++;
      if (Date.now() - shown >= PROGRESS_SECONDS * 1000) {
        shown = Date.now();
        console.log(`${new Date().toISOString()} ${done} steps, last: ${name}`);
      }
      return result;
    },
  };
}

const [generation, dumpFolder, out] = process.argv.slice(2);
if (generation === undefined || dumpFolder === undefined || out === undefined)
  throw new Error("usage: import-local.ts <generation> <dump folder> <out folder>");
if (!/^[a-z0-9-]{1,40}$/.test(generation))
  throw new Error("generation must be 1 to 40 lowercase letters, digits and dashes");

const dumps = new Map<string, string>();
const dates = new Set<string>();
for (const name of readdirSync(dumpFolder)) {
  const match = /^ol_dump_(editions|authors|works)_(\d{4}-\d{2}-\d{2})\.txt\.gz$/.exec(name);
  if (match?.[1] === undefined || match[2] === undefined) continue;
  dumps.set(match[1], join(dumpFolder, name));
  dates.add(match[2]);
}
const editions = dumps.get("editions");
const [date] = dates;
if (editions === undefined || date === undefined || dates.size !== 1)
  throw new Error(`${dumpFolder} must hold an editions dump, and dumps of one date only`);

const authorsPath = dumps.get("authors");
const worksPath = dumps.get("works");
const params: ImportParams = {
  generation,
  url: `https://archive.org/download/ol_dump_${date}/ol_dump_editions_${date}.txt.gz`,
};
const reads = new Set<string>();
const store = folderStore(out, reads);
const summary = await runImport(
  params,
  resumableSteps(join(out, "steps", generation), store, reads),
  store,
  localDump(editions),
  DEFAULT_LIMITS,
  `import-local-${generation}`,
  authorsPath === undefined ? undefined : localDump(authorsPath),
  worksPath === undefined ? undefined : localDump(worksPath),
);
console.log(JSON.stringify(summary, null, 2));
