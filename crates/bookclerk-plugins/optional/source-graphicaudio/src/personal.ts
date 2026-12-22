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
  runningTimeSeconds,
  type Config,
} from "./library.ts";
import { asObject, storeError } from "./util.ts";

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
 * list shows, to the second: the host refuses a position whose runtime is
 * more than 1% off the copy's, which dropped seconds can be on a short title.
 *
 * @param product - The product.
 * @returns The runtime, or `undefined` when unknown, zero or out of range.
 */
export function runtimeMs(product: Product | undefined): number | undefined {
  const raw = product?.runningTime;
  const seconds = raw === undefined ? undefined : runningTimeSeconds(raw);
  if (seconds === undefined || seconds <= 0) return undefined;
  const ms = seconds * 1000;
  return ms <= MAX_TIMELINE_MS ? ms : undefined;
}

/**
 * One product's state as the host reads it.
 *
 * @param productId - The product.
 * @param bookmark - Its bookmark, when it has one.
 * @param product - Its products-list row, for the runtime.
 * @param fields - The fields asked.
 * @returns The entry.
 */
export function entryFor(
  productId: string,
  bookmark: Bookmark | undefined,
  product: Product | undefined,
  fields: PersonalFields,
): PersonalStateEntry {
  const entry: PersonalStateEntry = { productId, finished: "unknown", readingStatus: "none" };
  if (!fields.position) return entry;
  const runtime = runtimeMs(product);
  if (runtime !== undefined) entry.runtimeMs = runtime;
  // An unplayed product has no bookmark, so a stored 0 with its time is a
  // restart; a 0 without a time tells nothing.
  if (bookmark !== undefined && (bookmark.positionMs > 0 || bookmark.atMs > 0)) {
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
  const entries = await pooled(ids, async (id) => {
    const answer = await client.bookmark(id);
    const bookmark = parseBookmark(answer);
    if (bookmarkUnread(answer, bookmark)) return undefined;
    return entryFor(id, bookmark, owned.get(id), params.fields);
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
