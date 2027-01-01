// Catalog records: the data behind each id
// (docs/adr/global-catalog.md#records).
//
// The import writes one entry per record into a third sorted set beside
// the autocomplete sets, keyed by the record's id as 32 lowercase hex
// digits, so the set's files sort by id and a reader finds every record
// under a 20-bit id prefix the same way the identifier index answers a
// 20-bit key prefix. An entry's name column holds the record as JSON; its
// kind is a RECORD_KINDS code.
//
// A work lists its editions with one link entry per edition (keyed by the
// work's id, the edition's id in the entry's id column), because imported
// editions have ids of their own rather than ids in their work's bucket.
//
// Link entries carry LINK_NAME, which sorts after any JSON object, so a
// work's own record comes before its links, and the import keeps at most
// RECORD_LINKS links per work (capLinks), so one work with thousands of
// editions cannot crowd the other records of its prefix out of a bounded
// read.
//
// An entry is one source's statement about one record, and its kind names
// the source (RECORD_SOURCES). Each source writes its own kinds in files of
// its own; recordAnswers joins them on the id and resolveRecord folds them
// into single values, the same way for every reader.
//
// Fields are capped, and recordJson then holds the whole JSON under
// RECORD_BYTES by shortening its lists, so an entry stays far under
// MAX_ENTRY_TEXT whatever the dump holds. Sans-IO.

import type { BookDisplay } from "./book-display.ts";
import { formatId, type CatalogId, type CatalogKind } from "./ids.ts";
import { kindName, seriesPart, type SeriesPart } from "./names.ts";
import {
  printBinding,
  type AuthorRecord,
  type EditionRecord,
  type MediaKind,
  type PrintBinding,
  type WorkRecord,
} from "./ol-dump.ts";
import type { EditionFacts } from "./edition-claim.ts";
import { languageOfTag } from "./languages.ts";
import type { BookFacts, PersonFacts } from "./wikidata-facts.ts";
import { parseBioFact, parsePlotFact, type PlotFact } from "./wikipedia-plot.ts";

/** Kind codes of record entries; disjoint from the name kinds' scheme codes. */
export const RECORD_KINDS = {
  edition: 1,
  work: 2,
  person: 3,
  /** A work's link to one of its editions. */
  editionOf: 4,
  /** A work's description, keyed by the work. */
  workDescription: 5,
  /** An edition's description, keyed by the edition. */
  editionDescription: 6,
  /**
   * A work's link to another with the same authors and normalized title:
   * possibly a copy of the same book, never merged on that alone.
   */
  maybeSame: 7,
  /** Wikidata's facts about a work, keyed by the work. */
  workFacts: 8,
  /** Wikidata's facts about an edition, keyed by the edition. */
  editionFacts: 9,
  /** Wikidata's facts about a person, keyed by the person. */
  personFacts: 10,
  /** A series, keyed by its own id. */
  series: 11,
  /** A series' link to one of its works, keyed by the series. */
  seriesWork: 12,
  /** The plot of a work's Wikipedia article, keyed by the work. */
  workPlot: 13,
  /** The plot of an edition's Wikipedia article, keyed by the edition. */
  editionPlot: 14,
  /**
   * Wikidata's facts about one of a work's editions, keyed by the work:
   * what a reader takes when the work has no facts stated about itself.
   */
  workEditionFacts: 15,
  // 16 to 21 are name kinds (names.ts), which no record kind reuses.
  /** A work's link to an edition libraries' stores describe, keyed by the work. */
  contributedEditionOf: 22,
  /** What two or more libraries say about an edition, keyed by the edition. */
  contributedEdition: 23,
  // 24 is kept for vested contributed claims about a person
  // (docs/adr/global-catalog.md#records).
  /** The introduction of a person's Wikipedia article, keyed by the person. */
  personBio: 25,
  /** A LibriVox recording, keyed by its edition (librivox-records.ts). */
  librivoxEdition: 31,
  /** A LibriVox recording's chapters, keyed by its edition. */
  librivoxChapters: 32,
  /** A work's link to a LibriVox recording of it, keyed by the work. */
  librivoxEditionOf: 33,
  /**
   * A work's link to a LibriVox recording with the same authors and title:
   * possibly of the same book, never joined on that alone.
   */
  librivoxMaybeOf: 34,
  /** A person only LibriVox names: a reader, or an author not yet tied to another source. */
  librivoxPerson: 35,
  /** A translated work's link to the work it was translated from (translations.ts). */
  workTranslationOf: 37,
  /** A work's link to a work that is a translation of it. */
  workTranslation: 38,
  // 26 to 29 are kept for what audio fingerprints show: two editions
  // holding the same recording (26), the map of positions between them
  // (27), a segment that recurs across recordings (28) and a partial
  // overlap that is never merge evidence (29).
  /**
   * One of a work's audio editions, keyed by the work: its identifiers, so
   * a reader learns which recordings a book has from the work's record
   * alone, without reading every edition (AUDIO_EDITIONS).
   */
  audioEdition: 30,
  // 31 to 35 are kept for LibriVox recordings.
  /**
   * How Wikidata says one of a work's editions is published, keyed by the
   * work. It corrects the work's audio editions as an edition's own facts
   * correct its `media` (EditionMediaData).
   */
  workEditionMedia: 36,
  /** A podcast, keyed by its work (podcast-records.ts). */
  podcast: 39,
  /** A podcast's description, keyed by its work. */
  podcastDescription: 40,
  // 41 to 43 are kept for podcast episodes; 44 and 45 are a name kind's.
  /**
   * Open Library deleted the record or merged it into another since the base
   * was built, keyed by the record. Only a generation of changes holds these;
   * overlayRecords (changes.ts) applies them, and no answer shows them.
   */
  removed: 60,
} as const;

/** A record entry's kind code. */
export type RecordKindCode = (typeof RECORD_KINDS)[keyof typeof RECORD_KINDS];

/** Where a record entry's statement comes from. */
export type RecordSource =
  "openlibrary" | "wikidata" | "wikipedia" | "librivox" | "contributed" | "podcastindex";

/**
 * The source of each kind of entry. An entry is one source's statement
 * about one record, so a source's import writes and replaces only its own
 * kinds.
 */
