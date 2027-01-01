// Takes the episodes scripts/seed-feeds.ts found to an embedding job on a
// workstation, and its vectors back as rows to build a search set from
// (docs/adr/global-catalog.md#podcast-search).
//
// Usage: node scripts/seed-episodes.ts texts <catalog folder> <parts> <out.jsonl>
//        node scripts/seed-episodes.ts rows <catalog folder> <parts> <vectors.jsonl> \
//          <set> <model> <revision>
//
// <parts> is a range of the 64 parts, such as 0-5: one set holds about six.
// It may also be `shows`, for the shows scripts/import-podcasts.ts left in
// changes/texts-000.jsonl and on; their set is `shows` too.
// `texts` writes {"id", "text"} for each episode, the texts the Worker would
// embed. The job answers {"id", "vector"} for each, in the same order, as
// for pack-vectors.ts. `rows` joins them and writes
// podcasts/found/<set>/ in the folder, `seed-00` being the first set, for
// scripts/build-episodes.ts. The files under podcasts/changes/ stay on the
// workstation: in the bucket the hourly run would embed them all again.

import {
  createReadStream,
  createWriteStream,
  mkdirSync,
  readdirSync,
  writeFileSync,
} from "node:fs";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { gzipSync } from "node:zlib";

import {
  CHANGES_FILE,
  changesOrder,
  changesWork,
  episodeText,
  foundPrefix,
  PIECE_EPISODES,
  rowLine,
  SHOW_TEXT,
  showKey,
  showRow,
  type ShowText,
} from "../episode-embed.ts";
import { isSetName, SHOWS_SET } from "../episode-sets.ts";
import { cut } from "../feed-values.ts";
import { TEXTS_COUNT_FILE, textsFile } from "../podcast-job.ts";
import type { ShowFacts } from "../show-about.ts";
import { quantize } from "../vector-files.ts";
import { parseVectorLine } from "../vector-pack.ts";

const usage = `usage: seed-episodes.ts texts <catalog folder> <parts> <out.jsonl>
       seed-episodes.ts rows <catalog folder> <parts> <vectors.jsonl> <set> <model> <revision>`;
const [mode, folder, parts = "", file, set, model, revision] = process.argv.slice(2);
const [, first = "", last = first] = /^(\d{1,2})(?:-(\d{1,2}))?$/.exec(parts) ?? [];
const ofShows = parts === SHOWS_SET;
if (folder === undefined || file === undefined || (first === "" && !ofShows))
  throw new Error(usage);

/**
 * The changes files of the wanted parts, in the order they were written.
 *
 * @param root - The catalog folder.
 * @returns Each file's key and the name of its rows.
 */
function changesFiles(root: string): { key: string; name: string }[] {
  const base = "podcasts/changes/";
  const keys = readdirSync(join(root, base))
    .filter((hour) => /^\d+$/.test(hour))
    .flatMap((hour) => readdirSync(join(root, base, hour)).map((own) => `${base}${hour}/${own}`));
  return changesOrder(keys).flatMap((key) => {
    const [, hour, name = ""] = CHANGES_FILE.exec(key) ?? [];
    const part = parseInt(name, 16);
    return part >= Number(first) && part <= Number(last) ? [{ key, name: `${hour}-${name}` }] : [];
  });
}

/** Texts that become one or more files of rows. */
interface Batch {
  /** What the files are called, up to the number of the piece. */
  readonly name: string;
  /** Keys that are gone before the batch. */
  readonly gone: readonly string[];
  /** What the feeds say of their shows. */
  readonly shows: readonly ShowFacts[];
  /** Each text's key, the text, and its row once there is a vector. */
  readonly items: readonly {
    readonly id: string;
    readonly text: string;
    readonly row: (vector: string) => string;
  }[];
}

/**
 * What is to be embedded, in a fixed order.
 *
 * @param root - The catalog folder.
 * @yields The shows as one batch, or a batch for each file of changes.
 */
async function* batches(root: string): AsyncGenerator<Batch> {
  if (ofShows) {
    const lines: string[] = [];
    const count = Number(await readFile(join(root, TEXTS_COUNT_FILE), "utf8"));
    for (let number = 0; number < count; number++) {
      const text = await readFile(join(root, textsFile(number)), "utf8");
      for (const line of text.trim().split("\n")) lines.push(line);
    }
    const items = lines.map((line) => {
      const show = JSON.parse(line) as ShowText;
      const text = cut(show.text, SHOW_TEXT);
      return { id: showKey(show.show), text, row: (vector: string) => showRow(show, vector) };
    });
    // Older than anything an hourly run writes, so a newer row replaces it.
    yield { name: "1-ff-0", gone: [], shows: [], items };
    return;
  }
  for (const { key, name } of changesFiles(root)) {
    const { gone, shows, episodes } = changesWork(await readFile(join(root, key), "utf8"));
    const items = episodes.map((work) => ({
      id: work.key,
      text: episodeText(work.episode, work.show),
      row: (vector: string) => rowLine(work, vector),
    }));
    yield { name, gone, shows, items };
  }
}

let texts = 0;
if (mode === "texts") {
  const out = createWriteStream(file);
  for await (const { items } of batches(folder))
    for (const { id, text } of items) {
      if (!out.write(`${JSON.stringify({ id, text })}\n`))
        await new Promise<void>((done) => out.once("drain", done));
      texts++;
    }
  await new Promise<void>((done) => out.end(done));
} else if (
  mode === "rows" &&
  set !== undefined &&
  isSetName(set) &&
  (set === SHOWS_SET) === ofShows &&
  model !== undefined &&
  revision !== undefined
) {
  const vectors = createInterface({ input: createReadStream(file) })[Symbol.asyncIterator]();
  let dims = 0;
  const next = async (id: string): Promise<string> => {
    const { value, done } = await vectors.next();
    if (done === true) throw new Error(`the vectors end before ${id}`);
    if (dims === 0) dims = (JSON.parse(value) as { vector: unknown[] }).vector.length;
    const parsed = parseVectorLine(value, dims);
    if (!parsed.ok) throw new Error(`the vector of ${id}: ${parsed.reason}`);
    if (parsed.key !== id) throw new Error(`${parsed.key} is where the vector of ${id} should be`);
    return Buffer.from(quantize(parsed.values).vector.buffer).toString("base64");
  };
  mkdirSync(join(folder, foundPrefix(set)), { recursive: true });
  for await (const { name, gone, shows, items } of batches(folder))
    for (let piece = 0; piece * PIECE_EPISODES < Math.max(items.length, 1); piece++) {
      const own = items.slice(piece * PIECE_EPISODES, (piece + 1) * PIECE_EPISODES);
      const rows: string[] = [];
      for (const { id, row } of own) rows.push(row(await next(id)));
      const told = piece === 0 ? { gone, shows } : { gone: [] };
      const head = JSON.stringify({ model, revision, ...told });
      writeFileSync(
        join(folder, foundPrefix(set), `${name}-${piece}.jsonl.gz`),
        gzipSync([head, ...rows, ""].join("\n")),
      );
      texts += own.length;
    }
  if ((await vectors.next()).done !== true) throw new Error("there are more vectors than texts");
} else throw new Error(usage);
console.log(JSON.stringify({ texts }));
