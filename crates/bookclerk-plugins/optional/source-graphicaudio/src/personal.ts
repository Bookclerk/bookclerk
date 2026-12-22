/**
 * The account holder's listening position on GraphicAudio, both ways.
 *
 * Only the Access App API keeps state for the patron, and only a position:
 * `api/bookmark` answers `bookmark` (milliseconds into the product) and
 * `timestamp` (unix seconds), and takes a new `value` the same way. The
 * app works out "finished" on the device and keeps no ratings or reviews,
 * so those fields are not offered. Without a device sign-in there is no
 * token for the API: reads find nothing and writes are refused.
 *
 * The readers below are sans-IO: they take parsed JSON and are what the
 * `graphicaudio_personal` fuzz target drives.
 */

import {
  MAX_PERSONAL_STATE_BATCH,
  PluginError,
  type PersonalFields,
  type PersonalStateChange,
  type PersonalStateEntry,
  type PersonalWriteOutcome,
  type ReadPersonalStateParams,
  type ReadPersonalStateResult,
  type WritePersonalStateParams,
  type WritePersonalStateResult,
} from "@bookclerk/plugin-sdk/workerd";

import { AccessClient, isSample, type Product } from "./client.ts";
import {
  accessBaseUrl,
  hasDeviceToken,
  readAuth,
  runningTimeMinutes,
  type Config,
} from "./library.ts";
import { asObject, isRateLimited, storeError } from "./util.ts";

/** The fields GraphicAudio reads and writes: the position only. */
export const PERSONAL_FIELDS: PersonalFields = {
  position: true,
  finished: false,
  ratings: false,
  review: false,
  readingStatus: false,
  readingDates: false,
};

/**
 * The position a change sends, in milliseconds.
 *
 * A position of zero arrives without `positionMs` (the wire drops a zero),
 * so a change that carries only `positionChangedAtUnixMs` is the patron's
 * restart: the start of the book. With neither, the change sets no
 * position.
 *
 * @param entry - The change's state.
 * @returns The position, or `undefined` when the change sets none.
 */
export function pushedPosition(entry: PersonalStateEntry): number | undefined {
  if (entry.positionMs !== undefined) return entry.positionMs;
  return (entry.positionChangedAtUnixMs ?? 0) > 0 ? 0 : undefined;
}

/** Longest position or runtime the host accepts, in milliseconds (1,000 hours). */
export const MAX_TIMELINE_MS = 1000 * 60 * 60 * 1000;

/** Latest bookmark time taken, in unix seconds (year 9999). */
const MAX_UNIX_SECONDS = 253_402_300_799;

/** Longest outcome message the host accepts, in bytes. */
const MAX_OUTCOME_MESSAGE_BYTES = 1024;

/** Products looked up at once. */
const CONCURRENCY = 4;

/**
 * Listed runtimes below this many milliseconds (100 minutes) are looked up
 * exactly: from here on, the minute a listing may be off is within the 1%
 * the host allows between two runtimes.
 */
const EXACT_BELOW_MS = 100 * 60_000;

/**
 * How far an exact runtime may be from the listed one, in milliseconds: the
 * minute lost to rounding, and a second for what an encoder pads.
 */
const LISTING_SLACK_MS = 61_000;

/**
 * Most products whose exact runtime one read looks up. Each takes three
 * requests, and the isolate has 200 for one call, which also asks for up to
 * {@link MAX_PERSONAL_STATE_BATCH} bookmarks.
 */
export const MAX_EXACT_LOOKUPS = 40;

/** Most exact runtimes kept in memory. */
const MAX_KEPT_RUNTIMES = 1000;

/**
 * Exact runtimes this isolate has looked up, in milliseconds, by API origin
 * and product: a recording's length does not change between syncs.
 */
const exactRuntimes = new Map<string, number>();

/** UTF-8 encoding, for byte bounds. */
const UTF8 = new TextEncoder();

