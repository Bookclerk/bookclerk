// Lists Podcast Index's popular shows as catalog files, writing only what
// changed since the last run
// (docs/adr/global-catalog.md#podcast-index-import).
//
// Usage: node scripts/import-podcasts.ts <export.db> <YYYY-MM-DD> <out folder> [published folder] [--min-score N] [--accept-change]
//
// The export is the SQLite file inside podcastindex_feeds.db.tgz and the
// day is the one it was made on. The published folder holds the live
// podcasts/manifest.json, the state file it names and, if there are any, the
// Apple numbers libraries agree on (podcasts/apple.txt); without one every
// file is new.
//
// Under <out folder> it writes the changed files and the new manifest at
// their object keys, changes/texts-000.jsonl and on ({"id", "show", "title",
// "text"} for each show whose text is new or changed) with their number in
// changes/texts-count.txt, changes/removed.txt
// (`<id> <number>` of each show taken off) and changes/expired.txt (object keys to delete). Copy the files to
// the bucket first and the manifest last. A run stops without writing the
// manifest when the list changed by more than a tenth, unless told
// --accept-change.

import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { parseArgs } from "node:util";

import { parseAppleNumbers } from "../apple-claim.ts";
import { APPLE_NUMBERS_KEY } from "../catalog-outbound.ts";
import {
  ACTIVE_SCORE,
  EXPORT_COLUMNS,
  MIN_SCORE,
  parseExportRow,
  selectShows,
  type ExportShow,
} from "../podcast-export.ts";
import {
  contentName,
  feedListPath,
  listChangeProblem,
  livePaths,
  nextManifest,
  parsePodcastManifest,
  parseState,
  PODCAST_MANIFEST_KEY,
  podcastFiles,
  podcastManifestBytes,
  stateText,
  type BuiltFile,
  type PodcastManifest,
  type ShowState,
} from "../podcast-files.ts";
import { FEED_PARTS, feedListText, partOf } from "../feed-state.ts";
import { REMOVED_FILE, TEXTS_COUNT_FILE, textsFile, textsFiles } from "../podcast-job.ts";
import {
  podcastWorkId,
  sharedGuids,
  showEntries,
  withAppleNumbers,
  showWords,
  type ShowEntries,
} from "../podcast-records.ts";
import type { ShowText } from "../episode-embed.ts";
import { recordKey } from "../records.ts";

const { values: options, positionals } = parseArgs({
  allowPositionals: true,
  options: { "min-score": { type: "string" }, "accept-change": { type: "boolean" } },
});
const [exportPath, day, outFolder, publishedFolder] = positionals;
if (exportPath === undefined || day === undefined || outFolder === undefined)
  throw new Error(
    "usage: import-podcasts.ts <export.db> <YYYY-MM-DD> <out folder> [published folder] [--min-score N] [--accept-change]",
  );
const today = Date.parse(`${day}T00:00:00Z`) / 86_400_000;
if (!/^\d{4}-\d{2}-\d{2}$/.test(day) || !Number.isInteger(today))
  throw new Error("the day must be YYYY-MM-DD");
const minScore = Number(options["min-score"] ?? MIN_SCORE);
if (!Number.isInteger(minScore) || minScore < 0)
  throw new Error("--min-score takes a whole number");
if (existsSync(join(outFolder, PODCAST_MANIFEST_KEY)))
  throw new Error("the output folder already holds a run; use an empty one");

/** The live manifest and what it says the last run knew, if there is one. */
let before: PodcastManifest | undefined;
/** The shows listed before, by Podcast Index number. */
let held = new Map<number, ShowState>();
/** The Apple numbers libraries agree on, by feedSpelling. */
let found = new Map<string, number>();
if (publishedFolder !== undefined) {
  const text = readFileSync(join(publishedFolder, PODCAST_MANIFEST_KEY), "utf8");
  before = parsePodcastManifest(JSON.parse(text));
  if (before === undefined) throw new Error("the published manifest is malformed");
  const state = parseState(readFileSync(join(publishedFolder, before.state), "utf8"));
  if (state?.size !== before.shows)
    throw new Error("the published state does not match its manifest");
  held = state;
  const numbers = join(publishedFolder, APPLE_NUMBERS_KEY);
  if (existsSync(numbers)) {
    const parsed = parseAppleNumbers(readFileSync(numbers, "utf8"));
    if (parsed === undefined) throw new Error("the Apple numbers are malformed");
    found = parsed;
  }
}

/**
 * Reads the shows worth weighing: those with a score that may do, and those listed.
 *
 * @param path - The export.
 * @yields Each show that may be listed.
 */
