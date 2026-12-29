// Publishing edition claims (docs/adr/global-catalog.md#edition-claims).
//
// A run weighs the editions the intake queued, one page at a time: a value
// two libraries state is a fact, and an edition with a title becomes a
// record under a catalog id of its own, or under the base's id when the
// base has its leading identifier. Editions placed in an older base are
// placed again. What changed goes into D1 as the rows of
// the published files together with the shards that hold them, and then
// every shard that is behind its rows is written whole and the manifest
// replaced. A run that dies anywhere leaves rows and shard versions the
// next run goes on from.
//
// Runs must not overlap, so a run holds a lease (claims.ts).

import type { CatalogBucket } from "./bucket.ts";
import {
  CLAIMS_MANIFEST_KEY,
  MAX_RETIRED_FILES,
  NO_CLAIMS,
  claimFilePath,
  claimManifestBytes,
  parseClaimManifest,
  shardName,
  type ClaimManifest,
  type ClaimPart,
  type RetiredFile,
} from "./claim-files.ts";
import {
  FACT_NAMES,
  MAX_CLAIM_IDS,
  type EditionFacts,
  type FactName,
  type Statement,
} from "./edition-claim.ts";
import { RETIRE_SECONDS } from "./fingerprint-merge.ts";
import { QUEUE_DAYS } from "./fingerprint-fold.ts";
import { compareBytes, indexKey, normalize, rowCode, type Identifier } from "./identifiers.ts";
import { derivedId, parseId } from "./ids.ts";
import { dayOf, keyWeights, marks, runs, standing } from "./intake.ts";
import { librivoxEditionId, workTitleKey } from "./librivox-records.ts";
import { RECORD_LAYOUT, writeNameFile, type NameFile } from "./name-files.ts";
import type { NameEntry } from "./name-runs.ts";
import { keyPrefix, writeIndexFile } from "./parquet-index.ts";
import {
  capLinks,
  isRecordKind,
  keyBytes,
  recordKey,
  RECORD_KINDS,
  type ContributedData,
  type ContributedLinkData,
  type EditionData,
} from "./records.ts";
import {
  lookupPrefixes,
  manifestVersion,
  readRecord,
  type BlockReader,
  type FooterCache,
  type Manifest,
} from "./storage.ts";

/** Subjects one page of the walk weighs. */
export const CLAIM_PAGE = 80;

/**
 * Most characters of claims one page reads. An edition's claims are at most
 * 16 keys' word about four stores of 8 KB each, so a page of the longest
 * would not fit in memory.
 */
export const MAX_PAGE_TEXT = 4_000_000;

/** Most pages one run weighs. */
export const MAX_CLAIM_PAGES = 12;

/** Most shard files one run writes; the rest wait for the next. */
export const MAX_CLAIM_FILES = 128;

/** Seconds a run may hold its lease: a scheduled run's longest life. */
export const CLAIM_LEASE_SECONDS = 900;

/** Name of the run's lease. */
export const CLAIM_LEASE = "leases/claim-fold";

/**
 * Days a claim is kept after a library last stated it. A library states
 * everything again within a hundred, so this drops what nobody holds.
 */
export const CLAIM_DAYS = 400;

/** Version of an edition weighed without a place in the queue, where they rise from 0. */
const NOT_QUEUED = -1;

/** Statements one database batch carries. */
const BATCH = 50;

/** What a run needs. */
export interface ClaimFoldDeps {
  /** The intake database. */
  readonly db: D1Database;
  /** The catalog bucket. */
  readonly bucket: CatalogBucket;
  /** Current time, whole seconds since the Unix epoch. */
  readonly now: number;
  /** The live base manifest; undefined before the first import. */
  readonly base: Manifest | undefined;
  /** Reads file blocks. */
  readonly readBlock: BlockReader;
  /** Footer cache. */
  readonly footers: FooterCache;
  /**
   * Takes or renews this run's lease.
   *
   * @returns False when another run holds it.
   */
  readonly lease: () => Promise<boolean>;
}

