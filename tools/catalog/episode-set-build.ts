// Builds a search set of episodes, or of the shows, from the rows the hourly runs, or
// the seed's embedding, left (docs/adr/global-catalog.md#podcast-search).
//
// The rows are read twice: first to learn which row of each episode is the
// last one, then to take those. Notes are only passed through, so a month of
// episodes is held as its titles, words and vectors.

import type { EmbeddedEpisode } from "./episode-embed.ts";
import { rowNames } from "./episode-search.ts";
import {
  emptySearch,
  isSetName,
  MAX_GONE,
  SHOWS_SET,
  writeGone,
  type EpisodeSet,
  type SetFile,
} from "./episode-sets.ts";
import { searchTerms, titleTerm } from "./search-terms.ts";
import { COMMON_SHARE, WordIndex, writeSearchSet } from "./search-build.ts";
import { MAX_SEARCH_WORKS, ROW_TEXT, ROW_TITLE, type SearchManifest } from "./search-files.ts";

/** A word in fewer episodes than this is never common, however small the set. */
const COMMON_LEAST = 1000;

/** Bytes of a row's names besides the show's title: the date and two marks. */
const NAMES_HEAD = 14;

/** Most lines a file of rows has. */
const FILE_LINES = 65_536;

/**
 * A show's title cut so that it fits a row beside the episode's.
 *
 * @param show - The show's title.
 * @param title - The episode's title.
 * @returns The start of it.
 */
function showOf(show: string, title: string): string {
  const own = Math.min(Buffer.byteLength(title), ROW_TITLE);
  const room = new Uint8Array(ROW_TEXT - own - NAMES_HEAD);
  const { written } = new TextEncoder().encodeInto(show, room);
  return new TextDecoder().decode(room.subarray(0, written));
}

/** What the first line of a file of rows says. */
interface FoundHead {
  /** The model that made the vectors; absent when there are none. */
  readonly model?: string;
  /** Its revision. */
  readonly revision?: string;
  /** Keys whose rows so far are gone. */
  readonly gone: readonly string[];
}

/** Which rows a set takes. */
interface Plan {
  /** Each episode's last row: its file's number times FILE_LINES, and its line. */
  readonly last: ReadonlyMap<string, number>;
  /** Every key that is gone from older sets. */
  readonly gone: ReadonlySet<string>;
  /** What made the vectors; undefined when no file has any. */
  readonly made: { readonly model: string; readonly revision: string } | undefined;
}

/**
 * Finds each episode's last row.
 *
 * @param files - The files in order (foundOrder), each read whole.
 * @returns The plan, or undefined when the files say nothing.
 * @throws Error when two models made the vectors.
 */
async function planRows(files: AsyncIterable<string>): Promise<Plan | undefined> {
  const last = new Map<string, number>();
  const byShow = new Map<string, Set<string>>();
  const gone = new Set<string>();
  let made: Plan["made"] | undefined;
  let number = 0;
  for await (const text of files) {
    const [head = "", ...lines] = text.split("\n");
    const { model, revision, gone: keys } = JSON.parse(head) as FoundHead;
    if (model !== undefined && revision !== undefined) {
      if (made !== undefined && (made.model !== model || made.revision !== revision))
        throw new Error("the episodes were embedded by two models; embed them again by one");
      made = { model, revision };
    }
    for (const key of keys) {
      gone.add(key);
      const show = byShow.get(key.slice(0, 16));
      for (const own of key.length === 16 ? (show ?? []) : [key]) last.delete(own);
      if (key.length === 16) byShow.delete(key);
    }
    lines.forEach((line, i) => {
      if (line === "") return;
      // The key comes first (EmbeddedEpisode), so the rest need not be parsed yet.
      const key = line.slice('{"key":"'.length, '{"key":"'.length + 32);
      last.set(key, number * FILE_LINES + i);
      const show = byShow.get(key.slice(0, 16));
      if (show === undefined) byShow.set(key.slice(0, 16), new Set([key]));
      else show.add(key);
    });
    number++;
  }
  return last.size === 0 && gone.size === 0 ? undefined : { last, gone, made };
}

/**
 * Builds a set.
 *
 * @param name - The set's name.
 * @param generation - The build's generation.
 * @param files - Reads the files of rows in order (foundOrder), each whole;
 *   called twice.
 * @param write - Takes each file's next bytes; one file's pieces follow
 *   each other.
 * @returns The set, or undefined when the files say nothing. One whose
 *   episodes all went is empty (emptySearch) and still names what is gone.
 * @throws Error when it would be larger than a set may be.
 */
export async function buildEpisodeSet(
  name: string,
  generation: string,
  files: () => AsyncIterable<string>,
  write: (file: SetFile, bytes: Uint8Array) => void,
): Promise<EpisodeSet | undefined> {
  if (!isSetName(name)) throw new Error(`${name} is no name of a set`);
  const plan = await planRows(files());
  if (plan === undefined) return undefined;
  const { last, made } = plan;
  if (last.size > MAX_SEARCH_WORKS)
    throw new Error(`${last.size} episodes are more than a set may hold`);
  // The seed's sets are parts of one list and the shows are one set, so
  // these take nothing from another.
  const gone = writeGone(/^\d/.test(name) ? plan.gone : []);
  if (gone.length / 8 > MAX_GONE) throw new Error("more keys are gone than a set may name");
  if (last.size === 0) {
    write("gone", gone);
    return { name, search: emptySearch(generation), gone: gone.length / 8 };
  }
  if (made === undefined) throw new Error("no file says which model made the vectors");

  const words = new WordIndex();
  const works: { key: string; title: string; authors: string[] }[] = [];
  let vectors = new Int8Array(0);
  let dims = 0;
  let number = 0;
  for await (const text of files()) {
    const lines = text.split("\n").slice(1);
    for (const [i, line] of lines.entries()) {
      if (line === "" || last.get(line.slice(8, 40)) !== number * FILE_LINES + i) continue;
      const { key, title, show, at, notes, vector } = JSON.parse(line) as EmbeddedEpisode;
      const bytes = Buffer.from(vector, "base64");
      if (dims === 0) {
        dims = bytes.length;
        vectors = new Int8Array(last.size * dims);
      }
      if (bytes.length !== dims) throw new Error(`episode ${key} has a vector of another size`);
      vectors.set(new Int8Array(bytes.buffer, bytes.byteOffset, dims), works.length * dims);
      const whole = name === SHOWS_SET ? titleTerm(title) : undefined;
      words.add({
        terms: searchTerms([title, show, notes].join("\n")),
        whole: whole ? [whole] : [],
      });
      works.push({ key, title, authors: rowNames(at, showOf(show, title)) });
    }
    number++;
  }
  const pieces = writeSearchSet({
    works,
    vectors: { bytes: vectors, dims },
    words,
    generation,
    ...made,
    commonShare: Math.max(COMMON_SHARE, Math.min(1, COMMON_LEAST / works.length)),
  });
  let piece = pieces.next();
  for (; piece.done !== true; piece = pieces.next()) write(piece.value.file, piece.value.bytes);
  write("gone", gone);
  const { version: _version, ...search }: SearchManifest & { version: 1 } = piece.value;
  return { name, search, gone: gone.length / 8 };
}
