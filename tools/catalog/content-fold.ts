// Publishing content vectors (docs/adr/global-catalog.md#content-vectors).
//
// A run weighs the copies the intake queued, one page at a time. A copy
// speaks for another with as many files when their files are, place by
// place, one recording; when the vectors two libraries made of them agree,
// one is published under the copy, and every file compared with one of its
// files and found the same leads there.
//
// "The same" is never followed from copy to copy. Prints that differ a
// little are the same, so a chain of made-up prints, each a little nearer to
// another book, would lead from any book to any other, and any library may
// upload prints. One recording may therefore be published under more than
// one of its copies, which costs a row and misleads nobody.
//
// What changed goes into D1 as the rows of the published files, and then
// every shard behind its rows is written whole and the manifest replaced,
// as the fold of edition claims does (claim-fold.ts).
//
// Runs must not overlap, so a run holds a lease (claims.ts).

import type { CatalogBucket } from "./bucket.ts";
import { MAX_RETIRED_FILES, shardName, type RetiredFile } from "./claim-files.ts";
import {
  CONTENT_MANIFEST_KEY,
  FILES_SET,
  NO_CONTENT,
  contentFilePath,
  contentManifestBytes,
  parseContentManifest,
  writeContentFile,
  type ContentFileRow,
  type ContentManifest,
} from "./content-files.ts";
import { CONTENT_SPACES, fileKey, likeness, spaceName } from "./content-vector.ts";
import { QUEUE_DAYS } from "./fingerprint-fold.ts";
import { RETIRE_SECONDS } from "./fingerprint-merge.ts";
import { dayOf, keyWeights, marks, runs } from "./intake.ts";
import type { NameFile } from "./name-files.ts";
import { writeVectorFile } from "./vector-files.ts";

/** Copies one page of the walk weighs. */
export const CONTENT_PAGE = 40;

/** Most pages one run weighs. */
export const MAX_CONTENT_PAGES = 12;

/** Most shard files one run writes; the rest wait for the next. */
export const MAX_CONTENT_FILES = 128;

/** Seconds a run may hold its lease: a scheduled run's longest life. */
export const CONTENT_LEASE_SECONDS = 900;

/** Name of the run's lease. */
export const CONTENT_LEASE = "leases/content-fold";

/**
 * Days a vector is kept after a library last stated it. A library states
 * everything again within a hundred, so this drops what nobody holds.
 */
export const CONTENT_DAYS = 400;

/**
 * Least cosine of two libraries' vectors that agree. Two speech models gave
 * vectors of one passage that are 0.91 to 0.93 alike (ADR transcripts.md),
 * and one model hears one recording the same way twice.
 */
export const MIN_LIKENESS = 0.9;

/**
 * Most libraries whose vectors of a recording are weighed, those that
 * count most first: each vector is compared with every other.
 */
const MAX_VOICES = 256;

/** Statements one database batch carries. */
const BATCH = 50;

/** What a run needs. */
export interface ContentFoldDeps {
  /** The intake database. */
  readonly db: D1Database;
  /** The catalog bucket. */
  readonly bucket: CatalogBucket;
  /** Current time, whole seconds since the Unix epoch. */
  readonly now: number;
  /**
   * Takes or renews this run's lease.
   *
   * @returns False when another run holds it.
   */
  readonly lease: () => Promise<boolean>;
}

/** What a run did. */
export interface ContentFoldResult {
  /** Copies weighed. */
  readonly weighed: number;
  /** Published copies whose vector or files changed. */
  readonly published: number;
  /** Shard files written. */
  readonly files: number;
  /** Why the run stopped: another holds the lease. */
  readonly stopped?: "busy";
}

/** One library's vector of a recording, as the fold weighs it. */
export interface Heard {
  /** The key that sent it. */
  readonly keyId: string;
  /** The vector. */
  readonly vector: Int8Array<ArrayBuffer>;
  /** Whether only parts of the book were listened to. */
  readonly sampled: boolean;
  /** How much was listened to, in milliseconds. */
  readonly coveredMs: number;
}

/** A vector and how many libraries have one like it. */
interface Backed {
  /** The vector. */
  readonly of: Heard;
  /** The libraries, its own included. */
  readonly keys: number;
}

