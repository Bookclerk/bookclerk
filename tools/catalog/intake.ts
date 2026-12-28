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
export const MAX_BOUND = 90;

/**
 * What the catalog answers to one offer:
 *
 * - `send`: upload the print within ASK_SECONDS.
 * - `counted`: the catalog holds this print and has this key as its witness.
 * - `full`: the edition's file has all the prints the catalog keeps, and
 *   none of them gives up its place to this key.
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
 * What decides whether a key may take the place of a print of a subject
 * that has all the prints it keeps.
 */
interface Seats {
  /** The day each witnessing key registered, and the asking key's. */
  readonly days: ReadonlyMap<string, number>;
  /** Published pairs, as `subject\ndigest`: a published print keeps its place. */
  readonly folded: ReadonlySet<string>;
}

/**
 * The day a time falls in.
 *
 * @param now - Whole seconds since the Unix epoch.
 * @returns Whole days since the Unix epoch.
 */
export function dayOf(now: number): number {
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
 * @param size - Most values in a run; MAX_BOUND unless a statement binds several a value.
 * @returns Runs of at most that many values, in order.
 */
export function runs<T>(values: readonly T[], size: number = MAX_BOUND): T[][] {
  const out: T[][] = [];
  for (let i = 0; i < values.length; i += size) out.push(values.slice(i, i + size));
  return out;
}

/**
 * A list of placeholders.
 *
 * @param count - How many values are bound.
 * @returns `?, ?, …`.
 */
export function marks(count: number): string {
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
 * The prints a print now shares a subject with. Read after the print's
 * witnesses are written, not from what was known before: of two uploads
 * that arrive together, the one that writes second then sees the first.
 *
 * @param db - The intake database.
 * @param digest - The print's digest.
 * @param subjects - The subjects the print may have joined.
 * @returns The other prints of those subjects that hold it, by digest,
 *   each with the subjects it shares with the print.
 */
async function peers(
  db: D1Database,
  digest: string,
  subjects: readonly string[],
): Promise<Map<string, string[]>> {
  const others = new Map<string, string[]>();
  for (const [subject, prints] of await witnessed(db, subjects)) {
    if (!prints.has(digest)) continue;
    for (const other of prints.keys()) {
      if (other === digest) continue;
      const shared = others.get(other);
      if (shared === undefined) others.set(other, [subject]);
      else shared.push(subject);
    }
  }
  return others;
}

/**
 * Reads what decides who may take a place in the subjects that are full.
 *
 * @param db - The intake database.
 * @param known - Who has witnessed which print.
 * @param keyId - The key that asks for a place.
 * @returns The keys' registration days and the published pairs of the
 *   subjects that are full or that the key's own prints can fill before
 *   the request is answered; empty when there is none.
 */
async function seats(db: D1Database, known: Witnessed, keyId: string): Promise<Seats> {
  const days = new Map<string, number>();
  const folded = new Set<string>();
  // Also the subjects this key's own offers can fill within one request.
  const full = [...known].filter(
    ([, prints]) => prints.size >= MAX_SUBJECT_PRINTS - MAX_KEY_PRINTS,
  );
  if (full.length === 0) return { days, folded };
  const keys = new Set([keyId]);
  for (const [, prints] of full)
    for (const held of prints.values()) for (const k of held) keys.add(k);
  for (const run of runs([...keys])) {
    const { results } = await db
      .prepare(
        `SELECT key_id, registered_day FROM contributor_keys WHERE key_id IN (${marks(run.length)})`,
      )
      .bind(...run)
      .all<{ key_id: string; registered_day: number }>();
    for (const row of results) days.set(row.key_id, row.registered_day);
  }
  for (const run of runs(full.map(([subject]) => subject))) {
    const { results } = await db
      .prepare(
        `SELECT subject, digest FROM fingerprint_folded WHERE subject IN (${marks(run.length)})`,
      )
      .bind(...run)
      .all<{ subject: string; digest: string }>();
    for (const row of results) folded.add(`${row.subject}\n${row.digest}`);
  }
  return { days, folded };
}

/**
 * The print of a full subject that gives up its place to a key: the one
 * whose first witness registered last, when that is after the key did, the
 * weights of the print's keys do not yet add up to one, and the print is
 * not published. Places would otherwise belong to whoever came first, and
 * a few keys made for the purpose could keep every honest print of an
 * edition out; an older key costs its holder the wait.
 *
 * A print whose keys' weights add up to one keeps its place: a library at
 * full weight never loses one, so no old key can clear out what established
 * libraries hold, and neither does a print that can vest, so the fold never
 * publishes a print whose witnesses were removed while it worked. The
 * weights are counted before any cut (keyTrust), which only protects more.
 *
 * @param subject - The subject.
 * @param prints - Its prints and their keys.
 * @param keyId - The key that asks for a place.
 * @param held - Registration days and published pairs.
 * @param today - The current day.
 * @returns The digest of the print that goes, or undefined when none does.
 */
function displaced(
  subject: string,
  prints: ReadonlyMap<string, ReadonlySet<string>>,
  keyId: string,
  held: Seats,
  today: number,
): string | undefined {
  const own = held.days.get(keyId);
  if (own === undefined) return undefined;
  let last: { digest: string; day: number } | undefined;
  for (const [digest, keys] of prints) {
    if (held.folded.has(`${subject}\n${digest}`)) continue;
    // A key whose day is not known counts as the oldest there is.
    const days = [...keys].map((k) => held.days.get(k) ?? 0);
    const day = Math.min(...days);
    // Whole days of the ramp, so this and the statement's sum agree exactly.
    const grown = days.reduce((sum, d) => sum + Math.min(RAMP_DAYS, Math.max(0, today - d)), 0);
    if (day <= own || grown >= RAMP_DAYS) continue;
    if (last === undefined || day > last.day || (day === last.day && digest < last.digest))
      last = { digest, day };
  }
  return last?.digest;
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
 * not already, and where the print is known, or the key has not reached
 * its number of different prints and the subject has not reached its own
 * or holds a print that gives up its place to the key (displaced).
 *
 * @param known - Who has witnessed which print.
 * @param keyId - The key.
 * @param digest - The print's digest.
 * @param subjects - The subjects asked about.
 * @param held - What decides who may take a place in a full subject.
 * @param today - The current day.
 * @returns `open`, the subjects it may witness; `mine`, how many of the
 *   subjects it already has; and `gone`, by subject, the print that gives
 *   up its place.
 */
function openSubjects(
  known: Witnessed,
  keyId: string,
  digest: string,
  subjects: readonly string[],
  held: Seats,
  today: number,
): { open: string[]; mine: number; gone: Map<string, string> } {
  const open: string[] = [];
  const gone = new Map<string, string>();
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
    else {
      const goes = displaced(subject, prints, keyId, held, today);
      if (goes === undefined) continue;
      open.push(subject);
      gone.set(subject, goes);
    }
  }
  return { open, mine, gone };
}

/**
 * A statement that makes room in a full subject for a print of an older
 * key, run before the witness statement in the same batch: it removes the
 * witnesses of the one print that gives up its place (see displaced), and
 * nothing when the subject has room, holds the print already, or the key
 * has reached its own number of prints there. The choice is made again
 * here, inside the write, as the caps are.
 *
 * @param db - The intake database.
 * @param subject - The subject.
 * @param digest - The print that asks for a place.
 * @param keyId - Its witnessing key.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns The bound statement.
 */
function roomStatement(
  db: D1Database,
  subject: string,
  digest: string,
  keyId: string,
  now: number,
): D1PreparedStatement {
  return db
    .prepare(
      `DELETE FROM fingerprint_witnesses WHERE subject = ?1 AND digest = (
         SELECT w.digest FROM fingerprint_witnesses w
           LEFT JOIN contributor_keys k ON k.key_id = w.key_id
          WHERE w.subject = ?1
            AND NOT EXISTS (SELECT 1 FROM fingerprint_folded f
                             WHERE f.subject = ?1 AND f.digest = w.digest)
          GROUP BY w.digest
         HAVING MIN(COALESCE(k.registered_day, 0)) >
                (SELECT registered_day FROM contributor_keys WHERE key_id = ?3)
            AND SUM(MIN(?7, MAX(0, ?6 - COALESCE(k.registered_day, 0)))) < ?7
          ORDER BY MIN(COALESCE(k.registered_day, 0)) DESC, w.digest LIMIT 1)
         AND NOT EXISTS (SELECT 1 FROM fingerprint_witnesses WHERE subject = ?1 AND digest = ?2)
         AND (SELECT COUNT(DISTINCT digest) FROM fingerprint_witnesses WHERE subject = ?1) >= ?4
         AND (SELECT COUNT(DISTINCT digest) FROM fingerprint_witnesses
               WHERE subject = ?1 AND key_id = ?3) < ?5`,
    )
    .bind(subject, digest, keyId, MAX_SUBJECT_PRINTS, MAX_KEY_PRINTS, dayOf(now), RAMP_DAYS);
}

/**
 * A statement recording one witness, unless the subject or the key has
 * reached its number of different prints by the time it runs. The caps are
 * checked again here, inside the write, because two uploads that each read
 * a free place before either wrote would otherwise both take it.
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
      `INSERT OR IGNORE INTO fingerprint_witnesses (subject, digest, key_id, duration_ms, witnessed_day)
       SELECT ?1, ?2, ?3, ?4, ?5
       WHERE (EXISTS (SELECT 1 FROM fingerprint_witnesses WHERE subject = ?1 AND digest = ?2)
              OR (SELECT COUNT(DISTINCT digest) FROM fingerprint_witnesses WHERE subject = ?1) < ?6)
         AND (SELECT COUNT(DISTINCT digest) FROM fingerprint_witnesses
              WHERE subject = ?1 AND key_id = ?3 AND digest <> ?2) < ?7`,
    )
    .bind(subject, digest, keyId, durationMs, dayOf(now), MAX_SUBJECT_PRINTS, MAX_KEY_PRINTS);
}

/**
 * The statement that queues a subject for the fold (fingerprint-fold.ts),
 * batched with each witness and with each verdict on two of the subject's
 * prints: the subject is due at once, and a subject already queued gets a
 * new version, so a fold that examined it before this change does not take
 * it off the queue.
 *
 * @param db - The intake database.
 * @param subject - The subject a witness or a verdict is being recorded for.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns The bound statement.
 */
function queueStatement(db: D1Database, subject: string, now: number): D1PreparedStatement {
  return db
    .prepare(
      `INSERT INTO fold_queue (subject, due_day, queued_day, version) VALUES (?1, 0, ?2, 0)
       ON CONFLICT (subject) DO UPDATE SET due_day = 0, queued_day = ?2, version = version + 1`,
    )
    .bind(subject, dayOf(now));
}

/**
 * The statement that queues the copies with one of two files for the fold,
 * batched with the verdict that the files are one recording: copies that
 * stood alone may now agree.
 *
 * @param db - The intake database.
 * @param low - One file's digest.
 * @param high - The other's.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns The bound statement.
 */
function queueCopies(
  db: D1Database,
  low: string,
  high: string,
  now: number,
): D1PreparedStatement {
  return db
    .prepare(
      `INSERT INTO content_queue (copy, due_day, queued_day, version)
       SELECT DISTINCT copy, 0, ?3, 0 FROM content_files WHERE digest IN (?1, ?2)
       ON CONFLICT (copy) DO UPDATE SET due_day = 0, queued_day = ?3, version = version + 1`,
    )
    .bind(low, high, dayOf(now));
}

/**
 * Answers a key's offers and records what follows from them: a witness
 * for each print the catalog already holds, compared with the other prints
 * of the subjects it joins, and an ask for each print it wants sent.
 *
 * @param db - The intake database.
 * @param bucket - The catalog bucket, holding the prints.
 * @param keyId - The registered key that signed the offers.
 * @param offers - The validated offers.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns One answer per offer, in order.
 */
export async function answerOffers(
  db: D1Database,
  bucket: CatalogBucket,
  keyId: string,
  offers: readonly Offer[],
  now: number,
): Promise<OfferAnswer[]> {
  await db.batch([
    db
      .prepare(
        `DELETE FROM fingerprint_ask_subjects WHERE key_id = ?1 AND digest IN
           (SELECT digest FROM fingerprint_asks WHERE key_id = ?1 AND expires_at <= ?2)`,
      )
      .bind(keyId, now),
    db
      .prepare("DELETE FROM fingerprint_asks WHERE key_id = ? AND expires_at <= ?")
      .bind(keyId, now),
  ]);
  // The prints this key has an open ask for.
  const asked = new Set(
    (
      await db
        .prepare("SELECT digest FROM fingerprint_asks WHERE key_id = ?")
        .bind(keyId)
        .all<{ digest: string }>()
    ).results.map((row) => row.digest),
  );
  // Hash counts of the offered prints the catalog holds, by digest.
  const held = new Map<string, number>();
  for (const run of runs([...new Set(offers.map((offer) => offer.digest))])) {
    const { results } = await db
      .prepare(
        `SELECT digest, hashes FROM fingerprint_prints WHERE digest IN (${marks(run.length)})`,
      )
      .bind(...run)
      .all<{ digest: string; hashes: number }>();
    for (const row of results) held.set(row.digest, row.hashes);
  }
  const known = await witnessed(db, offers.flatMap(offerSubjects));
  const places = await seats(db, known, keyId);

  const writes: D1PreparedStatement[] = [];
  // Held prints this key offered, each with the subjects it was offered
  // for: the ones it joins now and the ones the key witnessed before. The
  // second kind is how a verdict that failed to be reached is tried again.
  const joined = new Map<string, string[]>();
  // The asks to write, one per digest however many offers name it, each
  // with the subjects these offers add to it.
  const asks = new Map<string, { offer: Offer; subjects: Set<string> }>();
  // Offers answered from what was read before the write, to confirm after
  // it: by index, the subjects a held print was to join.
  const joining = new Map<number, string[]>();
  const answers = offers.map((offer, index): OfferAnswer => {
    const subjects = offerSubjects(offer);
    const { open, mine, gone } = openSubjects(
      known,
      keyId,
      offer.digest,
      subjects,
      places,
      dayOf(now),
    );
    if (held.has(offer.digest) && (open.length > 0 || mine > 0)) {
      const into = joined.get(offer.digest);
      if (into === undefined) joined.set(offer.digest, [...subjects]);
      else into.push(...subjects);
    }
    if (open.length === 0) {
      if (mine === 0) return "full";
      // Counted from what was read or from an earlier offer of this batch,
      // whose write may yet be refused: confirmed after the write as well.
      if (held.has(offer.digest)) joining.set(index, subjects);
      return "counted";
    }
    if (held.has(offer.digest)) {
      for (const subject of open) {
        const goes = gone.get(subject);
        if (goes !== undefined) {
          known.get(subject)?.delete(goes);
          writes.push(roomStatement(db, subject, offer.digest, keyId, now));
        }
        note(known, subject, offer.digest, keyId);
        writes.push(
          witnessStatement(db, subject, offer.digest, keyId, offer.durationMs, now),
          queueStatement(db, subject, now),
        );
      }
      joining.set(index, subjects);
      return "counted";
    }
    if (!asked.has(offer.digest)) {
      if (asked.size >= MAX_OPEN_ASKS) return "later";
      asked.add(offer.digest);
    }
    let ask = asks.get(offer.digest);
    if (ask === undefined) asks.set(offer.digest, (ask = { offer, subjects: new Set() }));
    // A print offered for two editions before its upload is asked for both.
    for (const subject of open) ask.subjects.add(subject);
    return "send";
  });
  for (const [digest, { offer, subjects }] of asks) {
    writes.push(
      db
        .prepare(
          // The cap is a condition of the write, as the witness caps are:
          // two requests of one key may each have read room for a new ask.
          `INSERT OR REPLACE INTO fingerprint_asks (key_id, digest, hashes, duration_ms, expires_at)
           SELECT ?1, ?2, ?3, ?4, ?5
           WHERE EXISTS (SELECT 1 FROM fingerprint_asks WHERE key_id = ?1 AND digest = ?2)
              OR (SELECT COUNT(*) FROM fingerprint_asks WHERE key_id = ?1) < ?6`,
        )
        .bind(keyId, digest, offer.hashes, offer.durationMs, now + ASK_SECONDS, MAX_OPEN_ASKS),
    );
    // Subjects are rows added to the ask, never a list written over it, so
    // two requests that add different subjects at once both keep theirs.
    for (const subject of subjects)
      writes.push(
        db
          .prepare(
            `INSERT OR IGNORE INTO fingerprint_ask_subjects (key_id, digest, subject)
             SELECT ?1, ?2, ?3
             WHERE EXISTS (SELECT 1 FROM fingerprint_asks WHERE key_id = ?1 AND digest = ?2)`,
          )
          .bind(keyId, digest, subject),
      );
  }
  if (writes.length > 0) await db.batch(writes);
  // An answer says what the write did, not what was read before it.
  if (joining.size > 0) {
    const after = await witnessed(db, [...joining.values()].flat());
    for (const [index, subjects] of joining) {
      const digest = (offers[index] as Offer).digest;
      if (!subjects.some((subject) => after.get(subject)?.get(digest)?.has(keyId) === true))
        answers[index] = "full";
    }
  }
  if (asks.size > 0) {
    const open = new Set(
      (
        await db
          .prepare("SELECT digest FROM fingerprint_asks WHERE key_id = ?")
          .bind(keyId)
          .all<{ digest: string }>()
      ).results.map((row) => row.digest),
    );
    offers.forEach((offer, index) => {
      if (answers[index] === "send" && !open.has(offer.digest)) answers[index] = "later";
    });
  }
  for (const [digest, into] of joined) {
    const load = async (): Promise<Uint32Array | undefined> => {
      const bytes = await bucket.get(inboxKey(digest));
      const parsed = bytes === undefined ? undefined : parsePrint(bytes);
      return parsed?.ok === true ? parsed.hashes : undefined;
    };
    // The answers stand whether or not a verdict can be reached now: a
    // failed read is tried again when the print is next offered.
    const count = held.get(digest) ?? 0;
    await peers(db, digest, into)
      .then((others) => compare(db, bucket, digest, count, load, others, now))
      .catch(() => undefined);
  }
  return answers;
}

/** One row of fingerprint_asks, as an upload reads it. */
interface AskRow {
  /** Hashes the offer said the print has. */
  readonly hashes: number;
  /** The audio's length as the offer stated it. */
  readonly duration_ms: number;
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
      "SELECT hashes, duration_ms FROM fingerprint_asks WHERE key_id = ? AND digest = ? AND expires_at > ?",
    )
    .bind(keyId, digest, now)
    .first<AskRow>();
  if (ask === null || ask.hashes !== hashes.length) return false;
  const subjects = (
    await db
      .prepare("SELECT subject FROM fingerprint_ask_subjects WHERE key_id = ? AND digest = ?")
      .bind(keyId, digest)
      .all<{ subject: string }>()
  ).results.map((row) => row.subject);
  const known = await witnessed(db, subjects);
  const { open, gone } = openSubjects(
    known,
    keyId,
    digest,
    subjects,
    await seats(db, known, keyId),
    dayOf(now),
  );

  const stored = await db
    .prepare("SELECT 1 AS held FROM fingerprint_prints WHERE digest = ?")
    .bind(digest)
    .first<{ held: number }>();
  // The object first: a row without its print could never be compared.
  if (stored === null && open.length > 0) await bucket.put(inboxKey(digest), body);
  const writes: D1PreparedStatement[] = [];
  if (open.length > 0)
    writes.push(
      db
        .prepare(
          "INSERT OR IGNORE INTO fingerprint_prints (digest, hashes, received_day) VALUES (?, ?, ?)",
        )
        .bind(digest, hashes.length, dayOf(now)),
      ...open.flatMap((subject) => [
        ...(gone.has(subject) ? [roomStatement(db, subject, digest, keyId, now)] : []),
        witnessStatement(db, subject, digest, keyId, ask.duration_ms, now),
        queueStatement(db, subject, now),
      ]),
    );
  // The upload answers for the subjects it read and no others: an offer
  // that added one while the print was being stored keeps its ask, and
  // the upload it was told to send finds it.
  for (const run of runs(subjects))
    writes.push(
      db
        .prepare(
          `DELETE FROM fingerprint_ask_subjects WHERE key_id = ? AND digest = ? AND subject IN (${marks(run.length)})`,
        )
        .bind(keyId, digest, ...run),
    );
  writes.push(
    db
      .prepare(
        `DELETE FROM fingerprint_asks WHERE key_id = ?1 AND digest = ?2 AND NOT EXISTS
           (SELECT 1 FROM fingerprint_ask_subjects WHERE key_id = ?1 AND digest = ?2)`,
      )
      .bind(keyId, digest),
  );
  await db.batch(writes);
  // The print is taken whether or not its verdicts can be reached now: a
  // failed read is tried again when the print is next offered.
  await peers(db, digest, open)
    .then((others) => compare(db, bucket, digest, hashes.length, async () => hashes, others, now))
    .catch(() => undefined);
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
 * Compares a print with others and records each verdict once. A verdict
 * can change which prints of a subject vest together, and it may be
 * reached long after the witnesses it is about (a read that failed is
 * tried again whenever the print is next offered), so each new verdict
 * queues the subjects the two prints share for the fold, in one batch
 * with it.
 *
 * @param db - The intake database.
 * @param bucket - The catalog bucket, holding the other prints.
 * @param digest - The print's digest.
 * @param count - Hashes in the print.
 * @param load - Reads the print's hashes, called at most once and only
 *   when a verdict needs them; undefined when they cannot be read.
 * @param others - The prints to compare it with, by digest, each with the
 *   subjects it shares with the print.
 * @param now - Current time, whole seconds since the Unix epoch.
 */
async function compare(
  db: D1Database,
  bucket: CatalogBucket,
  digest: string,
  count: number,
  load: () => Promise<Uint32Array | undefined>,
  others: ReadonlyMap<string, readonly string[]>,
  now: number,
): Promise<void> {
  if (others.size === 0) return;
  const done = new Set(
    (
      await db
        .prepare("SELECT low, high FROM fingerprint_comparisons WHERE low = ? OR high = ?")
        .bind(digest, digest)
        .all<{ low: string; high: string }>()
    ).results.map((row) => (row.low === digest ? row.high : row.low)),
  );
  const writes: D1PreparedStatement[] = [];
  let hashes: Uint32Array | undefined;
  let loaded = false;
  const changed = new Set<string>();
  for (const [other, shared] of others) {
    if (done.has(other)) continue;
    const row = await db
      .prepare("SELECT hashes FROM fingerprint_prints WHERE digest = ?")
      .bind(other)
      .first<{ hashes: number }>();
    if (row === null) continue;
    let same = false;
    if (comparableLengths(count, row.hashes)) {
      if (!loaded) {
        hashes = await load();
        loaded = true;
      }
      // Without this print's own hashes no verdict can be reached now.
      if (hashes === undefined) break;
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
    if (same) writes.push(queueCopies(db, low, high, now));
    for (const subject of shared) changed.add(subject);
  }
  for (const subject of changed) writes.push(queueStatement(db, subject, now));
  if (writes.length > 0) await db.batch(writes);
}

/**
 * Keys a vested recording needs before the keys that witnessed only other
 * recordings of the subject count as contradicted. Two keys can vest a
 * print, but two keys must not be enough to mark a third as wrong.
 */
export const CUT_QUORUM = 3;

/**
 * How many times its share of contradicted editions a key loses of its
 * weight: a key contradicted on a quarter of its editions counts for
 * nothing, and one contradicted on one in a hundred keeps 96 percent.
 */
export const CUT_FACTOR = 4;

/**
 * How much of its weight a key keeps, by how often it was contradicted.
 * Honest libraries are contradicted now and then (a file tagged with the
 * wrong book, an edition a store sells under another's number), so the
 * cut follows the share of a key's editions, not their count.
 *
 * @param upheld - Editions for which a print the key witnessed vested.
 * @param contradicted - Editions for which the key was contradicted.
 * @returns A share from 0 to 1: 1 when it was never contradicted, and
 *   CUT_FACTOR times the contradicted share less otherwise.
 */
export function keyTrust(upheld: number, contradicted: number): number {
  if (contradicted <= 0) return 1;
  return Math.max(0, 1 - (CUT_FACTOR * contradicted) / (Math.max(0, upheld) + contradicted));
}

/**
 * How much a key's word counts: nothing on the day it registers, growing
 * evenly to full weight after RAMP_DAYS, times what it keeps of that.
 *
 * @param registered - The day the key registered, in whole days since the Unix epoch.
 * @param today - The current day, likewise.
 * @param trust - The share of its weight the key keeps (keyTrust); all of it unless given.
 * @returns A weight from 0 to 1.
 */
export function keyWeight(registered: number, today: number, trust: number = 1): number {
  return Math.min(1, Math.max(0, today - registered) / RAMP_DAYS) * trust;
}

/**
 * Reads what the word of each key behind some prints or claims counts for.
 *
 * @param db - The intake database.
 * @param keys - The keys.
 * @param today - The current day, in whole days since the Unix epoch.
 * @param trust - What each key keeps of its weight (keyTrust), by key. Keys
 *   it lacks are read and added; 0 is a key that lost all of it.
 * @returns The weights, by key; none for a key that is not registered.
 */
export async function keyWeights(
  db: D1Database,
  keys: ReadonlySet<string>,
  today: number,
  trust: Map<string, number>,
): Promise<Map<string, number>> {
  for (const run of runs([...keys].filter((key) => !trust.has(key)))) {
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
    for (const key of run) trust.set(key, 1);
    for (const row of results)
      trust.set(row.key_id, keyTrust(row.editions - row.against, row.against));
  }
  const weights = new Map<string, number>();
  for (const run of runs([...keys])) {
    const { results } = await db
      .prepare(
        `SELECT key_id, registered_day FROM contributor_keys WHERE key_id IN (${marks(run.length)})`,
      )
      .bind(...run)
      .all<{ key_id: string; registered_day: number }>();
    for (const row of results)
      weights.set(row.key_id, keyWeight(row.registered_day, today, trust.get(row.key_id)));
  }
  return weights;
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
  /** Keys that witnessed a print of a vested group, sorted. */
  readonly upheld: readonly string[];
  /**
   * Keys that witnessed only recordings that did not vest, while a
   * recording did vest that at least CUT_QUORUM keys witnessed and more
   * keys than any recording of theirs; sorted.
   */
  readonly contradicted: readonly string[];
}

/**
 * Decides which of one subject's prints are vested. Prints that compare as
 * one recording count together, so two libraries whose copies differ by a
 * watermark still corroborate each other.
 *
 * @param witnesses - The subject's witnesses.
 * @param same - Whether two different digests were found to be one recording.
 * @param weight - A key's weight, from 0 to 1.
 * @param barred - Whether a key has lost all its weight to contradictions.
 *   Such a key is not one of the two a recording needs, where a key that
 *   is only new is; what it witnessed can still be upheld by others.
 * @returns The vested groups, whether the subject holds a conflict, and
 *   the keys it upheld and contradicted.
 */
export function standing(
  witnesses: readonly Witness[],
  same: (a: string, b: string) => boolean,
  weight: (keyId: string) => number,
  barred: (keyId: string) => boolean = () => false,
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
  const won = groups.filter(({ keys }) => {
    const counted = [...keys].filter((key) => !barred(key));
    // Weights are fractions of a ramp, and their sum in floating point
    // can fall a hair short of the whole they make: thirtieths do.
    return counted.length >= 2 && counted.reduce((sum, key) => sum + weight(key), 0) >= 1 - 1e-9;
  });
  const upheld = new Set(won.flatMap(({ keys }) => [...keys]));
  // The largest following a vested recording has, if it is a quorum.
  const most = Math.max(0, ...won.map(({ keys }) => keys.size));
  const contradicted = new Set<string>();
  if (most >= CUT_QUORUM)
    for (const { keys } of groups)
      if (keys.size < most) for (const key of keys) if (!upheld.has(key)) contradicted.add(key);
  // A key with a recording as widely witnessed as the vested one is not
  // contradicted, whatever else it witnessed.
  for (const { keys } of groups)
    if (keys.size >= most) for (const key of keys) contradicted.delete(key);
  return {
    vested: won.map(({ digests }) => digests),
    conflict: groups.length > 1,
    upheld: [...upheld].sort(),
    contradicted: [...contradicted].sort(),
  };
}