/** What a run did. */
export interface ClaimFoldResult {
  /** Editions weighed. */
  readonly weighed: number;
  /** Editions whose published facts changed. */
  readonly published: number;
  /** Shard files written. */
  readonly files: number;
  /**
   * Why the run did nothing: another holds the lease, or there is no base
   * to find editions in, and an edition the base has must keep its id.
   */
  readonly stopped?: "busy" | "unloaded";
}

/** One claim about an edition, as the fold weighs it. */
export interface Claimed {
  /** The key that made it. */
  readonly keyId: string;
  /** The package it was read through. */
  readonly source: string;
  /** The day it was last stated. */
  readonly day: number;
  /** What it says. */
  readonly statement: Statement;
}

/** What an edition's claims establish. */
export interface Weighed {
  /** The facts two libraries state. */
  readonly facts: Partial<EditionFacts>;
  /** The identifiers two libraries state. */
  readonly ids: readonly (readonly [string, string])[];
  /** The packages behind the facts, sorted. */
  readonly sources: readonly string[];
  /** Whether a value has its two keys and only waits for their weights. */
  readonly waiting: boolean;
}

/**
 * Finds the values of one fact that are vested, as intake.ts standing
 * decides it: stated by two keys or more whose weights add up to one.
 *
 * @param stated - Each claim that states the fact, with its value as text.
 * @param weight - A key's weight, from 0 to 1.
 * @returns The vested values, the one to publish first: that of the most
 *   keys, then the one stated last, then the first as text; and whether
 *   another value waits only for its keys' weights.
 */
function vestedValues(
  stated: readonly { readonly claim: Claimed; readonly value: string }[],
  weight: (keyId: string) => number,
): { values: string[]; waiting: boolean } {
  const { vested } = standing(
    stated.map(({ claim, value }) => ({ digest: value, keyId: claim.keyId })),
    () => false,
    weight,
  );
  const seen = new Map<string, { keys: Set<string>; day: number }>();
  for (const { claim, value } of stated) {
    const held = seen.get(value);
    if (held === undefined) seen.set(value, { keys: new Set([claim.keyId]), day: claim.day });
    else {
      held.keys.add(claim.keyId);
      held.day = Math.max(held.day, claim.day);
    }
  }
  const values = vested.flat().sort((a, b) => {
    const [x, y] = [seen.get(a), seen.get(b)];
    return (
      (y?.keys.size ?? 0) - (x?.keys.size ?? 0) || (y?.day ?? 0) - (x?.day ?? 0) || (a < b ? -1 : 1)
    );
  });
  const waiting = [...seen].some(([value, { keys }]) => keys.size >= 2 && !values.includes(value));
  return { values, waiting };
}

/**
 * Weighs an edition's claims, fact by fact. A library that states one value
 * for two stores is still one library.
 *
 * @param claims - Every claim about the edition.
 * @param weight - A key's weight, from 0 to 1.
 * @returns What they establish.
 */
export function weighClaims(
  claims: readonly Claimed[],
  weight: (keyId: string) => number,
): Weighed {
  const facts: Partial<Record<FactName, unknown>> = {};
  const sources = new Set<string>();
  let waiting = false;
  for (const name of FACT_NAMES) {
    const stated = claims.flatMap((claim) => {
      const value = claim.statement.facts[name];
      return value === undefined ? [] : [{ claim, value: JSON.stringify(value) }];
    });
    const found = vestedValues(stated, weight);
    waiting ||= found.waiting;
    const [best] = found.values;
    if (best === undefined) continue;
    facts[name] = JSON.parse(best) as unknown;
    for (const { claim, value } of stated) if (value === best) sources.add(claim.source);
  }
  const named = vestedValues(
    claims.flatMap((claim) =>
      claim.statement.ids.map((id) => ({ claim, value: JSON.stringify(id) })),
    ),
    weight,
  );
  return {
    facts: facts as Partial<EditionFacts>,
    ids: named.values.map((id) => JSON.parse(id) as [string, string]),
    sources: [...sources].sort(),
    waiting: waiting || named.waiting,
  };
}

