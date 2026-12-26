// Contribution intake: registered keys, the prints the catalog asked for,
// who witnessed which print, and which prints are one recording
// (docs/adr/global-catalog.md#fingerprint-intake).
//
// The rows live in D1 (migrations/0001_intake.sql) and the prints
// themselves in the bucket's inbox. Nothing here is published: folding
// vested prints into the catalog's files reads these tables later.

import type { CatalogBucket } from "./bucket.ts";
import { offerSubjects, type Offer } from "./fingerprint-offer.ts";
import { comparableLengths, parsePrint, sameRecording } from "./prints.ts";

/** Seconds in a day; intake rows keep days, not times. */
const DAY = 86_400;

/** Seconds an ask stays open for its upload. */
export const ASK_SECONDS = 3600;

/** Most asks one key may have open. */
export const MAX_OPEN_ASKS = 400;

/** Most different prints kept for one subject, over all keys. */
export const MAX_SUBJECT_PRINTS = 4;

/** Most different prints one key may witness for one subject. */
export const MAX_KEY_PRINTS = 2;

/** Days over which a new key's weight grows from nothing to full. */
export const RAMP_DAYS = 30;

/** Most values bound into one statement, under D1's limit of 100. */
const MAX_BOUND = 90;

/**
 * What the catalog answers to one offer:
 *
 * - `send`: upload the print within ASK_SECONDS.
 * - `counted`: the catalog holds this print and has this key as its witness.
 * - `full`: the edition's file has all the prints the catalog keeps.
 * - `later`: this key has too many uploads outstanding.
 */
export type OfferAnswer = "send" | "counted" | "full" | "later";

/** One row of fingerprint_witnesses, as far as intake reads it. */
interface WitnessRow {
  /** What the print is a print of. */
  readonly subject: string;
  /** The print's digest. */
  readonly digest: string;
  /** The key that said so. */
  readonly key_id: string;
}

/** Who has witnessed which print, by subject. */
type Witnessed = Map<string, Map<string, Set<string>>>;

/**
 * The day a time falls in.
 *
 * @param now - Whole seconds since the Unix epoch.
 * @returns Whole days since the Unix epoch.
 */
function dayOf(now: number): number {
  return Math.floor(now / DAY);
}

/**
 * Where a print waits in the bucket before it is folded.
 *
 * @param digest - The print's digest, 43 base64url characters.
 * @returns The object's key.
 */
export function inboxKey(digest: string): string {
  return `inbox/fingerprints/${digest}`;
}

/**
 * Splits a list into runs short enough to bind into one statement.
 *
 * @param values - The values.
 * @returns Runs of at most MAX_BOUND values, in order.
 */
function runs<T>(values: readonly T[]): T[][] {
  const out: T[][] = [];
  for (let i = 0; i < values.length; i += MAX_BOUND) out.push(values.slice(i, i + MAX_BOUND));
  return out;
}

/**
 * A list of placeholders.
 *
 * @param count - How many values are bound.
 * @returns `?, ?, …`.
 */
function marks(count: number): string {
  return Array.from({ length: count }, () => "?").join(", ");
}

/**
 * Registers a key to contribute; registering again changes nothing.
 *
 * @param db - The intake database.
 * @param keyId - SHA-256 of the public key, 43 base64url characters.
 * @param key - The public key, 43 base64url characters.
 * @param now - Current time, whole seconds since the Unix epoch.
 */
export async function registerKey(
  db: D1Database,
  keyId: string,
  key: string,
  now: number,
): Promise<void> {
  await db
    .prepare(
      "INSERT OR IGNORE INTO contributor_keys (key_id, public_key, registered_day) VALUES (?, ?, ?)",
    )
    .bind(keyId, key, dayOf(now))
    .run();
}

/**
 * When a key was registered.
 *
 * @param db - The intake database.
 * @param keyId - SHA-256 of the public key.
 * @returns The day, in whole days since the Unix epoch, or undefined for a
 *   key that is not registered.
 */
export async function registeredDay(db: D1Database, keyId: string): Promise<number | undefined> {
  const row = await db
    .prepare("SELECT registered_day FROM contributor_keys WHERE key_id = ?")
    .bind(keyId)
    .first<{ registered_day: number }>();
  return row?.registered_day;
}

