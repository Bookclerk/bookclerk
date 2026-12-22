/**
 * The account holder's own state on Libro.fm, both ways: listening position
 * and finished mark. Libro.fm keeps no patron ratings or reviews (its
 * recommendations are booksellers'), so those fields are not offered.
 *
 * Libro.fm keeps one `user_metadata` per owned title: `finished`, `hidden`,
 * `changed_at`, `last_touched_at`, and the position as a track
 * (`track_index`, from 0) and seconds into it (`track_seconds`). The v12
 * API this plugin calls sends those two at the top of `user_metadata`; v13
 * nests them in an `audiobook` object, which is read too. The host's
 * position is over the whole book,
 * so both directions go through the title's tracks, whose lengths only the
 * download manifest lists. Writes go through `sync_library`, which always
 * sets the hidden flag and the position, so a write resends the stored
 * ones for what it leaves alone.
 *
 * The readers below are sans-IO: they take parsed JSON and are what the
 * `libro_personal` fuzz target drives.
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

import { LibroClient, type ManifestTrack } from "./client.ts";
import { readAuth, storePage } from "./library.ts";
import { asObject, pointer, shapeError, type JsonObject } from "./parse.ts";

/** The fields Libro.fm reads and writes: position and finished. */
export const PERSONAL_FIELDS: PersonalFields = {
  position: true,
  finished: true,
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

/** Most tracks a title is read with; more is not a manifest Libro.fm sends. */
export const MAX_TRACKS = 10_000;

/** Longest outcome message the host accepts, in bytes. */
const MAX_OUTCOME_MESSAGE_BYTES = 1024;

/** Titles looked up at once. */
const CONCURRENCY = 4;

/** UTF-8 encoding, for byte bounds. */
const UTF8 = new TextEncoder();

/** One title's personal metadata, as Libro.fm keeps it. */
export interface LibroPersonal {
  /** Whether the title is marked finished. */
  finished: boolean;
  /** Whether the patron hid the title. */
  hidden: boolean;
  /** The track the position is in, from 0. */
  trackIndex: number;
  /** Seconds into that track (fractional). */
  trackSeconds: number;
  /** Unix milliseconds of `changed_at`, or 0. */
  changedAtMs: number;
  /** Unix milliseconds of `last_touched_at`, or 0. */
  touchedAtMs: number;
}

/**
 * Unix milliseconds of a time Libro.fm sends.
 *
 * @param value - The field.
 * @returns The time, or `0` when absent, not a string, unreadable or before 1970.
 */
export function unixMs(value: unknown): number {
  if (typeof value !== "string") return 0;
  const ms = Date.parse(value);
  return Number.isSafeInteger(ms) && ms > 0 ? ms : 0;
}

/**
 * Reads a `user_metadata` object.
 *
 * @param value - The object (a library row's `user_metadata`, or the
 *   `user_metadata` of a `by_isbn` answer).
 * @returns The metadata, or `undefined` when it is missing or a field has
 *   the wrong type.
 */
export function readUserMetadata(value: unknown): LibroPersonal | undefined {
  const o = asObject(value);
  if (o === undefined) return undefined;
  const flag = (key: string): boolean | undefined => {
    const field = o[key];
    if (field === undefined || field === null) return false;
    return typeof field === "boolean" ? field : undefined;
  };
  const finished = flag("finished");
  const hidden = flag("hidden");
  if (finished === undefined || hidden === undefined) return undefined;
  let trackIndex = 0;
  let trackSeconds = 0;
  // v12 (what the API answers on the paths this plugin calls) keeps the
  // position at the top; v13 nests it in `audiobook`.
  const audiobook = o["audiobook"];
  const a = audiobook === undefined || audiobook === null ? o : asObject(audiobook);
  if (a === undefined) return undefined;
  const index = a["track_index"];
  if (index !== undefined && index !== null) {
    if (typeof index !== "number" || !Number.isSafeInteger(index) || index < 0) return undefined;
    trackIndex = index;
  }
  const seconds = a["track_seconds"];
  if (seconds !== undefined && seconds !== null) {
    if (typeof seconds !== "number" || !Number.isFinite(seconds) || seconds < 0) return undefined;
    trackSeconds = seconds;
  }
  return {
    finished,
    hidden,
    trackIndex,
    trackSeconds,
    changedAtMs: unixMs(o["changed_at"]),
    touchedAtMs: unixMs(o["last_touched_at"]),
  };
}

/**
 * Reads a `users/metadata/by_isbn` answer.
 *
 * @param value - The parsed answer, or `undefined` for a 404.
 * @returns The metadata, or `undefined` when the account has no such title
 *   (a 404, or a missing or `null` `user_metadata`).
 * @throws `unavailable` when the answer is not an object or its
 *   `user_metadata` has another shape, so a write is retried rather than
 *   refused as a title the account lacks.
 */
export function parseMetadataAnswer(value: unknown): LibroPersonal | undefined {
  if (value === undefined) return undefined;
  const o = asObject(value);
  if (o === undefined) throw shapeError("user metadata answer is not an object");
  const raw = o["user_metadata"];
  if (raw === undefined || raw === null) return undefined;
  const meta = readUserMetadata(raw);
  if (meta === undefined) throw shapeError("user metadata is in another shape");
  return meta;
}

/**
 * The track lengths of a manifest, when every track has one.
 *
 * @param tracks - The manifest's tracks.
 * @returns The lengths in milliseconds, or `undefined` when there are none,
 *   too many, one is unknown (0), or they add up past {@link MAX_TIMELINE_MS}.
 */
export function trackLengths(tracks: readonly ManifestTrack[]): number[] | undefined {
  if (tracks.length === 0 || tracks.length > MAX_TRACKS) return undefined;
  let total = 0;
  const out: number[] = [];
  for (const track of tracks) {
    const ms = track.durationMs;
    if (!Number.isSafeInteger(ms) || ms <= 0) return undefined;
    total += ms;
    if (total > MAX_TIMELINE_MS) return undefined;
    out.push(ms);
  }
  return out;
}

/**
 * The position over the whole book of a track and seconds into it.
 *
 * @param trackIndex - The track, from 0.
 * @param trackSeconds - Seconds into it.
 * @param lengths - Every track's length in milliseconds.
 * @returns The position in milliseconds, at most the book's length, or
 *   `undefined` for a track the book does not have.
 */
export function positionFromTrack(
  trackIndex: number,
  trackSeconds: number,
  lengths: readonly number[],
): number | undefined {
  if (!Number.isSafeInteger(trackIndex) || trackIndex < 0 || trackIndex >= lengths.length) {
    return undefined;
  }
  let start = 0;
  for (let i = 0; i < trackIndex; i += 1) start += lengths[i] ?? 0;
  const into = Math.min(Math.round(trackSeconds * 1000), lengths[trackIndex] ?? 0);
  return start + Math.max(0, into);
}

/**
 * The track and seconds into it of a position over the whole book.
 *
 * @param positionMs - The position in milliseconds.
 * @param lengths - Every track's length in milliseconds (at least one).
 * @returns The track (from 0) and seconds; a position past the end is the
 *   end of the last track.
 */
export function trackFromPosition(
  positionMs: number,
  lengths: readonly number[],
): { trackIndex: number; trackSeconds: number } {
  let left = Math.max(0, Math.floor(positionMs));
  for (let i = 0; i < lengths.length; i += 1) {
    const length = lengths[i] ?? 0;
    if (left < length || i === lengths.length - 1) {
      return { trackIndex: i, trackSeconds: Math.min(left, length) / 1000 };
    }
    left -= length;
  }
  return { trackIndex: 0, trackSeconds: 0 };
}

/**
 * One title's state as the host reads it.
 *
 * A place Libro.fm holds that the tracks cannot put on the book (their
 * lengths are unknown, or it is past them) goes out as a change time without
 * a runtime: the host then neither takes a position nor sends its own over
 * the one it cannot see.
 *
 * @param productId - The title's ISBN.
 * @param meta - Its metadata.
 * @param lengths - Its track lengths, when known.
 * @param fields - The fields the host asked for.
 * @returns The entry.
 */
export function entryFor(
  productId: string,
  meta: LibroPersonal,
  lengths: readonly number[] | undefined,
  fields: PersonalFields,
): PersonalStateEntry {
  const entry: PersonalStateEntry = { productId, finished: "unknown", readingStatus: "none" };
  if (fields.position) {
    const position = lengths && positionFromTrack(meta.trackIndex, meta.trackSeconds, lengths);
    const at = meta.touchedAtMs || meta.changedAtMs;
    if (needsTracks(meta, fields) && position === undefined) {
      entry.positionChangedAtUnixMs = at || 1;
    } else if (lengths !== undefined) {
      entry.runtimeMs = lengths.reduce((sum, ms) => sum + ms, 0);
      // A position of 0 is what Libro.fm keeps for an unplayed title as well
      // as a restarted one, and its times are the whole row's: a finished
      // mark moves them too. So a 0 is no report, with a time or without.
      if (position !== undefined && position > 0) {
        entry.positionMs = position;
        if (at > 0) entry.positionChangedAtUnixMs = at;
      }
    }
  }
  if (fields.finished) {
    entry.finished = meta.finished ? "finished" : "unfinished";
    if (meta.changedAtMs > 0) entry.finishedChangedAtUnixMs = meta.changedAtMs;
  }
  return entry;
}

/**
 * Whether a product id is an ISBN Libro.fm can be asked about, as the scan
 * lists it: up to 13 digits (fewer than 10 for an ISBN-10 whose leading
 * zeros Libro.fm's numeric ISBN dropped), or an ISBN-10 ending in its X
 * check digit.
 *
 * @param id - The id.
 * @returns True for an ISBN the metadata lookup takes.
 */
export function validIsbn(id: string): boolean {
  return /^[0-9]{1,13}$/.test(id) || /^[0-9]{9}[Xx]$/.test(id);
}

/**
 * Whether `sync_library` can take an ISBN: the app sends it as a number,
 * which an ISBN-10 ending in X cannot be.
 *
 * @param id - An ISBN {@link validIsbn} took.
 * @returns True for an all-digit ISBN.
 */
export function syncableIsbn(id: string): boolean {
  return /^[0-9]{1,13}$/.test(id);
}

/**
 * Reads a `sync_library` answer.
 *
 * @param value - The parsed answer.
 * @returns The ISBNs Libro.fm took, as the digits of the number (an
 *   ISBN-10 with a leading 0 loses it, as it does on the way there).
 * @throws `unavailable` when the answer is not an object or `updated_isbns`
 *   is present and not a list.
 */
export function parseSyncAnswer(value: unknown): Set<string> {
  const o = asObject(value);
  if (o === undefined) throw shapeError("sync_library answer is not an object");
  const list = o["updated_isbns"];
  if (list === undefined || list === null) return new Set();
  if (!Array.isArray(list)) throw shapeError("updated_isbns is not a list");
  const out = new Set<string>();
  for (const item of list) {
    if (typeof item === "string" && /^[0-9]{1,13}$/.test(item)) out.add(String(Number(item)));
    else if (typeof item === "number" && Number.isSafeInteger(item) && item > 0) {
      out.add(String(item));
    }
  }
  return out;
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
 * A title's track lengths, from its download manifest.
 *
 * @param client - A signed-in client.
 * @param isbn - The title.
 * @param strict - Whether a failed lookup throws (a write, which must be
 *   retried) rather than reading as unknown lengths (a read, which then
 *   reports a position it cannot place).
 * @returns The lengths, or `undefined` when the manifest has none usable.
 * @throws `rate_limited` and `unauthorized` as the call does, and every
 *   other failure when `strict`.
 */
async function lengthsOf(
  client: LibroClient,
  isbn: string,
  strict: boolean,
): Promise<number[] | undefined> {
  try {
    return trackLengths((await client.downloadManifest(isbn, "zip")).tracks);
  } catch (err) {
    if (
      strict ||
      (err instanceof PluginError && (err.code === "rate_limited" || err.code === "unauthorized"))
    ) {
      throw err;
    }
    return undefined;
  }
}

/**
 * Whether reading a title's position needs its track lengths.
 *
 * @param meta - Its metadata.
 * @param fields - The fields asked.
 * @returns True when the position is asked and not at the start.
 */
function needsTracks(meta: LibroPersonal, fields: PersonalFields): boolean {
  return fields.position && (meta.trackIndex > 0 || meta.trackSeconds > 0);
}

/**
 * The client for an account the host sent credentials for.
 *
 * @param base - The API origin.
 * @param accountId - The account.
 * @param credential - The host's credential for it.
 * @param credential.accountId - The account the credential belongs to.
 * @param credential.credentials - The credential blob.
 * @returns The client.
 * @throws `unauthorized` when the credential is for another account or unreadable.
 */
function accountClient(
  base: string,
  accountId: string,
  credential: { accountId: string; credentials: Uint8Array },
): LibroClient {
  if (accountId === "" || credential.accountId !== accountId) {
    throw new PluginError("unauthorized", `no credentials for account \`${accountId}\` from host`);
  }
  return new LibroClient(base, readAuth(credential.credentials).access_token);
}

/**
 * Several titles' metadata.
 *
 * @param client - A signed-in client.
 * @param isbns - The titles.
 * @returns The metadata of the titles the account has, by ISBN.
 */
async function fetchMetadata(
  client: LibroClient,
  isbns: readonly string[],
): Promise<Map<string, LibroPersonal>> {
  const found = await pooled(isbns, async (isbn) =>
    parseMetadataAnswer(await client.userMetadata(isbn)),
  );
  const out = new Map<string, LibroPersonal>();
  isbns.forEach((isbn, i) => {
    const meta = found[i];
    if (meta !== undefined) out.set(isbn, meta);
  });
  return out;
}

/**
 * Entries for titles whose metadata is known, with track lengths looked up
 * where a position needs them.
 *
 * @param client - A signed-in client.
 * @param titles - ISBN and metadata, in order.
 * @param fields - The fields asked.
 * @returns The entries, in order.
 */
async function entries(
  client: LibroClient,
  titles: readonly [string, LibroPersonal][],
  fields: PersonalFields,
): Promise<PersonalStateEntry[]> {
  return pooled(titles, async ([isbn, meta]) => {
    const lengths = needsTracks(meta, fields) ? await lengthsOf(client, isbn, false) : undefined;
    return entryFor(isbn, meta, lengths, fields);
  });
}

/**
 * `readPersonalState`: the asked titles one lookup each, or, with no ids,
 * the whole library a page at a time (Libro.fm has no change feed, so there
 * is no sync token). Hidden titles are left out, as scans leave them out.
 *
 * @param base - The API origin.
 * @param params - The host's request.
 * @returns The entries and the next cursor.
 */
export async function readPersonalState(
  base: string,
  params: ReadPersonalStateParams,
): Promise<ReadPersonalStateResult> {
  const client = accountClient(base, params.accountId, params.credential);
  if (params.productIds.length > 0) {
    const isbns = [...new Set(params.productIds)]
      .filter(validIsbn)
      .slice(0, MAX_PERSONAL_STATE_BATCH);
    const metadata = await fetchMetadata(client, isbns);
    const titles = isbns.flatMap((isbn): [string, LibroPersonal][] => {
      const meta = metadata.get(isbn);
      return meta === undefined || meta.hidden ? [] : [[isbn, meta]];
    });
    return { entries: await entries(client, titles, params.fields), nextCursor: "", syncToken: "" };
  }
  const page = storePage(params.cursor);
  const listed = await client.libraryPage(page);
  const seen = new Set<string>();
  const titles: [string, LibroPersonal][] = [];
  for (const book of listed.audiobooks) {
    const meta = readUserMetadata(pointer(book.row, "user_metadata"));
    if (meta === undefined || meta.hidden || seen.has(book.isbn) || !validIsbn(book.isbn)) {
      continue;
    }
    seen.add(book.isbn);
    titles.push([book.isbn, meta]);
  }
  // `storePage` takes pages up to 0xffff_ffff, so never hand back one past it.
  const more =
    page < Math.max(1, listed.totalPages) && listed.audiobooks.length > 0 && page < 0xffff_ffff;
  return {
    entries: await entries(client, titles, params.fields),
    nextCursor: more ? String(page + 1) : "",
    syncToken: "",
  };
}

/**
 * A time as Libro.fm's app writes it (`yyyy-MM-dd'T'HH:mm:ss.SSS'Z'`).
 *
 * @param ms - Unix milliseconds.
 * @returns The text.
 */
function libroTime(ms: number): string {
  return new Date(ms).toISOString();
}

/**
 * The `sync_library` row for one change, or why there is none.
 *
 * @param change - The change.
 * @param current - The title's stored metadata.
 * @param lengths - Its track lengths, when the change moves the position.
 * @param now - Unix milliseconds now, for a change with no time.
 * @returns The row; `null` when the change leaves Libro.fm as it is; or the
 *   refusal when a position cannot be placed on the title's tracks.
 */
export function syncRow(
  change: PersonalStateChange,
  current: LibroPersonal,
  lengths: readonly number[] | undefined,
  now: number,
): JsonObject | null | PersonalWriteOutcome {
  const { entry, fields } = change;
  const productId = entry.productId;
  let trackIndex = current.trackIndex;
  let trackSeconds = current.trackSeconds;
  let moved = false;
  const positionMs = pushedPosition(entry);
  if (fields.position && positionMs !== undefined) {
    if (lengths === undefined) {
      return {
        productId,
        status: "refused",
        code: "unsupported",
        message: "Libro.fm lists no track lengths for this title",
      };
    }
    const runtime = lengths.reduce((sum, length) => sum + length, 0);
    if (Math.floor(positionMs) > runtime) {
      return {
        productId,
        status: "refused",
        code: "invalid_params",
        message: "the position is past the end of the title on Libro.fm",
      };
    }
    ({ trackIndex, trackSeconds } = trackFromPosition(positionMs, lengths));
    moved = trackIndex !== current.trackIndex || trackSeconds !== current.trackSeconds;
  }
  let finished: string | null = null;
  if (fields.finished && entry.finished !== "unknown") {
    const want = entry.finished === "finished";
    if (want !== current.finished) finished = want ? "true" : "false";
  }
  if (!moved && finished === null) return null;
  const times = [
    moved ? (entry.positionChangedAtUnixMs ?? 0) : 0,
    finished !== null ? (entry.finishedChangedAtUnixMs ?? 0) : 0,
  ];
  const at = Math.max(...times);
  const when = libroTime(at > 0 ? at : now);
  return {
    isbn: Number(productId),
    hide: current.hidden,
    finished,
    track_seconds: trackSeconds,
    track_index: trackIndex,
    last_touched_at: when,
    changed_at: when,
  };
}

/**
 * Whether a value is an outcome rather than a row.
 *
 * @param value - What {@link syncRow} answered.
 * @returns True for an outcome.
 */
function isOutcome(value: JsonObject | PersonalWriteOutcome): value is PersonalWriteOutcome {
  return typeof (value as { status?: unknown }).status === "string";
}

/**
 * `writePersonalState`: reads the titles' metadata (and, for a position,
 * their track lengths), then sends every change in one `sync_library`
 * call. A title Libro.fm leaves out of its answer is refused.
 *
 * @param base - The API origin.
 * @param params - The host's request.
 * @returns One outcome per change.
 * @throws `rate_limited` or `unauthorized` when Libro.fm stops the whole call.
 */
export async function writePersonalState(
  base: string,
  params: WritePersonalStateParams,
): Promise<WritePersonalStateResult> {
  const client = accountClient(base, params.accountId, params.credential);
  const changes: PersonalStateChange[] = [];
  const seen = new Set<string>();
  for (const change of params.changes) {
    if (seen.has(change.entry.productId) || changes.length >= MAX_PERSONAL_STATE_BATCH) continue;
    seen.add(change.entry.productId);
    changes.push(change);
  }
  const known = changes.map((c) => c.entry.productId).filter(validIsbn);
  const metadata = await fetchMetadata(client, known);
  const now = Date.now();
  const planned = await pooled(
    changes,
    async (change): Promise<JsonObject | null | PersonalWriteOutcome> => {
      const productId = change.entry.productId;
      const current = metadata.get(productId);
      if (current === undefined) {
        return {
          productId,
          status: "refused",
          code: "not_found",
          message: "the account has no such title on Libro.fm",
        };
      }
      if (!syncableIsbn(productId)) {
        return {
          productId,
          status: "refused",
          code: "invalid_params",
          message: "Libro.fm syncs an ISBN as a number, which one ending in X cannot be",
        };
      }
      const moves = change.fields.position && pushedPosition(change.entry) !== undefined;
      if (!moves) return syncRow(change, current, undefined, now);
      try {
        return syncRow(change, current, await lengthsOf(client, productId, true), now);
      } catch (err) {
        if (
          err instanceof PluginError &&
          (err.code === "rate_limited" || err.code === "unauthorized")
        ) {
          throw err;
        }
        const message = err instanceof Error ? err.message : String(err);
        const code = err instanceof PluginError ? err.code : "unavailable";
        return { productId, status: "failed", code, message: outcomeMessage(message) };
      }
    },
  );
  const rows = planned.filter((p): p is JsonObject => p !== null && !isOutcome(p));
  let taken = new Set<string>();
  let failed: PersonalWriteOutcome | undefined;
  if (rows.length > 0) {
    try {
      taken = parseSyncAnswer(await client.syncLibrary(rows));
    } catch (err) {
      if (
        err instanceof PluginError &&
        (err.code === "rate_limited" || err.code === "unauthorized")
      ) {
        throw err;
      }
      const message = err instanceof Error ? err.message : String(err);
      const code = err instanceof PluginError ? err.code : "unavailable";
      failed = { productId: "", status: "failed", code, message: outcomeMessage(message) };
    }
  }
  const outcomes = changes.map((change, i): PersonalWriteOutcome => {
    const productId = change.entry.productId;
    const plan = planned[i];
    if (plan === null || plan === undefined) return { productId, status: "applied" };
    if (isOutcome(plan)) return plan;
    if (failed !== undefined) return { ...failed, productId };
    return taken.has(String(Number(productId)))
      ? { productId, status: "applied" }
      : {
          productId,
          status: "refused",
          code: "forbidden",
          message: "Libro.fm did not take the change",
        };
  });
  return { outcomes };
}