/** One product's bookmark. */
export interface Bookmark {
  /** Milliseconds into the product. */
  positionMs: number;
  /** Unix milliseconds GraphicAudio stored it, or 0 when not sent. */
  atMs: number;
}

/**
 * A whole number GraphicAudio sent as a JSON number or as a string of
 * digits.
 *
 * @param value - The field.
 * @returns The number, or `undefined` when it is neither, has a fraction or
 *   sign, or is past what a double holds exactly.
 */
function wholeNumber(value: unknown): number | undefined {
  const n =
    typeof value === "number"
      ? value
      : typeof value === "string" && /^[0-9]{1,16}$/.test(value)
        ? Number(value)
        : undefined;
  return n !== undefined && Number.isSafeInteger(n) ? n : undefined;
}

/**
 * Reads a bookmark answer.
 *
 * GraphicAudio sends `bookmark` (milliseconds) and `timestamp` (Unix
 * seconds) as strings of digits once a bookmark is stored, and as `null`
 * before; a JSON number is taken too.
 *
 * @param value - The parsed answer, or `undefined` for a 404.
 * @returns The bookmark, or `undefined` when there is none (a 404, no
 *   `bookmark`, or a field of the wrong type or out of range).
 * @throws `unavailable` when the answer is not an object.
 */
export function parseBookmark(value: unknown): Bookmark | undefined {
  if (value === undefined) return undefined;
  const o = asObject(value);
  if (o === undefined) throw storeError("bookmark answer is not an object");
  const position = wholeNumber(o["bookmark"]);
  if (position === undefined || position < 0 || position > MAX_TIMELINE_MS) return undefined;
  const stamp = wholeNumber(o["timestamp"]);
  const atMs = stamp !== undefined && stamp > 0 && stamp <= MAX_UNIX_SECONDS ? stamp * 1000 : 0;
  return { positionMs: position, atMs };
}

/**
 * Whether an answer holds a bookmark that {@link parseBookmark} cannot read,
 * as opposed to none.
 *
 * @param value - The parsed answer, or `undefined` for a 404.
 * @param bookmark - What it read as.
 * @returns True for a `bookmark` of the wrong type or out of range.
 */
export function bookmarkUnread(value: unknown, bookmark: Bookmark | undefined): boolean {
  const raw = asObject(value)?.["bookmark"];
  return bookmark === undefined && raw !== undefined && raw !== null;
}

/**
 * A product's runtime in milliseconds, from the running time the products
 * list shows.
 *
 * @param product - The product.
 * @returns The runtime, or `undefined` when unknown, zero or out of range.
 */
export function runtimeMs(product: Product | undefined): number | undefined {
  const raw = product?.runningTime;
  const minutes = raw === undefined ? undefined : runningTimeMinutes(raw);
  if (minutes === undefined || minutes <= 0) return undefined;
  const ms = minutes * 60_000;
  return ms <= MAX_TIMELINE_MS ? ms : undefined;
}

/**
 * Whether a bookmark tells a position. An unplayed product has no bookmark,
 * so a stored 0 with its time is a restart; a 0 without a time tells
 * nothing.
 *
 * @param bookmark - The bookmark, when there is one.
 * @returns True when the host is sent a position.
 */
function tellsPosition(bookmark: Bookmark | undefined): bookmark is Bookmark {
  return bookmark !== undefined && (bookmark.positionMs > 0 || bookmark.atMs > 0);
}

/**
 * The runtime to report for a product with a position. The products list
 * rounds to minutes, which for a short title can be more than the 1% the
 * host allows, so a short one's comes from its audio file.
 *
 * @param client - A signed-in client.
 * @param product - The product.
 * @param mayLookUp - Claims one of the read's lookups; false when none is left.
 * @returns The exact runtime for a short title when the file gives one that
 *   fits the listing, else the listed one.
 * @throws `rate_limited` when the store asks to slow down.
 */
