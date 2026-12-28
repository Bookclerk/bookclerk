/**
 * The hourly run that contributes audio fingerprints.
 *
 * It walks the library's stored copies once a day, offers the fingerprints
 * of those that came from a store, and uploads the ones the catalog asks
 * for. Where the walk stands and which copies are settled is kept in `KV`,
 * so a run that ends early costs nothing. Like `protocol.ts`, this module
 * names no SDK type.
 */

import {
  Intake,
  IntakeFailure,
  MAX_OFFERS,
  MAX_OFFER_IDS,
  MAX_PRINT_BYTES,
  type IntakeReason,
  type Offer,
  type OfferAnswer,
} from "./intake.ts";
import { base64Url, normalizeAsin, normalizeIsbn, normalizeOlid } from "./protocol.ts";

/** An audio file's fingerprint as the library lists it. */
export interface StoredPrint {
  /** How it was made. */
  readonly algorithm: string;
  /** SHA-256 of its bytes, 64 lowercase hex digits. */
  readonly digest: string;
  /** Hashes in it. */
  readonly hashes: number;
  /** Length of the audio in milliseconds. */
  readonly durationMs: number;
}

/** A stored copy as the library lists it. */
export interface StoredCopy {
  /** The edition's own identifiers. */
  readonly identifiers: readonly { readonly scheme: string; readonly value: string }[];
  /** The store it was downloaded from; absent for an upload. */
  readonly store?: string;
  /** Its audio files in playing order. */
  readonly files: readonly StoredPrint[];
}

/** The part of `env.LIBRARY.fingerprints` the run uses. */
export interface PrintSource {
  /**
   * Lists the copies with fingerprints.
   *
   * @param query - Where to continue.
   * @returns One page.
   */
  list(query: {
    cursor?: string;
  }): Promise<{ readonly copies: readonly StoredCopy[]; readonly cursor?: string }>;
  /**
   * Reads part of a fingerprint.
   *
   * @param read - Its digest and the first byte wanted.
   * @returns The bytes and the size of the whole.
   */
  get(read: {
    digest: string;
    offset: number;
  }): Promise<{ readonly bytes: Uint8Array; readonly size: number }>;
}

/** The part of `env.KV` the run uses. */
export interface Notes {
  /**
   * Reads a key.
   *
   * @param key - The key.
   * @returns Its value, or null.
   */
  get(key: string): Promise<string | null>;
  /**
   * Writes a key.
   *
   * @param key - The key.
   * @param value - Its value.
   * @param options - Seconds until it expires.
   */
  put(key: string, value: string, options?: { expirationTtl?: number }): Promise<void>;
}

/** What one run works with. */
export interface RunOptions {
  /** The connection to the catalog. */
  readonly intake: Intake;
  /** The contributor's public key. */
  readonly key: string;
  /** The library's fingerprints. */
  readonly prints: PrintSource;
  /** Where the run keeps its place. */
  readonly notes: Notes;
  /** Current time, milliseconds since the Unix epoch. */
  readonly now: () => number;
  /** Waits some milliseconds. */
  readonly sleep: (ms: number) => Promise<void>;
  /** Whether the host asked the run to stop. */
  readonly stopped: () => boolean;
}

/** What one run did. */
export interface RunResult {
  /**
   * How it ended: `resting` when the next walk is not due, `walked` when it
   * reached the library's end, `paused` when it goes on in the next run, or
   * why the catalog took no more.
   */
  readonly end: "resting" | "walked" | "paused" | IntakeReason;
  /** Fingerprints offered. */
  readonly offered: number;
  /** Fingerprints uploaded. */
  readonly uploaded: number;
  /** Fingerprints the catalog did not understand; absent when there were none. */
  readonly skipped?: number;
}

/** Longest a run works before it leaves the rest to the next one, in milliseconds. */
export const RUN_MS = 5 * 60_000;

/** Bytes one run uploads before it leaves the rest to the next one. */
export const RUN_BYTES = 64 * 1024 * 1024;

/**
 * Milliseconds between two calls to the library, which stays under the 120
 * a minute it allows a plugin.
 */
export const LIBRARY_SPACING_MS = 600;

/** Milliseconds from the end of a walk to the start of the next. */
export const WALK_MS = 23 * 3_600_000;

/** Seconds a settled copy is not offered again: 90 days. */
export const SETTLED_SECONDS = 90 * 86_400;