export const RECORD_SOURCES: Readonly<Record<RecordKindCode, RecordSource>> = {
  1: "openlibrary",
  2: "openlibrary",
  3: "openlibrary",
  4: "openlibrary",
  5: "openlibrary",
  6: "openlibrary",
  7: "openlibrary",
  8: "wikidata",
  9: "wikidata",
  10: "wikidata",
  11: "wikidata",
  12: "wikidata",
  13: "wikipedia",
  14: "wikipedia",
  15: "wikidata",
  22: "contributed",
  23: "contributed",
  25: "wikipedia",
  31: "librivox",
  32: "librivox",
  33: "librivox",
  34: "librivox",
  35: "librivox",
  37: "wikidata",
  38: "wikidata",
  30: "openlibrary",
  36: "wikidata",
  39: "podcastindex",
  40: "podcastindex",
  60: "openlibrary",
};

/**
 * Name column of a link entry: "~" sorts after the "{" every record's JSON
 * starts with, so a work's record precedes its links.
 */
export const LINK_NAME = "~";

/** Most link entries (editions of a work, works of a series) kept under one key. */
export const RECORD_LINKS = 64;

/** Most audio editions kept under one work. */
export const AUDIO_EDITIONS = 16;

/** Most UTF-8 bytes of one record's JSON. */
export const RECORD_BYTES = 32 * 1024;

/** Longest title, subtitle, name or other text kept in a record, in characters. */
export const RECORD_TEXT = 500;

/** Most items of any list kept in a record. */
export const RECORD_ITEMS = 16;

/** Most works linked as look-alikes: a larger group is left alone. */
export const MAX_LOOKALIKES = 4;

/** Most authors in a work's duplicate key; a work with more has no key. */
export const SAME_KEY_AUTHORS = 8;

/**
 * The key under which look-alike works meet in the works set: the work's
 * author ids sorted, then its normalized title, so two works by the same
 * people with the same title (as Open Library sometimes splits one book)
 * share it. Sharing it only flags works as possibly the same: work
 * identity comes from strong identifiers, never from titles.
 *
 * @param record - The parsed work.
 * @returns The key, or undefined for a work with no author, more than
 *   SAME_KEY_AUTHORS of them, or no title left once normalized.
 */
export function workSameKey(record: WorkRecord): string | undefined {
  if (record.authors.length === 0 || record.authors.length > SAME_KEY_AUTHORS) return undefined;
  const title = kindName("title", record.title);
  if (title === undefined) return undefined;
  return `${[...record.authors].sort().join(",")}\t${title}`;
}

/** Most identifiers kept in an edition record. */
export const RECORD_IDENTIFIERS = 32;

/** What an edition record holds. */
export interface EditionData {
  /** Title, possibly empty. */
  readonly title: string;
  /** Subtitle, when present. */
  readonly subtitle?: string;
  /** Publisher names. */
  readonly publishers: string[];
  /** Publication date as written. */
  readonly published?: string;
  /** Print, ebook or audio, when known. */
  readonly media?: MediaKind;
  /** Explicit binding on a print edition. Earlier imports omit it. */
  readonly binding?: PrintBinding;
  /** Page count. */
  readonly pages?: number;
  /** The work's catalog id. */
  readonly work?: string;
  /** Authors' catalog ids. */
  readonly authors: string[];
  /** Series statements as written. */
  readonly series: string[];
  /** The same statements split into series name and place (seriesPart). */
  readonly inSeries: SeriesPart[];
  /** Language codes. */
  readonly languages: string[];
  /** Open Library cover ids. */
  readonly covers: number[];
  /** Normalized identifiers as [scheme, value]. */
  readonly identifiers: [string, string][];
  /** Codes of the languages it was translated from, when it is a translation. */
  readonly translatedFrom?: string[];
  /**
   * Works with the same authors and title when no identifier says which it
   * is an edition of; never joined on that alone.
   */
  readonly maybeWorks?: string[];
  /** Translators' catalog ids. */
  readonly translators?: string[];
  /** Genre names, from a source that gives them per edition. */
  readonly genres?: string[];
  /** Year the text was first published, when the edition is a later recording of it. */
  readonly textYear?: string;
  /** The text a recording was read from, as [site, number]; not an identifier of its own. */
  readonly readFrom?: [string, string];
  /** What only an audio edition has. */
  readonly recording?: RecordingData;
}

/** What an audio edition holds beside what every edition does. */
export interface RecordingData {
  /** Its length in seconds. */
  readonly seconds: number;
  /** Its narrators, who read longest first: catalog id and the name credited. */
  readonly narrators: { readonly id: string; readonly name: string }[];
  /** Which recording of the text it is, when its publisher made several. */
  readonly version?: number;
  /** Whether a cast reads it. */
  readonly dramatic?: boolean;
  /** The Internet Archive item that holds its files. */
  readonly archive?: string;
}

/** What a chapters entry holds. */
export interface ChaptersData {
  /** Each chapter's start in whole seconds and its title, possibly empty. */
  readonly chapters: [number, string][];
  /** Where the last chapter ends, in seconds. */
  readonly seconds: number;
}

/** What a translated work's link to its original holds. */
export interface TranslationData {
  /** The Wikidata item that states it: an edition of the translated work. */
  readonly item: string;
  /** The Wikidata property that states it. */
  readonly property: "P629";
}

/** What an audio edition's entry under its work holds. */
export interface AudioEditionData {
  /** Normalized identifiers as [scheme, value]. */
  readonly audio: [string, string][];
}

/**
 * The entry that names an audio edition under its work.
 *
 * @param edition - The edition's record.
 * @returns Its JSON, or undefined when the edition is not known to be audio.
 */
export function audioEditionJson(edition: EditionData): string | undefined {
  return edition.media === "audio"
    ? JSON.stringify({ audio: edition.identifiers } satisfies AudioEditionData)
    : undefined;
}

/** What Wikidata's entry about the carrier of a work's edition holds. */
export interface EditionMediaData {
  /** Normalized identifiers as [scheme, value], for an audio edition. */
  readonly audio?: [string, string][];
  /** How the edition is published. */
  readonly media: MediaKind;
}

/** What libraries' stores say about an edition, as far as two of them agree. */
export interface ContributedData {
  /** The facts, each stated by at least two libraries. */
  readonly facts: EditionFacts;
  /** The edition's identifiers as [scheme, value], likewise. */
  readonly identifiers: [string, string][];
  /** The packages the stores were read through, sorted. */
  readonly sources: string[];
  /** Its work's catalog id, when one of its identifiers leads to exactly one. */
  readonly work?: string;
}

/** What a work's link to a contributed edition holds. */
export interface ContributedLinkData {
  /** The edition's identifiers as [scheme, value]. */
  readonly identifiers: [string, string][];
  /** Print, ebook or audio, when known. */
  readonly media?: MediaKind;
}