/**
 * Orders vectors by which is published first, as weighVectors says.
 *
 * @param a - One.
 * @param b - Another.
 * @returns Negative when `a` goes first.
 */
function byPreference(a: Backed, b: Backed): number {
  return (
    Number(a.of.sampled) - Number(b.of.sampled) ||
    b.keys - a.keys ||
    b.of.coveredMs - a.of.coveredMs ||
    (a.of.vector.join() < b.of.vector.join() ? -1 : 1)
  );
}

/**
 * Finds the vector of a recording to publish. A vector is vested when two
 * libraries or more, whose weights add up to one, have one like it. Of the
 * vested ones, that of a book heard whole goes before one of samples, then
 * the one more libraries agree with, then the one made from more audio,
 * then the first as numbers, so the order they were read in never matters.
 *
 * @param heard - Every vector of the recording in one space.
 * @param weight - A key's weight, from 0 to 1.
 * @returns The vector, if one is vested, and whether one that would go
 *   before it has its two libraries and only waits for their weights.
 */
export function weighVectors(
  heard: readonly Heard[],
  weight: (keyId: string) => number,
): { best: Heard | undefined; waiting: boolean } {
  const vested: Backed[] = [];
  const young: Backed[] = [];
  for (const of of heard) {
    const keys = new Set([of.keyId]);
    for (const other of heard)
      if (likeness(of.vector, other.vector) >= MIN_LIKENESS) keys.add(other.keyId);
    if (keys.size < 2) continue;
    // Thirtieths of a ramp can add up to a hair less than one.
    const counts = [...keys].reduce((sum, key) => sum + weight(key), 0) >= 1 - 1e-9;
    (counts ? vested : young).push({ of, keys: keys.size });
  }
  vested.sort(byPreference);
  const [best] = vested;
  const waiting = young.some((one) => best === undefined || byPreference(one, best) < 0);
  return { best: best?.of, waiting };
}

/** One queued copy as a run read it. */
interface Queued {
  /** The copy. */
  readonly copy: string;
  /** The row's version when read. */
  readonly version: number;
  /** The day a vector last queued it. */
  readonly queued_day: number;
}

/** A published vector. */
interface Published {
  /** The vector. */
  readonly vector: Int8Array;
  /** Whether it is of samples. */
  readonly sampled: boolean;
}

/**
 * SQL for the files of some copies and every file known to be the same
 * recording as one of them, as `alike(mine, part, parts, digest)`.
 *
 * @param count - How many copies are bound.
 * @returns The WITH clause.
 */
function alikeFiles(count: number): string {
  return `WITH own AS (SELECT copy AS mine, part, parts, digest FROM content_files
                WHERE copy IN (${marks(count)})),
       alike AS (SELECT mine, part, parts, digest FROM own
         UNION SELECT mine, part, parts, high FROM own
                 JOIN fingerprint_comparisons ON low = digest AND same = 1
         UNION SELECT mine, part, parts, low FROM own
                 JOIN fingerprint_comparisons ON high = digest AND same = 1)`;
}

/**
 * Finds the copies that are one recording with each of some copies, itself
 * included: those with as many files, each of which is the same recording
 * as the file at its place.
 *
 * @param db - The intake database.
 * @param copies - The copies.
 * @returns The others of each, sorted; a copy whose files are gone is absent.
 */
async function sameCopies(
  db: D1Database,
  copies: readonly string[],
): Promise<Map<string, string[]>> {
  const { results } = await db
    .prepare(
      `${alikeFiles(copies.length)}
       SELECT mine, o.copy AS copy FROM alike AS a
         JOIN content_files AS o ON o.digest = a.digest AND o.part = a.part AND o.parts = a.parts
        GROUP BY mine, o.copy HAVING COUNT(DISTINCT o.part) = MAX(o.parts)
        ORDER BY mine, o.copy`,
    )
    .bind(...copies)
    .all<{ mine: string; copy: string }>();
  const out = new Map<string, string[]>();
  for (const { mine, copy } of results) out.set(mine, [...(out.get(mine) ?? []), copy]);
  return out;
}

/**
 * The rows that lead to a published copy: from each of its files, and from
 * each file that was compared with one of them and is the same recording.
 *
 * @param db - The intake database.
 * @param copy - The copy the vectors are under.
 * @returns The rows.
 */