function* exportShows(path: string): Generator<ExportShow> {
  // The file is a download: read only, no extensions, and no code its schema names.
  const db = new DatabaseSync(path, { readOnly: true, allowExtension: false });
  try {
    db.exec("PRAGMA trusted_schema = OFF");
    if (
      db.prepare("SELECT type FROM sqlite_schema WHERE name = 'podcasts'").get()?.["type"] !==
      "table"
    )
      throw new Error("the export has no podcasts table");
    const query = db.prepare(
      `SELECT ${EXPORT_COLUMNS.join(", ")} FROM podcasts
       WHERE popularityScore >= ? OR id IN (SELECT value FROM json_each(?))`,
    );
    for (const row of query.iterate(
      Math.min(minScore, ACTIVE_SCORE),
      JSON.stringify([...held.keys()]),
    )) {
      const show = parseExportRow(row);
      if (show !== undefined) yield show;
    }
  } finally {
    db.close();
  }
}

/**
 * Writes a file under the output folder.
 *
 * @param path - Its path there.
 * @param bytes - Its content.
 */
function put(path: string, bytes: Uint8Array | string): void {
  const target = join(outFolder ?? "", path);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, bytes);
}

const listed = withAppleNumbers(selectShows(exportShows(exportPath), held, today, minScore), found);
const problem = listChangeProblem(before?.shows ?? 0, listed.length);
if (problem !== undefined && (listed.length === 0 || options["accept-change"] !== true))
  throw new Error(`${problem}; look at the export, then run again with --accept-change`);

const shared = sharedGuids(listed.map(({ show }) => show));
const entries: ShowEntries[] = [];
const state = new Map<number, ShowState>();
const changed: string[] = [];
/** Shows made at a time: hashing runs on other threads, so they need not wait for each other. */
const BATCH = 256;
for (let at = 0; at < listed.length; at += BATCH) {
  const batch = listed.slice(at, at + BATCH);
  const made = await Promise.all(
    batch.map(async ({ show, failing }) => {
      const claimed = show.guid !== undefined && shared.has(show.guid);
      const entry = await showEntries(show, today, claimed);
      const { id, title, author, language, guid, feed } = show;
      const own = guid === undefined || claimed ? {} : { guid };
      const about = { title, author, language, ...own, feed };
      // All a search may use of the show, so that any change of it is exported.
      const said = [entry.text ?? "", author, language, guid ?? "", feed].join("\n");
      const text = await contentName(new TextEncoder().encode(said));
      return { id, about, words: showWords(show), failing, entry, text };
    }),
  );
  for (const { id, about, words, failing, entry, text } of made) {
    if (entry.text !== undefined && held.get(id)?.text !== text)
      changed.push(
        `${JSON.stringify({ id: entry.key, show: id, ...about, text: entry.text, words } satisfies ShowText)}\n`,
      );
    state.set(id, { text, ...(failing === undefined ? {} : { failing }) });
    // The text is not needed again, and all of them together are large.
    entries.push({ ...entry, text: undefined });
  }
}
const removed: string[] = [];
for (const id of held.keys())
  if (!state.has(id)) removed.push(`${recordKey((await podcastWorkId(id)).bytes)} ${id}\n`);

const published = new Set(livePaths(before));
const files: Omit<BuiltFile, "bytes">[] = [];
const written = { files: 0, bytes: 0 };
for await (const { bytes, ...file } of podcastFiles(entries)) {
  files.push(file);
  if (published.has(file.path)) continue;
  put(file.path, bytes);
  written.files++;
  written.bytes += bytes.length;
}
const stateBytes = new TextEncoder().encode(stateText(state));
const statePath = `podcasts/state-${await contentName(stateBytes)}.txt`;
if (!published.has(statePath)) put(statePath, stateBytes);
const parts = Array.from({ length: FEED_PARTS }, (): [number, string][] => []);
for (const { show } of listed) parts[partOf(show.id)]?.push([show.id, show.feed]);
const feeds: string[] = [];
for (const [part, own] of parts.entries()) {
  const bytes = new TextEncoder().encode(feedListText(own));
  const path = await feedListPath(part, bytes);
  feeds.push(path);
  if (!published.has(path)) put(path, bytes);
}
const { manifest, expired } = nextManifest(
  { export: day, shows: listed.length, state: statePath, feeds, files },
  before,
  Math.floor(Date.now() / 1000),
);
const manifestBytes = podcastManifestBytes(manifest);
if (parsePodcastManifest(JSON.parse(new TextDecoder().decode(manifestBytes))) === undefined)
  throw new Error("the manifest written would not be read back");
const texts = textsFiles(changed);
for (const [number, text] of texts.entries()) put(textsFile(number), text);
put(TEXTS_COUNT_FILE, String(texts.length));
put(REMOVED_FILE, removed.join(""));
put("changes/expired.txt", expired.map((path) => `${path}\n`).join(""));
put(PODCAST_MANIFEST_KEY, manifestBytes);
console.log(
  JSON.stringify({
    shows: listed.length,
    failing: listed.filter((l) => l.failing !== undefined).length,
    changedTexts: changed.length,
    removed: removed.length,
    files: files.length,
    writtenFiles: written.files,
    writtenBytes: written.bytes,
  }),
);