/**
 * A contributed edition as an edition's record, for an edition no other
 * source has. Its people are names without ids, so they are read from the
 * contributed facts instead.
 *
 * @param contributed - What the libraries say.
 * @returns The record.
 */
function contributedRecord({ facts, identifiers, work }: ContributedData): EditionData {
  const language = facts.language === undefined ? undefined : languageOfTag(facts.language);
  const series = facts.series ?? [];
  return {
    title: facts.title,
    ...(facts.subtitle === undefined ? {} : { subtitle: facts.subtitle }),
    publishers: facts.publisher === undefined ? [] : [facts.publisher],
    ...(facts.published === undefined ? {} : { published: facts.published }),
    ...(facts.media === undefined ? {} : { media: facts.media }),
    ...(work === undefined ? {} : { work }),
    authors: [],
    series: series.map((s) => s.name),
    inSeries: series.map((s) => ({ ...s })),
    languages: language === undefined ? [] : [language],
    covers: [],
    identifiers,
  };
}

/** What a work record holds. */
export interface WorkData {
  /** Title, possibly empty. */
  readonly title: string;
  /** Authors' catalog ids. */
  readonly authors: string[];
  /** Subject headings. */
  readonly subjects: string[];
  /** What only a podcast has; its presence says the work is one. */
  readonly podcast?: PodcastData;
}

/** How long a podcast has gone without a new episode: over 12 months, or over 24. */
export type PodcastPause = "silent" | "abandoned";

/** What a podcast holds beside what every work does. */
export interface PodcastData {
  /** Address of its feed. */
  readonly feed: string;
  /** Who makes it, as its feed says; a name, not a person of the catalog. */
  readonly author?: string;
  /** Its podcast GUID in lower case, as its feed claims it. */
  readonly guid?: string;
  /** Its Podcast Index number. */
  readonly podcastIndex: number;
  /** Its Apple Podcasts number. */
  readonly apple?: number;
  /** Address of its website. */
  readonly site?: string;
  /** Address of its cover image. */
  readonly image?: string;
  /** Three-letter language code. */
  readonly language?: string;
  /** Whether its feed marks it explicit. */
  readonly explicit?: boolean;
  /** Whether its episodes are meant to be heard in order. */
  readonly serial?: boolean;
  /** Set once it has gone a year without a new episode. */
  readonly pause?: PodcastPause;
}

/** Where a description came from; the description rules choose among sources. */
export type DescriptionSource = "openlibrary" | "podcastindex";

/** What a description entry holds. */
export interface DescriptionData {
  /** Plain text, never cut (ol-dump.ts description()). */
  readonly text: string;
  /** Where it came from. */
  readonly source: DescriptionSource;
}

/**
 * The description entry of a work or edition, kept apart from the record
 * so descriptions can follow their own terms and selection rules
 * (docs/adr/global-catalog.md#data-and-licensing).
 *
 * @param text - The description.
 * @param source - Where it came from; Open Library by default.
 * @returns Its JSON, or undefined when it does not fit in RECORD_BYTES.
 */
export function descriptionJson(
  text: string,
  source: DescriptionSource = "openlibrary",
): string | undefined {
  const json = JSON.stringify({ text, source } satisfies DescriptionData);
  return encoder.encode(json).length <= RECORD_BYTES ? json : undefined;
}

/** What a person record holds. */
export interface PersonData {
  /** Name, possibly empty. */
  readonly name: string;
  /** Other names the person is known by. */
  readonly alternateNames: string[];
  /** Year of birth as written, such as `1770` or `c. 620 BCE`. */
  readonly born?: string;
  /** Year of death as written. */
  readonly died?: string;
}

/**
 * A text cut to RECORD_TEXT characters, never inside a surrogate pair.
 *
 * @param text - The text.
 * @returns The capped text.
 */
export function capText(text: string): string {
  if (text.length <= RECORD_TEXT) return text;
  const cut = text.slice(0, RECORD_TEXT);
  return /[\ud800-\udbff]$/.test(cut) ? cut.slice(0, -1) : cut;
}

/**
 * A list's first items, each text capped.
 *
 * @param items - The list.
 * @param max - Most items kept.
 * @returns The capped list.
 */
function capList(items: readonly string[], max: number = RECORD_ITEMS): string[] {
  return items.slice(0, max).map(capText);
}

/**
 * An edition's record.
 *
 * @param record - The parsed edition.
 * @param work - Its work's id, when it names one.
 * @param authors - Its authors' ids, in order.
 * @returns The record.
 */
export function editionData(
  record: EditionRecord,
  work: CatalogId | undefined,
  authors: readonly CatalogId[],
): EditionData {
  const binding = record.media === "print" ? printBinding(record.physicalFormat) : undefined;
  return {
    title: capText(record.title),
    ...(record.subtitle === undefined ? {} : { subtitle: capText(record.subtitle) }),
    publishers: capList(record.publishers),
    ...(record.publishDate === undefined ? {} : { published: capText(record.publishDate) }),
    ...(record.media === undefined ? {} : { media: record.media }),
    ...(binding === undefined ? {} : { binding }),
    ...(record.pages === undefined ? {} : { pages: record.pages }),
    ...(work === undefined ? {} : { work: formatId(work) }),
    authors: authors.slice(0, RECORD_ITEMS).map(formatId),
    series: capList(record.series),
    inSeries: record.series
      .slice(0, RECORD_ITEMS)
      .map(seriesPart)
      .filter((p): p is SeriesPart => p !== undefined)
      .map((p) =>
        p.position === undefined ? { name: capText(p.name) } : { ...p, name: capText(p.name) },
      ),
    languages: capList(record.languages),
    covers: record.covers.slice(0, RECORD_ITEMS),
    identifiers: record.identifiers
      .slice(0, RECORD_IDENTIFIERS)
      .map((id): [string, string] => [id.scheme, capText(id.value)]),
    ...(record.translatedFrom === undefined
      ? {}
      : { translatedFrom: capList(record.translatedFrom) }),
  };
}

/**
 * A work's record.
 *
 * @param record - The parsed work.
 * @param authors - Its authors' ids, in order.
 * @returns The record.
 */
export function workData(record: WorkRecord, authors: readonly CatalogId[]): WorkData {
  return {
    title: capText(record.title),
    authors: authors.slice(0, RECORD_ITEMS).map(formatId),
    subjects: capList(record.subjects),
  };
}