/** Seconds a copy the catalog did not understand is passed over: a week. */
export const SKIPPED_SECONDS = 7 * 86_400;

/**
 * Fingerprints not understood in a row that mean the catalog no longer
 * speaks this plugin's language, rather than that one copy is odd.
 */
export const MAX_SKIPS = 3;

/** Milliseconds to leave the catalog alone after each kind of failure. */
const REST_MS: Readonly<Record<IntakeReason, number>> = {
  unregistered: 0,
  not_asked: 0,
  slow: 0,
  clock: 6 * 3_600_000,
  closed: 6 * 3_600_000,
  rejected: 24 * 3_600_000,
};

/** Key of the walk's place. */
const WALK_KEY = "walk";

/** Most audio files a copy may have for the catalog to take it. */
const MAX_PARTS = 2000;

/** Where the walk stands. */
interface Walk {
  /** The library page to read next; absent to start at the beginning. */
  readonly cursor?: string;
  /** Nothing is sent before this time, milliseconds since the Unix epoch. */
  readonly restUntil: number;
}

/**
 * Reads the walk's place.
 *
 * @param text - The stored note, or null.
 * @returns The place; the beginning when the note cannot be read.
 */
export function parseWalk(text: string | null): Walk {
  let value: unknown;
  try {
    value = JSON.parse(text ?? "null");
  } catch {
    value = null;
  }
  const { cursor, restUntil } = (typeof value === "object" && value !== null ? value : {}) as {
    cursor?: unknown;
    restUntil?: unknown;
  };
  return {
    ...(typeof cursor === "string" && cursor !== "" ? { cursor } : {}),
    restUntil: typeof restUntil === "number" ? restUntil : 0,
  };
}

/**
 * The identifiers a copy is offered under: the edition's own ISBN, ASIN and
 * Open Library id.
 *
 * @param copy - The copy.
 * @returns `[scheme, value]` pairs, normalized, sorted and distinct, at most
 *   {@link MAX_OFFER_IDS}; none for a copy that is not contributed, which is
 *   one that did not come from a store, or has no such identifier or more
 *   files than the catalog takes.
 */
export function offerIds(copy: StoredCopy): (readonly [string, string])[] {
  if (!copy.store || copy.files.length === 0 || copy.files.length > MAX_PARTS) return [];
  const ids = new Map<string, readonly [string, string]>();
  for (const { scheme, value } of copy.identifiers) {
    let id: readonly [string, string | undefined];
    if (scheme === "isbn") id = ["isbn", normalizeIsbn(value)];
    else if (scheme === "asin") id = ["asin", normalizeAsin(value)];
    else if (scheme === "openLibraryEdition") id = ["olid", normalizeOlid(value, "M")];
    else continue;
    if (id[1] !== undefined) ids.set(id.join(":"), [id[0], id[1]]);
  }
  return [...ids.entries()]
    .sort(([a], [b]) => (a < b ? -1 : 1))
    .slice(0, MAX_OFFER_IDS)
    .map(([, id]) => id);
}

/**
 * Bytes of a hex text.
 *
 * @param hex - An even number of hex digits.
 * @returns The bytes.
 */
function fromHex(hex: string): Uint8Array {
  return Uint8Array.from(hex.match(/../g) ?? [], (pair) => Number.parseInt(pair, 16));
}

/**
 * Key of the note that a copy is settled. It covers what was offered and
 * by whom, so a copy is offered again when its identifiers or its audio
 * change, or the library gets another contributor key.
 *
 * @param key - The contributor's public key.
 * @param ids - The copy's identifiers.
 * @param files - Its files.
 * @returns The key.
 */
async function settledKey(
  key: string,
  ids: readonly (readonly [string, string])[],
  files: readonly StoredPrint[],
): Promise<string> {
  const text = JSON.stringify([key, ids, files.map((file) => file.digest)]);
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return `settled:${base64Url(new Uint8Array(digest))}`;
}

/** A copy being offered. */
interface Pending {
  /** Key of its {@link settledKey} note. */
  readonly note: string;
  /** Files whose answer is not final yet. */
  left: number;
}

/** A fingerprint waiting to be offered. */
interface Queued {
  /** The copy it is of. */
  readonly copy: Pending;
  /** Its digest, hex. */
  readonly digest: string;
  /** What the catalog is sent. */
  readonly offer: Offer;
}

