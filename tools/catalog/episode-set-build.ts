// Builds a search set of episodes, or of the shows, from the rows the hourly runs, or
// the seed's embedding, left (docs/adr/global-catalog.md#podcast-search).
//
// The rows are read twice: first to learn which row of each episode is the
// last one, then to take those. Notes are only passed through, so a month of
// episodes is held as its titles, words and vectors.

import { episodeOf, type EmbeddedEpisode, type EmbeddedShow } from "./episode-embed.ts";
import { rowNames, showTerm } from "./episode-search.ts";
import {
  ALIKE_SET,
  emptySearch,
  GoneKeys,
  isSetName,
  MAX_ABOUT,
  MAX_GONE,
  ofEpisodes,
  SHOWS_SET,
  writeGone,
  type EpisodeSet,
  type SetFile,
} from "./episode-sets.ts";
import {
  COMMON_SHARE,
  WordIndex,
  writeSearchSet,
  type SetInput,
  type WorkTerms,
} from "./search-build.ts";
import {
  MAX_SEARCH_WORKS,
  ROW_TEXT,
  ROW_TITLE,
  rowBytes,
  SearchRows,
  type SearchManifest,
} from "./search-files.ts";
import { languageByte } from "./search-languages.ts";
import { namePairs, podcastTerms, titleTerm, wordPairs } from "./search-terms.ts";
import {
  AboutShows,
  alikeVector,
  knownShows,
  recommendations,
  recommendedByte,
  type NamedShow,
  type KnownShow,
  type ShowFacts,
} from "./show-about.ts";
import { quantize } from "./vector-files.ts";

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

/** Where a row's key starts in its line, after `{"key":"`. */
const KEY_AT = 8;

/** What the first line of a file of rows says. */
interface FoundHead {
  /** The model that made the vectors; absent when there are none. */
  readonly model?: string;
  /** Its revision. */
  readonly revision?: string;
  /** Keys whose rows so far are gone. */
  readonly gone: readonly string[];
  /** What the feeds say of their shows. */
  readonly shows?: readonly ShowFacts[];
}

/** Which rows a set takes. */
interface Plan {
  /** How many input files the builder actually read. */
  readonly inputs: number;
  /** Each episode's last row: its file's number times FILE_LINES, and its line. */
  readonly last: ReadonlyMap<string, number>;
  /** Every key that is gone from older sets. */
  readonly gone: ReadonlySet<string>;
  /** What the feeds say of their shows. */
  readonly about: AboutShows;
  /** Whether they say anything. */
  readonly told: boolean;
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
  const about = new AboutShows();
  let told = false;
  let made: Plan["made"] | undefined;
  let number = 0;
  for await (const text of files) {
    const [head = "", ...lines] = text.split("\n");
    const { model, revision, gone: keys, shows = [] } = JSON.parse(head) as FoundHead;
    if (model !== undefined && revision !== undefined) {
      if (made !== undefined && (made.model !== model || made.revision !== revision))
        throw new Error("the episodes were embedded by two models; embed them again by one");
      made = { model, revision };
    }
    for (const facts of shows) about.tell(facts);
    told ||= shows.length > 0;
    for (const key of keys) {
      gone.add(key);
      const show = byShow.get(key.slice(0, 16));
      for (const own of key.length === 16 ? (show ?? []) : [key]) last.delete(own);
      if (key.length === 16) byShow.delete(key);
    }
    lines.forEach((line, i) => {
      if (line === "") return;
      // The key comes first (EmbeddedEpisode), so the rest need not be parsed yet.
      // A slice would keep the whole file in memory for as long as the key.
      const key = Buffer.from(line.slice(KEY_AT, KEY_AT + 32), "latin1").toString("latin1");
      last.set(key, number * FILE_LINES + i);
      const show = byShow.get(key.slice(0, 16));
      if (show === undefined) byShow.set(key.slice(0, 16), new Set([key]));
      else show.add(key);
    });
    number++;
  }
  return last.size === 0 && gone.size === 0 && !told
    ? undefined
    : { last, gone, about, told, made, inputs: number };
}

/** What a set holds of one episode or show. */
interface SetWork {
  /** What its row says. */
  readonly row: SetInput["works"][number];
  /** What a search may find it by. */
  readonly terms: WorkTerms;
  /** Its vector. */
  readonly vector: Int8Array;
}

/**
 * The terms of a work whose names count more than the rest of its text.
 *
 * @param names - Its names: its title first.
 * @param body - The rest.
 * @param title - The title, when a search for exactly that is to find it first.
 * @returns The terms.
 */
