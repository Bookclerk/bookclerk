/**
 * The account holder's own state on Chirp, both ways: listening position,
 * finished mark, star rating and review.
 *
 * Chirp keeps one `UserAudiobook` per owned title, with the position over
 * the whole book (`currentOverallOffsetMs`, dated by
 * `currentOverallOffsetMsRecordedAt`), `finishedAt`, and the patron's
 * `userReview` (one overall rating, 1 to 5, and a text with no headline).
 * Reads ask for up to a batch of titles in one aliased query; writes read
 * the same query first, for the `UserAudiobook` id the finished mutations
 * take and the review fields a write leaves alone.
 *
 * The readers below are sans-IO: they take the parsed GraphQL answer and
 * are what the `chirp_personal` fuzz target drives.
 */

import {
  MAX_PERSONAL_STATE_BATCH,
  MAX_REVIEW_TEXT_BYTES,
  MAX_REVIEW_TITLE_BYTES,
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

import { ChirpClient, GraphqlError } from "./client.ts";
import { readAuth } from "./library.ts";
import { asObject, pointer, shapeError, trim, type JsonObject } from "./parse.ts";
import * as Q from "./queries.ts";

/** The fields Chirp reads and writes: all four. */
export const PERSONAL_FIELDS: PersonalFields = {
  position: true,
  finished: true,
  ratings: true,
  review: true,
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

/** Largest position Chirp's `Int` argument holds. */
/**
 * The change time, in unix milliseconds, reported with a title Chirp shows
 * unrated: the oldest nonzero time, since 0 would read as not reported.
 */
const SEEN_UNRATED_AT_MS = 1;

const MAX_GRAPHQL_INT = 0x7fff_ffff;

/** Longest outcome message the host accepts, in bytes. */
const MAX_OUTCOME_MESSAGE_BYTES = 1024;

/** The reason the position mutation is sent with (the app's on pause). */
const POSITION_REASON = "Paused";

/**
 * The smallest offset Chirp stores, in milliseconds. Chirp accepts an
 * offset of zero but keeps the old one (seen live, December 2026), so a
 * restart is sent as this offset instead.
 */
const MIN_STORED_OFFSET_MS = 1;

/** UTF-8 encoding, for byte bounds. */
const UTF8 = new TextEncoder();

/** One title's state on Chirp, and what a write needs to change it. */
export interface ChirpPersonal {
  /** The state, as the host reads it. */
  entry: PersonalStateEntry;
  /** Chirp's `UserAudiobook` id, which the finished mutations take. */
  userAudiobookId: string;
  /** The stored rating, 1 to 5, or 0 when none. */
  rating: number;
  /** The stored review text as Bookclerk reads it, or `""` when none. */
  review: string;
  /**
   * The stored review text exactly as Chirp holds it, or `""` when none: what
   * a rating-only change posts back, so the review is not cut or trimmed.
   */
  storedReview: string;
}

/**
 * Unix milliseconds of an ISO 8601 time Chirp sends.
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
 * A whole number of milliseconds on a book's timeline.
 *
 * @param value - The field.
 * @returns The value, or `undefined` when absent, not a whole number, negative
 *   or past {@link MAX_TIMELINE_MS}.
 */
export function timeline(value: unknown): number | undefined {
  return typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value >= 0 &&
    value <= MAX_TIMELINE_MS
    ? value
    : undefined;
}

/**
 * Review text as the host takes it: control characters other than line
 * breaks and tabs dropped, edges trimmed, and cut to the byte bound at a
 * character boundary.
 *
 * @param text - The store's text.
 * @param maxBytes - The bound.
 * @returns The text.
 */
export function cleanText(text: string, maxBytes: number = MAX_REVIEW_TEXT_BYTES): string {
  // eslint-disable-next-line no-control-regex
  const kept = trim(text.replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/g, ""));
  if (UTF8.encode(kept).length <= maxBytes) return kept;
  let out = "";
  let bytes = 0;
  for (const ch of kept) {
    const size = UTF8.encode(ch).length;
    if (bytes + size > maxBytes) break;
    out += ch;
    bytes += size;
  }
  return trim(out);
}

/**
 * A message cut to the bound the host keeps for an outcome.
 *
 * @param text - The message.
 * @returns The message, at most {@link MAX_OUTCOME_MESSAGE_BYTES} bytes.
 */
export function outcomeMessage(text: string): string {
  return cleanText(text.replace(/[\r\n\t]+/g, " "), MAX_OUTCOME_MESSAGE_BYTES);
}

/**
 * Reads one title's `UserAudiobook`.
 *
 * @param productId - The title's product id.
 * @param runtime - The title's `durationMs`.
 * @param raw - The `UserAudiobook` object.
 * @returns The state, or `undefined` when the account has no such title or
 *   a field has the wrong type.
 */
export function readUserAudiobook(
  productId: string,
  runtime: unknown,
  raw: unknown,
): ChirpPersonal | undefined {
  const ua = asObject(raw);
  if (ua === undefined) return undefined;
  const rawId = ua["id"];
  const id =
    typeof rawId === "string"
      ? trim(rawId)
      : typeof rawId === "number" && Number.isSafeInteger(rawId)
        ? String(rawId)
        : "";
  if (id === "") return undefined;
  const entry: PersonalStateEntry = { productId, finished: "unknown", readingStatus: "none" };
  const runtimeMs = timeline(runtime);
  if (runtimeMs !== undefined && runtimeMs > 0) entry.runtimeMs = runtimeMs;

  const offset = ua["currentOverallOffsetMs"];
  if (offset !== undefined && offset !== null) {
    const position = timeline(offset);
    if (position === undefined) return undefined;
    const at = unixMs(ua["currentOverallOffsetMsRecordedAt"]);
    // A position of 0 with no time is no report; with a time it is a restart.
    if (position > 0 || at > 0) {
      entry.positionMs = position;
      if (at > 0) entry.positionChangedAtUnixMs = at;
    }
  }

  const finishedAt = ua["finishedAt"];
  if (finishedAt === null || finishedAt === undefined) {
    entry.finished = "unfinished";
  } else if (typeof finishedAt === "string") {
    entry.finished = "finished";
    const at = unixMs(finishedAt);
    if (at > 0) entry.finishedChangedAtUnixMs = at;
  } else {
    return undefined;
  }

  let rating = 0;
  // Chirp shows no rating at all (as opposed to one out of range).
  let unrated = true;
  let review = "";
  let storedReview = "";
  const rawReview = ua["userReview"];
  if (rawReview !== null && rawReview !== undefined) {
    const r = asObject(rawReview);
    if (r === undefined) return undefined;
    const stars = r["rating"];
    if (stars !== null && stars !== undefined) {
      unrated = false;
      if (typeof stars !== "number" || !Number.isSafeInteger(stars)) return undefined;
      // Chirp rates 1 to 5; anything else is not a rating the host can hold.
      if (stars >= 1 && stars <= 5) rating = stars;
    }
    const text = r["review"];
    if (text !== null && text !== undefined) {
      if (typeof text !== "string") return undefined;
      storedReview = text;
      review = cleanText(text);
    }
    const at = unixMs(r["createdAt"]);
    if (rating > 0) {
      // One overall rating on a whole-star scale without dimensions goes
      // in `ratingSteps` (see the rating scale in `index.ts`).
      entry.ratingSteps = rating;
      if (at > 0) entry.ratingsChangedAtUnixMs = at;
    }
    if (review !== "") {
      // A headline Bookclerk posted is the first paragraph; the host
      // recognizes that form against the review it sent.
      entry.reviewText = review;
      if (at > 0) entry.reviewChangedAtUnixMs = at;
    }
  }
  if (unrated) {
    // Chirp keeps no rating apart from a review, so a cleared rating leaves
    // no time behind. Report the title as seen unrated at the oldest time
    // there is: an unrated entry with no time would read as not reported,
    // and Bookclerk would keep a rating the patron took away on Chirp. As
    // the oldest time, it never outranks a rating changed in Bookclerk.
    entry.ratingsChangedAtUnixMs = SEEN_UNRATED_AT_MS;
  }
  return { entry, userAudiobookId: id, rating, review, storedReview };
}

/**
 * Reads the answer to {@link personalQuery}: one alias per asked id.
 *
 * @param answer - The parsed GraphQL answer.
 * @param ids - The ids asked, in alias order.
 * @returns The titles the account has, by product id; an alias Chirp
 *   answered `null` (an unknown or unowned title) or in another shape is
 *   left out.
 * @throws `unavailable` when the answer has no `data` object.
 */
export function parsePersonalAnswer(
  answer: unknown,
  ids: readonly string[],
): Map<string, ChirpPersonal> {
  const data = asObject(pointer(answer, "data"));
  if (data === undefined) throw shapeError("personal state answer has no data");
  const out = new Map<string, ChirpPersonal>();
  ids.forEach((id, i) => {
    if (out.has(id)) return;
    const book = asObject(data[`a${i}`]);
    if (book === undefined) return;
    const state = readUserAudiobook(id, book["durationMs"], book["currentUserUserAudiobook"]);
    if (state !== undefined) out.set(id, state);
  });
  return out;
}

/**
 * Reads one page of the account's library for a full read.
 *
 * @param answer - The parsed answer to `PERSONAL_LIBRARY_PAGE`.
 * @returns The titles' state, in Chirp's order, each product once; rows
 *   without a usable id or in another shape are left out.
 * @throws `unavailable` when the list is missing or not a list.
 */
export function parseLibraryPersonalPage(answer: unknown): {
  states: ChirpPersonal[];
  rows: number;
} {
  const items = pointer(answer, "data", "currentUserAudiobooks");
  if (!Array.isArray(items)) throw shapeError("currentUserAudiobooks is not a list");
  const seen = new Set<string>();
  const states: ChirpPersonal[] = [];
  for (const item of items) {
    const book = asObject(pointer(item, "audiobook"));
    const rawId = book?.["id"];
    const id =
      typeof rawId === "string"
        ? trim(rawId)
        : typeof rawId === "number" && Number.isSafeInteger(rawId)
          ? String(rawId)
          : "";
    if (book === undefined || !validProductId(id) || seen.has(id)) continue;
    const state = readUserAudiobook(id, book["durationMs"], item);
    if (state === undefined) continue;
    seen.add(id);
    states.push(state);
  }
  return { states, rows: items.length };
}

/**
 * Whether the host can key state by a product id.
 *
 * @param id - The id.
 * @returns True for 1 to 256 bytes with no control character.
 */
export function validProductId(id: string): boolean {
  // eslint-disable-next-line no-control-regex
  return id !== "" && UTF8.encode(id).length <= 256 && !/[\u0000-\u001f\u007f-\u009f]/.test(id);
}

/**
 * One aliased query reading several titles' state.
 *
 * @param count - How many titles.
 * @returns The document.
 */
export function personalQuery(count: number): string {
  const params = Array.from({ length: count }, (_, i) => `$id${i}: ID!`).join(", ");
  const fields = Array.from(
    { length: count },
    (_, i) =>
      `  a${i}: audiobook(id: $id${i}) { id durationMs currentUserUserAudiobook { ${Q.PERSONAL_FIELDS} } }\n`,
  ).join("");
  return `query BookclerkPersonalState(${params}) {\n${fields}}`;
}

/**
 * Reads several titles' state.
 *
 * @param client - A signed-in client.
 * @param ids - Product ids, at most a batch.
 * @returns The titles the account has, by product id.
 */
export async function fetchPersonal(
  client: ChirpClient,
  ids: readonly string[],
): Promise<Map<string, ChirpPersonal>> {
  if (ids.length === 0) return new Map();
  const variables = Object.fromEntries(ids.map((id, i) => [`id${i}`, id]));
  let answer: JsonObject;
  try {
    answer = await client.graphql(
      "BookclerkPersonalState",
      personalQuery(ids.length),
      variables,
      true,
    );
  } catch (err) {
    // Every alias failed: none of the titles is one Chirp knows.
    if (err instanceof GraphqlError && err.messages.toLowerCase().includes("not found")) {
      return new Map();
    }
    throw err;
  }
  return parsePersonalAnswer(answer, ids);
}

/**
 * Only the fields the host asked for.
 *
 * @param entry - The full entry.
 * @param fields - The fields asked.
 * @returns The entry without the others.
 */
function onlyFields(entry: PersonalStateEntry, fields: PersonalFields): PersonalStateEntry {
  const out: PersonalStateEntry = {
    productId: entry.productId,
    finished: "unknown",
    readingStatus: "none",
  };
  if (fields.position) {
    if (entry.positionMs !== undefined) out.positionMs = entry.positionMs;
    if (entry.positionChangedAtUnixMs !== undefined) {
      out.positionChangedAtUnixMs = entry.positionChangedAtUnixMs;
    }
    if (entry.runtimeMs !== undefined) out.runtimeMs = entry.runtimeMs;
  }
  if (fields.finished) {
    out.finished = entry.finished;
    if (entry.finishedChangedAtUnixMs !== undefined) {
      out.finishedChangedAtUnixMs = entry.finishedChangedAtUnixMs;
    }
  }
  if (fields.ratings) {
    if (entry.ratingSteps !== undefined) out.ratingSteps = entry.ratingSteps;
    // Kept without a rating too: it marks a title seen unrated.
    if (entry.ratingsChangedAtUnixMs !== undefined) {
      out.ratingsChangedAtUnixMs = entry.ratingsChangedAtUnixMs;
    }
  }
  if (fields.review && entry.reviewText !== undefined) {
    out.reviewText = entry.reviewText;
    if (entry.reviewChangedAtUnixMs !== undefined) {
      out.reviewChangedAtUnixMs = entry.reviewChangedAtUnixMs;
    }
  }
  return out;
}

/**
 * The client for an account the host sent credentials for.
 *
 * @param graphqlUrl - The API endpoint.
 * @param accountId - The account.
 * @param credential - The host's credential for it.
 * @param credential.accountId - The account the credential belongs to.
 * @param credential.credentials - The credential blob.
 * @returns The client.
 * @throws `unauthorized` when the credential is for another account or unreadable.
 */
function accountClient(
  graphqlUrl: string,
  accountId: string,
  credential: { accountId: string; credentials: Uint8Array },
): ChirpClient {
  if (accountId === "" || credential.accountId !== accountId) {
    throw new PluginError("unauthorized", `no credentials for account \`${accountId}\` from host`);
  }
  return new ChirpClient(graphqlUrl, readAuth(credential.credentials).access_token);
}

/**
 * The library page a read cursor names: `""` for the first, else a page
 * number from 2 this plugin wrote.
 *
 * @param cursor - The cursor.
 * @returns The page.
 * @throws `invalid_cursor` for anything else.
 */
function cursorPage(cursor: string): number {
  if (cursor === "") return 1;
  const page = /^[1-9][0-9]{0,5}$/.test(cursor) ? Number(cursor) : 0;
  if (page < 2)
    throw new PluginError("invalid_cursor", "not a personal-state page this plugin wrote");
  return page;
}

/**
 * `readPersonalState`: the asked titles in one query, or, with no ids, the
 * whole library a page at a time (Chirp has no change feed, so there is
 * no sync token).
 *
 * @param graphqlUrl - The API endpoint.
 * @param params - The host's request.
 * @returns The entries and the next cursor.
 */
export async function readPersonalState(
  graphqlUrl: string,
  params: ReadPersonalStateParams,
): Promise<ReadPersonalStateResult> {
  const client = accountClient(graphqlUrl, params.accountId, params.credential);
  if (params.productIds.length > 0) {
    const ids = [...new Set(params.productIds)].slice(0, MAX_PERSONAL_STATE_BATCH);
    const states = await fetchPersonal(client, ids);
    const entries = ids.flatMap((id) => {
      const state = states.get(id);
      return state === undefined ? [] : [onlyFields(state.entry, params.fields)];
    });
    return { entries, nextCursor: "", syncToken: "" };
  }
  const page = cursorPage(params.cursor);
  const answer = await client.graphql(
    "BookclerkPersonalLibrary",
    Q.PERSONAL_LIBRARY_PAGE,
    { page, pageSize: MAX_PERSONAL_STATE_BATCH },
    true,
  );
  const { states, rows } = parseLibraryPersonalPage(answer);
  return {
    entries: states.map((s) => onlyFields(s.entry, params.fields)),
    nextCursor: rows >= MAX_PERSONAL_STATE_BATCH ? String(page + 1) : "",
    syncToken: "",
  };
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
 * The outcome for an error a change hit.
 *
 * @param productId - The title.
 * @param err - What was thrown.
 * @returns `refused` for an answer that says no; `failed` otherwise.
 */
function failure(productId: string, err: unknown): PersonalWriteOutcome {
  if (err instanceof GraphqlError) {
    return {
      productId,
      status: "refused",
      code: "forbidden",
      message: outcomeMessage(err.message),
    };
  }
  const message = err instanceof Error ? err.message : String(err);
  const code = err instanceof PluginError ? err.code : "unavailable";
  return { productId, status: "failed", code, message: outcomeMessage(message) };
}

/**
 * The errors a mutation payload lists, as one message.
 *
 * @param answer - The answer.
 * @param field - The mutation's field.
 * @returns The messages, or `""` when there are none.
 */
export function payloadErrors(answer: unknown, field: string): string {
  const errors = pointer(answer, "data", field, "errors");
  if (!Array.isArray(errors)) return "";
  return errors
    .map((e) => (typeof e === "string" ? e : pointer(e, "message")))
    .filter((m): m is string => typeof m === "string" && m !== "")
    .join("; ");
}

/**
 * What a mutation's answer says about the change: saved, refused with the
 * errors its payload lists, or neither (no result object for the field),
 * which proves nothing was saved.
 */
export type MutationReply =
  | { readonly kind: "saved" }
  | { readonly kind: "refused"; readonly message: string }
  | { readonly kind: "missing" };

/**
 * Reads a mutation's answer. Sans-IO, so the `chirp_mutation` fuzz target
 * drives the same code.
 *
 * @param answer - The parsed answer.
 * @param field - The mutation's field.
 * @returns `refused` when the payload lists errors, `missing` when
 *   `data.<field>` is not an object, and `saved` otherwise.
 */
export function readMutationReply(answer: unknown, field: string): MutationReply {
  const errors = payloadErrors(answer, field);
  if (errors !== "") return { kind: "refused", message: errors };
  const result = pointer(answer, "data", field);
  if (typeof result !== "object" || result === null || Array.isArray(result)) {
    return { kind: "missing" };
  }
  return { kind: "saved" };
}

/**
 * Sends one mutation and checks its answer.
 *
 * @param client - A signed-in client.
 * @param name - Operation name.
 * @param query - Operation document.
 * @param field - The mutation's field.
 * @param variables - Its variables.
 * @throws {GraphqlError} when the payload lists errors.
 * @throws {PluginError} `unavailable` when the answer has no result for the
 *   field, so the change is retried rather than taken as saved.
 */
async function mutate(
  client: ChirpClient,
  name: string,
  query: string,
  field: string,
  variables: Record<string, unknown>,
): Promise<void> {
  const answer = await client.graphql(name, query, variables, true);
  const reply = readMutationReply(answer, field);
  switch (reply.kind) {
    case "saved":
      return;
    case "refused":
      throw new GraphqlError(reply.message);
    case "missing":
      throw new PluginError("unavailable", `Chirp answered ${name} with no ${field} result`);
  }
}

/**
 * The review text to post for a Bookclerk review: Chirp keeps no headline,
 * so a headline goes on its own first line. Nothing is cut: the title and
 * text each keep their own bound.
 *
 * @param entry - The change.
 * @returns The text, or `""` for no review.
 */
export function reviewToPost(entry: PersonalStateEntry): string {
  const title = cleanText(entry.reviewTitle ?? "", MAX_REVIEW_TITLE_BYTES);
  const text = cleanText(entry.reviewText ?? "");
  if (text === "") return "";
  // Each part is already within its own bound; the joined text keeps both
  // whole.
  return title === "" ? text : `${title}\n\n${text}`;
}

/**
 * Applies one change.
 *
 * @param client - A signed-in client.
 * @param change - The change.
 * @param current - The title's state on Chirp.
 * @returns The outcome.
 */
async function applyChange(
  client: ChirpClient,
  change: PersonalStateChange,
  current: ChirpPersonal,
): Promise<PersonalWriteOutcome> {
  const { entry, fields } = change;
  const productId = entry.productId;
  const positionMs = pushedPosition(entry);
  if (fields.position && positionMs !== undefined && Math.floor(positionMs) > MAX_GRAPHQL_INT) {
    return {
      productId,
      status: "refused",
      code: "invalid_params",
      message: "the position is past what Chirp can store",
    };
  }
  if (fields.position && positionMs !== undefined) {
    const at = entry.positionChangedAtUnixMs ?? 0;
    await mutate(
      client,
      "BookclerkUpdatePosition",
      Q.UPDATE_POSITION,
      "updateUserAudiobookPosition",
      {
        audiobookId: productId,
        currentOverallOffsetMs: Math.max(MIN_STORED_OFFSET_MS, Math.floor(positionMs)),
        // Unix seconds, as the app sends them.
        recordedAt: String(Math.floor((at > 0 ? at : Date.now()) / 1000)),
        reason: POSITION_REASON,
        allowUnmarkingBookAsFinished: false,
      },
    );
  }
  if (fields.finished && entry.finished !== "unknown") {
    const finished = entry.finished === "finished";
    if (finished !== (current.entry.finished === "finished")) {
      // These payloads carry no error list; a refusal is a GraphQL error.
      const [name, query, field] = finished
        ? ["BookclerkMarkFinished", Q.MARK_FINISHED, "markAudiobookFinished"]
        : ["BookclerkMarkUnfinished", Q.MARK_UNFINISHED, "markAudiobookUnfinished"];
      await mutate(client, name, query, field, { id: current.userAudiobookId });
    }
  }
  if (fields.ratings || fields.review) {
    const rawRating = fields.ratings ? (entry.ratingSteps ?? 0) : current.rating;
    const rating = rawRating >= 1 && rawRating <= 5 ? Math.floor(rawRating) : 0;
    // A rating-only change posts the stored review back exactly as Chirp
    // holds it.
    const review = fields.review ? reviewToPost(entry) : current.storedReview;
    if (fields.review && UTF8.encode(review).length > MAX_REVIEW_TEXT_BYTES) {
      // Chirp has no headline, so it is joined to the body; past the
      // host's bound the next read would cut it and pull the cut text back.
      return {
        productId,
        status: "refused",
        code: "invalid_params",
        message: "the headline and review together are longer than Bookclerk reads back",
      };
    }
    if (rating === current.rating && (!fields.review || review === current.review)) {
      return { productId, status: "applied" };
    }
    if (rating === 0 && review === "") {
      await mutate(client, "BookclerkDeleteReview", Q.DELETE_REVIEW, "deleteUserReview", {
        audiobookId: productId,
      });
    } else {
      await mutate(client, "BookclerkPostReview", Q.POST_REVIEW, "postUserReview", {
        audiobookId: productId,
        rating: rating === 0 ? null : rating,
        review: review === "" ? null : review,
      });
    }
  }
  return { productId, status: "applied" };
}

/**
 * `writePersonalState`: reads the titles' state first, then applies each
 * change in turn. A title the account does not have on Chirp is refused.
 *
 * @param graphqlUrl - The API endpoint.
 * @param params - The host's request.
 * @returns One outcome per change tried, and why Chirp stopped when it
 *   did part-way.
 * @throws `rate_limited` or `unauthorized` when Chirp stops the call before
 *   any change was answered.
 */
export async function writePersonalState(
  graphqlUrl: string,
  params: WritePersonalStateParams,
): Promise<WritePersonalStateResult> {
  const client = accountClient(graphqlUrl, params.accountId, params.credential);
  const changes: PersonalStateChange[] = [];
  const seen = new Set<string>();
  for (const change of params.changes) {
    if (seen.has(change.entry.productId) || changes.length >= MAX_PERSONAL_STATE_BATCH) continue;
    seen.add(change.entry.productId);
    changes.push(change);
  }
  const current = await fetchPersonal(
    client,
    changes.map((c) => c.entry.productId),
  );
  const outcomes: PersonalWriteOutcome[] = [];
  for (const change of changes) {
    const productId = change.entry.productId;
    const state = current.get(productId);
    if (state === undefined) {
      outcomes.push({
        productId,
        status: "refused",
        code: "not_found",
        message: "the account has no such title on Chirp",
      });
      continue;
    }
    try {
      outcomes.push(await applyChange(client, change, state));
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
