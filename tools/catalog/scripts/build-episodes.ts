// Builds search sets of podcast episodes, or of the shows
// (docs/adr/global-catalog.md#podcast-search).
//
// Usage: node --max-old-space-size=7000 scripts/build-episodes.ts \
//          <sets> <generation> <catalog folder> <out folder> [--publish [--upgrade]]
//
// To replace a version 1 manifest, use all as <sets>, a fresh generation and
// --publish --upgrade. Rebuild every live set before replacing the manifest.
//
// <sets> is one or more, with commas between: a month, `YYYY-MM`, `seed-NN`,
// `shows` or `alike`, both made from the rows of the shows. A set's rows are
// read from podcasts/found/<set>/ in the catalog folder, which is laid out like
// the bucket. Its files go to podcasts/search/<set>/<generation>/ in the out
// folder and the sets' counts to podcasts/search/made.json, which the
// Worker object that asked for them copies (episode-import.ts). For the seed,
// --publish instead writes the sets into podcasts/search/manifest.json
// there: copy the files to the bucket first and the manifest last, since it
// puts them live. The shows' sets also read what the episodes' sets say of
// the shows (show-about.ts): those made with them, and those of the manifest,
// which with --publish is the one in the out folder. So build the seed's
// episodes first. A set without rows is left out; one whose rows all went is
// published empty.

import {
  closeSync,
  existsSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  renameSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { gunzipSync } from "node:zlib";

import { MADE_KEY, parseMade } from "../episode-job.ts";
import { foundOrder, foundPrefix } from "../episode-embed.ts";
import { buildEpisodeSet, visibleAbout } from "../episode-set-build.ts";
import { legacyRecounts } from "../show-about.ts";
import {
  ALIKE_SET,
  EPISODE_SETS_KEY,
  episodeSetsBytes,
  GoneKeys,
  ofEpisodes,
  parseEpisodeSets,
  rebuildNames,
  SET_PIECE,
  setFileSize,
  setPiecePath,
  SHOWS_SET,
  withSets,
  versioned,
  type EpisodeSet,
  type SetFile,
} from "../episode-sets.ts";
import { summaryPieces } from "./episode-steps.ts";
import { retried } from "./podcast-steps.ts";

const { values: options, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    origin: { type: "string" },
    publish: { type: "boolean", default: false },
    upgrade: { type: "boolean", default: false },
  },
});
const [names, generation, folder, out] = positionals;
if (names === undefined || generation === undefined || folder === undefined || out === undefined)
  throw new Error(
    "usage: build-episodes.ts <sets> <generation> <catalog folder> <out> [--publish [--upgrade]]",
  );
if (options.upgrade && (!options.publish || names !== "all"))
  throw new Error("use all and --publish with --upgrade");

/**
 * A set's rows.
 *
 * @param name - The set's name.
 * @yields Each file's text, in order.
 */