/** One run's work. */
class Run {
  /** What it works with. */
  private readonly options: RunOptions;
  /** When it leaves the rest to the next run. */
  private readonly until: number;
  /** Bytes it may still upload. */
  private bytesLeft = RUN_BYTES;
  /** Digests uploaded, as the library writes them. */
  private readonly sent = new Set<string>();
  /** Fingerprints offered. */
  offered = 0;
  /** Fingerprints passed over. */
  skipped = 0;
  /** Fingerprints passed over since the catalog last took one. */
  private inRow = 0;

  /**
   * Starts a run's clock.
   *
   * @param options - What the run works with.
   */
  constructor(options: RunOptions) {
    this.options = options;
    this.until = options.now() + RUN_MS;
  }

  /**
   * Fingerprints uploaded.
   *
   * @returns Their number.
   */
  get uploaded(): number {
    return this.sent.size;
  }

  /**
   * Whether there is time and allowance left.
   *
   * @returns False when the run should end.
   */
  readonly more = (): boolean =>
    this.bytesLeft > 0 && this.options.now() < this.until && !this.options.stopped();

  /**
   * Reads a whole fingerprint from the library.
   *
   * @param digest - Its digest, hex.
   * @returns Its bytes, or `undefined` when the library no longer has it,
   *   cannot read it, or they are not what the digest names.
   */
  private async read(digest: string): Promise<Uint8Array<ArrayBuffer> | undefined> {
    let out: Uint8Array<ArrayBuffer> | undefined;
    let at = 0;
    do {
      let part: { readonly bytes: Uint8Array; readonly size: number };
      try {
        await this.options.sleep(LIBRARY_SPACING_MS);
        part = await this.options.prints.get({ digest, offset: at });
      } catch (err) {
        // `internal`: this one is damaged, and must not hold the rest back.
        const { code } = err as { code?: unknown };
        if (code === "not_found" || code === "internal") return undefined;
        throw err;
      }
      out ??= new Uint8Array(Math.min(part.size, MAX_PRINT_BYTES));
      if (part.bytes.length === 0 || part.bytes.length > out.length - at) return undefined;
      out.set(part.bytes, at);
      at += part.bytes.length;
    } while (at < out.length);
    const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", out));
    return base64Url(hash) === base64Url(fromHex(digest)) ? out : undefined;
  }

  /**
   * Uploads a fingerprint the catalog asked for, once a run.
   *
   * @param digest - Its digest, hex.
   * @returns Whether the catalog has it now.
   * @throws {IntakeFailure} When the catalog does not take it.
   */
  private async upload(digest: string): Promise<boolean> {
    if (this.sent.has(digest)) return true;
    const print = await this.read(digest);
    if (print === undefined) return false;
    try {
      await this.options.intake.upload(print);
    } catch (err) {
      // An answer lost on the way: the next walk's offer is told `counted`.
      if (err instanceof IntakeFailure && err.reason === "not_asked") return false;
      throw err;
    }
    this.inRow = 0;
    this.sent.add(digest);
    this.bytesLeft -= print.length;
    return true;
  }

  /**
   * Offers some fingerprints, registering the key first when the catalog
   * does not know it. The offer is what finds that out, so a catalog that
   * takes no contributions costs no work.
   *
   * @param offers - The offers.
   * @returns The answers, or `undefined` when the run ended before the key
   *   was registered.
   */
  private async offer(offers: readonly Offer[]): Promise<OfferAnswer[] | undefined> {
    const { intake } = this.options;
    try {
      return await intake.offer(offers);
    } catch (err) {
      if (!(err instanceof IntakeFailure) || err.reason !== "unregistered") throw err;
    }
    return (await intake.register(this.more)) ? intake.offer(offers) : undefined;
  }

  /**
   * Passes over a copy with a fingerprint the catalog did not understand,
   * so that it does not hold back the copies after it.
   *
   * @param copy - The copy.
   * @param err - What the catalog's refusal was thrown as.
   * @throws The error itself when it is of another kind, or the
   *   {@link MAX_SKIPS}th in a row.
   */
  private async skip(copy: Pending, err: unknown): Promise<void> {
    if (!(err instanceof IntakeFailure) || err.reason !== "rejected") throw err;
    this.skipped += 1;
    this.inRow += 1;
    await this.options.notes.put(copy.note, "skipped", { expirationTtl: SKIPPED_SECONDS });
    if (this.inRow >= MAX_SKIPS) throw err;
  }

