// The fold: moves vested prints from the intake into the published
// fingerprint set (docs/adr/global-catalog.md#fingerprint-files).
//
// A run reads the subjects the intake queued as it recorded witnesses,
// decides which of their prints are vested (intake.ts standing), and
// publishes the ones no layer lists yet as one new layer: the prints
// themselves, a file listing them, and the postings of every print whose
// hashes no earlier layer indexed. Then it names the layer in the manifest
// and only then records the pairs as folded, so a run that dies midway
// publishes them again rather than losing them.
//
// Runs must not overlap, and the bucket cannot refuse a second writer of
// the manifest, so a run holds a lease (claims.ts) from start to finish.

import type { CatalogBucket } from "./bucket.ts";
import {
  DIGEST_BYTES,
  FINGERPRINT_MANIFEST_KEY,
  MAX_LAYERS,
  MAX_ROW_SUBJECTS,
  MAX_SHARD_BITS,
  MIN_SHARD_BITS,
  SILENCE_HASH,
  digestBytes,
  fingerprintManifestBytes,
  hashRest,
  hashShard,
  layerName,
  parseFingerprintManifest,
  postingsPath,
  printPath,
  printsPath,
  writePostingsFile,
  writePrintsFile,
  type FingerprintManifest,
  type Layer,
  type PrintRow,
} from "./fingerprint-files.ts";
import { compareBytes } from "./identifiers.ts";
import {
  ASK_SECONDS,
  RAMP_DAYS,
  dayOf,
  inboxKey,
  keyTrust,
  keyWeight,
  marks,
  runs,
  standing,
  type Witness,
} from "./intake.ts";
import { parsePrint } from "./prints.ts";
import { base64Url } from "./session.ts";

/**
 * Most hashes one run indexes: what fits a Worker's memory as postings,
 * about 100 hours of audio. A single longer print is still indexed, alone.
 */
export const MAX_FOLD_HASHES = 3_000_000;

/** Subjects one page of the walk examines. */
export const FOLD_PAGE = 900;

/** Most pages one run examines. */
export const MAX_FOLD_PAGES = 20;

/** Most print and subject pairs one run publishes. */
export const MAX_FOLD_PAIRS = 20_000;

/** Postings a layer aims to put in each shard: a footer of about 64 row groups. */
export const TARGET_SHARD_ROWS = 262_144;

/** Seconds a run may hold the fold's lease: a scheduled run's longest life. */
export const FOLD_LEASE_SECONDS = 900;

/** Name of the fold's lease. */
export const FOLD_LEASE = "leases/fingerprint-fold";

/**
 * Days a subject with a print that has not vested stays queued after its
 * last witness: twice the ramp, so two keys new that day have long had
 * their full weight.
 */
export const QUEUE_DAYS = 2 * RAMP_DAYS;

/** Queue places one statement settles, two values each. */
const QUEUE_PER_STATEMENT = 40;

/** Marks one DELETE of stale marks names, two values each. */
const STALE_PER_DELETE = 40;

/** Rows one INSERT of folded pairs carries, three values each. */
const FOLDED_PER_INSERT = 30;

/** Marks one INSERT carries, four values each. */
const MARKS_PER_INSERT = 20;

/** Statements one database batch carries. */
const BATCH = 50;

/** What a fold run needs. */
export interface FoldDeps {
  /** The intake database. */
  readonly db: D1Database;
  /** The catalog bucket. */
  readonly bucket: CatalogBucket;
  /** Current time, whole seconds since the Unix epoch. */
  readonly now: number;
  /**
   * Takes or renews the fold's lease for this run.
   *
   * @returns False when another run holds it.
   */
  readonly lease: () => Promise<boolean>;
}

/** Why a run published nothing. */
export type FoldStop = "busy" | "full" | "nothing";

/** What a run did. */
export interface FoldResult {
  /** Lapsed asks removed. */
  readonly swept: number;
  /** The layer published, when one was. */
  readonly layer?: string;
  /** Prints the layer lists. */
  readonly prints: number;
  /** Print and subject pairs the layer published. */
  readonly pairs: number;
  /** Postings the layer indexed. */
  readonly postings: number;
  /**
   * Why nothing was published: another run holds the lease, the manifest
   * has MAX_LAYERS layers, or no print newly vested.
   */
  readonly stopped?: FoldStop;
}