/** One queued subject as a run read it. */
interface Queued {
  /** The subject. */
  readonly subject: string;
  /** The row's version when read. */
  readonly version: number;
  /** The day a claim last queued it. */
  readonly queued_day: number;
  /** The day it is due. */
  readonly due_day: number;
}

/** One row of the published files. */
interface FileRow {
  /** The set it is in. */
  readonly part: ClaimPart;
  /** Its key, 32 hex digits. */
  readonly key: string;
  /** A record kind, or an identifier's row code. */
  readonly kind: number;
  /** The edition's catalog id, 32 hex digits. */
  readonly cid: string;
  /** The entry's JSON; empty in the index. */
  readonly name: string;
}

/** What was published of an edition. */
interface Held {
  /** Its catalog id, 32 hex digits. */
  readonly cid: string;
  /** What was published, as JSON. */
  readonly text: string;
  /** The same, read. */
  readonly data: ContributedData;
  /** The base's generation it was placed in. */
  readonly base: string;
}

/** An edition to publish. */
interface Edition {
  /** What it is filed under. */
  readonly subject: string;
  /** What was published of it before. */
  readonly held: Held | undefined;
  /** What to publish, as far as the claims say. */
  readonly data: ContributedData;
  /** The identifiers of data, normalized. */
  readonly ids: readonly Identifier[];
}

/** What the base and its changes say about one identifier. */
interface BaseEditions {
  /** Its index key. */
  readonly key: Uint8Array;
  /** The base's editions that carry it, in id order. */
  readonly editions: readonly Uint8Array[];
}

/**
 * Finds the base's editions of some identifiers.
 *
 * @param deps - What the run works with.
 * @param base - The base manifest.
 * @param ids - The identifiers.
 * @returns What the base says, by `scheme:value`.
 */
async function baseEditions(
  { readBlock, footers }: ClaimFoldDeps,
  base: Manifest,
  ids: readonly Identifier[],
): Promise<Map<string, BaseEditions>> {
  const keys = new Map<string, { id: Identifier; key: Uint8Array }>();
  for (const id of ids) {
    const name = `${id.scheme}:${id.value}`;
    if (!keys.has(name)) keys.set(name, { id, key: await indexKey(id) });
  }
  const prefixes = [...new Set([...keys.values()].map(({ key }) => keyPrefix(key)))];
  const rows = await lookupPrefixes(prefixes, base, readBlock, footers);
  const found = new Map<string, BaseEditions>();
  for (const [name, { id, key }] of keys) {
    const editions: Uint8Array[] = [];
    for (const row of rows.get(keyPrefix(key)) ?? []) {
      if (row.scheme !== rowCode(id) || compareBytes(row.key, key) !== 0) continue;
      // The base's index still leads to an edition the changes removed.
      if (
        base.changes !== undefined &&
        (await readRecord(recordKey(row.cid), base, readBlock, footers))?.data === undefined
      )
        continue;
      editions.push(row.cid);
    }
    found.set(name, { key, editions: editions.sort(compareBytes) });
  }
  return found;
}

/**
 * Finds the work each edition is of: the one work that the base's editions
 * with one of its identifiers and the same title belong to. An identifier
 * whose edition has another title was printed twice or copied wrongly, and
 * proves nothing.
 *
 * @param deps - What the run works with.
 * @param base - The base manifest.
 * @param editions - The editions.
 * @param known - What the base says about their identifiers.
 * @returns The works' catalog ids, by subject.
 */
async function worksOf(
  { readBlock, footers }: ClaimFoldDeps,
  base: Manifest,
  editions: readonly Edition[],
  known: ReadonlyMap<string, BaseEditions>,
): Promise<Map<string, string>> {
  const named = (ids: readonly Identifier[]): Uint8Array[] =>
    ids.flatMap((id) => [...(known.get(`${id.scheme}:${id.value}`)?.editions ?? [])]);
  const records = new Map<string, EditionData>();
  // By whole id: a prefix's read may stop short, and an edition it did not
  // reach would unlink the work.
  for (const key of new Set(editions.flatMap(({ ids }) => named(ids).map(recordKey)))) {
    const { data } = (await readRecord(key, base, readBlock, footers)) ?? {};
    if (data !== undefined && "publishers" in data) records.set(key, data);
  }
  const works = new Map<string, string>();
  for (const { subject, ids, data } of editions) {
    const title = workTitleKey(data.facts.title);
    const proven = new Set<string>();
    for (const bytes of named(ids)) {
      const record = records.get(recordKey(bytes));
      if (record?.work !== undefined && title !== undefined && workTitleKey(record.title) === title)
        proven.add(record.work);
    }
    const [only] = proven;
    if (only !== undefined && proven.size === 1) works.set(subject, only);
  }
  return works;
}