/**
 * A person's record.
 *
 * @param record - The parsed author.
 * @returns The record.
 */
export function personData(record: AuthorRecord): PersonData {
  return { name: capText(record.name), alternateNames: capList(record.alternateNames) };
}

/** UTF-8 encoder for measuring records. */
const encoder = new TextEncoder();

/**
 * A record as JSON of at most RECORD_BYTES UTF-8 bytes: when the capped
 * fields still encode longer (escaped control characters, or text that
 * takes three bytes a character), every list is halved until it fits, a
 * recording's narrators included. `readFrom` is a pair, not a list, and is
 * kept whole.
 *
 * @param data - The record.
 * @returns Its JSON, or undefined when it does not fit even with every
 *   list emptied.
 */
export function recordJson(data: EditionData | WorkData | PersonData): string | undefined {
  let current: Record<string, unknown> = { ...data };
  for (;;) {
    const text = JSON.stringify(current);
    if (encoder.encode(text).length <= RECORD_BYTES) return text;
    let shortened = false;
    const next: Record<string, unknown> = {};
    for (const [field, value] of Object.entries(current)) {
      const recording = field === "recording" ? (value as RecordingData) : undefined;
      if (Array.isArray(value) && value.length > 0 && field !== "readFrom") {
        next[field] = value.slice(0, value.length >> 1);
        shortened = true;
      } else if (recording !== undefined && recording.narrators.length > 0) {
        const { narrators } = recording;
        next[field] = { ...recording, narrators: narrators.slice(0, narrators.length >> 1) };
        shortened = true;
      } else next[field] = value;
    }
    if (!shortened) return undefined;
    current = next;
  }
}

/** Kinds of link entries, which a key keeps RECORD_LINKS of. */
const LINK_KINDS: ReadonlySet<number> = new Set([
  RECORD_KINDS.editionOf,
  RECORD_KINDS.seriesWork,
  RECORD_KINDS.librivoxEditionOf,
  RECORD_KINDS.librivoxMaybeOf,
  RECORD_KINDS.workTranslation,
  RECORD_KINDS.contributedEditionOf,
]);

/**
 * Drops a work's link entries past the RECORD_LINKS-th, its audio
 * editions past the AUDIO_EDITIONS-th and Wikidata's statements about its
 * editions' carriers past the RECORD_LINKS-th, from a stream of record
 * entries in key order; every other entry passes. Statements that name an
 * audio edition sort first, so a cut drops others.
 *
 * @param entries - Record entries sorted as name-runs.ts sorts them.
 * @param max - Most links kept per work; RECORD_LINKS unless a test needs fewer.
 * @yields The entries kept, in order.
 */
export async function* capLinks<T extends { readonly key: string; readonly kind: number }>(
  entries: AsyncIterable<T>,
  max: number = RECORD_LINKS,
): AsyncGenerator<T> {
  let key = "";
  let links = 0;
  let audio = 0;
  let media = 0;
  for await (const entry of entries) {
    if (entry.key !== key) {
      key = entry.key;
      links = 0;
      audio = 0;
      media = 0;
    }
    if (LINK_KINDS.has(entry.kind)) {
      links += 1;
      if (links > max) continue;
    } else if (entry.kind === RECORD_KINDS.audioEdition) {
      audio += 1;
      if (audio > AUDIO_EDITIONS) continue;
    } else if (entry.kind === RECORD_KINDS.workEditionMedia) {
      media += 1;
      if (media > max) continue;
    }
    yield entry;
  }
}

/**
 * An id's sort key in the record set: its bytes as lowercase hex.
 *
 * @param bytes - The 16 id bytes.
 * @returns 32 hex digits.
 */
export function recordKey(bytes: Uint8Array): string {
  let out = "";
  for (const b of bytes) out += b.toString(16).padStart(2, "0");
  return out;
}

/** The kind a record kind code names, and the kind of id its key is. */
export const RECORD_KIND_OF: Readonly<Record<RecordKindCode, CatalogKind>> = {
  1: "edition",
  2: "work",
  3: "person",
  4: "work",
  5: "work",
  6: "edition",
  7: "work",
  8: "work",
  9: "edition",
  10: "person",
  11: "series",
  12: "series",
  13: "work",
  14: "edition",
  15: "work",
  22: "work",
  23: "edition",
  25: "person",
  31: "edition",
  32: "edition",
  33: "work",
  34: "work",
  35: "person",
  37: "work",
  38: "work",
  30: "work",
  36: "work",
  39: "work",
  40: "work",
  // Any of the three; an answer never shows one.
  60: "work",
};

/** A series as its record holds it. */
export interface SeriesData {
  /** The series' name. */
  readonly name: string;
  /** Its Wikidata id. */
  readonly qid: string;
}

/** A value of a resolved record and the source that gave it. */
export interface Sourced<T> {
  /** The value. */
  readonly value: T;
  /** The source whose statement it is. */
  readonly source: RecordSource;
}

/** A work's place in a series, resolved. */
export interface ResolvedSeries {
  /** The series' catalog id, when the catalog holds the series. */
  readonly id?: string;
  /** The series' name. */
  readonly name: string;
  /** The place as written, such as `3` or `2.5`. */
  readonly place?: string;
}

/**
 * One record's sources folded into single values (resolveRecord). Each
 * value names its source, so a reader can still rank sources its own way
 * from the statements beside it.
 */
export interface Resolved {
  /** Genres and subjects, the preferred source's first, without repeats. */
  readonly genres?: Sourced<string>[];
  /** Series the record belongs to. */
  readonly series?: Sourced<ResolvedSeries>[];
  /** A work's first publication date, or an edition's own. */
  readonly published?: Sourced<string>;
  /** Print, ebook or audio. */
  readonly media?: Sourced<MediaKind>;
  /** Page count. */
  readonly pages?: Sourced<number>;
  /** A recording's length in seconds. */
  readonly seconds?: Sourced<number>;
  /** A recording's narrators by name, who read longest first. */
  readonly narrators?: Sourced<string>[];
  /** An edition's authors by name, when libraries state them. */
  readonly authors?: Sourced<string>[];
  /** An edition's title, when libraries state one; `data` holds the record's own. */
  readonly title?: Sourced<string>;
  /** An edition's subtitle, when libraries state one. */
  readonly subtitle?: Sourced<string>;
  /** An edition's publisher, when libraries state one. */
  readonly publisher?: Sourced<string>;
  /** An edition's language tag, when libraries state one. */
  readonly language?: Sourced<string>;
  /** Whether an edition's text is shortened. */
  readonly abridged?: Sourced<boolean>;
}