function namedTerms(names: readonly string[], body: string, title = ""): WorkTerms {
  const inNames = names.flatMap(podcastTerms);
  const whole = titleTerm(title);
  return {
    terms: [...inNames, ...podcastTerms(body)],
    names: inNames,
    whole: [
      ...names.flatMap(wordPairs),
      ...namePairs(body),
      ...(whole === undefined ? [] : [whole]),
    ],
  };
}

/**
 * An episode as its set holds it.
 *
 * @param episode - Its row.
 * @param vector - Its vector.
 * @returns What the set holds.
 */
function episodeWork(episode: EmbeddedEpisode, vector: Int8Array): SetWork {
  const { key, title, show, language = "", at, notes } = episode;
  return {
    row: {
      key,
      title,
      authors: rowNames(at, showOf(show, title)),
      language: languageByte(language),
    },
    terms: namedTerms([title, show], notes),
    vector,
  };
}

/** What the shows' sets take from the episodes' sets. */
interface ShowsAbout {
  /** What is known of each show. */
  readonly known: ReadonlyMap<number, KnownShow>;
  /** By how many others each is recommended. */
  readonly recommended: ReadonlyMap<number, number>;
}

/**
 * A show as the set to search holds it.
 *
 * @param own - Its row.
 * @param vector - Its vector.
 * @param about - What the episodes' sets say.
 * @returns What the set holds.
 */
function showWork(own: EmbeddedShow, vector: Int8Array, about: ShowsAbout): SetWork {
  // A row already made from a legacy export may have omitted the notes.
  const { key, title, author = "", language = "", notes = "" } = own;
  const { show } = episodeOf(key);
  const names = [title, author, ...(about.known.get(show)?.hosts ?? [])];
  return {
    row: {
      key,
      title,
      authors: [],
      language: languageByte(language),
      recommended: recommendedByte(about.recommended.get(show) ?? 0),
    },
    terms: namedTerms([...new Set(names)], notes, title),
    vector,
  };
}

/**
 * A show as the set of what shows are like holds it.
 *
 * @param own - Its row.
 * @param vector - Its vector.
 * @param about - What the episodes' sets say.
 * @returns What the set holds.
 */
function alikeWork({ key, title }: EmbeddedShow, vector: Int8Array, about: ShowsAbout): SetWork {
  const { show } = episodeOf(key);
  return {
    row: { key, title, authors: [] },
    terms: { terms: [], whole: [showTerm(show)] },
    vector: quantize(alikeVector(vector, about.known.get(show)?.middle)).vector,
  };
}

/** Reads the files of rows that belong to a set. */
type RowFiles = () => AsyncIterable<string>;

/**
 * Reads a set's rows.
 *
 * @param files - Its files.
 * @param last - Which row of each key counts (Plan).
 * @yields Each episode or show once.
 */
async function* lastRows(files: RowFiles, last: Plan["last"]): AsyncGenerator<EmbeddedShow> {
  let number = 0;
  for await (const text of files()) {
    for (const [i, line] of text.split("\n").slice(1).entries())
      if (line !== "" && last.get(line.slice(KEY_AT, KEY_AT + 32)) === number * FILE_LINES + i)
        yield JSON.parse(line) as EmbeddedShow;
    number++;
  }
}

/**
 * Puts together what the shows' sets take from the episodes'.
 *
 * @param rows - The shows.
 * @param files - What each episodes' set says of the shows, the oldest first.
 * @param vectors - Whether the set uses the episode vectors.
 * @returns It.
 */
async function showsAbout(
  rows: AsyncIterable<EmbeddedShow>,
  files: AsyncIterable<string>,
  vectors: boolean,
): Promise<ShowsAbout> {
  const listed: NamedShow[] = [];
  for await (const { key, guid, feed } of rows)
    listed.push({ show: episodeOf(key).show, guid, feed });
  const known = await knownShows(files, vectors);
  return { known, recommended: recommendations(listed, known) };
}

/** Where the shows' sets read what the episodes' sets say of them; the oldest set first. */
export type AboutFiles = (revision: string) => AsyncIterable<string>;

/**
 * Recounts one set for `alike` when later sets can hide its episodes or
 * another set contributes to a legacy direction-only summary. A v2
 * summary has no episode ids, but the original search rows have both the id
 * and the exact signed bytes that went into that summary.
 *
 * @param search - Counts from the set's manifest.
 * @param pieces - The set's works file, in order.
 * @param newer - Removal and replacement lists from strictly later sets.
 * @yields Each show's surviving episode summary. The separate `shows` build
 *   always takes hosts and recommendations directly from the original file.
 * @throws Error when the file does not hold exactly the expected rows.
 */