/**
 * The rows an edition is published as.
 *
 * @param cid - Its catalog id's bytes.
 * @param own - The base's edition with its leading identifier, if any. One
 *   the base got only after the edition was published has another id: the
 *   facts are then under both, since libraries may hold either.
 * @param data - What is published.
 * @param ids - Its identifiers, normalized.
 * @param known - What the base says about them.
 * @returns Its record, the link from its work, and an index row for each
 *   identifier the base has no edition for: one the base knows goes on
 *   leading to the base's edition alone.
 */
function rowsOf(
  cid: Uint8Array,
  own: Uint8Array | undefined,
  data: ContributedData,
  ids: readonly Identifier[],
  known: ReadonlyMap<string, BaseEditions>,
): FileRow[] {
  const edition = recordKey(own ?? cid);
  const rows = [...new Set([edition, recordKey(cid)])].map((key): FileRow => ({
    part: "r",
    key,
    kind: RECORD_KINDS.contributedEdition,
    cid: key,
    name: JSON.stringify(data),
  }));
  const work = data.work === undefined ? undefined : parseId(data.work);
  if (work !== undefined)
    rows.push({
      part: "r",
      key: recordKey(work.bytes),
      kind: RECORD_KINDS.contributedEditionOf,
      cid: edition,
      name: JSON.stringify({
        identifiers: data.identifiers,
        ...(data.facts.media === undefined ? {} : { media: data.facts.media }),
      } satisfies ContributedLinkData),
    });
  for (const id of ids) {
    const base = known.get(`${id.scheme}:${id.value}`);
    if (base !== undefined && base.editions.length === 0)
      rows.push({ part: "i", key: recordKey(base.key), kind: rowCode(id), cid: edition, name: "" });
  }
  return rows;
}

/**
 * Shard of a row.
 *
 * @param row - The row.
 * @returns The first byte of its key.
 */
function shardOf(row: Pick<FileRow, "key">): number {
  return Number.parseInt(row.key.slice(0, 2), 16);
}

/**
 * The statements that publish one edition's rows in place of those it had,
 * in one batch, so a shard's version always covers its rows.
 *
 * @param db - The intake database.
 * @param subject - What it is filed under.
 * @param cid - Its catalog id, 32 hex digits.
 * @param data - What is published.
 * @param rows - Its rows.
 * @param base - The base's generation it was placed in.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns The bound statements.
 */
function publishStatements(
  db: D1Database,
  subject: string,
  cid: string,
  data: ContributedData,
  rows: readonly FileRow[],
  base: string,
  now: number,
): D1PreparedStatement[] {
  const behind = `INSERT INTO claim_shards (part, shard, version, written, behind_at)
       SELECT DISTINCT part, shard, 1, 0, ? FROM claim_rows WHERE subject = ?
       ON CONFLICT (part, shard) DO UPDATE SET version = version + 1,
         behind_at = CASE WHEN version > written THEN behind_at ELSE excluded.behind_at END`;
  return [
    db.prepare(behind).bind(now, subject),
    db.prepare("DELETE FROM claim_rows WHERE subject = ?").bind(subject),
    ...rows.map((row) =>
      db
        .prepare(
          `INSERT OR REPLACE INTO claim_rows (part, shard, key, kind, cid, subject, name)
           VALUES (?, ?, ?, ?, ?, ?, ?)`,
        )
        .bind(row.part, shardOf(row), row.key, row.kind, row.cid, subject, row.name),
    ),
    db.prepare(behind).bind(now, subject),
    db
      .prepare(
        "INSERT OR REPLACE INTO claimed_editions (subject, cid, data, base) VALUES (?, ?, ?, ?)",
      )
      .bind(subject, cid, JSON.stringify(data), base),
  ];
}

