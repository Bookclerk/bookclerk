/**
 * The one network call the Hardcover guest makes: a GraphQL `POST`.
 *
 * `fetch` is passed in so the unit tests can answer it; in the isolate it is
 * the global `fetch`, which the host's egress gate limits to the hosts
 * `plugin.toml` declares.
 */

import type {
  PersonalStateChange,
  PersonalStateEntry,
  PersonalTitleRef,
  PersonalWriteOutcome,
  MetadataEditions,
  MetadataEditionsParams,
  MetadataLookupParams,
  MetadataRecord,
  MetadataSearchParams,
  WantedTitles,
} from "@bookclerk/plugin-sdk/workerd";
import {
  GRAPHQL_URL,
  ProviderFailure,
  authorization,
  groupsFromPlacement,
  hardcoverId,
  planEditions,
  planLookup,
  planSearch,
  recordsFromLookup,
  recordsFromSearch,
  retryAfterMs,
  userAgent,
  type GraphqlRequest,
} from "./hardcover.ts";
import {
  booksFromMatch,
  booksToReread,
  datesMutation,
  datesOnReads,
  entriesFor,
  mutationAnswers,
  outcomesOf,
  planMatch,
  planShelf,
  planWrites,
  rowMutation,
  shelfFromBody,
  type MutationAnswer,
  type ShelfRow,
} from "./personal.ts";
import {
  planWantedBooks,
  planWantedRows,
  wantedRowsFromBody,
  wantedTitlesFromBody,
} from "./wanted.ts";

/** The subset of `fetch` the client calls. */
export type Fetch = (url: string, init: RequestInit) => Promise<Response>;

/** Longest a request may take before it is abandoned, in milliseconds (Hardcover stops queries at 30 s). */
export const REQUEST_TIMEOUT_MS = 32_000;

/**
 * Largest response body read, in bytes; twenty editions with their books,
 * or fifty placed editions with their siblings, are far smaller.
 */
export const MAX_BODY_BYTES = 8 * 1024 * 1024;

/**
 * Reads a response body, stopping as soon as it passes `max` bytes.
 *
 * The stream is cancelled once the cap is passed, so a body without
 * `Content-Length` never buffers more than `max` bytes plus one chunk.
 *
 * @param response - The response to read.
 * @param max - Most bytes accepted.
 * @returns The body, or `undefined` when it is larger than `max`.
 */
export async function readCapped(response: Response, max: number): Promise<Uint8Array | undefined> {
  const reader = response.body?.getReader();
  if (reader === undefined) return new Uint8Array();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > max) {
      await reader.cancel();
      return undefined;
    }
    chunks.push(value);
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.byteLength;
  }
  return out;
}

/** How the client reaches Hardcover. */
export interface ClientOptions {
  /** `fetch` to call. */
  fetch: Fetch;
  /** Plugin version, sent in `User-Agent`. */
  version: string;
  /** The linked account's access token, when the host handed one. */
  accessToken: string | undefined;
}

/**
 * Reads a response body as JSON, refusing one larger than `MAX_BODY_BYTES`.
 *
 * @param response - The response to read.
 * @returns The parsed body.
 * @throws {ProviderFailure} `unavailable` when the body is too large or not JSON.
 */
async function readJson(response: Response): Promise<unknown> {
  const declared = Number(response.headers.get("content-length") ?? "0");
  if (declared > MAX_BODY_BYTES) {
    throw new ProviderFailure("unavailable", "Hardcover sent a response that is too large");
  }
  let bytes: Uint8Array | undefined;
  try {
    bytes = await readCapped(response, MAX_BODY_BYTES);
  } catch (err) {
    const reason = err instanceof Error ? err.message : String(err);
    throw new ProviderFailure("unavailable", `Hardcover response failed: ${reason}`);
  }
  if (bytes === undefined) {
    throw new ProviderFailure("unavailable", "Hardcover sent a response that is too large");
  }
  try {
    return JSON.parse(new TextDecoder().decode(bytes)) as unknown;
  } catch {
    throw new ProviderFailure("unavailable", "Hardcover sent a response that is not JSON");
  }
}

/**
 * Sends one GraphQL request and reads its JSON body.
 *
 * @param options - How to reach Hardcover.
 * @param request - The query and its variables.
 * @returns The parsed body.
 * @throws {ProviderFailure} `unauthorized` without a linked account or when
 *   Hardcover refuses its token (HTTP 401 or 403), `rate_limited` on HTTP 429
 *   (with its `Retry-After`), `unavailable` when the request fails, times
 *   out or gets another error status.
 */
export async function post(options: ClientOptions, request: GraphqlRequest): Promise<unknown> {
  const auth = authorization(options.accessToken);
  let response: Response;
  try {
    response = await options.fetch(GRAPHQL_URL, {
      method: "POST",
      headers: {
        accept: "application/json",
        "content-type": "application/json",
        authorization: auth,
        "user-agent": userAgent(options.version),
      },
      body: JSON.stringify(request),
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    });
  } catch (err) {
    const reason = err instanceof Error ? err.message : String(err);
    throw new ProviderFailure("unavailable", `Hardcover request failed: ${reason}`);
  }
  if (response.status === 401 || response.status === 403) {
    await response.body?.cancel();
    throw new ProviderFailure(
      "unauthorized",
      `Hardcover refused the sign-in (HTTP ${response.status}); link the account again from Accounts`,
    );
  }
  if (response.status === 429) {
    await response.body?.cancel();
    throw new ProviderFailure(
      "rate_limited",
      "Hardcover asked for fewer requests (HTTP 429)",
      retryAfterMs(response.headers.get("retry-after"), Date.now()),
    );
  }
  if (!response.ok) {
    await response.body?.cancel();
    throw new ProviderFailure("unavailable", `Hardcover answered HTTP ${response.status}`);
  }
  return readJson(response);
}

