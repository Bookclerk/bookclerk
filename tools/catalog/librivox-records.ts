// LibriVox recordings as catalog records
// (docs/adr/global-catalog.md#librivox-import).
//
// Each finished recording becomes one audio edition with its narrators and
// timed chapters, in record files of LibriVox's own that the records route
// reads beside the other sources'. Ids are derived from LibriVox's numbers,
// so a node that knows a recording's number knows its catalog id without a
// lookup, and a new import gives every recording the id it had.
//
// A recording joins a work only on an identifier: the catalog's edition or
// Wikidata's item names this recording, or the Project Gutenberg text it
// was read from. The titles must agree as well, because a volunteer may
// read one poem out of a book with that number, and because spam pages in
// Open Library copy other books' numbers. A work by the same authors with
// the same title is only flagged, as look-alike works are. Sans-IO: books
// and lookups in, record entries out.

import { derivedId, formatId, openLibraryPersonId, type CatalogId } from "./ids.ts";
import type { LibrivoxAuthor, LibrivoxBook, LibrivoxPerson } from "./librivox-feed.ts";
import type { NameFile } from "./name-files.ts";
import type { NameEntry } from "./name-runs.ts";
import { kindName } from "./names.ts";
import {
  capText,
  MAX_LOOKALIKES,
  RECORD_BYTES,
  RECORD_ITEMS,
  RECORD_KINDS,
  recordJson,
  recordKey,
  type ChaptersData,
  type EditionData,
  type PersonData,
  type RecordingData,
  type WorkAudioData,
} from "./records.ts";
import { FACTS_GENERATION_PATTERN, parseFactFiles } from "./wikidata-facts.ts";

/** Object key of the LibriVox manifest. */
export const LIBRIVOX_MANIFEST_KEY = "librivox/manifest.json";

/** What the LibriVox manifest says is live. */
export interface LibrivoxManifest {
  /** The live generation; its files sit under `librivox/<generation>/`. */
  readonly generation: string;
  /** The record files keyed by catalog id, in key order. */
  readonly records: readonly NameFile[];
}

/** Most narrators kept of a recording, those who read longest first. */
export const MAX_NARRATORS = 64;

/**
 * How far the sections' lengths together may be from the recording's, as a
 * share of it. Past that some section's length is wrong, so no chapter
 * after it would start where it says.
 */
export const CHAPTER_DRIFT = 0.02;

/** How LibriVox numbers a person: authors and readers apart. */
export type LibrivoxRole = "author" | "reader";

/** A work some identifier of a recording leads to. */
export interface WorkEvidence {
  /** The work's id bytes. */
  readonly work: Uint8Array;
  /** The title the edition or item with that identifier carries. */
  readonly title: string;
}

/** Lookups in the catalog a LibriVox pack joins. */
export interface LibrivoxJoins {
  /** The works of the editions and items that carry an identifier of the recording. */
  readonly evidence?: (scheme: "librivox" | "gutenberg", value: string) => readonly WorkEvidence[];
  /** The Open Library author Wikidata ties a LibriVox person to. */
  readonly personOf?: (role: LibrivoxRole, id: string) => string | undefined;
  /**
   * The works an author wrote under a title (workTitleKey).
   *
   * @param author - The author's catalog id.
   */
  readonly worksTitled?: (author: string, title: string) => readonly Uint8Array[];
}

/**
 * Open Library's code for each language LibriVox names. A name missing here
 * gives the edition no language rather than a guess.
 */