/** One of a work's audio editions as the records route answers it. */
export interface AudioEditionAnswer {
  /** The edition's catalog id. */
  readonly id: string;
  /** Normalized identifiers as [scheme, value]. */
  readonly identifiers: [string, string][];
}

/** One record as the records route answers it. */
export interface RecordAnswer {
  /** Reader-facing labels, supplied on the records route alongside the raw statements. */
  readonly display?: BookDisplay;
  /** The record's catalog id. */
  readonly id: string;
  /** What it is. */
  readonly type: "edition" | "work" | "person" | "series";
  /** Its data; absent for a work known only from its editions. */
  readonly data?: EditionData | WorkData | PersonData | SeriesData;
  /** A work's editions' ids, when it has any. */
  readonly editions?: string[];
  /**
   * Recordings with the work's authors and title: possibly of the same
   * book, until an identifier shows it is.
   */
  readonly maybeEditions?: string[];
  /** An audio edition's chapters, when their times are known. */
  readonly chapters?: ChaptersData;
  /** The work this one is a translation of, and the statement that says so. */
  readonly translationOf?: TranslationData & { readonly id: string };
  /** Works that are translations of this one. */
  readonly translations?: string[];
  /** The source of `data`, when it is not Open Library. */
  readonly source?: RecordSource;
  /** A work's audio editions with their identifiers, when it has any. */
  readonly audio?: AudioEditionAnswer[];
  /** A series' works' ids, when it has any. */
  readonly works?: string[];
  /** Its description, when the import kept one. */
  readonly description?: DescriptionData;
  /**
   * Works with the same authors and normalized title: possibly the same
   * book, until an identifier or a node's contribution shows it is.
   */
  readonly maybeSame?: string[];
  /** Wikidata's statement about it, as the Wikidata import filed it. */
  readonly wikidata?: BookFacts | PersonFacts;
  /** The plot of its Wikipedia article, under the article's own licence. */
  readonly plot?: PlotFact;
  /** A person's bio: their Wikipedia article's introduction, under its licence. */
  readonly bio?: PlotFact;
  /** What libraries' stores say about an edition. */
  readonly contributed?: ContributedData;
  /** Its sources folded into single values, when they give any. */
  readonly resolved?: Resolved;
}

/** What resolveRecord folds: one record's statements, by source. */
export interface RecordStatements {
  /** What the record is. */
  readonly type: RecordAnswer["type"];
  /** The record itself, from Open Library unless `source` says otherwise. */
  readonly data?: EditionData | WorkData | PersonData | SeriesData;
  /** The source of `data`. */
  readonly source?: RecordSource;
  /** Wikidata's facts. */
  readonly wikidata?: BookFacts | PersonFacts;
  /** What libraries' stores say about an edition. */
  readonly contributed?: ContributedData;
}

/**
 * Folds one record's statements into single values. A pure function of
 * the statements, so the order sources were imported in cannot change the
 * result, and the Worker, the embedding texts and any other reader agree.
 *
 * What libraries contribute about an edition leads: at least two of them
 * agree on it, and it is kept up between dumps. Of the imports, Wikidata
 * leads for what it curates per book: genres, series and their order, the
 * first publication date, and an edition's format (Open Library sometimes
 * lists an ebook's ISBN on a print edition). Open Library's subjects follow
 * Wikidata's genres; its series statements and dates are used where
 * Wikidata has none.
 *
 * @param statements - The record's statements.
 * @returns The resolved values, or undefined when no source gives any.
 */
export function resolveRecord(statements: RecordStatements): Resolved | undefined {
  const { type, data, wikidata, contributed, source = "openlibrary" } = statements;
  if (type !== "work" && type !== "edition") return undefined;
  const book = wikidata !== undefined && "genres" in wikidata ? wikidata : undefined;
  const genres: Sourced<string>[] = [];
  const seen = new Set<string>();
  const addGenre = (value: string, source: RecordSource): void => {
    const name = value.trim();
    const fold = name.toLowerCase();
    if (name === "" || seen.has(fold) || genres.length >= 2 * RECORD_ITEMS) return;
    seen.add(fold);
    genres.push({ value: name, source });
  };
  for (const genre of book?.genres ?? [])
    if (genre.label !== undefined) addGenre(genre.label, "wikidata");
  if (type === "work" && data !== undefined && "subjects" in data)
    for (const subject of data.subjects) addGenre(subject, source);
  const series: Sourced<ResolvedSeries>[] = [];
  for (const s of book?.series ?? [])
    if (s.label !== undefined)
      series.push({
        value: {
          ...(s.id === undefined ? {} : { id: s.id }),
          name: s.label,
          ...(s.ordinal === undefined ? {} : { place: s.ordinal }),
        },
        source: "wikidata",
      });
  const edition = type === "edition" && data !== undefined && "inSeries" in data ? data : undefined;
  for (const genre of edition?.genres ?? []) addGenre(genre, source);
  if (series.length === 0)
    for (const s of edition?.inSeries ?? [])
      series.push({
        value: { name: s.name, ...(s.position === undefined ? {} : { place: s.position }) },
        source,
      });
  let published: Sourced<string> | undefined;
  if (book?.published !== undefined) published = { value: book.published, source: "wikidata" };
  else if (edition?.published !== undefined) published = { value: edition.published, source };
  let media: Sourced<MediaKind> | undefined;
  if (type === "edition" && book?.format !== undefined)
    media = { value: book.format, source: "wikidata" };
  else if (edition?.media !== undefined) media = { value: edition.media, source };
  let pages: Sourced<number> | undefined;
  if (edition?.pages !== undefined) pages = { value: edition.pages, source };
  else if (type === "edition" && book?.pages !== undefined)
    pages = { value: book.pages, source: "wikidata" };
  const recording = edition?.recording;
  const narrators: Sourced<string>[] = (recording?.narrators ?? []).map((n) => ({
    value: n.name,
    source,
  }));
  let seconds: Sourced<number> | undefined;
  if (recording !== undefined) seconds = { value: recording.seconds, source };
  const stated = type === "edition" ? contributed?.facts : undefined;
  const claimed = <T>(value: T): Sourced<T> => ({ value, source: "contributed" });
  if (stated?.series !== undefined && stated.series.length > 0)
    series.splice(
      0,
      series.length,
      ...stated.series.map(({ name, position }) =>
        claimed({ name, ...(position === undefined ? {} : { place: position }) }),
      ),
    );
  if (stated?.published !== undefined) published = claimed(stated.published);
  if (stated?.media !== undefined) media = claimed(stated.media);
  // Libraries state whole minutes: an import's length that rounds to the
  // same is the same statement, only more exact.
  if (stated?.minutes !== undefined && Math.round((seconds?.value ?? 0) / 60) !== stated.minutes)
    seconds = claimed(60 * stated.minutes);
  if (stated?.narrators !== undefined && stated.narrators.length > 0)
    narrators.splice(0, narrators.length, ...stated.narrators.map(claimed));
  const authors = (stated?.authors ?? []).map(claimed);
  const resolved: Resolved = {
    ...(genres.length === 0 ? {} : { genres }),
    ...(series.length === 0 ? {} : { series }),
    ...(published === undefined ? {} : { published }),
    ...(media === undefined ? {} : { media }),
    ...(pages === undefined ? {} : { pages }),
    ...(seconds === undefined ? {} : { seconds }),
    ...(narrators.length === 0 ? {} : { narrators }),
    ...(authors.length === 0 ? {} : { authors }),
    ...(stated?.abridged === undefined ? {} : { abridged: claimed(stated.abridged) }),
    ...(stated === undefined ? {} : { title: claimed(stated.title) }),
    ...(stated?.subtitle === undefined ? {} : { subtitle: claimed(stated.subtitle) }),
    ...(stated?.publisher === undefined ? {} : { publisher: claimed(stated.publisher) }),
    ...(stated?.language === undefined ? {} : { language: claimed(stated.language) }),
  };
  return Object.keys(resolved).length === 0 ? undefined : resolved;
}