export async function* visibleAbout(
  { dims, works }: Pick<SearchManifest, "dims" | "works">,
  pieces: AsyncIterable<Uint8Array>,
  newer: readonly GoneKeys[],
): AsyncGenerator<string> {
  const about = new AboutShows();
  const size = rowBytes(dims);
  let count = 0;
  let tail: Uint8Array = new Uint8Array();
  for await (const piece of pieces) {
    // A row may span two files. Retain only that incomplete row.
    const bytes = tail.length === 0 ? piece : Buffer.concat([tail, piece]);
    const rows = new SearchRows(count, bytes, dims);
    count += rows.count;
    if (count > works) throw new Error("more episode rows than expected");
    for (let at = 0; at < rows.count; at++) {
      const key = rows.key(at);
      if (!GoneKeys.any(newer, key))
        about.count(episodeOf(key).show, rows.storedVector(at) as Int8Array);
    }
    tail = Uint8Array.from(bytes.subarray(rows.count * size));
  }
  if (count !== works || tail.length > 0) throw new Error("incomplete episode rows");
  yield* about.lines();
}

/**
 * Builds a set.
 *
 * @param name - The set's name.
 * @param generation - The build's generation.
 * @param files - Reads the files of rows in order (foundOrder), each whole;
 *   called more than once. Both sets of the shows are built from the shows' rows.
 * @param write - Takes each file's next bytes; one file's pieces follow
 *   each other.
 * @param abouts - For the shows' sets: reads the `about` file of every
 *   episodes' set whose vectors are of a revision.
 * @returns The set, or undefined when the files say nothing. One whose
 *   episodes all went is empty (emptySearch) and still names what is gone.
 * @throws Error when it would be larger than a set may be.
 */
export async function buildEpisodeSet(
  name: string,
  generation: string,
  files: RowFiles,
  write: (file: SetFile, bytes: Uint8Array) => void,
  abouts: AboutFiles = async function* () {},
): Promise<EpisodeSet | undefined> {
  if (!isSetName(name)) throw new Error(`${name} is no name of a set`);
  const plan = await planRows(files());
  if (plan === undefined) return undefined;
  const { last, made } = plan;
  const inputs = ofEpisodes(name) ? {} : { showFiles: plan.inputs };
  if (last.size > MAX_SEARCH_WORKS)
    throw new Error(`${last.size} episodes are more than a set may hold`);
  // The seed's sets are parts of one list and the shows are one set, so
  // these take nothing from another.
  const gone = writeGone(/^\d/.test(name) ? plan.gone : []);
  if (gone.length / 8 > MAX_GONE) throw new Error("more keys are gone than a set may name");
  let about = 0;
  const writeRest = (): void => {
    write("gone", gone);
    if (!ofEpisodes(name)) return;
    for (const line of plan.about.lines()) {
      const bytes = new TextEncoder().encode(line);
      about += bytes.length;
      write("about", bytes);
    }
    if (about > MAX_ABOUT) throw new Error("the set says more of its shows than it may");
  };
  if (last.size === 0) {
    writeRest();
    return { name, search: emptySearch(generation), gone: gone.length / 8, about, ...inputs };
  }
  if (made === undefined) throw new Error("no file says which model made the vectors");

  const shows = ofEpisodes(name)
    ? { known: new Map(), recommended: new Map() }
    : await showsAbout(lastRows(files, last), abouts(made.revision), name === ALIKE_SET);
  const words = new WordIndex();
  const works: SetInput["works"][number][] = [];
  let vectors = new Int8Array(0);
  let dims = 0;
  for await (const own of lastRows(files, last)) {
    const vector = new Int8Array(Uint8Array.from(Buffer.from(own.vector, "base64")).buffer);
    if (dims === 0) {
      dims = vector.length;
      vectors = new Int8Array(last.size * dims);
    }
    if (vector.length !== dims) throw new Error(`episode ${own.key} has a vector of another size`);
    if (ofEpisodes(name)) plan.about.count(episodeOf(own.key).show, vector);
    const work =
      name === SHOWS_SET
        ? showWork(own, vector, shows)
        : name === ALIKE_SET
          ? alikeWork(own, vector, shows)
          : episodeWork(own, vector);
    vectors.set(work.vector, works.length * dims);
    words.add(work.terms);
    works.push(work.row);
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
  writeRest();
  const { version: _version, ...search }: SearchManifest & { version: 1 } = piece.value;
  return { name, search, gone: gone.length / 8, about, ...inputs };
}