const LANGUAGES: ReadonlyMap<string, string> = new Map([
  ["Afrikaans", "afr"],
  ["Ancient Greek", "grc"],
  ["Arabic", "ara"],
  ["Bulgarian", "bul"],
  ["Cantonese Chinese", "chi"],
  ["Catalan", "cat"],
  ["Bisaya/Cebuano", "ceb"],
  ["Chinese", "chi"],
  ["Church Slavonic", "chu"],
  ["Croatian", "hrv"],
  ["Czech", "cze"],
  ["Danish", "dan"],
  ["Dholuo/Luo", "luo"],
  ["Dutch", "dut"],
  ["English", "eng"],
  ["Esperanto", "epo"],
  ["Estonian", "est"],
  ["Finnish", "fin"],
  ["French", "fre"],
  ["German", "ger"],
  ["Greek", "gre"],
  ["Hebrew", "heb"],
  ["Hindi", "hin"],
  ["Hungarian", "hun"],
  ["Indonesian", "ind"],
  ["Irish", "gle"],
  ["Italian", "ita"],
  ["Japanese", "jpn"],
  ["Javanese", "jav"],
  ["Korean", "kor"],
  ["Latin", "lat"],
  ["Latvian", "lav"],
  ["Lithuanian", "lit"],
  ["Luxembourgish", "ltz"],
  ["Macedonian", "mac"],
  ["Maori", "mao"],
  ["Middle English", "enm"],
  ["Multilingual", "mul"],
  ["Norwegian", "nor"],
  ["Old English", "ang"],
  ["Persian", "per"],
  ["Persian/Farsi", "per"],
  ["Polish", "pol"],
  ["Portuguese", "por"],
  ["Romanian", "rum"],
  ["Russian", "rus"],
  ["Sanskrit", "san"],
  ["Spanish", "spa"],
  ["Swedish", "swe"],
  ["Tagalog", "tgl"],
  ["Tamil", "tam"],
  ["Telugu", "tel"],
  ["Turkish", "tur"],
  ["Ukrainian", "ukr"],
  ["Urdu", "urd"],
  ["Welsh", "wel"],
  ["Yiddish", "yid"],
]);

/**
 * Id of a LibriVox recording.
 *
 * @param id - LibriVox's book number.
 * @returns The edition's id.
 */
export function librivoxEditionId(id: string): Promise<CatalogId> {
  return derivedId("edition", `librivox:${id}`);
}

/**
 * Id of a person only LibriVox's numbers name.
 *
 * @param role - Which of LibriVox's two numberings the number is from.
 * @param id - The number.
 * @returns The person's id.
 */
export function librivoxPersonId(role: LibrivoxRole, id: string): Promise<CatalogId> {
  return derivedId("person", `librivox-${role}:${id}`);
}

/**
 * The spelling under which two titles are the same: the name index's, with
 * a subtitle (after a colon or semicolon, or an ", or" title) left off.
 * What follows a comma stays, since it is often a volume.
 *
 * @param title - A title.
 * @returns The spelling, or undefined when nothing is left.
 */
export function workTitleKey(title: string): string | undefined {
  const main = title.split(/[:;]|,? or,|, or /i)[0] ?? "";
  return kindName("title", main) ?? kindName("title", title);
}

/**
 * Whether two titles name one text: the same whole, or the same once the
 * subtitle either may carry is left off.
 *
 * @param a - One title.
 * @param b - The other.
 * @returns True when they agree.
 */
function sameTitle(a: string, b: string): boolean {
  const key = workTitleKey(a);
  return key !== undefined && key === workTitleKey(b);
}

/**
 * Ids once each, in key order, so the result does not depend on the order
 * the lookups gave.
 *
 * @param ids - 16-byte ids.
 * @returns The distinct ids.
 */
function distinctIds(ids: readonly Uint8Array[]): Uint8Array[] {
  const byKey = new Map(ids.map((id) => [recordKey(id), id]));
  return [...byKey.keys()].sort().flatMap((key) => byKey.get(key) ?? []);
}

/** What a recording's lookups say about its work. */
export interface WorkMatch {
  /** The work it is a recording of. */
  readonly work?: Uint8Array;
  /** Works it may be of, when no identifier settles it. */
  readonly maybe: readonly Uint8Array[];
}

/**
 * Finds a recording's work (see the head of this file).
 *
 * @param book - The recording.
 * @param authors - Its authors' catalog ids.
 * @param joins - Lookups in the catalog.
 * @returns The work, when the identifiers whose titles agree lead to
 *   exactly one; else up to MAX_LOOKALIKES works that may be it, and none
 *   when there are more.
 */