async function reportedRuntimeMs(
  client: AccessClient,
  product: Product,
  mayLookUp: () => boolean,
): Promise<number | undefined> {
  const listed = runtimeMs(product);
  if (listed === undefined || listed >= EXACT_BELOW_MS) return listed;
  const key = `${client.base} ${product.id}`;
  let exact = exactRuntimes.get(key);
  if (exact === undefined && mayLookUp()) {
    try {
      exact = await client.streamDurationMs(product.id);
    } catch (err) {
      // The position is still worth reporting with the listed runtime.
      if (isRateLimited(err)) throw err;
    }
    if (exact !== undefined) {
      if (exactRuntimes.size >= MAX_KEPT_RUNTIMES) exactRuntimes.clear();
      exactRuntimes.set(key, exact);
    }
  }
  return exact !== undefined && Math.abs(exact - listed) <= LISTING_SLACK_MS ? exact : listed;
}

/**
 * One product's state as the host reads it.
 *
 * @param productId - The product.
 * @param bookmark - Its bookmark, when it has one.
 * @param runtime - Its runtime in milliseconds, when known.
 * @param fields - The fields asked.
 * @returns The entry.
 */
export function entryFor(
  productId: string,
  bookmark: Bookmark | undefined,
  runtime: number | undefined,
  fields: PersonalFields,
): PersonalStateEntry {
  const entry: PersonalStateEntry = { productId, finished: "unknown", readingStatus: "none" };
  if (!fields.position) return entry;
  if (runtime !== undefined) entry.runtimeMs = runtime;
  if (tellsPosition(bookmark)) {
    entry.positionMs = bookmark.positionMs;
    if (bookmark.atMs > 0) entry.positionChangedAtUnixMs = bookmark.atMs;
  }
  return entry;
}

/**
 * A message cut to the bound the host keeps for an outcome.
 *
 * @param text - The message.
 * @returns One line of at most {@link MAX_OUTCOME_MESSAGE_BYTES} bytes.
 */
export function outcomeMessage(text: string): string {
  // eslint-disable-next-line no-control-regex
  const line = text.replace(/[\u0000-\u001f\u007f-\u009f]+/g, " ").trim();
  if (UTF8.encode(line).length <= MAX_OUTCOME_MESSAGE_BYTES) return line;
  let out = "";
  let bytes = 0;
  for (const ch of line) {
    const size = UTF8.encode(ch).length;
    if (bytes + size > MAX_OUTCOME_MESSAGE_BYTES) break;
    out += ch;
    bytes += size;
  }
  return out;
}

/**
 * Runs `work` over `items`, a few at a time, keeping their order.
 *
 * @param items - The inputs.
 * @param work - What to run for each.
 * @returns The results, in input order.
 */
async function pooled<T, R>(items: readonly T[], work: (item: T) => Promise<R>): Promise<R[]> {
  const out: R[] = new Array<R>(items.length);
  let next = 0;
  // After one lane fails, the others claim nothing more: the call is
  // failing, and a rate limit would only be hit again.
  let failed = false;
  const lane = async (): Promise<void> => {
    while (!failed && next < items.length) {
      const i = next;
      next += 1;
      try {
        out[i] = await work(items[i] as T);
      } catch (err) {
        failed = true;
        throw err;
      }
    }
  };
  await Promise.all(Array.from({ length: Math.min(CONCURRENCY, items.length) }, lane));
  return out;
}

/**
 * The device client for an account the host sent credentials for.
 *
 * @param config - The instance settings.
 * @param accountId - The account.
 * @param credential - The host's credential for it.
 * @param credential.accountId - The account the credential belongs to.
 * @param credential.credentials - The credential blob.
 * @returns The client, or `undefined` when the account has no device sign-in.
 * @throws `unauthorized` when the credential is for another account or unreadable.
 */