async function rowsOf(db: D1Database, copy: string): Promise<ContentFileRow[]> {
  const { results } = await db
    .prepare(`${alikeFiles(1)} SELECT DISTINCT part, parts, digest FROM alike`)
    .bind(copy)
    .all<{ part: number; parts: number; digest: string }>();
  return results.map(({ part, parts, digest }) => ({ file: fileKey(digest), part, parts, copy }));
}

/**
 * Shard of a key.
 *
 * @param key - 32 hex digits.
 * @returns Its first byte.
 */
function shardOf(key: string): number {
  return Number.parseInt(key.slice(0, 2), 16);
}

/**
 * The statements that publish one recording, in one batch, so a shard's
 * version always covers its rows.
 *
 * @param db - The intake database.
 * @param copy - The copy its vectors are under.
 * @param vectors - The vectors that changed, by space.
 * @param rows - Its files' rows that are new.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns The bound statements.
 */
function publishStatements(
  db: D1Database,
  copy: string,
  vectors: ReadonlyMap<string, Heard>,
  rows: readonly ContentFileRow[],
  now: number,
): D1PreparedStatement[] {
  const behind = `ON CONFLICT (part, shard) DO UPDATE SET version = version + 1,
         behind_at = CASE WHEN version > written THEN behind_at ELSE excluded.behind_at END`;
  const filesBehind = `INSERT INTO content_shards (part, shard, version, written, behind_at)
       SELECT DISTINCT '${FILES_SET}', shard, 1, 0, ? FROM content_rows WHERE copy = ? ${behind}`;
  const shard = shardOf(copy);
  return [
    ...[...vectors].flatMap(([space, { vector, sampled }]) => [
      db
        .prepare(
          `INSERT OR REPLACE INTO content_published (space, shard, copy, vector, sampled)
           VALUES (?, ?, ?, ?, ?)`,
        )
        .bind(space, shard, copy, vector, Number(sampled)),
      db
        .prepare(
          `INSERT INTO content_shards (part, shard, version, written, behind_at)
           VALUES (?, ?, 1, 0, ?) ${behind}`,
        )
        .bind(space, shard, now),
    ]),
    ...(rows.length === 0
      ? []
      : [
          db
            .prepare(
              `INSERT OR IGNORE INTO content_rows (shard, file, part, parts, copy)
               SELECT value ->> 0, value ->> 1, value ->> 2, value ->> 3, ?1 FROM json_each(?2)`,
            )
            .bind(
              copy,
              JSON.stringify(
                rows.map(({ file, part, parts }) => [shardOf(file), file, part, parts]),
              ),
            ),
          db.prepare(filesBehind).bind(now, copy),
        ]),
  ];
}

/** The published vectors of some copies, by copy and space. */
type PublishedCopies = Map<string, Map<string, Published>>;

/**
 * Reads what is published under some copies.
 *
 * @param db - The intake database.
 * @param copies - The copies.
 * @returns Their vectors; a copy with none is absent.
 */
async function publishedOf(db: D1Database, copies: readonly string[]): Promise<PublishedCopies> {
  const out: PublishedCopies = new Map();
  for (const run of runs(copies)) {
    const { results } = await db
      .prepare(
        `SELECT copy, space, vector, sampled FROM content_published
          WHERE copy IN (${marks(run.length)})`,
      )
      .bind(...run)
      .all<{ copy: string; space: string; vector: readonly number[]; sampled: number }>();
    for (const { copy, space, vector, sampled } of results) {
      const spaces = out.get(copy) ?? new Map<string, Published>();
      out.set(copy, spaces.set(space, { vector: Int8Array.from(vector), sampled: sampled === 1 }));
    }
  }
  return out;
}

/**
 * Reads what libraries heard in some copies.
 *
 * @param db - The intake database.
 * @param copies - The copies.
 * @returns Their vectors with the space of each; a copy with none is absent.
 */
