/**
 * The hourly run that contributes audio fingerprints.
 *
 * It walks the library's stored copies once a day (`walk.ts`), offers the
 * fingerprints of those that came from a store, and uploads the ones the
 * catalog asks for. Like `protocol.ts`, this module names no SDK type.
 */

import {
  IntakeFailure,
  MAX_OFFERS,
  MAX_OFFER_IDS,
  MAX_PRINT_BYTES,
  type Offer,
  type OfferAnswer,
} from "./intake.ts";
import { base64Url, normalizeAsin, normalizeIsbn } from "./protocol.ts";
import {
  goOn,
  LIBRARY_SPACING_MS,
  Run,
  SETTLED_SECONDS,
  settledKey,
  type RunEnd,
  type RunOptions,
} from "./walk.ts";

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
  /**
   * Those of the edition's identifiers that are its product id at the store
   * the copy came from; absent from a host that does not tell them apart.
   */
  readonly storeIdentifiers?: readonly { readonly scheme: string; readonly value: string }[];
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

/** What a run that contributes fingerprints works with. */
export interface PrintRunOptions extends RunOptions {
  /** The library's fingerprints. */
  readonly prints: PrintSource;
}

/** What one run did. */
export interface RunResult {
  /** How it ended. */
  readonly end: RunEnd;
  /** Fingerprints offered. */
  readonly offered: number;
  /** Fingerprints uploaded. */
  readonly uploaded: number;
  /** Fingerprints the catalog did not understand; absent when there were none. */
  readonly skipped?: number;
}

/** Bytes one run uploads before it leaves the rest to the next one. */
export const RUN_BYTES = 64 * 1024 * 1024;

/** Key of the walk's place. */
const WALK_KEY = "walk";

/** Most audio files a copy may have for the catalog to take it. */
const MAX_PARTS = 2000;

/**
 * The identifiers a copy is offered under: the ISBNs and ASINs its store
 * gave the edition.
 *
 * The library also keeps identifiers a lookup found by the title. Every
 * library runs the same lookup, so two of them would vouch for the same
 * wrong one, and the catalog would publish the audio under it.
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
  for (const { scheme, value } of copy.storeIdentifiers ?? []) {
    let id: readonly [string, string | undefined];
    if (scheme === "isbn") id = ["isbn", normalizeIsbn(value)];
    else if (scheme === "asin") id = ["asin", normalizeAsin(value)];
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

/** A copy being offered. */
interface Pending {
  /** Key of its `settledKey` note. */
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

/** One run's fingerprints. */
class PrintRun extends Run<Queued, OfferAnswer> {
  /** The library's fingerprints. */
  private readonly prints: PrintSource;
  /** Bytes it may still upload. */
  private bytesLeft = RUN_BYTES;
  /** Digests uploaded, as the library writes them. */
  private readonly sent = new Set<string>();

  /**
   * Starts a run's clock.
   *
   * @param options - What the run works with.
   */
  constructor(options: PrintRunOptions) {
    super(options);
    this.prints = options.prints;
  }

  /**
   * Fingerprints uploaded.
   *
   * @returns Their number.
   */
  get uploaded(): number {
    return this.sent.size;
  }

  /** Whether there is time and allowance left. */
  override more(): boolean {
    return this.bytesLeft > 0 && super.more();
  }

  /** The note of the copy a fingerprint is of. */
  protected override noteOf({ copy }: Queued): string {
    return copy.note;
  }

  /** Offers some fingerprints. */
  protected override send(items: readonly Queued[]): Promise<OfferAnswer[]> {
    return this.options.intake.offer(items.map((item) => item.offer));
  }

  /** Uploads a fingerprint the catalog asks for, and settles its copy with its last one. */
  protected override async settle(item: Queued, answer: OfferAnswer | undefined): Promise<boolean> {
    // Too many uploads are open; they lapse within the hour.
    if (answer === "later") return false;
    if (answer === "send") {
      if (!this.more()) return false;
      try {
        if (!(await this.upload(item.digest))) return true;
      } catch (err) {
        await this.skip(item, err);
        return true;
      }
    }
    item.copy.left -= 1;
    if (item.copy.left === 0) await this.note(item, "1", SETTLED_SECONDS);
    return true;
  }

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
        part = await this.prints.get({ digest, offset: at });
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
      const note = await settledKey(
        key,
        ids,
        copy.files.map((file) => file.digest),
      );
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
    return this.batches(queue, MAX_OFFERS);
  }
}

/**
 * Runs once: goes on with the walk over the library where the last run
 * left it.
 *
 * @param options - What the run works with.
 * @returns What it did.
 * @throws Whatever the library or its notes fail with.
 */
export async function contribute(options: PrintRunOptions): Promise<RunResult> {
  const { prints } = options;
  const run = new PrintRun(options);
  const end = await goOn(options, {
    key: WALK_KEY,
    list: (query) => prints.list(query),
    page: ({ copies }) => run.page(copies),
    more: () => run.more(),
  });
  return {
    end,
    offered: run.offered,
    uploaded: run.uploaded,
    ...(run.skipped > 0 ? { skipped: run.skipped } : {}),
  };
}