/**
 * Orders two plots by article title, then revision, so the one a record
 * shows does not depend on the order its entries were read in.
 *
 * @param a - One plot.
 * @param b - Another.
 * @returns Negative when a comes first, positive when b does, else 0.
 */
function plotOrder(a: PlotFact, b: PlotFact): number {
  if (a.article !== b.article) return a.article < b.article ? -1 : 1;
  return a.revision === b.revision ? 0 : a.revision < b.revision ? -1 : 1;
}

/**
 * Turns record entries read from the files into answers: each record
 * entry becomes one answer, and the other entries under a key join the
 * answer for that key, or one made for it when no source filed a record
 * there (a work known only from its editions):
 *
 * - a work's link entries become its `editions`, a series' its `works`;
 * - a work's audio edition entries become its `audio`, less those Wikidata
 *   says are published otherwise and with those only Wikidata says are audio;
 * - a description entry becomes `description`;
 * - look-alike links become `maybeSame`;
 * - a LibriVox recording is its edition's record, its chapters `chapters`,
 *   and its link one of its work's `editions` and `audio` or, when only the authors
 *   and title agree, `maybeEditions`;
 * - a translation's links become its `translationOf` and the original's
 *   `translations`;
 * - Wikidata's facts become `wikidata`, a Wikipedia plot `plot`;
 * - what libraries' stores say becomes an edition's `contributed`, its
 *   record too when no other source has one, and its link one of its work's
 *   `editions` and, when it is audio, `audio`;
 * - a podcast is its work's record, and its description `description`;
 * - `resolved` folds the sources' statements (resolveRecord).
 *
 * Entries may come from several sets of files (Open Library's base and
 * each other source's own files) in any order.
 *
 * @param entries - Entries: id bytes, kind code and payload.
 * @returns The answers, in id order; entries whose payload is not valid
 *   JSON or whose kind is not a record kind are left out.
 */