/**
 * Reads the fingerprint manifest, uncached.
 *
 * @param bucket - The catalog bucket.
 * @returns The manifest; one with no layers when there is none.
 * @throws Error when the stored manifest is malformed, so a run never
 *   replaces a manifest it cannot read with an empty one.
 */
export async function readFingerprintManifest(bucket: CatalogBucket): Promise<FingerprintManifest> {
  const bytes = await bucket.get(FINGERPRINT_MANIFEST_KEY);
  if (bytes === undefined) return { sequence: 0, layers: [], merges: [], retired: [] };
  let manifest: FingerprintManifest | undefined;
  try {
    manifest = parseFingerprintManifest(JSON.parse(new TextDecoder().decode(bytes)));
  } catch {
    manifest = undefined;
  }
  if (manifest === undefined) throw new Error("the fingerprint manifest is malformed");
  return manifest;
}

/**
 * Removes asks that lapsed more than an hour ago, with their subjects. An
 * ask's own key removes it when it next offers; this is for keys that
 * never return.
 *
 * @param db - The intake database.
 * @param now - Current time in seconds.
 * @returns How many asks were removed.
 */
async function sweepAsks(db: D1Database, now: number): Promise<number> {
  const before = now - ASK_SECONDS;
  const [, asks] = await db.batch([
    db
      .prepare(
        `DELETE FROM fingerprint_ask_subjects WHERE EXISTS
           (SELECT 1 FROM fingerprint_asks a
             WHERE a.key_id = fingerprint_ask_subjects.key_id
               AND a.digest = fingerprint_ask_subjects.digest AND a.expires_at <= ?1)`,
      )
      .bind(before),
    db.prepare("DELETE FROM fingerprint_asks WHERE expires_at <= ?").bind(before),
  ]);
  return asks?.meta.changes ?? 0;
}

/** What a run does with a subject's place in the queue once it is done. */
type Outcome =
  /** Nothing more can vest until a new witness queues the subject again. */
  | "drop"
  /**
   * A print waits on its keys' weights or on a verdict, or its bytes could
   * not be read: look again tomorrow.
   */
  | "tomorrow"
  /** A vested print did not fit this run: stay due. */
  | "keep";

/** One queued subject as a run read it. */
interface Queued {
  /** The subject. */
  readonly subject: string;
  /** The row's version when read; a witness recorded since has raised it. */
  readonly version: number;
  /** The day the subject was last queued by a witness. */
  readonly queued_day: number;
  /** The day the subject is due. */
  readonly due_day: number;
}

/** Prints found vested and not yet published, with what the fold needs of each. */
interface Found {
  /** The subjects each print newly vested for, by digest. */
  readonly subjects: Map<string, string[]>;
  /** Hashes in each of those prints, by digest. */
  readonly sizes: Map<string, number>;
  /** Digests of the prints the run will index: those no earlier layer indexed. */
  readonly index: Set<string>;
  /** What to do with each examined subject's place in the queue. */
  readonly outcomes: Map<string, { readonly version: number; outcome: Outcome }>;
  /**
   * For each subject weighed, the keys it upheld (false) and contradicted
   * (true), which replace the subject's marks.
   */
  readonly marks: Map<string, Map<string, boolean>>;
  /** The share of its weight each key keeps, read once a run. */
  readonly trust: Map<string, number>;
  /** Pairs found so far. */
  pairs: number;
  /** Hashes of the prints in `index`. */
  hashes: number;
}

/**
 * Examines one page of queued subjects: adds their newly vested prints and
 * decides each subject's place in the queue.
 *
 * @param db - The intake database.
 * @param page - The page's subjects.
 * @param today - The current day.
 * @param found - What the run has found, added to in place.
 */