/**
 * Reads who has witnessed which print for some subjects.
 *
 * @param db - The intake database.
 * @param subjects - The subjects.
 * @returns Each subject's prints and their keys; a subject nobody has
 *   witnessed is absent.
 */
async function witnessed(db: D1Database, subjects: readonly string[]): Promise<Witnessed> {
  const out: Witnessed = new Map();
  for (const run of runs([...new Set(subjects)])) {
    const { results } = await db
      .prepare(
        `SELECT subject, digest, key_id FROM fingerprint_witnesses WHERE subject IN (${marks(run.length)})`,
      )
      .bind(...run)
      .all<WitnessRow>();
    for (const row of results) note(out, row.subject, row.digest, row.key_id);
  }
  return out;
}

/**
 * Adds one witness to what is known.
 *
 * @param known - Who has witnessed which print, changed in place.
 * @param subject - What the print is a print of.
 * @param digest - The print's digest.
 * @param keyId - The witnessing key.
 */
function note(known: Witnessed, subject: string, digest: string, keyId: string): void {
  let prints = known.get(subject);
  if (prints === undefined) known.set(subject, (prints = new Map()));
  let keys = prints.get(digest);
  if (keys === undefined) prints.set(digest, (keys = new Set()));
  keys.add(keyId);
}

/**
 * The subjects a key may still witness a print for: those where it has
 * not already, and where the print is known or neither the subject nor the
 * key has reached its number of different prints.
 *
 * @param known - Who has witnessed which print.
 * @param keyId - The key.
 * @param digest - The print's digest.
 * @param subjects - The subjects asked about.
 * @returns `open`, the subjects it may witness, and `mine`, how many of
 *   the subjects it already has.
 */
function openSubjects(
  known: Witnessed,
  keyId: string,
  digest: string,
  subjects: readonly string[],
): { open: string[]; mine: number } {
  const open: string[] = [];
  let mine = 0;
  for (const subject of subjects) {
    const prints = known.get(subject) ?? new Map<string, Set<string>>();
    if (prints.get(digest)?.has(keyId) === true) {
      mine++;
      continue;
    }
    const own = [...prints.values()].filter((keys) => keys.has(keyId)).length;
    if (own >= MAX_KEY_PRINTS) continue;
    if (prints.has(digest) || prints.size < MAX_SUBJECT_PRINTS) open.push(subject);
  }
  return { open, mine };
}

/**
 * A statement recording one witness.
 *
 * @param db - The intake database.
 * @param subject - What the print is a print of.
 * @param digest - The print's digest.
 * @param keyId - The witnessing key.
 * @param durationMs - The audio's length as the key stated it.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns The bound statement.
 */
