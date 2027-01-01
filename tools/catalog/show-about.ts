// What the episodes and the feed of a show say of it, kept beside each
// episodes' set for the build of the shows' sets
// (docs/adr/global-catalog.md#podcast-search).
//
// The shows' sets are built from the weekly list, which knows neither who
// hosts a show, nor which shows it recommends, nor what its episodes are
// about. The build of an episodes' set reads all of that anyway, so it
// writes it down once, a line a show. For similarity the offline build
// recounts summaries affected by removals or legacy weighting (visibleAbout).
// Sans-IO.

import type { ShowTags } from "./podcast-tags.ts";
import { feedSpelling } from "./podcast-records.ts";

/** What a feed's tags say of its show that a search for shows uses. */
export interface ShowFacts {
  /** The show's Podcast Index number. */
  readonly show: number;
  /** Its hosts' names. */
  readonly hosts: readonly string[];
  /** The shows it recommends: each one's GUID, its feed (feedSpelling) or both. */
  readonly recommends: readonly string[];
}

/** One show's line of a set's `about` file. */
export interface ShowAbout extends Partial<Omit<ShowFacts, "show">> {
  /** The show's Podcast Index number. */
  readonly show: number;
  /** How many of its episodes the set holds. */
  readonly episodes: number;
  /** The sum of unit episode vectors as float32 in base64. Legacy files store its direction. */
  readonly middle?: string;
  /** Present when the stored sum still has its original length. */
  readonly summed?: true;
}

/** Roles of a `podcast:person` that make someone a host. */
const HOSTS = new Set(["host", "co-host", "cohost", "guest host"]);

/**
 * What a feed's tags say of its show.
 *
 * @param show - The show's Podcast Index number.
 * @param tags - The tags.
 * @returns The facts; empty lists for tags that say nothing, so that newer
 *   facts take the place of older ones.
 */
export function factsOf(show: number, { people = [], recommends = [] }: ShowTags): ShowFacts {
  const hosts = people.filter(({ role }) => HOSTS.has(role)).map(({ name }) => name);
  const named = recommends.flatMap(({ guid, feed }) => [guid, feedSpelling(feed ?? "")]);
  return {
    show,
    hosts: [...new Set(hosts)],
    recommends: [...new Set(named)].filter((own) => own !== undefined),
  };
}

/**
 * Adds a vector, scaled to length one, to a sum.
 *
 * @param sum - The sum, changed here.
 * @param vector - The vector.
 * @param times - How often it counts.
 */
export function addUnit(sum: Float32Array, vector: ArrayLike<number>, times = 1): void {
  let square = 0;
  for (let i = 0; i < sum.length; i++) square += (vector[i] as number) ** 2;
  const unit = square === 0 ? 0 : times / Math.sqrt(square);
  for (let i = 0; i < sum.length; i++) sum[i]! += (vector[i] as number) * unit;
}

/** Collects what one set's episodes and feeds say of their shows. */
export class AboutShows {
  /** The feeds' facts, by show. */
  private readonly facts = new Map<number, ShowFacts>();
  /** Each show's episodes and the sum of their vectors. */
  private readonly episodes = new Map<number, { count: number; sum: Float32Array }>();

  /**
   * Takes a feed's facts in place of older ones.
   *
   * @param facts - The facts.
   */
  tell(facts: ShowFacts): void {
    this.facts.set(facts.show, facts);
  }

  /**
   * Counts an episode.
   *
   * @param show - Its show's number.
   * @param vector - Its vector.
   */
  count(show: number, vector: Int8Array): void {
    let own = this.episodes.get(show);
    if (own === undefined) {
      own = { count: 0, sum: new Float32Array(vector.length) };
      this.episodes.set(show, own);
    }
    own.count++;
    addUnit(own.sum, vector);
  }

  /**
   * Writes the file.
   *
   * @yields A line of JSON a show (ShowAbout), by number.
   */
  *lines(): Generator<string> {
    const shows = new Set([...this.facts.keys(), ...this.episodes.keys()]);
    for (const show of [...shows].sort((a, b) => a - b)) {
      const { count, sum } = this.episodes.get(show) ?? { count: 0 };
      const line: ShowAbout = {
        ...this.facts.get(show),
        show,
        episodes: count,
        ...(sum === undefined
          ? {}
          : { middle: Buffer.from(sum.buffer).toString("base64"), summed: true }),
      };
      yield `${JSON.stringify(line)}\n`;
    }
  }
}

/**
 * Reads the builder's own summaries in file order.
 *
 * @param text - One set's summaries.
 * @yields The shows with facts or episode vectors.
 */
function* aboutRows(text: string): Generator<ShowAbout> {
  for (const line of text.split("\n")) if (line !== "") yield JSON.parse(line) as ShowAbout;
}

/**
 * Only a legacy direction for multiple episodes needs a recount, and only
 * when the same show contributes vectors in another set. A single episode
 * already has unit length.
 *
 * @param files - Summaries from sets of the selected revision, identified by index.
 * @returns Indexes of the sets that require their original episode rows.
 */