async function examine(
  db: D1Database,
  page: readonly Queued[],
  today: number,
  found: Found,
): Promise<void> {
  const subjects = page.map((row) => row.subject);
  const witnesses = new Map<string, Witness[]>();
  const folded = new Set<string>();
  for (const run of runs(subjects)) {
    const [seen, done] = await db.batch<{ subject: string; digest: string; key_id?: string }>([
      db
        .prepare(
          `SELECT subject, digest, key_id FROM fingerprint_witnesses WHERE subject IN (${marks(run.length)})`,
        )
        .bind(...run),
      db
        .prepare(
          `SELECT subject, digest FROM fingerprint_folded WHERE subject IN (${marks(run.length)})`,
        )
        .bind(...run),
    ]);
    for (const row of seen?.results ?? []) {
      let list = witnesses.get(row.subject);
      if (list === undefined) witnesses.set(row.subject, (list = []));
      list.push({ digest: row.digest, keyId: row.key_id ?? "" });
    }
    for (const row of done?.results ?? []) folded.add(`${row.subject}\n${row.digest}`);
  }

  // Only a subject two keys have witnessed can hold a vested print.
  const contested = page.filter(
    ({ subject }) => new Set((witnesses.get(subject) ?? []).map((w) => w.keyId)).size >= 2,
  );
  for (const { subject, version } of page)
    found.outcomes.set(subject, { version, outcome: "drop" });
  if (contested.length === 0) return;

  // Weights of every key that witnessed one of them.
  const keys = new Set<string>();
  for (const { subject } of contested)
    for (const { keyId } of witnesses.get(subject) ?? []) keys.add(keyId);
  const weights = new Map<string, number>();
  // What each key keeps of its weight, by how often it was contradicted.
  for (const run of runs([...keys].filter((key) => !found.trust.has(key)))) {
    const { results } = await db
      .prepare(
        // An edition with one part upheld and another contradicted is one
        // edition, and a contradicted one.
        `SELECT key_id, COUNT(DISTINCT edition) AS editions,
                COUNT(DISTINCT CASE WHEN contradicted = 1 THEN edition END) AS against
           FROM fingerprint_key_marks WHERE key_id IN (${marks(run.length)})
          GROUP BY key_id`,
      )
      .bind(...run)
      .all<{ key_id: string; editions: number; against: number }>();
    for (const key of run) found.trust.set(key, 1);
    for (const row of results)
      found.trust.set(row.key_id, keyTrust(row.editions - row.against, row.against));
  }
  for (const run of runs([...keys])) {
    const { results } = await db
      .prepare(
        `SELECT key_id, registered_day FROM contributor_keys WHERE key_id IN (${marks(run.length)})`,
      )
      .bind(...run)
      .all<{ key_id: string; registered_day: number }>();
    for (const row of results)
      weights.set(row.key_id, keyWeight(row.registered_day, today, found.trust.get(row.key_id)));
  }

  // Verdicts between the prints of subjects that hold more than one.
  const compared = new Set<string>();
  for (const { subject } of contested) {
    const list = witnesses.get(subject) ?? [];
    if (new Set(list.map((w) => w.digest)).size > 1) for (const w of list) compared.add(w.digest);
  }
  const same = new Set<string>();
  for (const run of runs([...compared])) {
    const { results } = await db
      .prepare(
        `SELECT low, high FROM fingerprint_comparisons WHERE same = 1 AND low IN (${marks(run.length)})`,
      )
      .bind(...run)
      .all<{ low: string; high: string }>();
    for (const row of results) same.add(`${row.low}\n${row.high}`);
  }
  const isSame = (a: string, b: string): boolean => same.has(a < b ? `${a}\n${b}` : `${b}\n${a}`);

  // Each subject's vested prints, and those of them no layer lists yet.
  const vested = new Map<string, Set<string>>();
  const fresh = new Set<string>();
  for (const { subject } of contested) {
    const groups = standing(
      witnesses.get(subject) ?? [],
      isSame,
      (k) => weights.get(k) ?? 0,
      (k) => found.trust.get(k) === 0,
    );
    const digests = new Set(groups.vested.flat());
    vested.set(subject, digests);
    found.marks.set(
      subject,
      new Map([
        ...groups.upheld.map((key): [string, boolean] => [key, false]),
        ...groups.contradicted.map((key): [string, boolean] => [key, true]),
      ]),
    );
    for (const digest of digests) if (!folded.has(`${subject}\n${digest}`)) fresh.add(digest);
  }

  // How long each print is, and whether an earlier layer indexed it.
  const sizes = new Map<string, number>();
  const indexed = new Set<string>();
  for (const run of runs([...fresh])) {
    const [prints, done] = await db.batch<{ digest: string; hashes?: number }>([
      db
        .prepare(
          `SELECT digest, hashes FROM fingerprint_prints WHERE digest IN (${marks(run.length)})`,
        )
        .bind(...run),
      db
        .prepare(
          `SELECT DISTINCT digest FROM fingerprint_folded WHERE digest IN (${marks(run.length)})`,
        )
        .bind(...run),
    ]);
    for (const row of prints?.results ?? []) sizes.set(row.digest, row.hashes ?? 0);
    for (const row of done?.results ?? []) indexed.add(row.digest);
  }

  /**
   * Takes a pair into the run's layer, if the run has room for it.
   *
   * @param subject - The subject.
   * @param digest - The print vested for it.
   * @returns False when the pair must wait for a later run.
   */
  const take = (subject: string, digest: string): boolean => {
    const size = sizes.get(digest);
    if (size === undefined || found.pairs >= MAX_FOLD_PAIRS) return false;
    let list = found.subjects.get(digest);
    if (list === undefined) {
      // A print that does not fit this run's memory waits for a later one.
      if (!indexed.has(digest)) {
        if (found.hashes > 0 && found.hashes + size > MAX_FOLD_HASHES) return false;
        found.index.add(digest);
        found.hashes += size;
      }
      found.sizes.set(digest, size);
      found.subjects.set(digest, (list = []));
    }
    if (list.length >= MAX_ROW_SUBJECTS) return false;
    list.push(subject);
    found.pairs++;
    return true;
  };

  for (const { subject, queued_day } of contested) {
    const entry = found.outcomes.get(subject);
    const digests = vested.get(subject) ?? new Set<string>();
    if (entry === undefined) continue;
    let waiting = false;
    for (const digest of digests)
      if (!folded.has(`${subject}\n${digest}`) && !take(subject, digest)) waiting = true;
    if (waiting) entry.outcome = "keep";
    // A print not vested may yet vest as its keys age or a verdict lands,
    // but not for ever: a subject nobody witnessed again in QUEUE_DAYS goes.
    else if (
      (witnesses.get(subject) ?? []).some((w) => !digests.has(w.digest)) &&
      today - queued_day <= QUEUE_DAYS
    )
      entry.outcome = "tomorrow";
  }
}