/**
 * Reads the rows some editions are published as.
 *
 * @param db - The intake database.
 * @param subjects - The editions' subjects.
 * @returns Each subject's rows as one text (rowsText).
 */
async function rowsBefore(
  db: D1Database,
  subjects: readonly string[],
): Promise<Map<string, string>> {
  const rows = new Map<string, FileRow[]>();
  for (const run of runs(subjects)) {
    const { results } = await db
      .prepare(
        `SELECT part, key, kind, cid, subject, name FROM claim_rows
          WHERE subject IN (${marks(run.length)})`,
      )
      .bind(...run)
      .all<FileRow & { subject: string }>();
    for (const row of results) rows.set(row.subject, [...(rows.get(row.subject) ?? []), row]);
  }
  return new Map([...rows].map(([subject, own]) => [subject, rowsText(own)]));
}

/**
 * An edition's rows as one text, so equal rows are equal text.
 *
 * @param rows - The rows, in any order.
 * @returns Their JSON.
 */
function rowsText(rows: readonly FileRow[]): string {
  return JSON.stringify(
    rows.map(({ part, key, kind, cid, name }) => [part, key, kind, cid, name].join("\n")).sort(),
  );
}

/**
 * The catalog id of an edition only claims describe.
 *
 * @param subject - What it is filed under.
 * @returns A LibriVox recording's own id, which its import derives from the
 *   number too; for any other, an id derived from its subject.
 */
async function editionId(subject: string): Promise<Uint8Array> {
  const [scheme, value] = [
    subject.slice(0, subject.indexOf(":")),
    subject.slice(subject.indexOf(":") + 1),
  ];
  const { bytes } = await (scheme === "librivox"
    ? librivoxEditionId(value)
    : derivedId("edition", `claim:${subject}`));
  return bytes;
}

/**
 * Cuts a page to what can be read at once. The rest stays where it was
 * read from, for the next page.
 *
 * @param db - The intake database.
 * @param page - The editions.
 * @returns Its first editions, at least one, whose claims come to
 *   MAX_PAGE_TEXT characters at most.
 */
async function fitting<T extends Pick<Queued, "subject">>(
  db: D1Database,
  page: readonly T[],
): Promise<readonly T[]> {
  const { results } = await db
    .prepare(
      `SELECT subject, SUM(LENGTH(statement)) AS size FROM edition_claims
        WHERE subject IN (${marks(page.length)}) GROUP BY subject`,
    )
    .bind(...page.map(({ subject }) => subject))
    .all<{ subject: string; size: number }>();
  const sizes = new Map(results.map(({ subject, size }) => [subject, size]));
  let total = 0;
  const over = page.findIndex(({ subject }, i) => {
    total += sizes.get(subject) ?? 0;
    return i > 0 && total > MAX_PAGE_TEXT;
  });
  return over < 0 ? page : page.slice(0, over);
}

/**
 * Weighs one page of editions, publishes what changed into D1 and settles
 * their places in the queue.
 *
 * @param deps - What the run works with.
 * @param base - The base manifest.
 * @param page - The editions: queued ones, or ones placed in another
 *   generation of the base, which have no place in the queue.
 * @returns How many editions changed.
 */