function deviceClient(
  config: Config,
  accountId: string,
  credential: { accountId: string; credentials: Uint8Array },
): AccessClient | undefined {
  if (accountId === "" || credential.accountId !== accountId) {
    throw new PluginError("unauthorized", `no credentials for account \`${accountId}\` from host`);
  }
  const auth = readAuth(credential.credentials);
  return hasDeviceToken(auth) ? new AccessClient(accessBaseUrl(config), auth.token) : undefined;
}

/**
 * The owned products, by id (samples left out).
 *
 * @param client - A signed-in client.
 * @returns The products, in the store's order.
 */
async function ownedProducts(client: AccessClient): Promise<Map<string, Product>> {
  const out = new Map<string, Product>();
  for (const product of await client.products()) {
    if (!isSample(product) && !out.has(product.id)) out.set(product.id, product);
  }
  return out;
}

/**
 * The offset a read cursor names: `""` for the start, else an offset this
 * plugin wrote.
 *
 * @param cursor - The cursor.
 * @returns The offset.
 * @throws `invalid_cursor` for anything else.
 */
function cursorOffset(cursor: string): number {
  if (cursor === "") return 0;
  const offset = /^[1-9][0-9]{0,6}$/.test(cursor) ? Number(cursor) : 0;
  if (offset === 0) {
    throw new PluginError("invalid_cursor", "not a personal-state offset this plugin wrote");
  }
  return offset;
}

/**
 * `readPersonalState`: the asked products' bookmarks, or, with no ids, the
 * owned products a batch at a time (GraphicAudio has no change feed, so
 * there is no sync token). Products the account does not own are left out,
 * and so is one whose bookmark does not read: an entry without a position
 * would say it was never played.
 *
 * @param config - The instance settings.
 * @param params - The host's request.
 * @returns The entries and the next cursor.
 */
export async function readPersonalState(
  config: Config,
  params: ReadPersonalStateParams,
): Promise<ReadPersonalStateResult> {
  const client = deviceClient(config, params.accountId, params.credential);
  if (client === undefined || !params.fields.position) {
    return { entries: [], nextCursor: "", syncToken: "" };
  }
  const owned = await ownedProducts(client);
  let ids: string[];
  let nextCursor = "";
  if (params.productIds.length > 0) {
    ids = [...new Set(params.productIds)]
      .filter((id) => owned.has(id))
      .slice(0, MAX_PERSONAL_STATE_BATCH);
  } else {
    const offset = cursorOffset(params.cursor);
    const all = [...owned.keys()];
    ids = all.slice(offset, offset + MAX_PERSONAL_STATE_BATCH);
    if (offset + MAX_PERSONAL_STATE_BATCH < all.length) {
      nextCursor = String(offset + MAX_PERSONAL_STATE_BATCH);
    }
  }
  let lookups = 0;
  const mayLookUp = (): boolean => {
    if (lookups >= MAX_EXACT_LOOKUPS) return false;
    lookups += 1;
    return true;
  };
  const entries = await pooled(ids, async (id) => {
    const answer = await client.bookmark(id);
    const bookmark = parseBookmark(answer);
    if (bookmarkUnread(answer, bookmark)) return undefined;
    const product = owned.get(id);
    const runtime =
      product !== undefined && tellsPosition(bookmark)
        ? await reportedRuntimeMs(client, product, mayLookUp)
        : runtimeMs(product);
    return entryFor(id, bookmark, runtime, params.fields);
  });
  return { entries: entries.filter((e) => e !== undefined), nextCursor, syncToken: "" };
}

/**
 * Whether an error stops the whole batch: a rate limit or a refused
 * sign-in, which every later change would hit too.
 *
 * @param err - What was thrown.
 * @returns True for `rate_limited` and `unauthorized`.
 */
function stopsBatch(err: unknown): err is PluginError {
  return err instanceof PluginError && (err.code === "rate_limited" || err.code === "unauthorized");
}

/**
 * Why a write stopped part-way, as the host reads it.
 *
 * @param err - The error that stopped the batch.
 * @returns The `stop*` fields of the reply, with the store's wait when it
 *   named one.
 */