/**
 * Reads the queued subjects that are due, a page at a time, until the
 * queue or the run's bounds end.
 *
 * @param db - The intake database.
 * @param today - The current day.
 * @returns What was found, and what to do with each subject examined.
 */
async function walk(db: D1Database, today: number): Promise<Found> {
  const found: Found = {
    subjects: new Map(),
    sizes: new Map(),
    index: new Set(),
    outcomes: new Map(),
    marks: new Map(),
    trust: new Map(),
    pairs: 0,
    hashes: 0,
  };
  let after: readonly [number, string] = [-1, ""];
  for (let page = 0; page < MAX_FOLD_PAGES; page++) {
    const { results } = await db
      .prepare(
        `SELECT subject, version, queued_day, due_day FROM fold_queue
          WHERE due_day <= ?1 AND (due_day, subject) > (?2, ?3)
          ORDER BY due_day, subject LIMIT ?4`,
      )
      .bind(today, after[0], after[1], FOLD_PAGE)
      .all<Queued>();
    if (results.length > 0) await examine(db, results, today, found);
    const last = results.at(-1);
    if (last === undefined || results.length < FOLD_PAGE) break;
    after = [last.due_day, last.subject];
    if (found.pairs >= MAX_FOLD_PAIRS || found.hashes >= MAX_FOLD_HASHES) break;
  }
  return found;
}

/**
 * Shard bits for a layer with some number of postings.
 *
 * @param postings - How many postings the layer holds.
 * @returns The fewest bits that leave about TARGET_SHARD_ROWS a shard,
 *   from MIN_SHARD_BITS to MAX_SHARD_BITS.
 */
export function shardBits(postings: number): number {
  let bits = MIN_SHARD_BITS;
  while (bits < MAX_SHARD_BITS && postings / 2 ** bits > TARGET_SHARD_ROWS) bits++;
  return bits;
}

/**
 * Writes a layer's postings files.
 *
 * @param bucket - The catalog bucket.
 * @param layer - The layer's name.
 * @param prints - Each indexed print's row number and hashes.
 * @returns The layer's shard bits, each shard file's size and the number
 *   of postings written.
 */
