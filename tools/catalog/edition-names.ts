// The names a work goes by in its editions, for a search
// (docs/adr/global-catalog.md#search).
//
// A work's record has one title, often that of its first language, while its
// editions carry the titles people know: "O Alquimista" is "The Alchemist",
// and "1984" is "Nineteen Eighty-Four". They also say which series a book is
// in. scripts/export-texts.ts counts both over all editions of the works a
// search covers. Sans-IO.

import { seriesPart } from "./names.ts";
import type { EditionData } from "./records.ts";

/** A name and how many editions carry it. */
export type NameCount = readonly [name: string, editions: number];

/** What a work's editions call it. */
export interface WorkNames {
  /** How many editions there are. */
  readonly editions: number;
  /** Their titles, the most frequent first, at most TITLES_KEPT. */
  readonly titles: readonly NameCount[];
  /** The series they name, without a number, the most frequent first, at most SERIES_KEPT. */
  readonly series: readonly NameCount[];
}

/** Most titles of a work's editions handed on. */
export const TITLES_KEPT = 24;

/** Most series of a work's editions handed on. */
export const SERIES_KEPT = 4;

/** Most different names of one kind counted for a work; a few works have thousands of editions. */
const NAMES_COUNTED = 256;

/** The counts of one work. */
interface Tally {
  /** How many editions. */
  editions: number;
  /** Titles and their editions. */
  readonly titles: [string, number][];
  /** Series and their editions; most works have none. */
  series?: [string, number][];
}

/**
 * Counts a name once more.
 *
 * @param counts - The counts so far. A list, because two million works have
 *   one, nearly all with a single name.
 * @param name - The name.
 */
function count(counts: [string, number][], name: string): void {
  const own = counts.find(([other]) => other === name);
  if (own !== undefined) own[1]++;
  else if (counts.length < NAMES_COUNTED) counts.push([name, 1]);
}

/** The names of some works, counted edition by edition. */
export class EditionNames {
  /** Each work's counts; undefined until an edition of it is met. */
  private readonly works = new Map<string, Tally | undefined>();

  /**
   * Names a work whose editions are to be counted; those of others are
   * passed over.
   *
   * @param work - Its catalog id.
   */
  want(work: string): void {
    if (!this.works.has(work)) this.works.set(work, undefined);
  }

  /**
   * Counts an edition, if it is of a wanted work.
   *
   * @param edition - Its record.
   */
  add(edition: Pick<EditionData, "work" | "title" | "series">): void {
    const { work, title, series } = edition;
    if (work === undefined || !this.works.has(work)) return;
    let own = this.works.get(work);
    if (own === undefined) {
      own = { editions: 0, titles: [] };
      this.works.set(work, own);
    }
    own.editions++;
    if (title.trim() !== "") count(own.titles, title.trim());
    const named = new Set(series.map((statement) => seriesPart(statement)?.name));
    for (const name of named) if (name !== undefined) count((own.series ??= []), name);
  }

  /**
   * What a work's editions call it.
   *
   * @param work - Its catalog id.
   * @returns The names; none for a work without editions.
   */
  of(work: string): WorkNames {
    const { editions = 0, titles = [], series = [] } = this.works.get(work) ?? {};
    const top = (counts: readonly NameCount[], most: number): NameCount[] =>
      [...counts].sort((a, b) => b[1] - a[1]).slice(0, most);
    return { editions, titles: top(titles, TITLES_KEPT), series: top(series, SERIES_KEPT) };
  }
}