function stopOf(
  err: PluginError,
): Pick<WritePersonalStateResult, "stopCode" | "stopMessage" | "stopRetryAfterMs"> {
  const wait = Number(err.details?.["retryAfterMs"]);
  return {
    stopCode: err.code,
    stopMessage: outcomeMessage(err.message),
    ...(Number.isSafeInteger(wait) && wait > 0 ? { stopRetryAfterMs: wait } : {}),
  };
}

/**
 * The outcome for an error a write hit.
 *
 * @param productId - The product.
 * @param err - What was thrown.
 * @returns `failed`, with the error's code.
 */
function failure(productId: string, err: unknown): PersonalWriteOutcome {
  const message = err instanceof Error ? err.message : String(err);
  const code = err instanceof PluginError ? err.code : "unavailable";
  return { productId, status: "failed", code, message: outcomeMessage(message) };
}

/**
 * Applies one change.
 *
 * @param client - A signed-in client.
 * @param change - The change.
 * @returns The outcome.
 */
async function applyChange(
  client: AccessClient,
  change: PersonalStateChange,
): Promise<PersonalWriteOutcome> {
  const { entry, fields } = change;
  const productId = entry.productId;
  const positionMs = pushedPosition(entry);
  if (!fields.position || positionMs === undefined) return { productId, status: "applied" };
  const position = Math.max(0, Math.floor(positionMs));
  if (position > MAX_TIMELINE_MS) {
    // Cutting it would leave the store and the host's baseline apart.
    return {
      productId,
      status: "refused",
      code: "invalid_params",
      message: "the position is past what GraphicAudio can hold",
    };
  }
  const answer = await client.putBookmark(productId, position);
  if (answer === undefined) {
    return {
      productId,
      status: "refused",
      code: "not_found",
      message: "GraphicAudio has no bookmark for this product",
    };
  }
  return { productId, status: "applied" };
}

/**
 * `writePersonalState`: sets each owned product's bookmark in turn. A
 * product the account does not own, or any change without a device
 * sign-in, is refused.
 *
 * @param config - The instance settings.
 * @param params - The host's request.
 * @returns One outcome per change tried, and why GraphicAudio stopped when it
 *   did part-way.
 * @throws `rate_limited` or `unauthorized` when GraphicAudio stops the call before
 *   any change was answered.
 */
export async function writePersonalState(
  config: Config,
  params: WritePersonalStateParams,
): Promise<WritePersonalStateResult> {
  const client = deviceClient(config, params.accountId, params.credential);
  const changes: PersonalStateChange[] = [];
  const seen = new Set<string>();
  for (const change of params.changes) {
    if (seen.has(change.entry.productId) || changes.length >= MAX_PERSONAL_STATE_BATCH) continue;
    seen.add(change.entry.productId);
    changes.push(change);
  }
  if (client === undefined) {
    return {
      outcomes: changes.map((c) => ({
        productId: c.entry.productId,
        status: "refused",
        code: "unsupported",
        message: "GraphicAudio keeps a position only for a device sign-in",
      })),
    };
  }
  const owned = await ownedProducts(client);
  const outcomes: PersonalWriteOutcome[] = [];
  for (const change of changes) {
    const productId = change.entry.productId;
    if (!owned.has(productId)) {
      outcomes.push({
        productId,
        status: "refused",
        code: "not_found",
        message: "the account does not own this product on GraphicAudio",
      });
      continue;
    }
    try {
      outcomes.push(await applyChange(client, change));
    } catch (err) {
      if (!stopsBatch(err)) {
        outcomes.push(failure(productId, err));
        continue;
      }
      // Nothing answered yet: the error itself tells the host to wait or
      // sign in again. Otherwise keep the answers and say why the rest was
      // not tried, so the host sends it again.
      if (outcomes.length === 0) throw err;
      return { outcomes, ...stopOf(err) };
    }
  }
  return { outcomes };
}
