// Builds search sets of podcast episodes, or of the shows
// (docs/adr/global-catalog.md#podcast-search).
//
// Usage: node --max-old-space-size=7000 scripts/build-episodes.ts \
//          <sets> <generation> <catalog folder> <out folder> [--publish]
//
// <sets> is one or more, with commas between: a month, `YYYY-MM`, `seed-NN`,
// or `shows`. A set's rows are read from podcasts/found/<set>/ in the
// catalog folder, which is laid out like the bucket. Its files go to podcasts/search/<set>/<generation>/ in the
// out folder and the sets' counts to podcasts/search/made.json, which the
// Worker object that asked for them copies (episode-import.ts). For the seed,
// --publish instead writes the sets into podcasts/search/manifest.json
// there: copy the files to the bucket first and the manifest last, since it
// puts them live. A set without rows is left out; one whose rows all went is
// published empty.

import {
  closeSync,
  existsSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { gunzipSync } from "node:zlib";

import { MADE_KEY, parseMade } from "../episode-job.ts";
import { foundOrder, foundPrefix } from "../episode-embed.ts";
import { buildEpisodeSet } from "../episode-set-build.ts";
import {
  EPISODE_SETS_KEY,
  episodeSetsBytes,
  parseEpisodeSets,
  SET_PIECE,
  withSets,
  versioned,
  type EpisodeSet,
  type SetFile,
} from "../episode-sets.ts";

const { values: options, positionals } = parseArgs({
  allowPositionals: true,
  options: { publish: { type: "boolean", default: false } },
});
const [names, generation, folder, out] = positionals;
if (names === undefined || generation === undefined || folder === undefined || out === undefined)
  throw new Error(
    "usage: build-episodes.ts <sets> <generation> <catalog folder> <out> [--publish]",
  );

/**
 * A set's rows.
 *
 * @param name - The set's name.
 * @yields Each file's text, in order.
 */
async function* rowsOf(name: string): AsyncGenerator<string> {
  const prefix = foundPrefix(name);
  const keys = existsSync(join(folder as string, prefix))
    ? readdirSync(join(folder as string, prefix))
    : [];
  for (const key of foundOrder(keys.map((own) => `${prefix}${own}`)))
    yield gunzipSync(readFileSync(join(folder as string, key))).toString();
}

/** Writes a set's files, each in pieces of SET_PIECE bytes. */
class PieceWriter {
  /** The set's folder. */
  private readonly path: string;
  /** Each file's piece being written: its number, its handle and its bytes. */
  private readonly open = new Map<SetFile, { number: number; fd: number; size: number }>();

  /**
   * Makes the set's folder.
   *
   * @param path - The folder.
   */
  constructor(path: string) {
    this.path = path;
    mkdirSync(path, { recursive: true });
  }

  /**
   * Adds bytes to a file.
   *
   * @param file - Which file.
   * @param bytes - The bytes.
   */
  write(file: SetFile, bytes: Uint8Array): void {
    for (let at = 0; at < bytes.length;) {
      let piece = this.open.get(file);
      if (piece === undefined || piece.size === SET_PIECE) {
        if (piece !== undefined) closeSync(piece.fd);
        const number = piece === undefined ? 0 : piece.number + 1;
        const own = `${file}-${String(number).padStart(3, "0")}.bin`;
        piece = { number, fd: openSync(join(this.path, own), "w"), size: 0 };
        this.open.set(file, piece);
      }
      const written = writeSync(piece.fd, bytes.subarray(at, at + SET_PIECE - piece.size));
      piece.size += written;
      at += written;
    }
  }

  /** Closes the files. */
  close(): void {
    for (const { fd } of this.open.values()) closeSync(fd);
  }
}

const made: EpisodeSet[] = [];
for (const name of names.split(",")) {
  const writer = new PieceWriter(join(out, `podcasts/search/${name}/${generation}`));
  const set = await buildEpisodeSet(
    name,
    generation,
    () => rowsOf(name),
    (file, bytes) => writer.write(file, bytes),
  );
  writer.close();
  console.log(JSON.stringify({ set: name, rows: set?.search.works ?? 0 }));
  if (set !== undefined) made.push(set);
}
if (options.publish) {
  const path = join(out, EPISODE_SETS_KEY);
  const before = existsSync(path)
    ? parseEpisodeSets(JSON.parse(readFileSync(path, "utf8")))
    : { sets: [], retired: [] };
  if (before === undefined) throw new Error(`${path} is malformed`);
  writeFileSync(path, episodeSetsBytes(withSets(before, made).sets));
} else {
  const path = join(out, MADE_KEY);
  writeFileSync(path, JSON.stringify(made.map(versioned)));
  if (parseMade(readFileSync(path, "utf8")) === undefined)
    throw new Error("the Worker would refuse these sets");
}