function witnessStatement(
  db: D1Database,
  subject: string,
  digest: string,
  keyId: string,
  durationMs: number,
  now: number,
): D1PreparedStatement {
  return db
    .prepare(
      "INSERT OR IGNORE INTO fingerprint_witnesses (subject, digest, key_id, duration_ms, witnessed_day) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(subject, digest, keyId, durationMs, dayOf(now));
}

/**
 * Answers a key's offers and records what follows from them: a witness
 * for each print the catalog already holds, and an ask for each print it
 * wants sent.
 *
 * @param db - The intake database.
 * @param keyId - The registered key that signed the offers.
 * @param offers - The validated offers.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns One answer per offer, in order.
 */
export async function answerOffers(
  db: D1Database,
  keyId: string,
  offers: readonly Offer[],
  now: number,
): Promise<OfferAnswer[]> {
  await db
    .prepare("DELETE FROM fingerprint_asks WHERE key_id = ? AND expires_at <= ?")
    .bind(keyId, now)
    .run();
  const asked = new Set(
    (
      await db
        .prepare("SELECT digest FROM fingerprint_asks WHERE key_id = ?")
        .bind(keyId)
        .all<{ digest: string }>()
    ).results.map((row) => row.digest),
  );
  const held = new Set<string>();
  for (const run of runs([...new Set(offers.map((offer) => offer.digest))])) {
    const { results } = await db
      .prepare(`SELECT digest FROM fingerprint_prints WHERE digest IN (${marks(run.length)})`)
      .bind(...run)
      .all<{ digest: string }>();
    for (const row of results) held.add(row.digest);
  }
  const known = await witnessed(db, offers.flatMap(offerSubjects));

  const writes: D1PreparedStatement[] = [];
  const answers = offers.map((offer): OfferAnswer => {
    const subjects = offerSubjects(offer);
    const { open, mine } = openSubjects(known, keyId, offer.digest, subjects);
    if (open.length === 0) return mine > 0 ? "counted" : "full";
    if (held.has(offer.digest)) {
      for (const subject of open) {
        note(known, subject, offer.digest, keyId);
        writes.push(witnessStatement(db, subject, offer.digest, keyId, offer.durationMs, now));
      }
      return "counted";
    }
    if (!asked.has(offer.digest) && asked.size >= MAX_OPEN_ASKS) return "later";
    asked.add(offer.digest);
    writes.push(
      db
        .prepare(
          "INSERT OR REPLACE INTO fingerprint_asks (key_id, digest, hashes, duration_ms, subjects, expires_at) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(
          keyId,
          offer.digest,
          offer.hashes,
          offer.durationMs,
          JSON.stringify(open),
          now + ASK_SECONDS,
        ),
    );
    return "send";
  });
  if (writes.length > 0) await db.batch(writes);
  return answers;
}

/** One row of fingerprint_asks, as an upload reads it. */
interface AskRow {
  /** Hashes the offer said the print has. */
  readonly hashes: number;
  /** The audio's length as the offer stated it. */
  readonly duration_ms: number;
  /** JSON list of the subjects the print was offered for. */
  readonly subjects: string;
}

/**
 * Takes an uploaded print the catalog asked this key for: stores it in the
 * inbox, records the key as its witness and compares it with the other
 * prints of the same subjects.
 *
 * @param db - The intake database.
 * @param bucket - The catalog bucket.
 * @param keyId - The registered key that signed the upload.
 * @param digest - SHA-256 of the body, 43 base64url characters.
 * @param body - The print's bytes as uploaded.
 * @param hashes - The print's hashes, parsed from the body.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns False when no open ask of this key names the print and its
 *   length; nothing is stored then.
 */
export async function takePrint(
  db: D1Database,
  bucket: CatalogBucket,
  keyId: string,
  digest: string,
  body: Uint8Array,
  hashes: Uint32Array,
  now: number,
): Promise<boolean> {
  const ask = await db
    .prepare(
      "SELECT hashes, duration_ms, subjects FROM fingerprint_asks WHERE key_id = ? AND digest = ? AND expires_at > ?",
    )
    .bind(keyId, digest, now)
    .first<AskRow>();
  if (ask === null || ask.hashes !== hashes.length) return false;
  const subjects = JSON.parse(ask.subjects) as string[];
  const known = await witnessed(db, subjects);
  const { open } = openSubjects(known, keyId, digest, subjects);

  const others = new Set<string>();
  for (const subject of open)
    for (const other of known.get(subject)?.keys() ?? []) if (other !== digest) others.add(other);

  const stored = await db
    .prepare("SELECT 1 AS held FROM fingerprint_prints WHERE digest = ?")
    .bind(digest)
    .first<{ held: number }>();
  // The object first: a row without its print could never be compared.
  if (stored === null && open.length > 0) await bucket.put(inboxKey(digest), body);
  const writes = [
    db.prepare("DELETE FROM fingerprint_asks WHERE key_id = ? AND digest = ?").bind(keyId, digest),
  ];
  if (open.length > 0)
    writes.push(
      db
        .prepare(
          "INSERT OR IGNORE INTO fingerprint_prints (digest, hashes, received_day) VALUES (?, ?, ?)",
        )
        .bind(digest, hashes.length, dayOf(now)),
      ...open.map((subject) => witnessStatement(db, subject, digest, keyId, ask.duration_ms, now)),
    );
  await db.batch(writes);
  await compare(db, bucket, digest, hashes, [...others]);
  return true;
}

/**
 * The two digests of a comparison in the order its row keeps them.
 *
 * @param a - One digest.
 * @param b - The other.
 * @returns The lower, then the higher.
 */
function ordered(a: string, b: string): [string, string] {
  return a < b ? [a, b] : [b, a];
}

/**
 * Compares a new print with others and records each verdict once.
 *
 * @param db - The intake database.
 * @param bucket - The catalog bucket, holding the other prints.
 * @param digest - The new print's digest.
 * @param hashes - The new print's hashes.
 * @param others - Digests of the prints to compare it with.
 */
async function compare(
  db: D1Database,
  bucket: CatalogBucket,
  digest: string,
  hashes: Uint32Array,
  others: readonly string[],
): Promise<void> {
  if (others.length === 0) return;
  const done = new Set(
    (
      await db
        .prepare("SELECT low, high FROM fingerprint_comparisons WHERE low = ? OR high = ?")
        .bind(digest, digest)
        .all<{ low: string; high: string }>()
    ).results.map((row) => (row.low === digest ? row.high : row.low)),
  );
  const writes: D1PreparedStatement[] = [];
  for (const other of others) {
    if (done.has(other)) continue;
    const row = await db
      .prepare("SELECT hashes FROM fingerprint_prints WHERE digest = ?")
      .bind(other)
      .first<{ hashes: number }>();
    if (row === null) continue;
    let same = false;
    if (comparableLengths(hashes.length, row.hashes)) {
      const bytes = await bucket.get(inboxKey(other));
      const parsed = bytes === undefined ? undefined : parsePrint(bytes);
      // A print missing from the inbox is left for a later upload to compare.
      if (parsed === undefined || !parsed.ok) continue;
      same = sameRecording(hashes, parsed.hashes);
    }
    const [low, high] = ordered(digest, other);
    writes.push(
      db
        .prepare("INSERT OR IGNORE INTO fingerprint_comparisons (low, high, same) VALUES (?, ?, ?)")
        .bind(low, high, same ? 1 : 0),
    );
  }
  if (writes.length > 0) await db.batch(writes);
}

/**
 * How much a key's word counts: nothing on the day it registers, growing
 * evenly to full weight after RAMP_DAYS.
 *
 * @param registered - The day the key registered, in whole days since the Unix epoch.
 * @param today - The current day, likewise.
 * @returns A weight from 0 to 1.
 */
export function keyWeight(registered: number, today: number): number {
  return Math.min(1, Math.max(0, today - registered) / RAMP_DAYS);
}

/** One key's witness of one print, for one subject. */
export interface Witness {
  /** The print's digest. */
  readonly digest: string;
  /** The witnessing key. */
  readonly keyId: string;
}

/** Where one subject's prints stand. */
export interface Standing {
  /**
   * Groups of digests that are one recording and vested: witnessed by at
   * least two keys whose weights add up to one or more.
   */
  readonly vested: readonly (readonly string[])[];
  /** True when the subject's prints are not all one recording. */
  readonly conflict: boolean;
}

/**
 * Decides which of one subject's prints are vested. Prints that compare as
 * one recording count together, so two libraries whose copies differ by a
 * watermark still corroborate each other.
 *
 * @param witnesses - The subject's witnesses.
 * @param same - Whether two different digests were found to be one recording.
 * @param weight - A key's weight, from 0 to 1.
 * @returns The vested groups, and whether the subject holds a conflict.
 */
export function standing(
  witnesses: readonly Witness[],
  same: (a: string, b: string) => boolean,
  weight: (keyId: string) => number,
): Standing {
  const groups: { digests: string[]; keys: Set<string> }[] = [];
  for (const { digest, keyId } of witnesses) {
    // A print that is one recording with two groups joins them.
    const group = { digests: [digest], keys: new Set([keyId]) };
    for (let i = groups.length - 1; i >= 0; i--) {
      const other = groups[i];
      if (other === undefined || !other.digests.some((d) => d === digest || same(d, digest)))
        continue;
      for (const d of other.digests) if (!group.digests.includes(d)) group.digests.push(d);
      for (const key of other.keys) group.keys.add(key);
      groups.splice(i, 1);
    }
    groups.push(group);
  }
  const vested = groups
    .filter(
      ({ keys }) => keys.size >= 2 && [...keys].reduce((sum, key) => sum + weight(key), 0) >= 1,
    )
    .map(({ digests }) => digests);
  return { vested, conflict: groups.length > 1 };
}