async function weighPage(
  deps: ClaimFoldDeps,
  base: Manifest,
  page: readonly Queued[],
): Promise<number> {
  const { db, now } = deps;
  const today = dayOf(now);
  const subjects = page.map((row) => row.subject);
  const [stated, printed] = await db.batch<Record<string, string | number>>([
    db
      .prepare(
        `SELECT subject, key_id, source, statement, stated_day FROM edition_claims
          WHERE subject IN (${marks(subjects.length)})`,
      )
      .bind(...subjects),
    db
      .prepare(
        `SELECT subject, cid, data, base FROM claimed_editions WHERE subject IN (${marks(subjects.length)})`,
      )
      .bind(...subjects),
  ]);
  const claims = new Map<string, Claimed[]>();
  for (const row of stated?.results ?? []) {
    const subject = String(row["subject"]);
    const list = claims.get(subject) ?? [];
    list.push({
      keyId: String(row["key_id"]),
      source: String(row["source"]),
      day: Number(row["stated_day"]),
      statement: JSON.parse(String(row["statement"])) as Statement,
    });
    claims.set(subject, list);
  }
  const published = new Map(
    (printed?.results ?? []).map((row) => [
      String(row["subject"]),
      {
        cid: String(row["cid"]),
        text: String(row["data"]),
        data: JSON.parse(String(row["data"])) as ContributedData,
        base: String(row["base"]),
      } satisfies Held,
    ]),
  );
  const trust = new Map<string, number>();
  const weights = await keyWeights(
    db,
    new Set([...claims.values()].flat().map((claim) => claim.keyId)),
    today,
    trust,
  );
  // A key whose prints lost it all its weight is not one of a fact's two.
  const heard = (subject: string): Claimed[] =>
    (claims.get(subject) ?? []).filter(({ keyId }) => trust.get(keyId) !== 0);

  const settle: D1PreparedStatement[] = [];
  const changed: Edition[] = [];
  for (const { subject, version, queued_day } of page) {
    const weighed = weighClaims(heard(subject), (key) => weights.get(key) ?? 0);
    settle.push(
      weighed.waiting && today - queued_day <= QUEUE_DAYS
        ? db
            .prepare("UPDATE claim_queue SET due_day = ? WHERE subject = ? AND version = ?")
            .bind(today + 1, subject, version)
        : db
            .prepare("DELETE FROM claim_queue WHERE subject = ? AND version = ?")
            .bind(subject, version),
    );
    const held = published.get(subject);
    // A fact stays published when the claims behind it lapse, and is
    // replaced once two libraries agree on another value.
    const facts = { ...held?.data.facts, ...weighed.facts };
    const { title } = facts;
    const placed = held === undefined || held.base === manifestVersion(base);
    const silent = weighed.sources.length === 0 && weighed.ids.length === 0;
    if (title === undefined || (placed && silent)) continue;
    const ids = new Map<string, Identifier>();
    for (const [scheme, value] of [...weighed.ids, ...(held?.data.identifiers ?? [])]) {
      const id = normalize(scheme, value);
      if (id !== undefined && ids.size < MAX_CLAIM_IDS) ids.set(`${scheme}:${value}`, id);
    }
    const data: ContributedData = {
      facts: orderedFacts({ ...facts, title }),
      identifiers: [...ids.values()]
        .map(({ scheme, value }): [string, string] => [scheme, value])
        .sort((a, b) => (a.join(":") < b.join(":") ? -1 : 1)),
      sources: [...new Set([...weighed.sources, ...(held?.data.sources ?? [])])].sort(),
      ...(held?.data.work === undefined ? {} : { work: held.data.work }),
    };
    if (placed && held?.text === JSON.stringify(data)) continue;
    changed.push({ subject, held, data, ids: [...ids.values()] });
  }

  const known = await baseEditions(
    deps,
    base,
    changed.flatMap((edition) => edition.ids),
  );
  const works = await worksOf(deps, base, changed, known);
  const before = await rowsBefore(
    db,
    changed.flatMap(({ subject, held }) => (held === undefined ? [] : [subject])),
  );
  let moved = 0;
  const statements: D1PreparedStatement[][] = [];
  for (const { subject, held, data, ids } of changed) {
    const [own] = known.get(subject)?.editions ?? [];
    const bytes = held === undefined ? (own ?? (await editionId(subject))) : keyBytes(held.cid);
    // The work found now, or none: a new title or base may have undone the
    // match the edition was published with.
    const { work: _, ...stated } = data;
    const work = works.get(subject);
    const full: ContributedData = { ...stated, ...(work === undefined ? {} : { work }) };
    const rows = rowsOf(bytes, own, full, ids, known);
    if (before.get(subject) === rowsText(rows)) {
      const place = db.prepare("UPDATE claimed_editions SET base = ? WHERE subject = ?");
      statements.push([place.bind(manifestVersion(base), subject)]);
      continue;
    }
    moved += 1;
    statements.push(
      publishStatements(db, subject, recordKey(bytes), full, rows, manifestVersion(base), now),
    );
  }
  // Each edition's statements are one batch; the queue is settled last, so
  // a run that dies before that weighs the page again.
  for (const batch of statements) await db.batch(batch);
  for (const batch of runs(settle, BATCH)) await db.batch(batch);
  return moved;
}