export function recordAnswers(
  entries: readonly { kind: number; name: string; key: string; cid: Uint8Array }[],
): RecordAnswer[] {
  /** An answer being built, by its key and type. */
  interface Draft {
    id: string;
    type: RecordAnswer["type"];
    data?: EditionData | WorkData | PersonData | SeriesData;
    source?: RecordSource;
    editions: string[];
    maybeEditions: string[];
    chapters?: ChaptersData;
    translationOf?: TranslationData & { readonly id: string };
    translations: string[];
    audio: AudioEditionAnswer[];
    /** LibriVox's recordings of the work. */
    recordings: AudioEditionAnswer[];
    /** Audio editions of the work that libraries' stores describe. */
    sold: AudioEditionAnswer[];
    corrected: Map<string, AudioEditionAnswer | undefined>;
    /** Whether libraries call an edition audio, by its id. */
    stated: Map<string, boolean>;
    works: string[];
    description?: DescriptionData;
    maybeSame: string[];
    wikidata?: BookFacts | PersonFacts;
    /** Facts stated about one of the work's editions: the first in entry order. */
    viaEdition?: BookFacts;
    plot?: PlotFact;
    /** The plot of an article about one of the work's editions. */
    viaPlot?: PlotFact;
    bio?: PlotFact;
    contributed?: ContributedData;
  }
  const drafts = new Map<string, Draft>();
  const draft = (key: string, type: RecordAnswer["type"]): Draft => {
    const slot = `${type}:${key}`;
    let d = drafts.get(slot);
    if (d === undefined) {
      d = {
        id: formatId({ kind: type, bytes: keyBytes(key) }),
        type,
        editions: [],
        maybeEditions: [],
        translations: [],
        audio: [],
        recordings: [],
        sold: [],
        corrected: new Map(),
        stated: new Map(),
        works: [],
        maybeSame: [],
      };
      drafts.set(slot, d);
    }
    return d;
  };
  for (const e of entries) {
    if (!isRecordKind(e.kind)) continue;
    const type = RECORD_KIND_OF[e.kind] as RecordAnswer["type"];
    switch (e.kind) {
      case RECORD_KINDS.removed:
        continue;
      case RECORD_KINDS.editionOf:
        draft(e.key, type).editions.push(formatId({ kind: "edition", bytes: e.cid }));
        continue;
      case RECORD_KINDS.librivoxMaybeOf:
        draft(e.key, type).maybeEditions.push(formatId({ kind: "edition", bytes: e.cid }));
        continue;
      case RECORD_KINDS.workTranslation:
        draft(e.key, type).translations.push(formatId({ kind: "work", bytes: e.cid }));
        continue;
      case RECORD_KINDS.seriesWork:
        draft(e.key, type).works.push(formatId({ kind: "work", bytes: e.cid }));
        continue;
      case RECORD_KINDS.maybeSame:
        draft(e.key, type).maybeSame.push(formatId({ kind: "work", bytes: e.cid }));
        continue;
      case RECORD_KINDS.edition:
      case RECORD_KINDS.work:
      case RECORD_KINDS.person:
      case RECORD_KINDS.series:
      case RECORD_KINDS.workDescription:
      case RECORD_KINDS.editionDescription:
      case RECORD_KINDS.workFacts:
      case RECORD_KINDS.editionFacts:
      case RECORD_KINDS.personFacts:
      case RECORD_KINDS.workPlot:
      case RECORD_KINDS.editionPlot:
      case RECORD_KINDS.workEditionFacts:
      case RECORD_KINDS.personBio:
      case RECORD_KINDS.librivoxEdition:
      case RECORD_KINDS.librivoxChapters:
      case RECORD_KINDS.librivoxEditionOf:
      case RECORD_KINDS.librivoxPerson:
      case RECORD_KINDS.workTranslationOf:
      case RECORD_KINDS.audioEdition:
      case RECORD_KINDS.workEditionMedia:
      case RECORD_KINDS.contributedEditionOf:
      case RECORD_KINDS.contributedEdition:
      case RECORD_KINDS.podcast:
      case RECORD_KINDS.podcastDescription:
        break;
    }
    let data: unknown;
    try {
      data = JSON.parse(e.name);
    } catch {
      continue;
    }
    if (typeof data !== "object" || data === null || Array.isArray(data)) continue;
    switch (e.kind) {
      case RECORD_KINDS.workDescription:
      case RECORD_KINDS.editionDescription: {
        const { text, source } = data as Partial<DescriptionData>;
        if (typeof text === "string" && source === "openlibrary")
          draft(e.key, type).description = { text, source };
        continue;
      }
      case RECORD_KINDS.podcastDescription: {
        const { text, source } = data as Partial<DescriptionData>;
        if (typeof text === "string" && source === "podcastindex")
          draft(e.key, type).description = { text, source };
        continue;
      }
      case RECORD_KINDS.workFacts:
      case RECORD_KINDS.editionFacts:
      case RECORD_KINDS.personFacts:
        if (typeof (data as { qid?: unknown }).qid === "string")
          draft(e.key, type).wikidata = data as BookFacts | PersonFacts;
        continue;
      case RECORD_KINDS.workEditionFacts: {
        const d = draft(e.key, type);
        const facts = data as BookFacts;
        // Several editions may lead here; the smallest Wikidata id is kept,
        // so the choice does not depend on the order entries were read in.
        if (
          typeof facts.qid === "string" &&
          (d.viaEdition === undefined || qidOrder(facts.qid, d.viaEdition.qid) < 0)
        )
          d.viaEdition = facts;
        continue;
      }
      case RECORD_KINDS.workTranslationOf: {
        const { item, property } = data as { item?: unknown; property?: unknown };
        if (typeof item === "string" && property === "P629")
          draft(e.key, type).translationOf = {
            id: formatId({ kind: "work", bytes: e.cid }),
            item,
            property,
          };
        continue;
      }
      case RECORD_KINDS.librivoxChapters: {
        const chapters = parseChapters(data);
        if (chapters !== undefined) draft(e.key, type).chapters = chapters;
        continue;
      }
      case RECORD_KINDS.librivoxEditionOf: {
        const { audio } = data as Partial<AudioEditionData>;
        if (!Array.isArray(audio)) continue;
        const d = draft(e.key, type);
        const id = formatId({ kind: "edition", bytes: e.cid });
        d.editions.push(id);
        d.recordings.push({ id, identifiers: audio });
        continue;
      }
      case RECORD_KINDS.audioEdition: {
        const { audio } = data as Partial<AudioEditionData>;
        if (Array.isArray(audio))
          draft(e.key, type).audio.push({
            id: formatId({ kind: "edition", bytes: e.cid }),
            identifiers: audio,
          });
        continue;
      }
      case RECORD_KINDS.workEditionMedia: {
        const { audio, media } = data as Partial<EditionMediaData>;
        if (typeof media !== "string") continue;
        const { corrected } = draft(e.key, type);
        const id = formatId({ kind: "edition", bytes: e.cid });
        // Two items about one edition: one that names a recording wins, so
        // the answer does not depend on the order entries were read in.
        if (media === "audio" && Array.isArray(audio))
          corrected.set(id, { id, identifiers: audio });
        else if (!corrected.has(id)) corrected.set(id, undefined);
        continue;
      }
      case RECORD_KINDS.contributedEdition: {
        const contributed = data as ContributedData;
        if (typeof contributed.facts?.title !== "string" || !Array.isArray(contributed.identifiers))
          continue;
        const d = draft(e.key, type);
        // An edition with two leading identifiers is stated under each; the
        // two are joined in one order, whichever was read first.
        d.contributed = joinContributed(d.contributed, contributed);
        continue;
      }
      case RECORD_KINDS.contributedEditionOf: {
        const { identifiers, media } = data as Partial<ContributedLinkData>;
        if (!Array.isArray(identifiers)) continue;
        const d = draft(e.key, type);
        const id = formatId({ kind: "edition", bytes: e.cid });
        d.editions.push(id);
        if (media === "audio") d.sold.push({ id, identifiers });
        // Stated under two of its identifiers: audio wins, in any order.
        if (media !== undefined) d.stated.set(id, media === "audio" || d.stated.get(id) === true);
        continue;
      }
      case RECORD_KINDS.personBio: {
        const bio = parseBioFact(data);
        if (bio !== undefined) draft(e.key, type).bio = bio;
        continue;
      }
      case RECORD_KINDS.workPlot:
      case RECORD_KINDS.editionPlot: {
        const plot = parsePlotFact(data);
        if (plot === undefined) continue;
        const d = draft(e.key, type);
        // A plot carried from an edition's article stands in only when the
        // record's own article has none; among several, the first by
        // article title and revision, whatever order the entries came in.
        const carried =
          typeof data === "object" &&
          data !== null &&
          (data as { via?: unknown }).via === "edition";
        const slot = carried ? "viaPlot" : "plot";
        const held = d[slot];
        if (held === undefined || plotOrder(plot, held) < 0) d[slot] = plot;
        continue;
      }
      case RECORD_KINDS.edition:
      case RECORD_KINDS.work:
      case RECORD_KINDS.person:
      case RECORD_KINDS.series:
      case RECORD_KINDS.librivoxEdition:
      case RECORD_KINDS.librivoxPerson:
      case RECORD_KINDS.podcast:
        break;
    }
    const d = draft(e.key, type);
    const from = RECORD_SOURCES[e.kind];
    if (from === "librivox" || from === "podcastindex") d.source = from;
    d.id = formatId({ kind: type, bytes: e.cid });
    d.data = data as EditionData | WorkData | PersonData | SeriesData;
  }
  const out: RecordAnswer[] = [];
  for (const d of drafts.values()) {
    if (d.data === undefined && d.contributed !== undefined) {
      d.data = contributedRecord(d.contributed);
      d.source = "contributed";
    }
    if (d.wikidata === undefined && d.viaEdition !== undefined) d.wikidata = d.viaEdition;
    const resolved = resolveRecord(d);
    // What libraries call it leads here as it does on the edition's own
    // record, then Wikidata's carrier.
    const recorded = ({ id }: AudioEditionAnswer): boolean =>
      d.stated.get(id) ?? (!d.corrected.has(id) || d.corrected.get(id) !== undefined);
    const listed = new Map<string, AudioEditionAnswer>();
    for (const edition of [
      ...d.audio.filter(recorded),
      ...[...d.corrected.values()].filter((c) => c !== undefined).filter(recorded),
      ...d.sold.filter(recorded),
      // Last, so a cut keeps the editions that shops sell.
      ...d.recordings,
    ])
      if (!listed.has(edition.id)) listed.set(edition.id, edition);
    const audio = [...listed.values()].slice(0, AUDIO_EDITIONS);
    out.push({
      id: d.id,
      type: d.type,
      ...(d.data === undefined ? {} : { data: d.data }),
      ...(d.source === undefined ? {} : { source: d.source }),
      ...(d.editions.length === 0 ? {} : { editions: [...new Set(d.editions)] }),
      ...(d.maybeEditions.length === 0 ? {} : { maybeEditions: d.maybeEditions }),
      ...(d.chapters === undefined ? {} : { chapters: d.chapters }),
      ...(d.translationOf === undefined ? {} : { translationOf: d.translationOf }),
      ...(d.translations.length === 0 ? {} : { translations: d.translations }),
      ...(audio.length === 0 ? {} : { audio }),
      ...(d.works.length === 0 ? {} : { works: d.works }),
      ...(d.description === undefined ? {} : { description: d.description }),
      ...(d.maybeSame.length === 0 ? {} : { maybeSame: d.maybeSame }),
      ...(d.wikidata === undefined ? {} : { wikidata: d.wikidata }),
      ...(d.plot === undefined
        ? d.viaPlot === undefined
          ? {}
          : { plot: d.viaPlot }
        : { plot: d.plot }),
      ...(d.bio === undefined ? {} : { bio: d.bio }),
      ...(d.contributed === undefined ? {} : { contributed: d.contributed }),
      ...(resolved === undefined ? {} : { resolved }),
    });
  }
  return out.sort((a, b) =>
    a.id.slice(1) < b.id.slice(1) ? -1 : a.id.slice(1) > b.id.slice(1) ? 1 : 0,
  );
}