  /**
   * Offers a batch and uploads what the catalog asks for. A batch that is
   * not understood is offered again in halves, which finds the fingerprint
   * at fault.
   *
   * @param batch - The offers, at most {@link MAX_OFFERS}.
   * @returns False when the run ended first.
   */
  private async batch(batch: readonly Queued[]): Promise<boolean> {
    if (!this.more()) return false;
    let answers: OfferAnswer[] | undefined;
    try {
      answers = await this.offer(batch.map((item) => item.offer));
    } catch (err) {
      const [first, ...rest] = batch;
      if (first !== undefined && rest.length === 0) {
        await this.skip(first.copy, err);
        return true;
      }
      if (!(err instanceof IntakeFailure) || err.reason !== "rejected") throw err;
      const half = Math.ceil(batch.length / 2);
      return (await this.batch(batch.slice(0, half))) && (await this.batch(batch.slice(half)));
    }
    if (answers === undefined) return false;
    this.inRow = 0;
    this.offered += batch.length;
    for (const [i, { copy, digest }] of batch.entries()) {
      const answer = answers[i];
      // Too many uploads are open; they lapse within the hour.
      if (answer === "later") return false;
      if (answer === "send") {
        if (!this.more()) return false;
        try {
          if (!(await this.upload(digest))) continue;
        } catch (err) {
          await this.skip(copy, err);
          continue;
        }
      }
      copy.left -= 1;
      if (copy.left === 0)
        await this.options.notes.put(copy.note, "1", { expirationTtl: SETTLED_SECONDS });
    }
    return true;
  }

  /**
   * Offers every copy of a page that is not settled.
   *
   * @param copies - The page.
   * @returns Whether the page is done; false when the run ended first.
   */
  async page(copies: readonly StoredCopy[]): Promise<boolean> {
    const { key, notes } = this.options;
    const queue: Queued[] = [];
    for (const copy of copies) {
      const ids = offerIds(copy);
      if (ids.length === 0) continue;
      const note = await settledKey(key, ids, copy.files);
      if ((await notes.get(note)) !== null) continue;
      const pending: Pending = { note, left: copy.files.length };
      copy.files.forEach((file, part) => {
        queue.push({
          copy: pending,
          digest: file.digest,
          offer: {
            ids,
            part,
            parts: copy.files.length,
            algorithm: file.algorithm,
            digest: base64Url(fromHex(file.digest)),
            hashes: file.hashes,
            duration_ms: file.durationMs,
          },
        });
      });
    }
    for (let at = 0; at < queue.length; at += MAX_OFFERS)
      if (!(await this.batch(queue.slice(at, at + MAX_OFFERS)))) return false;
    return true;
  }
}

/**
 * Runs once: goes on with the walk over the library where the last run
 * left it.
 *
 * @param options - What the run works with.
 * @returns What it did. A catalog that takes nothing is a result, not an
 *   error, since trying again at once would not help.
 * @throws Whatever the library or its notes fail with; the walk then starts
 *   over, which costs little as settled copies are passed over.
 */
export async function contribute(options: RunOptions): Promise<RunResult> {
  const { notes, now, prints, sleep } = options;
  const run = new Run(options);
  const save = (walk: Walk): Promise<void> => notes.put(WALK_KEY, JSON.stringify(walk));
  const ended = (end: RunResult["end"]): RunResult => ({
    end,
    offered: run.offered,
    uploaded: run.uploaded,
    ...(run.skipped > 0 ? { skipped: run.skipped } : {}),
  });
  let { cursor, restUntil } = parseWalk(await notes.get(WALK_KEY));
  // A rest is never longer than a day, so a later time is a clock set back.
  if (restUntil > now() && restUntil <= now() + REST_MS.rejected) return ended("resting");
  const place = (): { cursor?: string } => (cursor === undefined ? {} : { cursor });
  try {
    while (run.more()) {
      await sleep(LIBRARY_SPACING_MS);
      const page = await prints.list(place());
      if (!(await run.page(page.copies))) break;
      cursor = page.cursor;
      if (!cursor) {
        await save({ restUntil: now() + WALK_MS });
        return ended("walked");
      }
      await save({ cursor, restUntil: 0 });
    }
    return ended("paused");
  } catch (err) {
    if (!(err instanceof IntakeFailure)) {
      if (cursor !== undefined) await save({ restUntil: 0 });
      throw err;
    }
    restUntil = now() + REST_MS[err.reason];
    await save({ ...place(), restUntil });
    return ended(err.reason);
  }
}