export function matchWork(
  book: LibrivoxBook,
  authors: readonly string[],
  joins: LibrivoxJoins,
): WorkMatch {
  const evidence = [
    ...(joins.evidence?.("librivox", book.id) ?? []),
    ...(book.gutenberg === undefined ? [] : (joins.evidence?.("gutenberg", book.gutenberg) ?? [])),
  ];
  const proven = distinctIds(
    evidence.filter((e) => sameTitle(e.title, book.title)).map((e) => e.work),
  );
  const [only] = proven;
  if (only !== undefined && proven.length === 1) return { work: only, maybe: [] };
  const title = workTitleKey(book.title);
  const alike =
    proven.length > 0 || title === undefined
      ? proven
      : distinctIds(authors.flatMap((a) => [...(joins.worksTitled?.(a, title) ?? [])]));
  return { maybe: alike.length > MAX_LOOKALIKES ? [] : alike };
}

/**
 * A recording's narrators, those who read longest first, then by the order
 * they are first heard.
 *
 * @param book - The recording.
 * @returns Up to MAX_NARRATORS readers.
 */
export function narratorsOf(book: LibrivoxBook): LibrivoxPerson[] {
  const read = new Map<string, { person: LibrivoxPerson; seconds: number }>();
  for (const section of book.sections)
    for (const person of section.readers) {
      const held = read.get(person.id);
      if (held === undefined) read.set(person.id, { person, seconds: section.seconds });
      else held.seconds += section.seconds;
    }
  return [...read.values()]
    .sort((a, b) => b.seconds - a.seconds)
    .slice(0, MAX_NARRATORS)
    .map((r) => r.person);
}

/**
 * A recording's chapters with the second each starts at.
 *
 * @param book - The recording.
 * @returns The chapters, or undefined when it has none, when a section has
 *   no length or when the lengths do not add up to the recording's
 *   (CHAPTER_DRIFT).
 */
export function chaptersOf(book: LibrivoxBook): ChaptersData | undefined {
  if (book.sections.length === 0 || book.sections.some((s) => s.seconds === 0)) return undefined;
  const chapters: [number, string][] = [];
  let at = 0;
  for (const section of book.sections) {
    chapters.push([at, capText(section.title)]);
    at += section.seconds;
  }
  return Math.abs(at - book.seconds) > Math.max(5, CHAPTER_DRIFT * book.seconds)
    ? undefined
    : { chapters, seconds: at };
}

/** A person of a recording with the id the catalog knows them by. */
interface Credited {
  /** Their id. */
  readonly id: CatalogId;
  /** Their own record, when no other source has one under that id. */
  readonly entry?: NameEntry;
}

/**
 * Finds or makes the id of a person LibriVox credits.
 *
 * @param role - Which numbering their number is from.
 * @param person - The person.
 * @param joins - Lookups in the catalog.
 * @returns Their Open Library id's, when Wikidata ties the two; else an id
 *   of their own, with a record that holds their name.
 */
async function credit(
  role: LibrivoxRole,
  person: LibrivoxAuthor | LibrivoxPerson,
  joins: LibrivoxJoins,
): Promise<Credited> {
  const olid = joins.personOf?.(role, person.id);
  if (olid !== undefined) return { id: await openLibraryPersonId(olid) };
  const id = await librivoxPersonId(role, person.id);
  const { born, died } = person as LibrivoxAuthor;
  const data: PersonData = {
    name: capText(person.name),
    alternateNames: [],
    ...(born === undefined ? {} : { born }),
    ...(died === undefined ? {} : { died }),
  };
  const name = recordJson(data);
  if (name === undefined) return { id };
  return {
    id,
    entry: { key: recordKey(id.bytes), name, kind: RECORD_KINDS.librivoxPerson, cid: id.bytes },
  };
}

/**
 * The record entries of one recording: its edition, its chapters, the link
 * from its work or from the works it may be of, and a record for each
 * person no other source names.
 *
 * @param book - The recording.
 * @param joins - Lookups in the catalog; none by default.
 * @returns The entries; a person's repeat across recordings and fold when
 *   the runs merge.
 */