/**
 * Facts in FACT_NAMES' order, so equal facts are equal text.
 *
 * @param facts - The facts.
 * @returns The same facts.
 */
function orderedFacts(facts: EditionFacts): EditionFacts {
  return Object.fromEntries(
    FACT_NAMES.flatMap((name) => (facts[name] === undefined ? [] : [[name, facts[name]]])),
  ) as unknown as EditionFacts;
}

/**
 * Reads the manifest of the contributed files, uncached.
 *
 * @param bucket - The catalog bucket.
 * @returns The manifest; an empty one when there is none.
 * @throws Error when the stored manifest is malformed, so a run never
 *   replaces a manifest it cannot read with an empty one.
 */
export async function readClaimManifest(bucket: CatalogBucket): Promise<ClaimManifest> {
  const bytes = await bucket.get(CLAIMS_MANIFEST_KEY);
  if (bytes === undefined) return NO_CLAIMS;
  let manifest: ClaimManifest | undefined;
  try {
    manifest = parseClaimManifest(JSON.parse(new TextDecoder().decode(bytes)));
  } catch {
    manifest = undefined;
  }
  if (manifest === undefined) throw new Error("the claims manifest is malformed");
  return manifest;
}

/**
 * Writes one shard's file from its rows.
 *
 * @param db - The intake database.
 * @param part - The set.
 * @param shard - The shard.
 * @returns The file's bytes and first key, or undefined when it has no rows.
 */
async function shardFile(
  db: D1Database,
  part: ClaimPart,
  shard: number,
): Promise<{ bytes: Uint8Array; first: string } | undefined> {
  const { results } = await db
    .prepare(
      "SELECT key, kind, cid, name FROM claim_rows WHERE part = ? AND shard = ? ORDER BY key, kind, cid, subject",
    )
    .bind(part, shard)
    .all<Omit<FileRow, "part">>();
  const [head] = results;
  if (head === undefined) return undefined;
  if (part === "i") {
    const rows = new Map(
      results.map((row) => [
        `${row.key}:${row.kind}:${row.cid}`,
        { key: keyBytes(row.key), scheme: row.kind, cid: keyBytes(row.cid) },
      ]),
    );
    return { bytes: new Uint8Array(writeIndexFile([...rows.values()])), first: shardName(shard) };
  }
  const entries: NameEntry[] = [];
  const all = async function* (): AsyncGenerator<NameEntry> {
    for (const { key, kind, cid, name } of results)
      if (isRecordKind(kind)) yield { key, kind, name, cid: keyBytes(cid) };
  };
  for await (const entry of capLinks(all())) entries.push(entry);
  return {
    bytes: new Uint8Array(writeNameFile(entries, RECORD_LAYOUT.rowGroup, RECORD_LAYOUT.statistics)),
    first: head.key,
  };
}