async function heardIn(
  db: D1Database,
  copies: readonly string[],
): Promise<Map<string, (Heard & { space: string })[]>> {
  const out = new Map<string, (Heard & { space: string })[]>();
  for (const run of runs(copies)) {
    const { results } = await db
      .prepare(
        `SELECT copy, key_id, space, vector, sampled, covered_ms FROM content_vectors
          WHERE copy IN (${marks(run.length)}) ORDER BY copy, key_id, space`,
      )
      .bind(...run)
      .all<{
        copy: string;
        key_id: string;
        space: string;
        vector: readonly number[];
        sampled: number;
        covered_ms: number;
      }>();
    for (const row of results) {
      const list = out.get(row.copy) ?? [];
      out.set(row.copy, list);
      list.push({
        keyId: row.key_id,
        space: row.space,
        vector: Int8Array.from(row.vector),
        sampled: row.sampled === 1,
        coveredMs: row.covered_ms,
      });
    }
  }
  return out;
}

/**
 * Keeps one vector a library, its best, of the libraries that count most.
 * A library with many copies of one recording has one voice.
 *
 * @param heard - Vectors of one recording in one space.
 * @param weight - A key's weight, from 0 to 1.
 * @returns At most MAX_VOICES of them.
 */
function voices(heard: readonly Heard[], weight: (keyId: string) => number): Heard[] {
  const best = new Map<string, Heard>();
  for (const of of heard) {
    const other = best.get(of.keyId);
    if (
      other === undefined ||
      (Number(of.sampled) - Number(other.sampled) || other.coveredMs - of.coveredMs) < 0
    )
      best.set(of.keyId, of);
  }
  return [...best.values()].sort((a, b) => weight(b.keyId) - weight(a.keyId)).slice(0, MAX_VOICES);
}

/**
 * Weighs one page of copies, publishes what changed into D1 and settles
 * their places in the queue.
 *
 * @param deps - What the run works with.
 * @param page - The copies.
 * @returns How many published copies changed.
 */
async function weighPage({ db, now }: ContentFoldDeps, page: readonly Queued[]): Promise<number> {
  const today = dayOf(now);
  const near = await sameCopies(
    db,
    page.map(({ copy }) => copy),
  );
  const published = await publishedOf(db, [...new Set([...near.values()].flat())]);
  // A copy's vectors speak for the published copies it is the same as, too,
  // so those are weighed with it, each by what is the same as itself.
  const homes = [...published.keys()].filter((copy) => !near.has(copy));
  for (const run of runs(homes))
    for (const [copy, others] of await sameCopies(db, run)) near.set(copy, others);
  const heard = await heardIn(db, [...new Set([...near.values()].flat())]);
  const trust = new Map<string, number>();
  const weights = await keyWeights(
    db,
    new Set([...heard.values()].flat().map(({ keyId }) => keyId)),
    today,
    trust,
  );
  const weight = (key: string): number => weights.get(key) ?? 0;

  let moved = 0;
  /**
   * Weighs what was heard in one copy and those the same as it, and
   * publishes what changed under it.
   *
   * @param home - The copy.
   * @returns Whether vectors only wait for their libraries' weights.
   */
  const weigh = async (home: string): Promise<boolean> => {
    const held = published.get(home) ?? new Map<string, Published>();
    // A key whose prints lost it all its weight is not one of the two.
    const counted = (near.get(home) ?? [])
      .flatMap((copy) => heard.get(copy) ?? [])
      .filter(({ keyId }) => trust.get(keyId) !== 0);
    let waiting = false;
    const changed = new Map<string, Heard>();
    for (const space of new Set(counted.map((of) => of.space))) {
      const mine = counted.filter((of) => of.space === space);
      const found = weighVectors(voices(mine, weight), weight);
      waiting ||= found.waiting;
      const { best } = found;
      const before = held.get(space);
      // A vector that still agrees stays, unless it was of samples and the
      // new one is of the whole book: a file is not written for a hair.
      if (
        best !== undefined &&
        (before === undefined ||
          likeness(before.vector, best.vector) < MIN_LIKENESS ||
          (before.sampled && !best.sampled))
      )
        changed.set(space, best);
    }
    if (changed.size === 0 && held.size === 0) return waiting;
    const { results: before } = await db
      .prepare("SELECT file, part FROM content_rows WHERE copy = ?")
      .bind(home)
      .all<{ file: string; part: number }>();
    const known = new Set(before.map(({ file, part }) => `${file} ${part}`));
    // Two prints found the same stay the same, so rows are only added.
    const rows = (await rowsOf(db, home)).filter(({ file, part }) => !known.has(`${file} ${part}`));
    if (changed.size > 0 || rows.length > 0) {
      moved++;
      await db.batch(publishStatements(db, home, changed, rows, now));
      // The page's next copy may be the same as this one.
      published.set(home, new Map([...held, ...changed]));
    }
    return waiting;
  };

  const settle: D1PreparedStatement[] = [];
  const weighed = new Map<string, boolean>();
  for (const { copy, version, queued_day } of page) {
    const live = (near.get(copy) ?? []).filter((other) => published.has(other));
    let waiting = false;
    for (const home of live.length > 0 ? live : [copy]) {
      const waits = weighed.get(home) ?? (await weigh(home));
      weighed.set(home, waits);
      waiting ||= waits;
    }
    settle.push(
      waiting && today - queued_day <= QUEUE_DAYS
        ? db
            .prepare("UPDATE content_queue SET due_day = ? WHERE copy = ? AND version = ?")
            .bind(today + 1, copy, version)
        : db
            .prepare("DELETE FROM content_queue WHERE copy = ? AND version = ?")
            .bind(copy, version),
    );
  }
  // The queue is settled last, so a run that dies before that weighs the
  // page again.
  for (const batch of runs(settle, BATCH)) await db.batch(batch);
  return moved;
}