async function writePostings(
  bucket: CatalogBucket,
  layer: string,
  prints: readonly { readonly row: number; readonly hashes: Uint32Array }[],
): Promise<{ bits: number; shards: number[]; postings: number }> {
  let total = 0;
  for (const { hashes } of prints) for (const hash of hashes) if (hash !== SILENCE_HASH) total++;
  // A hash and where it is, in one number that sorts by hash and then by
  // place: the hash above a counter that rises with print and position.
  const keys = new BigUint64Array(total);
  const row = new Int32Array(total);
  const position = new Int32Array(total);
  let n = 0;
  for (const print of prints) {
    for (const [at, hash] of print.hashes.entries()) {
      if (hash === SILENCE_HASH) continue;
      keys[n] = (BigInt(hash) << 32n) | BigInt(n);
      row[n] = print.row;
      position[n] = at;
      n++;
    }
  }
  keys.sort();
  const bits = shardBits(total);
  const shards = Array.from({ length: 1 << bits }, () => 0);
  let from = 0;
  while (from < total) {
    const shard = hashShard(Number((keys[from] ?? 0n) >> 32n), bits);
    let to = from;
    while (to < total && hashShard(Number((keys[to] ?? 0n) >> 32n), bits) === shard) to++;
    const rest = new Int32Array(to - from);
    const print = new Int32Array(to - from);
    const place = new Int32Array(to - from);
    for (let i = from; i < to; i++) {
      const key = keys[i] ?? 0n;
      const source = Number(key & 0xffffffffn);
      rest[i - from] = hashRest(Number(key >> 32n), bits);
      print[i - from] = row[source] ?? 0;
      place[i - from] = position[source] ?? 0;
    }
    const bytes = new Uint8Array(writePostingsFile(rest, print, place));
    await bucket.put(postingsPath(layer, shard), bytes);
    shards[shard] = bytes.length;
    from = to;
  }
  return { bits, shards, postings: total };
}

/**
 * Records pairs as folded and settles the examined subjects' places in the
 * queue. A place is changed only at the version the run read, so a
 * subject a witness queued again meanwhile stays due.
 *
 * @param db - The intake database.
 * @param layer - The layer that lists the pairs; undefined when none was published.
 * @param pairs - Subject and digest of each pair published.
 * @param found - The run's outcomes.
 * @param today - The current day.
 */
async function record(
  db: D1Database,
  layer: string | undefined,
  pairs: readonly (readonly [string, string])[],
  found: Found,
  today: number,
): Promise<void> {
  const statements: D1PreparedStatement[] = [];
  if (layer !== undefined) {
    for (let i = 0; i < pairs.length; i += FOLDED_PER_INSERT) {
      const run = pairs.slice(i, i + FOLDED_PER_INSERT);
      statements.push(
        db
          .prepare(
            `INSERT OR IGNORE INTO fingerprint_folded (subject, digest, layer) VALUES ${run.map(() => "(?, ?, ?)").join(", ")}`,
          )
          .bind(...run.flatMap(([subject, digest]) => [subject, digest, layer])),
      );
    }
  }
  // Each weighed subject's marks become what this run found, before its
  // place in the queue is settled: a run that dies between the two weighs
  // the subject again. The new marks are written over the old ones first
  // and only then are the marks of keys the run no longer marks removed,
  // so whichever batch a run dies after, no subject is left without the
  // marks it had: a key's contradictions are never forgotten halfway.
  const stale: string[][] = [];
  for (const run of runs([...found.marks.keys()])) {
    const { results } = await db
      .prepare(
        `SELECT subject, key_id FROM fingerprint_key_marks WHERE subject IN (${marks(run.length)})`,
      )
      .bind(...run)
      .all<{ subject: string; key_id: string }>();
    for (const row of results)
      if (found.marks.get(row.subject)?.has(row.key_id) !== true)
        stale.push([row.subject, row.key_id]);
  }
  const marked = [...found.marks].flatMap(([subject, keys]) =>
    [...keys].map(([key, contradicted]) => [
      subject,
      key,
      subject.slice(0, subject.lastIndexOf("#")),
      contradicted ? 1 : 0,
    ]),
  );
  for (const run of runs(marked, MARKS_PER_INSERT))
    statements.push(
      db
        .prepare(
          `INSERT OR REPLACE INTO fingerprint_key_marks (subject, key_id, edition, contradicted) VALUES ${run.map(() => "(?, ?, ?, ?)").join(", ")}`,
        )
        .bind(...run.flat()),
    );
  for (const run of runs(stale, STALE_PER_DELETE))
    statements.push(
      db
        .prepare(
          `DELETE FROM fingerprint_key_marks WHERE (subject, key_id) IN (VALUES ${run.map(() => "(?, ?)").join(", ")})`,
        )
        .bind(...run.flat()),
    );
  const places = (outcome: Outcome): (string | number)[][] =>
    [...found.outcomes]
      .filter(([, entry]) => entry.outcome === outcome)
      .map(([subject, entry]) => [subject, entry.version]);
  const rows = (run: readonly unknown[]): string => run.map(() => "(?, ?)").join(", ");
  for (const run of runs(places("drop"), QUEUE_PER_STATEMENT))
    statements.push(
      db
        .prepare(`DELETE FROM fold_queue WHERE (subject, version) IN (VALUES ${rows(run)})`)
        .bind(...run.flat()),
    );
  for (const run of runs(places("tomorrow"), QUEUE_PER_STATEMENT))
    statements.push(
      db
        .prepare(
          `UPDATE fold_queue SET due_day = ? WHERE (subject, version) IN (VALUES ${rows(run)})`,
        )
        .bind(today + 1, ...run.flat()),
    );
  for (let i = 0; i < statements.length; i += BATCH) await db.batch(statements.slice(i, i + BATCH));
}