export async function librivoxEntries(
  book: LibrivoxBook,
  joins: LibrivoxJoins = {},
): Promise<NameEntry[]> {
  const all = (role: LibrivoxRole, people: readonly LibrivoxPerson[]): Promise<Credited[]> =>
    Promise.all(people.map((p) => credit(role, p, joins)));
  const readers = narratorsOf(book);
  const authors = await all("author", book.authors.slice(0, RECORD_ITEMS));
  const translators = await all("author", book.translators.slice(0, RECORD_ITEMS));
  const narrators = await all("reader", readers);
  const edition = (await librivoxEditionId(book.id)).bytes;
  const key = recordKey(edition);
  const { work, maybe } = matchWork(
    book,
    authors.map((a) => formatId(a.id)),
    joins,
  );
  const code = LANGUAGES.get(book.language ?? "");
  const identifiers: [string, string][] = [["librivox", book.id]];
  const recording: RecordingData = {
    seconds: book.seconds,
    narrators: narrators.map((n, i) => ({
      id: formatId(n.id),
      name: capText(readers[i]?.name ?? ""),
    })),
    ...(book.version === undefined ? {} : { version: book.version }),
    ...(book.dramatic ? { dramatic: true } : {}),
    ...(book.archive === undefined ? {} : { archive: book.archive }),
  };
  const data: EditionData = {
    title: capText(book.title),
    publishers: ["LibriVox"],
    media: "audio",
    ...(work === undefined ? {} : { work: formatId({ kind: "work", bytes: work }) }),
    ...(maybe.length === 0
      ? {}
      : { maybeWorks: maybe.map((bytes) => formatId({ kind: "work", bytes })) }),
    authors: authors.map((a) => formatId(a.id)),
    ...(translators.length === 0 ? {} : { translators: translators.map((t) => formatId(t.id)) }),
    series: [],
    inSeries: [],
    languages: code === undefined ? [] : [code],
    covers: [],
    identifiers,
    ...(book.genres.length === 0
      ? {}
      : { genres: book.genres.slice(0, RECORD_ITEMS).map(capText) }),
    ...(book.textYear === undefined ? {} : { textYear: book.textYear }),
    ...(book.gutenberg === undefined ? {} : { readFrom: ["gutenberg", book.gutenberg] }),
    recording,
  };
  const out: NameEntry[] = [];
  const json = recordJson(data);
  if (json === undefined) return out;
  out.push({ key, name: json, kind: RECORD_KINDS.librivoxEdition, cid: edition });
  const chapters = chaptersOf(book);
  const chapterJson = chapters === undefined ? undefined : JSON.stringify(chapters);
  // Kept whole or not at all: a cut list would end the book early.
  if (chapterJson !== undefined && new TextEncoder().encode(chapterJson).length <= RECORD_BYTES)
    out.push({ key, name: chapterJson, kind: RECORD_KINDS.librivoxChapters, cid: edition });
  const link = JSON.stringify({ audio: identifiers } satisfies WorkAudioData);
  if (work !== undefined)
    out.push({
      key: recordKey(work),
      name: link,
      kind: RECORD_KINDS.librivoxEditionOf,
      cid: edition,
    });
  for (const bytes of maybe)
    out.push({
      key: recordKey(bytes),
      name: link,
      kind: RECORD_KINDS.librivoxMaybeOf,
      cid: edition,
    });
  for (const { entry } of [...authors, ...translators, ...narrators])
    if (entry !== undefined) out.push(entry);
  return out;
}

/**
 * Path of one LibriVox record file.
 *
 * @param generation - The LibriVox generation.
 * @param index - The file's position, 0 to 999,999.
 * @returns `librivox/<generation>/ppp-fff.parquet`.
 */
export function librivoxFilePath(generation: string, index: number): string {
  const part = String(Math.floor(index / 1000)).padStart(3, "0");
  return `librivox/${generation}/${part}-${String(index % 1000).padStart(3, "0")}.parquet`;
}

/**
 * Validates a LibriVox manifest read from the bucket.
 *
 * @param value - Untrusted value.
 * @returns The manifest, or undefined when malformed: version 1, a
 *   generation FACTS_GENERATION_PATTERN accepts, and a file list
 *   parseFactFiles accepts under `librivox/<generation>/`.
 */
export function parseLibrivoxManifest(value: unknown): LibrivoxManifest | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { version, generation, records } = value as Record<string, unknown>;
  if (version !== 1 || typeof generation !== "string" || !FACTS_GENERATION_PATTERN.test(generation))
    return undefined;
  const files = parseFactFiles(records, `librivox/${generation}/`);
  return files === undefined ? undefined : { generation, records: files };
}