/**
 * Joins what is stated about one edition under two of its identifiers.
 *
 * @param a - One statement, if any was read before.
 * @param b - The other.
 * @returns The facts of the one that sorts first, with what only the other
 *   gives.
 */
function joinContributed(a: ContributedData | undefined, b: ContributedData): ContributedData {
  if (a === undefined) return b;
  const [first, second] = JSON.stringify(a) <= JSON.stringify(b) ? [a, b] : [b, a];
  const ids = new Map(
    [...first.identifiers, ...second.identifiers].map((id) => [id.join(":"), id]),
  );
  return {
    ...second,
    ...first,
    facts: { ...second.facts, ...first.facts },
    identifiers: [...ids.values()],
    sources: [...new Set([...first.sources, ...second.sources])].sort(),
  };
}

/**
 * A chapters entry's payload, checked.
 *
 * @param data - The parsed payload.
 * @returns The chapters, or undefined unless each has a title and starts
 *   no earlier than the one before.
 */
function parseChapters(data: object): ChaptersData | undefined {
  const { chapters, seconds } = data as { chapters?: unknown; seconds?: unknown };
  if (!Array.isArray(chapters) || typeof seconds !== "number") return undefined;
  const out: [number, string][] = [];
  let last = 0;
  for (const item of chapters as unknown[]) {
    if (!Array.isArray(item)) return undefined;
    const [start, title] = item as unknown[];
    if (typeof start !== "number" || typeof title !== "string") return undefined;
    if (!(start >= last && start <= seconds)) return undefined;
    last = start;
    out.push([start, title]);
  }
  return { chapters: out, seconds };
}

/**
 * Orders two Wikidata ids by their number, then as text.
 *
 * @param a - One id, such as `Q42`.
 * @param b - The other.
 * @returns Negative when `a` comes first, positive when `b` does, else 0.
 */
function qidOrder(a: string, b: string): number {
  const byNumber = (Number(a.slice(1)) || 0) - (Number(b.slice(1)) || 0);
  return byNumber !== 0 ? byNumber : a < b ? -1 : a > b ? 1 : 0;
}

/**
 * Whether a kind code is a record kind.
 *
 * @param kind - The code.
 * @returns True for a RECORD_KINDS code.
 */
export function isRecordKind(kind: number): kind is RecordKindCode {
  return (
    Number.isInteger(kind) &&
    ((kind >= RECORD_KINDS.edition && kind <= RECORD_KINDS.workEditionFacts) ||
      kind === RECORD_KINDS.contributedEditionOf ||
      kind === RECORD_KINDS.contributedEdition ||
      kind === RECORD_KINDS.personBio ||
      (kind >= RECORD_KINDS.librivoxEdition && kind <= RECORD_KINDS.librivoxPerson) ||
      kind === RECORD_KINDS.workTranslationOf ||
      kind === RECORD_KINDS.workTranslation ||
      kind === RECORD_KINDS.audioEdition ||
      kind === RECORD_KINDS.workEditionMedia ||
      kind === RECORD_KINDS.podcast ||
      kind === RECORD_KINDS.podcastDescription ||
      kind === RECORD_KINDS.removed)
  );
}

/**
 * A record key back to id bytes.
 *
 * @param key - 32 lowercase hex digits.
 * @returns The 16 bytes; zero bytes where the key is not hex.
 */
export function keyBytes(key: string): Uint8Array {
  const out = new Uint8Array(16);
  for (let i = 0; i < 16; i++) out[i] = parseInt(key.slice(2 * i, 2 * i + 2), 16) || 0;
  return out;
}