/**
 * Runs the fold once.
 *
 * @param deps - The database, the bucket, the clock and the lease.
 * @returns What the run did.
 * @throws Error when the stored manifest is malformed, or a read or write fails.
 */
export async function foldFingerprints(deps: FoldDeps): Promise<FoldResult> {
  const { db, bucket, now } = deps;
  const none = { prints: 0, pairs: 0, postings: 0 };
  if (!(await deps.lease())) return { swept: 0, ...none, stopped: "busy" };
  const swept = await sweepAsks(db, now);
  const manifest = await readFingerprintManifest(bucket);
  if (manifest.layers.length >= MAX_LAYERS) return { swept, ...none, stopped: "full" };

  const today = dayOf(now);
  const found = await walk(db, today);

  // Publish each print to be indexed; one whose bytes cannot be read, or
  // are not the print the intake recorded, is left out and tried again
  // tomorrow. Not at once: it would take its place in every run's bounds
  // ahead of the prints that can be published.
  const loaded: { digest: string; hashes: Uint32Array }[] = [];
  for (const digest of found.index) {
    const size = found.sizes.get(digest);
    const bytes = await bucket.get(inboxKey(digest));
    const parsed = bytes === undefined ? undefined : parsePrint(bytes);
    if (
      bytes === undefined ||
      parsed === undefined ||
      !parsed.ok ||
      parsed.hashes.length !== size ||
      base64Url(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))) !== digest
    ) {
      for (const subject of found.subjects.get(digest) ?? []) {
        const entry = found.outcomes.get(subject);
        // A subject with another print that did not fit stays due for it.
        if (entry !== undefined && entry.outcome !== "keep") entry.outcome = "tomorrow";
      }
      found.subjects.delete(digest);
      continue;
    }
    await bucket.put(printPath(digest), bytes);
    loaded.push({ digest, hashes: parsed.hashes });
  }

  const rows: (PrintRow & { readonly text: string })[] = [];
  for (const [text, subjects] of found.subjects) {
    const digest = digestBytes(text);
    if (digest === undefined || digest.length !== DIGEST_BYTES) continue;
    const hashes = found.sizes.get(text);
    if (hashes === undefined) continue;
    rows.push({ text, digest, hashes, subjects: [...subjects].sort() });
  }
  if (rows.length === 0) {
    await record(db, undefined, [], found, today);
    return { swept, ...none, stopped: "nothing" };
  }
  rows.sort((a, b) => compareBytes(a.digest, b.digest));
  const rowOf = new Map(rows.map((row, i) => [row.text, i]));

  const name = layerName(manifest.sequence);
  const written = await writePostings(
    bucket,
    name,
    loaded.flatMap(({ digest, hashes }) => {
      const row = rowOf.get(digest);
      return row === undefined ? [] : [{ row, hashes }];
    }),
  );
  const prints = new Uint8Array(writePrintsFile(rows));
  await bucket.put(printsPath(name), prints);

  // The manifest is replaced only while the lease still holds.
  if (!(await deps.lease())) return { swept, ...none, stopped: "busy" };
  const layer: Layer = {
    name,
    printsSize: prints.length,
    prints: rows.length,
    bits: written.bits,
    shards: written.shards,
    postings: written.postings,
  };
  await bucket.put(
    FINGERPRINT_MANIFEST_KEY,
    fingerprintManifestBytes({
      ...manifest,
      sequence: manifest.sequence + 1,
      layers: [...manifest.layers, layer],
    }),
  );
  const pairs = rows.flatMap((row) => row.subjects.map((subject) => [subject, row.text] as const));
  await record(db, name, pairs, found, today);
  return {
    swept,
    layer: name,
    prints: rows.length,
    pairs: pairs.length,
    postings: written.postings,
  };
}