export function legacyRecounts(files: Iterable<readonly [number, string]>): Set<number> {
  const first = new Map<number, number>();
  const recount = new Set<number>();
  for (const [index, text] of files)
    for (const { show, middle, episodes, summed } of aboutRows(text)) {
      if (middle === undefined) continue;
      const legacy = !summed && episodes > 1;
      const before = first.get(show);
      if (before === undefined) first.set(show, legacy ? index : -1);
      else {
        if (before >= 0) recount.add(before);
        if (legacy) recount.add(index);
      }
    }
  return recount;
}

/** What all the sets together say of a show. */
export interface KnownShow {
  /** Its hosts' names. */
  readonly hosts: readonly string[];
  /** The shows it recommends (ShowFacts). */
  readonly recommends: readonly string[];
  /** The middle of all its episodes' vectors, not scaled; undefined without episodes. */
  readonly middle: Float32Array | undefined;
}

/**
 * Puts the sets' files together.
 *
 * @param files - Each set's visible summaries, the oldest set first.
 * @param vectors - Whether the caller will compare shows by their episodes.
 * @returns What is known of each show, by number. The newest facts count,
 *   and every episode counts alike.
 * @throws Error when combining summaries would require guessing a lost sum.
 */
export async function knownShows(
  files: AsyncIterable<string>,
  vectors = true,
): Promise<Map<number, KnownShow>> {
  const known = new Map<number, KnownShow>();
  const directions = new Set<number>();
  for await (const text of files)
    for (const { show, hosts, recommends, episodes, middle, summed } of aboutRows(text)) {
      const before = known.get(show);
      let sum = before?.middle;
      if (vectors && middle !== undefined) {
        if (!summed && episodes > 1) directions.add(show);
        if (sum && directions.has(show)) throw new Error("recount legacy episode vectors");
        const own = new Float32Array(Uint8Array.from(Buffer.from(middle, "base64")).buffer);
        sum ??= new Float32Array(own.length);
        if (sum.length !== own.length) throw new Error("incompatible episode vector sizes");
        for (let i = 0; i < own.length; i++) sum[i]! += own[i]!;
      }
      known.set(show, {
        hosts: hosts ?? before?.hosts ?? [],
        recommends: recommends ?? before?.recommends ?? [],
        middle: sum,
      });
    }
  return known;
}

/** By how many shows one is recommended to be ahead by the most. */
const MOST_RECOMMENDED = 28;

/**
 * What a row holds of how often a show is recommended: each further show
 * that names it counts less than the one before.
 *
 * @param shows - How many other shows recommend it.
 * @returns 0 to 255, the most from MOST_RECOMMENDED shows.
 */
export function recommendedByte(shows: number): number {
  const share = Math.log(1 + shows) / Math.log(1 + MOST_RECOMMENDED);
  return Math.round(255 * Math.min(1, share));
}

/** A show and what others may name it by. */
export interface NamedShow {
  /** Its Podcast Index number. */
  readonly show: number;
  /** Its podcast GUID. */
  readonly guid?: string | undefined;
  /** Its feed's address. */
  readonly feed?: string | undefined;
}

/**
 * Counts by how many other listed shows each one is recommended.
 *
 * @param listed - The listed shows.
 * @param known - What is known of the shows.
 * @returns The counts by show; one nobody recommends is left out.
 */
export function recommendations(
  listed: readonly NamedShow[],
  known: ReadonlyMap<number, KnownShow>,
): Map<number, number> {
  /** The show each GUID and feed is of; 0 when it is of several. */
  const named = new Map<string, number>();
  for (const { show, guid, feed } of listed)
    for (const name of [guid?.toLowerCase(), feedSpelling(feed ?? "")])
      if (name !== undefined) named.set(name, named.has(name) ? 0 : show);
  const counts = new Map<number, number>();
  for (const { show } of listed) {
    const names = known.get(show)?.recommends ?? [];
    for (const other of new Set(names.map((name) => named.get(name) ?? 0)))
      if (other !== 0 && other !== show) counts.set(other, (counts.get(other) ?? 0) + 1);
  }
  return counts;
}

/** Share a show's own text has in the vector it is compared to others by; its episodes have the rest. */
const OWN_SHARE = 0.3;

/**
 * The vector a show is compared to other shows by: mostly the middle of its
 * episodes', since a description says little of what a show is like.
 *
 * @param own - The vector of the show's text.
 * @param middle - The middle of its episodes' vectors, if it has any.
 * @returns The vector; the show's own without episodes.
 */
export function alikeVector(own: Int8Array, middle: Float32Array | undefined): number[] {
  if (middle === undefined || middle.length !== own.length) return [...own];
  const mixed = new Float32Array(own.length);
  addUnit(mixed, own, OWN_SHARE);
  addUnit(mixed, middle, 1 - OWN_SHARE);
  return [...mixed];
}