/**
 * Reads the manifest of the content vectors, uncached.
 *
 * @param bucket - The catalog bucket.
 * @returns The manifest; an empty one when there is none.
 * @throws Error when the stored manifest is malformed, so a run never
 *   replaces a manifest it cannot read with an empty one.
 */
export async function readContentManifest(bucket: CatalogBucket): Promise<ContentManifest> {
  const bytes = await bucket.get(CONTENT_MANIFEST_KEY);
  if (bytes === undefined) return NO_CONTENT;
  let manifest: ContentManifest | undefined;
  try {
    manifest = parseContentManifest(JSON.parse(new TextDecoder().decode(bytes)));
  } catch {
    manifest = undefined;
  }
  if (manifest === undefined) throw new Error("the content manifest is malformed");
  return manifest;
}

/**
 * Writes one shard's file from its rows.
 *
 * @param db - The intake database.
 * @param set - The set.
 * @param shard - The shard.
 * @returns The file's bytes, or undefined when it has no rows or the
 *   catalog no longer takes vectors of its space.
 */
async function shardFile(
  db: D1Database,
  set: string,
  shard: number,
): Promise<Uint8Array | undefined> {
  if (set === FILES_SET) {
    const { results } = await db
      .prepare(
        "SELECT file, part, parts, copy FROM content_rows WHERE shard = ? ORDER BY file, part, copy",
      )
      .bind(shard)
      .all<ContentFileRow>();
    return results.length === 0 ? undefined : new Uint8Array(writeContentFile(results));
  }
  const space = CONTENT_SPACES.find((s) => spaceName(s) === set);
  const { results } = await db
    .prepare(
      "SELECT copy, vector FROM content_published WHERE space = ? AND shard = ? ORDER BY copy",
    )
    .bind(set, shard)
    .all<{ copy: string; vector: readonly number[] }>();
  if (space === undefined || results.length === 0) return undefined;
  const rows = results.map(({ copy, vector }) => {
    const bytes = Int8Array.from(vector);
    // Read back at length 1, as the library's own vectors are.
    const length = Math.sqrt(bytes.reduce((sum, v) => sum + v * v, 0));
    return { key: copy, vector: bytes, scale: Math.fround(1 / length) };
  });
  return new Uint8Array(writeVectorFile(rows, space.dims));
}

/** A shard whose file is behind its rows. */
interface Behind {
  /** The set. */
  readonly part: string;
  /** The shard. */
  readonly shard: number;
  /** Its rows' version when read. */
  readonly version: number;
}

/**
 * Writes the files that are behind their rows and names them in the
 * manifest, and deletes files replaced RETIRE_SECONDS ago or more.
 *
 * @param deps - What the run works with.
 * @returns How many files were written, or undefined when the lease was lost.
 */
