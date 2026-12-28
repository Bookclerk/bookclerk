/**
 * What the contributing runs share: a walk over one of the library's lists,
 * a page at a time and once a day, that sends the catalog what it has not
 * answered for yet.
 *
 * Where a walk stands and what is settled is kept in `KV`, so a run that
 * ends early costs nothing. `contribute.ts` walks the fingerprints,
 * `claims.ts` the stores' listings and `heard.ts` the transcripts' vectors. Like `protocol.ts`, this module names no
 * SDK type.
 */

import { IntakeFailure, type Intake, type IntakeReason } from "./intake.ts";
import { base64Url } from "./protocol.ts";

/** The part of `env.KV` a run uses. */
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

/** What every run works with. */
export interface RunOptions {
  /** The connection to the catalog. */
  readonly intake: Intake;
  /** The contributor's public key. */
  readonly key: string;
  /** Where the run keeps its place. */
  readonly notes: Notes;
  /** Current time, milliseconds since the Unix epoch. */
  readonly now: () => number;
  /** Waits some milliseconds. */
  readonly sleep: (ms: number) => Promise<void>;
  /** Whether the host asked the run to stop. */
  readonly stopped: () => boolean;
  /**
   * When the run leaves the rest to the next one, milliseconds since the
   * Unix epoch; {@link RUN_MS} from its start when left out.
   */
  readonly until?: number;
}

/**
 * How a run ended: `resting` when the next walk is not due, `walked` when it
 * reached the list's end, `paused` when it goes on in the next run, or why
 * the catalog took no more.
 */
export type RunEnd = "resting" | "walked" | "paused" | IntakeReason;

/** Longest a run works before it leaves the rest to the next one, in milliseconds. */
export const RUN_MS = 5 * 60_000;

/**
 * Milliseconds between two calls to the library, which stays under the 120
 * a minute it allows a plugin.
 */
export const LIBRARY_SPACING_MS = 600;

/** Milliseconds from the end of a walk to the start of the next. */
export const WALK_MS = 23 * 3_600_000;

/** Seconds a settled entry is not sent again: 90 days. */
export const SETTLED_SECONDS = 90 * 86_400;

/** Seconds an entry the catalog did not understand is passed over: a week. */
export const SKIPPED_SECONDS = 7 * 86_400;

/**
 * Entries not understood in a row that mean the catalog no longer speaks
 * this plugin's language, rather than that one entry is odd.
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

/** Where a walk stands. */
interface Place {
  /** The library page to read next; absent to start at the beginning. */
  readonly cursor?: string;
  /** Nothing is sent before this time, milliseconds since the Unix epoch. */
  readonly restUntil: number;
}

/**
 * Reads a walk's place.
 *
 * @param text - The stored note, or null.
 * @returns The place; the beginning when the note cannot be read.
 */