/** A shard whose file is behind its rows. */
interface Behind {
  /** The set. */
  readonly part: ClaimPart;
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
async function writeFiles({ db, bucket, now, lease }: ClaimFoldDeps): Promise<number | undefined> {
  const before = await readClaimManifest(bucket);
  const old = before.retired.filter((file) => now - file.at >= RETIRE_SECONDS);
  let retired: RetiredFile[] = before.retired.filter((file) => now - file.at < RETIRE_SECONDS);
  const { results: behind } = await db
    .prepare(
      // The longest behind first, and records before the index rows that
      // lead to them.
      `SELECT part, shard, version FROM claim_shards WHERE version > written
        ORDER BY behind_at, part DESC, shard LIMIT ?`,
    )
    .bind(Math.min(MAX_CLAIM_FILES, MAX_RETIRED_FILES - retired.length))
    .all<Behind>();
  if (behind.length === 0 && old.length === 0) return 0;
  const sets = {
    r: new Map(before.records.map((file) => [file.first.slice(0, 2), file])),
    i: new Map(before.index.map((file) => [file.first, file])),
  } satisfies Record<ClaimPart, Map<string, NameFile>>;
  let files = 0;
  for (const { part, shard } of behind) {
    const written = await shardFile(db, part, shard);
    const name = shardName(shard);
    const replaced = sets[part].get(name);
    if (replaced !== undefined) retired = [...retired, { path: replaced.path, at: now }];
    sets[part].delete(name);
    if (written === undefined) continue;
    const path = claimFilePath(part, shard, before.sequence);
    await bucket.put(path, written.bytes);
    files++;
    sets[part].set(name, { path, first: written.first, size: written.bytes.length });
  }
  if (old.length > 0) await bucket.delete(old.map((file) => file.path));
  // The manifest is replaced only while the lease still holds.
  if (!(await lease())) return undefined;
  const inOrder = (set: ReadonlyMap<string, NameFile>): NameFile[] =>
    [...set].sort(([a], [b]) => (a < b ? -1 : 1)).map(([, file]) => file);
  await bucket.put(
    CLAIMS_MANIFEST_KEY,
    claimManifestBytes({
      sequence: before.sequence + 1,
      records: inOrder(sets.r),
      index: inOrder(sets.i),
      retired,
    }),
  );
  for (const run of runs(behind, BATCH))
    await db.batch(
      run.map(({ part, shard, version }) =>
        db
          .prepare("UPDATE claim_shards SET written = ? WHERE part = ? AND shard = ?")
          .bind(version, part, shard),
      ),
    );
  return files;
}

/**
 * Runs the fold once.
 *
 * @param deps - What the run works with.
 * @returns What it did.
 * @throws Error when the stored manifest is malformed, or a read or write fails.
 */
export async function foldClaims(deps: ClaimFoldDeps): Promise<ClaimFoldResult> {
  const { db, now, base, lease } = deps;
  const none = { weighed: 0, published: 0, files: 0 };
  if (base === undefined) return { ...none, stopped: "unloaded" };
  if (!(await lease())) return { ...none, stopped: "busy" };
  const today = dayOf(now);
  await db
    .prepare("DELETE FROM edition_claims WHERE stated_day < ?")
    .bind(today - CLAIM_DAYS)
    .run();
  let weighed = 0;
  let published = 0;
  let pages = 0;
  for (; pages < MAX_CLAIM_PAGES; pages++) {
    // Each page leaves the queue or goes to tomorrow before the next is
    // read; one a claim changed meanwhile is simply weighed again.
    const { results } = await db
      .prepare(
        `SELECT subject, version, queued_day, due_day FROM claim_queue
          WHERE due_day <= ? ORDER BY due_day, subject LIMIT ?`,
      )
      .bind(today, CLAIM_PAGE)
      .all<Queued>();
    if (results.length === 0) break;
    const page = await fitting(db, results);
    published += await weighPage(deps, base, page);
    weighed += page.length;
  }
  // What time is left goes to the editions placed in an older base.
  const version = manifestVersion(base);
  for (; pages < MAX_CLAIM_PAGES; pages++) {
    const { results } = await db
      .prepare("SELECT subject FROM claimed_editions WHERE base < ? OR base > ? LIMIT ?")
      .bind(version, version, CLAIM_PAGE)
      .all<Pick<Queued, "subject">>();
    if (results.length === 0) break;
    const page = await fitting(db, results);
    published += await weighPage(
      deps,
      base,
      page.map(({ subject }) => ({ subject, version: NOT_QUEUED, queued_day: 0, due_day: 0 })),
    );
    weighed += page.length;
  }
  const files = await writeFiles(deps);
  return files === undefined
    ? { weighed, published, files: 0, stopped: "busy" }
    : { weighed, published, files };
}