async function writeFiles({
  db,
  bucket,
  now,
  lease,
}: ContentFoldDeps): Promise<number | undefined> {
  const before = await readContentManifest(bucket);
  const old = before.retired.filter((file) => now - file.at >= RETIRE_SECONDS);
  const retired: RetiredFile[] = before.retired.filter((file) => now - file.at < RETIRE_SECONDS);
  const { results: behind } = await db
    .prepare(
      // The longest behind first, and vectors before the files that lead
      // to them.
      `SELECT part, shard, version FROM content_shards WHERE version > written
        ORDER BY behind_at, part = '${FILES_SET}', part, shard LIMIT ?`,
    )
    .bind(Math.min(MAX_CONTENT_FILES, MAX_RETIRED_FILES - retired.length))
    .all<Behind>();
  if (behind.length === 0 && old.length === 0) return 0;
  const sets = new Map(
    Object.entries(before.sets).map(([set, files]) => [
      set,
      new Map(files.map((file) => [file.first, file])),
    ]),
  );
  let files = 0;
  for (const { part, shard } of behind) {
    const bytes = await shardFile(db, part, shard);
    const name = shardName(shard);
    const set = sets.get(part) ?? new Map<string, NameFile>();
    sets.set(part, set);
    const replaced = set.get(name);
    if (replaced !== undefined) retired.push({ path: replaced.path, at: now });
    set.delete(name);
    if (bytes === undefined) continue;
    const path = contentFilePath(part, shard, before.sequence);
    await bucket.put(path, bytes);
    files++;
    set.set(name, { path, first: name, size: bytes.length });
  }
  if (old.length > 0) await bucket.delete(old.map((file) => file.path));
  // The manifest is replaced only while the lease still holds.
  if (!(await lease())) return undefined;
  await bucket.put(
    CONTENT_MANIFEST_KEY,
    contentManifestBytes({
      sequence: before.sequence + 1,
      sets: Object.fromEntries(
        [...sets]
          .filter(([, set]) => set.size > 0)
          .sort(([a], [b]) => (a < b ? -1 : 1))
          .map(([part, set]) => [
            part,
            [...set.values()].sort((a, b) => (a.first < b.first ? -1 : 1)),
          ]),
      ),
      retired,
    }),
  );
  for (const run of runs(behind, BATCH))
    await db.batch(
      run.map(({ part, shard, version }) =>
        db
          .prepare("UPDATE content_shards SET written = ? WHERE part = ? AND shard = ?")
          .bind(version, part, shard),
      ),
    );
  return files;
}

/**
 * Drops the vectors no library has stated for CONTENT_DAYS, and the files
 * of copies nothing is kept of any more.
 *
 * @param db - The intake database.
 * @param today - The current day.
 */
async function dropLapsed(db: D1Database, today: number): Promise<void> {
  const { meta } = await db
    .prepare("DELETE FROM content_vectors WHERE stated_day < ?")
    .bind(today - CONTENT_DAYS)
    .run();
  if (meta.changes > 0)
    await db
      .prepare(
        `DELETE FROM content_files WHERE NOT EXISTS
           (SELECT 1 FROM content_vectors AS v WHERE v.copy = content_files.copy)
         AND NOT EXISTS
           (SELECT 1 FROM content_published AS p WHERE p.copy = content_files.copy)`,
      )
      .run();
}

/**
 * Runs the fold once.
 *
 * @param deps - What the run works with.
 * @returns What it did.
 * @throws Error when the stored manifest is malformed, or a read or write fails.
 */
export async function foldContent(deps: ContentFoldDeps): Promise<ContentFoldResult> {
  const { db, now, lease } = deps;
  if (!(await lease())) return { weighed: 0, published: 0, files: 0, stopped: "busy" };
  const today = dayOf(now);
  await dropLapsed(db, today);
  let weighed = 0;
  let published = 0;
  for (let pages = 0; pages < MAX_CONTENT_PAGES; pages++) {
    const { results } = await db
      .prepare(
        `SELECT copy, version, queued_day FROM content_queue
          WHERE due_day <= ? ORDER BY due_day, copy LIMIT ?`,
      )
      .bind(today, CONTENT_PAGE)
      .all<Queued>();
    if (results.length === 0) break;
    published += await weighPage(deps, results);
    weighed += results.length;
  }
  const files = await writeFiles(deps);
  return files === undefined
    ? { weighed, published, files: 0, stopped: "busy" }
    : { weighed, published, files };
}