export function parseWalk(text: string | null): Place {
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
 * A short name for some data.
 *
 * @param parts - The data.
 * @returns The SHA-256 of its JSON.
 */
export async function hashOf(...parts: readonly unknown[]): Promise<string> {
  const text = new TextEncoder().encode(JSON.stringify(parts));
  return base64Url(new Uint8Array(await crypto.subtle.digest("SHA-256", text)));
}

/**
 * Key of the note that an entry is settled. It names the contributor too, so
 * everything is sent again when the library gets another key.
 *
 * @param key - The contributor's public key.
 * @param parts - What the entry is known by.
 * @returns The key.
 */
export async function settledKey(key: string, ...parts: readonly unknown[]): Promise<string> {
  return `settled:${await hashOf(key, ...parts)}`;
}

/**
 * One run's work: sending items of one kind in batches.
 *
 * @typeParam Item - What is sent.
 * @typeParam Answer - What the catalog says to one.
 */
export abstract class Run<Item, Answer> {
  /** What it works with. */
  protected readonly options: RunOptions;
  /** When it leaves the rest to the next run. */
  private readonly until: number;
  /** Items the catalog answered. */
  offered = 0;
  /** Items passed over. */
  skipped = 0;
  /** Items passed over since the catalog last took one. */
  protected inRow = 0;

  /**
   * Starts a run's clock.
   *
   * @param options - What the run works with.
   */
  constructor(options: RunOptions) {
    this.options = options;
    this.until = options.until ?? options.now() + RUN_MS;
  }

  /**
   * Sends some items.
   *
   * @param items - The items.
   * @returns One answer per item, in order.
   * @throws {IntakeFailure} When the catalog does not take the request.
   */
  protected abstract send(items: readonly Item[]): Promise<Answer[]>;

  /**
   * The note that settles an item.
   *
   * @param item - The item.
   * @returns Its {@link settledKey}.
   */
  protected abstract noteOf(item: Item): string;

  /**
   * What the note of an item that was not understood holds.
   *
   * @param _item - The item.
   * @returns The text.
   */
  protected skippedNote(_item: Item): string {
    return "skipped";
  }

  /**
   * Acts on the answer to an item.
   *
   * @param item - The item.
   * @param answer - The answer.
   * @returns False to leave the rest to the next run.
   */
  protected abstract settle(item: Item, answer: Answer | undefined): Promise<boolean>;

  /**
   * Whether there is time left.
   *
   * @returns False when the run should end.
   */
  more(): boolean {
    return this.options.now() < this.until && !this.options.stopped();
  }

  /**
   * Sends some items, registering the key first when the catalog does not
   * know it. The items are what finds that out, so a catalog that takes no
   * contributions costs no work.
   *
   * @param items - The items.
   * @returns The answers, or `undefined` when the run ended before the key
   *   was registered.
   */
  private async signedUp(items: readonly Item[]): Promise<Answer[] | undefined> {
    try {
      return await this.send(items);
    } catch (err) {
      if (!(err instanceof IntakeFailure) || err.reason !== "unregistered") throw err;
    }
    return (await this.options.intake.register(() => this.more())) ? this.send(items) : undefined;
  }

  /**
   * Passes over an item the catalog did not understand, so that it does not
   * hold back those after it.
   *
   * @param item - The item.
   * @param err - What the catalog's refusal was thrown as.
   * @throws The error itself when it is of another kind, or the
   *   {@link MAX_SKIPS}th in a row.
   */
  protected async skip(item: Item, err: unknown): Promise<void> {
    if (!(err instanceof IntakeFailure) || err.reason !== "rejected") throw err;
    this.skipped += 1;
    this.inRow += 1;
    await this.note(item, this.skippedNote(item), SKIPPED_SECONDS);
    if (this.inRow >= MAX_SKIPS) throw err;
  }

  /**
   * Notes that an item is not to be sent for a while.
   *
   * @param item - The item.
   * @param value - What the note holds.
   * @param seconds - For how long.
   */
  protected note(item: Item, value: string, seconds: number): Promise<void> {
    return this.options.notes.put(this.noteOf(item), value, { expirationTtl: seconds });
  }

  /**
   * Sends a batch and acts on the answers. A batch that is not understood
   * is sent again in halves, which finds the item at fault.
   *
   * @param batch - The items, no more than one request takes.
   * @returns False when the run ended first.
   */
  private async batch(batch: readonly Item[]): Promise<boolean> {
    if (!this.more()) return false;
    let answers: Answer[] | undefined;
    try {
      answers = await this.signedUp(batch);
    } catch (err) {
      const [first, ...rest] = batch;
      if (first !== undefined && rest.length === 0) {
        await this.skip(first, err);
        return true;
      }
      if (!(err instanceof IntakeFailure) || err.reason !== "rejected") throw err;
      const half = Math.ceil(batch.length / 2);
      return (await this.batch(batch.slice(0, half))) && (await this.batch(batch.slice(half)));
    }
    if (answers === undefined) return false;
    this.inRow = 0;
    this.offered += batch.length;
    for (const [i, item] of batch.entries())
      if (!(await this.settle(item, answers[i]))) return false;
    return true;
  }

  /**
   * Sends a page's items.
   *
   * @param items - The items.
   * @param most - Most items in one request.
   * @returns Whether the page is done; false when the run ended first.
   */
  protected async batches(items: readonly Item[], most: number): Promise<boolean> {
    for (let at = 0; at < items.length; at += most)
      if (!(await this.batch(items.slice(at, at + most)))) return false;
    return true;
  }
}

/** A walk over one of the library's lists. */
export interface Walk<Page extends { readonly cursor?: string }> {
  /** Key of the note that holds its place. */
  readonly key: string;
  /**
   * Reads a page of the list.
   *
   * @param query - Where to continue.
   * @returns The page.
   */
  readonly list: (query: { cursor?: string }) => Promise<Page>;
  /**
   * Sends what a page holds.
   *
   * @param page - The page.
   * @returns Whether the page is done; false when the run ended first.
   */
  readonly page: (page: Page) => Promise<boolean>;
  /**
   * Whether there is time and allowance left.
   *
   * @returns False when the run should end.
   */
  readonly more: () => boolean;
}

/**
 * Goes on with a walk where the last run left it.
 *
 * @param options - What the run works with.
 * @param walk - The list and what is done with it.
 * @returns How it ended. A catalog that takes nothing is a result, not an
 *   error, since trying again at once would not help.
 * @throws Whatever the library or its notes fail with; the walk then starts
 *   over, which costs little as settled entries are passed over.
 */
export async function goOn<Page extends { readonly cursor?: string }>(
  { notes, now, sleep }: RunOptions,
  walk: Walk<Page>,
): Promise<RunEnd> {
  const save = (place: Place): Promise<void> => notes.put(walk.key, JSON.stringify(place));
  let { cursor, restUntil } = parseWalk(await notes.get(walk.key));
  // A rest is never longer than a day, so a later time is a clock set back.
  if (restUntil > now() && restUntil <= now() + REST_MS.rejected) return "resting";
  const place = (): { cursor?: string } => (cursor === undefined ? {} : { cursor });
  try {
    while (walk.more()) {
      await sleep(LIBRARY_SPACING_MS);
      const page = await walk.list(place());
      if (!(await walk.page(page))) break;
      cursor = page.cursor;
      if (!cursor) {
        await save({ restUntil: now() + WALK_MS });
        return "walked";
      }
      await save({ cursor, restUntil: 0 });
    }
    return "paused";
  } catch (err) {
    if (!(err instanceof IntakeFailure)) {
      if (cursor !== undefined) await save({ restUntil: 0 });
      throw err;
    }
    restUntil = now() + REST_MS[err.reason];
    await save({ ...place(), restUntil });
    return err.reason;
  }
}