/**
 * Answers `MetadataProvider.lookup`.
 *
 * @param options - How to reach Hardcover.
 * @param params - Lookup params from the host.
 * @returns Records for the editions the ISBNs and ASINs name; empty when no
 *   identifier is one Hardcover serves.
 * @throws {ProviderFailure} When the params are invalid or the request fails.
 */
export async function lookup(
  options: ClientOptions,
  params: MetadataLookupParams,
): Promise<MetadataRecord[]> {
  const plan = planLookup(params);
  if (plan.graphql === undefined) return [];
  return recordsFromLookup(await post(options, plan.graphql), plan);
}

/**
 * Answers `MetadataProvider.search`.
 *
 * @param options - How to reach Hardcover.
 * @param params - Search params from the host.
 * @returns Records whose title overlaps the asked title.
 * @throws {ProviderFailure} When the params are invalid or the request fails.
 */
export async function search(
  options: ClientOptions,
  params: MetadataSearchParams,
): Promise<MetadataRecord[]> {
  const plan = planSearch(params);
  return recordsFromSearch(await post(options, plan.graphql), plan);
}

/**
 * Answers `MetadataProvider.editions` with one request.
 *
 * @param options - How to reach Hardcover.
 * @param params - The identifiers to place and the wanted carriers.
 * @returns One group per asked identifier Hardcover could place.
 * @throws {ProviderFailure} When the params are invalid or the request fails.
 */
export async function editions(
  options: ClientOptions,
  params: MetadataEditionsParams,
): Promise<MetadataEditions> {
  const plan = planEditions(params);
  if (plan.graphql === undefined) return { groups: [] };
  return { groups: groupsFromPlacement(await post(options, plan.graphql), plan) };
}

/**
 * Reads the patron's Hardcover state for the asked titles: one request
 * places the titles that name no book yet, one reads the patron's rows.
 *
 * @param options - How to reach Hardcover, as the patron's account.
 * @param titles - The titles, with their identifiers and references.
 * @returns One entry per title Hardcover placed.
 * @throws {ProviderFailure} When a request fails.
 */
export async function readPersonal(
  options: ClientOptions,
  titles: readonly PersonalTitleRef[],
): Promise<PersonalStateEntry[]> {
  const plan = planMatch(titles);
  const placed = plan.graphql === undefined ? undefined : await post(options, plan.graphql);
  const books = booksFromMatch(placed, plan);
  const ids = [...new Set(books.values())];
  const shelf: Map<string, ShelfRow> =
    ids.length === 0 ? new Map() : shelfFromBody(await post(options, planShelf(ids)));
  return entriesFor(titles, books, shelf);
}

/**
 * Saves the patron's changes on Hardcover: one request reads their rows,
 * one adds, changes or removes rows, and one sets reading dates.
 *
 * @param options - How to reach Hardcover, as the patron's account.
 * @param changes - The host's changes.
 * @param today - Today, `YYYY-MM-DD`.
 * @returns One outcome per change.
 * @throws {ProviderFailure} When a request fails; the host retries every
 *   change of the call.
 */
export async function writePersonal(
  options: ClientOptions,
  changes: readonly PersonalStateChange[],
  today: string,
): Promise<PersonalWriteOutcome[]> {
  const ids = [
    ...new Set(
      changes
        .map((change) => hardcoverId(change.entry.storeRef ?? ""))
        .filter((id): id is string => id !== undefined),
    ),
  ];
  const shelf: Map<string, ShelfRow> =
    ids.length === 0 ? new Map() : shelfFromBody(await post(options, planShelf(ids)));
  const { steps, refused } = planWrites(changes, shelf, today);
  const rowRequest = rowMutation(steps);
  const rows: Map<number, MutationAnswer> =
    rowRequest === undefined
      ? new Map()
      : mutationAnswers(await post(options, rowRequest), "r", steps.length);
  // The row each step's dates go under: the one just added, or the one
  // already there.
  const rowIds = new Map<string, string>();
  steps.forEach((step, n) => {
    const added = step.row.kind === "insert" ? rows.get(n)?.id : undefined;
    const id = added ?? shelf.get(step.bookId)?.id;
    if (id !== undefined) rowIds.set(step.bookId, id);
  });
  // Hardcover may open a read of its own when a book changes shelf: dates
  // then go on that one, so one reading never shows twice.
  const unread = booksToReread(steps);
  const dated =
    unread.length === 0
      ? steps
      : datesOnReads(steps, shelfFromBody(await post(options, planShelf(unread))));
  const datesRequest = datesMutation(dated, rowIds);
  const dates: Map<number, MutationAnswer> =
    datesRequest === undefined
      ? new Map()
      : mutationAnswers(await post(options, datesRequest), "d", steps.length);
  return [...refused, ...outcomesOf(dated, rows, dates, datesRequest !== undefined)];
}

/**
 * One page of the patron's "Want to read" shelf: one request lists its rows,
 * one reads their books.
 *
 * @param options - How to reach Hardcover, as the patron's account.
 * @param cursor - The previous page's cursor; empty for the first.
 * @returns The page's titles and the next cursor.
 * @throws {ProviderFailure} When the cursor is not one of ours, or a request
 *   fails or is answered only in part.
 */
export async function listWanted(options: ClientOptions, cursor: string): Promise<WantedTitles> {
  const rows = wantedRowsFromBody(await post(options, planWantedRows(cursor)), cursor);
  const titles =
    rows.books.length === 0
      ? []
      : wantedTitlesFromBody(await post(options, planWantedBooks(rows.books)), rows.books);
  return { titles, nextCursor: rows.nextCursor };
}