async function* rowsOf(name: string): AsyncGenerator<string> {
  const prefix = foundPrefix(name === ALIKE_SET ? SHOWS_SET : name);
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
/** The folder whose manifest says which sets are live. */
const liveFolder = options.publish ? out : folder;
const manifestPath = join(liveFolder, EPISODE_SETS_KEY);
const manifest: unknown = existsSync(manifestPath)
  ? JSON.parse(readFileSync(manifestPath, "utf8"))
  : undefined;
const requested = options.upgrade ? rebuildNames(manifest, generation) : names.split(",");
if (requested === undefined)
  throw new Error("upgrade needs a version 1 manifest and a fresh generation");
const live =
  !options.upgrade && manifest !== undefined
    ? parseEpisodeSets(manifest)
    : { sets: [], retired: [] };
if (live === undefined) throw new Error(`${manifestPath} is malformed`);

/**
 * Reads a file already on disk, checking that a truncated removal list
 * cannot put an obsolete episode back.
 *
 * @param set - Its set.
 * @param file - Which file.
 * @returns All its bytes.
 */
function summary(set: EpisodeSet, file: "about" | "gone"): Buffer {
  const from = made.includes(set) ? out : liveFolder;
  const bytes = Buffer.concat(
    summaryPieces(set, file).map((path) => readFileSync(join(from as string, path))),
  );
  if (bytes.length !== setFileSize(set, file))
    throw new Error(`wrong ${file} size for ${set.name}`);
  return bytes;
}

/**
 * Reads rows only during an offline similarity build. Both the seed and
 * sets just built are local. The Container asks for older pieces in turn.
 *
 * @param set - The older set.
 * @yields One piece at a time.
 */
async function* worksOf(set: EpisodeSet): AsyncGenerator<Uint8Array> {
  const local = made.includes(set) || options.publish || options.origin === undefined;
  const from = made.includes(set) ? out : liveFolder;
  const size = setFileSize(set, "works");
  for (let at = 0; at < size; at += SET_PIECE) {
    const path = setPiecePath(set, "works", at / SET_PIECE);
    const bytes = local
      ? readFileSync(join(from as string, path))
      : await retried(5000, async () => {
          const response = await fetch(`${options.origin}/${path}`, { redirect: "error" });
          if (!response.ok) throw new Error(`${path}: HTTP ${response.status}`);
          return response.bytes();
        });
    if (bytes.length !== Math.min(SET_PIECE, size - at)) throw new Error(`wrong size for ${path}`);
    yield bytes;
  }
}

/**
 * What the episodes' sets say of the shows.
 *
 * @param revision - The model's revision; sets another made are left out.
 * @param alike - Whether the caller needs episode vectors.
 * @yields Each set's file, the oldest set first.
 */
async function* aboutsOf(revision: string, alike: boolean): AsyncGenerator<string> {
  const sets = withSets(live, made).sets.sets.filter(({ name }) => ofEpisodes(name));
  // Even a month left empty or built by another model can hide earlier rows.
  const removals = sets.flatMap((set, index) =>
    alike && index > 0 && set.gone > 0 ? [{ index, gone: new GoneKeys(summary(set, "gone")) }] : [],
  );
  /**
   * Reads just the local summaries to locate legacy sets that need a recount.
   *
   * @yields One compatible summary file at a time with its position in the manifest.
   */
  function* summaries(): Generator<readonly [number, string]> {
    for (const [index, set] of sets.entries())
      if (set.search.works > 0 && set.search.revision === revision)
        yield [index, summary(set, "about").toString()];
  }
  const legacy = alike && sets.length > 1 ? legacyRecounts(summaries()) : new Set<number>();
  for (const [index, set] of sets.entries()) {
    // A set left with no episode was made by no model.
    if (set.search.works > 0 && set.search.revision !== revision) continue;
    const newer = removals.filter((own) => own.index > index).map(({ gone }) => gone);
    if ((newer.length > 0 || legacy.has(index)) && set.search.works > 0)
      yield* visibleAbout(set.search, worksOf(set), newer);
    else yield summary(set, "about").toString();
  }
}

// The shows' sets last: they read what the others say.
const ordered = requested.sort((a, b) => Number(!ofEpisodes(a)) - Number(!ofEpisodes(b)));
for (const name of ordered) {
  const writer = new PieceWriter(join(out, `podcasts/search/${name}/${generation}`));
  let set: EpisodeSet | undefined;
  try {
    set = await buildEpisodeSet(
      name,
      generation,
      () => rowsOf(name),
      (file, bytes) => writer.write(file, bytes),
      (revision) => aboutsOf(revision, name === ALIKE_SET),
    );
  } finally {
    writer.close();
  }
  console.log(JSON.stringify({ set: name, rows: set?.search.works ?? 0 }));
  if (set !== undefined) made.push(set);
  else if (options.upgrade) throw new Error(`missing rows for ${name}`);
}
if (options.publish) {
  const bytes = episodeSetsBytes(withSets(live, made).sets);
  if (parseEpisodeSets(JSON.parse(new TextDecoder().decode(bytes))) === undefined)
    throw new Error("the Worker would refuse this manifest");
  writeFileSync(`${manifestPath}.tmp`, bytes);
  renameSync(`${manifestPath}.tmp`, manifestPath);
} else {
  const path = join(out, MADE_KEY);
  writeFileSync(path, JSON.stringify(made.map(versioned)));
  if (parseMade(readFileSync(path, "utf8")) === undefined)
    throw new Error("the Worker would refuse these sets");
}
