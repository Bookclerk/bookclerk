/**
 * A patron's own Hardcover shelves, ratings, reviews and reading dates, as
 * the host's store personal-state sync reads and writes them
 * (`docs/adr/store-personal-state.md`), without I/O.
 *
 * Hardcover keeps a patron's books as `user_books` rows (one per book, with
 * a status, a half-star rating and a review) and their reading dates as
 * `user_book_reads` rows under them. The host names titles by their
 * identifiers (`personalMatch = "identifiers"`); this module turns those
 * into Hardcover book ids, builds the requests, and maps the answers. Every
 * answer is untrusted JSON, so each field is checked before it is used.
 */

import type {
  Identifier,
  PersonalFields,
  PersonalStateChange,
  PersonalStateEntry,
  PersonalTitleRef,
  PersonalWriteOutcome,
  ReadingStatus,
} from "@bookclerk/plugin-sdk/workerd";
import {
  ProviderFailure,
  graphqlData,
  hardcoverId,
  isbn13,
  normalizeAsin,
  normalizeIsbn,
  object,
  text,
  type GraphqlRequest,
} from "./hardcover.ts";

/** Most titles one read or write names (the host's batch size). */
export const MAX_PERSONAL_TITLES = 50;

/** Longest review text sent or kept, in UTF-16 code units (the ABI's byte cap bounds it too). */
export const MAX_REVIEW_TEXT = 8192;

/** Hardcover's status ids and the shelves they are. */
const STATUS_BY_ID: ReadonlyMap<number, ReadingStatus> = new Map<number, ReadingStatus>([
  [1, "wantToRead"],
  [2, "reading"],
  [3, "read"],
  [5, "didNotFinish"],
]);

/** The Hardcover status id of each shelf. */
const ID_BY_STATUS: Readonly<Record<"wantToRead" | "reading" | "read" | "didNotFinish", number>> = {
  wantToRead: 1,
  reading: 2,
  read: 3,
  didNotFinish: 5,
};

/** The `user_books` columns a read selects. */
const USER_BOOK_FIELDS = `id book_id status_id rating review_markdown review_raw reviewed_at updated_at
user_book_reads(order_by: {id: desc}, limit: 1) { id started_at finished_at }`;

/** How a read finds each asked title's Hardcover book. */
export interface MatchPlan {
  /** The request that resolves editions, ISBNs and ASINs to books, when any title needs it. */
  graphql: GraphqlRequest | undefined;
  /** The asked titles, in order. */
  titles: readonly PersonalTitleRef[];
}

/**
 * The book id a title already names: the reference an earlier read gave,
 * else its Hardcover book identifier.
 *
 * @param title - One asked title.
 * @returns The book id, or `undefined`.
 */
export function knownBook(title: PersonalTitleRef): string | undefined {
  const ref = hardcoverId(title.storeRef);
  if (ref !== undefined) return ref;
  for (const id of title.identifiers) {
    if (id.scheme === "hardcoverBook") {
      const book = hardcoverId(id.value);
      if (book !== undefined) return book;
    }
  }
  return undefined;
}

/**
 * The edition ids, ISBN-13s and ASINs of the titles whose book is not
 * known yet.
 *
 * @param titles - The asked titles.
 * @returns Each kind, without repeats.
 */
function unresolved(titles: readonly PersonalTitleRef[]): {
  editions: number[];
  isbns: string[];
  asins: string[];
} {
  const editions = new Set<number>();
  const isbns = new Set<string>();
  const asins = new Set<string>();
  for (const title of titles) {
    if (knownBook(title) !== undefined) continue;
    for (const id of title.identifiers) addIdentifier(id, editions, isbns, asins);
  }
  return { editions: [...editions], isbns: [...isbns], asins: [...asins] };
}

/**
 * Files one identifier under the lookup it needs.
 *
 * @param id - The identifier.
 * @param editions - Hardcover edition ids.
 * @param isbns - ISBN-13s.
 * @param asins - ASINs.
 */
function addIdentifier(
  id: Identifier,
  editions: Set<number>,
  isbns: Set<string>,
  asins: Set<string>,
): void {
  switch (id.scheme) {
    case "hardcoverEdition": {
      const edition = hardcoverId(id.value);
      if (edition !== undefined) editions.add(Number(edition));
      break;
    }
    case "isbn": {
      const bare = normalizeIsbn(id.value);
      if (bare !== undefined) isbns.add(isbn13(bare));
      break;
    }
    case "asin": {
      const asin = normalizeAsin(id.value);
      if (asin !== undefined) asins.add(asin);
      break;
    }
    case "hardcoverBook":
    case "openLibraryEdition":
    case "openLibraryWork":
    case "catalogEdition":
    case "catalogWork":
    case "sourceEdition":
    case "sourceWork":
      break;
  }
}

/**
 * Plans the lookup of the asked titles' books.
 *
 * @param titles - The titles the host asked about.
 * @returns The plan; no request when every title names its book.
 * @throws {ProviderFailure} `invalid_params` for more than
 *   {@link MAX_PERSONAL_TITLES} titles.
 */
export function planMatch(titles: readonly PersonalTitleRef[]): MatchPlan {
  if (titles.length > MAX_PERSONAL_TITLES) {
    throw new ProviderFailure(
      "invalid_params",
      `at most ${MAX_PERSONAL_TITLES} titles per call, got ${titles.length}`,
    );
  }
  const { editions, isbns, asins } = unresolved(titles);
  if (editions.length + isbns.length + asins.length === 0) {
    return { graphql: undefined, titles };
  }
  return {
    graphql: {
      query: `query PersonalMatch($editions: [Int!]!, $isbns: [String!]!, $asins: [String!]!) {
byEdition: editions(where: {id: {_in: $editions}}) { id book_id }
byIsbn: editions(where: {isbn_13: {_in: $isbns}}) { isbn_13 book_id }
byAsin: editions(where: {asin: {_in: $asins}}) { asin book_id }
}`,
      variables: { editions, isbns, asins },
    },
    titles,
  };
}

/**
 * The book each asked title is, by the title's product id: its known book,
 * else the first of its edition, ISBN and ASIN that Hardcover placed. Each
 * book answers for one title only.
 *
 * @param body - The match answer, or `undefined` when no request was needed.
 * @param plan - The plan it answers.
 * @returns Book ids by product id; a title Hardcover does not know is left out.
 * @throws {ProviderFailure} As {@link graphqlData}.
 */
export function booksFromMatch(body: unknown, plan: MatchPlan): Map<string, string> {
  const byKey = new Map<string, string>();
  if (body !== undefined) {
    const data = graphqlData(body);
    const rows = (field: string, key: string, prefix: string): void => {
      const list = Array.isArray(data[field]) ? (data[field] as unknown[]) : [];
      for (const value of list.slice(0, 4 * MAX_PERSONAL_TITLES * 16)) {
        const row = object(value);
        const book = hardcoverId(row?.["book_id"]);
        if (row === undefined || book === undefined) continue;
        const raw = row[key];
        const id =
          key === "id" ? hardcoverId(raw) : key === "asin" ? normalizeAsin(text(raw) ?? "") : raw;
        if (typeof id !== "string") continue;
        const keyed = `${prefix}:${key === "isbn_13" ? (normalizeIsbn(id) ?? "") : id}`;
        if (!byKey.has(keyed)) byKey.set(keyed, book);
      }
    };
    rows("byEdition", "id", "e");
    rows("byIsbn", "isbn_13", "i");
    rows("byAsin", "asin", "a");
  }
  // One book answers for one title: a second title that finds the same
  // book (two library works sharing an ISBN) stays unmatched, so their
  // shelves never leak into each other. Titles the store already matched
  // (a stored reference, which the host also holds them to) claim their
  // book first, then titles whose Hardcover book id is among their
  // identifiers, then titles found by edition, ISBN or ASIN.
  const out = new Map<string, string>();
  const claimed = new Set<string>();
  const claim = (title: PersonalTitleRef, book: string | undefined): void => {
    if (book !== undefined && !out.has(title.productId) && !claimed.has(book)) {
      out.set(title.productId, book);
      claimed.add(book);
    }
  };
  for (const title of plan.titles) claim(title, hardcoverId(title.storeRef));
  for (const title of plan.titles) {
    if (hardcoverId(title.storeRef) === undefined) claim(title, knownBook(title));
  }
  for (const title of plan.titles) {
    if (knownBook(title) !== undefined) continue;
    for (const id of title.identifiers) {
      const book = byKey.get(matchKey(id) ?? "");
      if (book !== undefined) {
        if (!claimed.has(book)) {
          out.set(title.productId, book);
          claimed.add(book);
        }
        break;
      }
    }
  }
  return out;
}

/**
 * The key {@link booksFromMatch} files an identifier's answer under.
 *
 * @param id - The identifier.
 * @returns The key, or `undefined` for one the match does not look up.
 */
function matchKey(id: Identifier): string | undefined {
  switch (id.scheme) {
    case "hardcoverEdition": {
      const edition = hardcoverId(id.value);
      return edition === undefined ? undefined : `e:${edition}`;
    }
    case "isbn": {
      const bare = normalizeIsbn(id.value);
      return bare === undefined ? undefined : `i:${isbn13(bare)}`;
    }
    case "asin": {
      const asin = normalizeAsin(id.value);
      return asin === undefined ? undefined : `a:${asin}`;
    }
    case "hardcoverBook":
    case "openLibraryEdition":
    case "openLibraryWork":
    case "catalogEdition":
    case "catalogWork":
    case "sourceEdition":
    case "sourceWork":
      return undefined;
  }
}

/**
 * The request that reads the signed-in patron's rows for `books`.
 *
 * @param books - Hardcover book ids.
 * @returns The request.
 */
export function planShelf(books: readonly string[]): GraphqlRequest {
  return {
    query: `query PersonalShelf($books: [Int!]!) {
me { user_books(where: {book_id: {_in: $books}}) { ${USER_BOOK_FIELDS} } }
}`,
    variables: { books: books.map(Number) },
  };
}

/** One of the patron's Hardcover rows, checked. */
export interface ShelfRow {
  /** The `user_books` id. */
  id: string;
  /** The book. */
  bookId: string;
  /** The shelf, `unknown` for a status this plugin does not map. */
  status: ReadingStatus;
  /** The rating in half stars, 1 to 10, when rated. */
  halves: number | undefined;
  /** The review text, when written. */
  review: string | undefined;
  /** When the review was written, unix milliseconds. */
  reviewedAtMs: number | undefined;
  /** When the row last changed, unix milliseconds. */
  updatedAtMs: number | undefined;
  /** The latest read's id, when the patron has one. */
  readId: string | undefined;
  /** The latest read's start day. */
  startedOn: string | undefined;
  /** The latest read's finish day. */
  finishedOn: string | undefined;
}

/**
 * A `YYYY-MM-DD` day from an untrusted value (a date, or the date part of
 * a timestamp), when it is a real date.
 *
 * @param value - Untrusted JSON value.
 * @returns The day, or `undefined`.
 */
export function day(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const match = /^(\d{4})-(\d{2})-(\d{2})(?:$|[T ])/.exec(value);
  if (match === null) return undefined;
  const [, y, m, d] = match;
  const year = Number(y);
  const month = Number(m);
  const date = Number(d);
  if (year < 1000 || month < 1 || month > 12 || date < 1) return undefined;
  const last = new Date(Date.UTC(year, month, 0)).getUTCDate();
  return date <= last ? `${y}-${m}-${d}` : undefined;
}

/**
 * Unix milliseconds from an untrusted timestamp or date, when readable and
 * after 1970.
 *
 * @param value - Untrusted JSON value.
 * @returns The time, or `undefined`.
 */
export function instant(value: unknown): number | undefined {
  if (typeof value !== "string" || value.length > 64) return undefined;
  // Hasura's `timestamp` has no zone; Hardcover keeps UTC.
  const zoned = /[zZ]|[+-]\d{2}:?\d{2}$/.test(value) ? value : `${value}Z`;
  const at = Date.parse(
    zoned.includes("T") || zoned.length <= 11 ? zoned : zoned.replace(" ", "T"),
  );
  return Number.isFinite(at) && at > 0 ? at : undefined;
}

/**
 * Reads the patron's rows from a shelf answer.
 *
 * A shelf read is authoritative: a title missing from it reads as off
 * every shelf. So an answer that carries any GraphQL error, or no
 * `me.user_books` list, fails the read rather than unshelve every title.
 *
 * @param body - Parsed JSON body.
 * @returns The rows by book id; the first row wins for a book listed twice.
 * @throws {ProviderFailure} As {@link graphqlData}; `unavailable` for a
 *   partial answer (data with errors) or one without the shelf list.
 */
export function shelfFromBody(body: unknown): Map<string, ShelfRow> {
  const data = graphqlData(body);
  const errors = object(body)?.["errors"];
  if (Array.isArray(errors) && errors.length > 0) {
    throw new ProviderFailure("unavailable", "Hardcover answered the shelf read with an error");
  }
  const me = Array.isArray(data["me"]) ? object(data["me"][0]) : object(data["me"]);
  const books = me?.["user_books"];
  if (!Array.isArray(books)) {
    throw new ProviderFailure("unavailable", "Hardcover sent no shelf for the account");
  }
  const list = books as unknown[];
  const out = new Map<string, ShelfRow>();
  for (const value of list.slice(0, MAX_PERSONAL_TITLES * 4)) {
    const row = object(value);
    const id = hardcoverId(row?.["id"]);
    const bookId = hardcoverId(row?.["book_id"]);
    if (row === undefined || id === undefined || bookId === undefined || out.has(bookId)) continue;
    const statusId = row["status_id"];
    const status =
      typeof statusId === "number" ? (STATUS_BY_ID.get(statusId) ?? "unknown") : "unknown";
    const rating = row["rating"];
    const halves =
      typeof rating === "number" && Number.isFinite(rating) && rating >= 0.25 && rating <= 5
        ? Math.round(rating * 2)
        : typeof rating === "string" && /^\d(\.\d+)?$/.test(rating) && Number(rating) >= 0.25
          ? Math.min(10, Math.round(Number(rating) * 2))
          : undefined;
    const reads = Array.isArray(row["user_book_reads"]) ? row["user_book_reads"] : [];
    const read = object(reads[0]);
    out.set(bookId, {
      id,
      bookId,
      status,
      halves,
      // The review as written (`review_markdown`, the field a write sets),
      // so what was sent reads back the same; older reviews may have only
      // the plain-text copy.
      review: reviewText(row["review_markdown"]) ?? reviewText(row["review_raw"]),
      reviewedAtMs: instant(row["reviewed_at"]),
      updatedAtMs: instant(row["updated_at"]),
      readId: hardcoverId(read?.["id"]),
      startedOn: day(read?.["started_at"]),
      finishedOn: day(read?.["finished_at"]),
    });
  }
  return out;
}

/** Control characters a review may not carry: all but tab and line breaks. */
const STRAY_CONTROL = /[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F]/g;

/**
 * A review as the host takes it: trimmed, capped at the ABI's byte limit,
 * and with every control character but tab and line breaks turned into a
 * space, since the host refuses a whole read that carries one.
 *
 * @param value - Untrusted JSON value.
 * @returns The review text, or `undefined` when there is none.
 */
export function reviewText(value: unknown): string | undefined {
  const raw = typeof value === "string" ? value.replace(STRAY_CONTROL, " ") : value;
  return text(raw, MAX_REVIEW_TEXT);
}

/**
 * The entries a read answers: one per title Hardcover placed, carrying the
 * book id as its reference so the host can write it later, with the
 * patron's shelf, rating, review and dates when they have a row, and no
 * shelf when they do not.
 *
 * @param titles - The asked titles.
 * @param books - Their books, from {@link booksFromMatch}.
 * @param shelf - The patron's rows, from {@link shelfFromBody}.
 * @returns The entries, in title order.
 */
export function entriesFor(
  titles: readonly PersonalTitleRef[],
  books: ReadonlyMap<string, string>,
  shelf: ReadonlyMap<string, ShelfRow>,
): PersonalStateEntry[] {
  const out: PersonalStateEntry[] = [];
  for (const title of titles) {
    const book = books.get(title.productId);
    if (book === undefined) continue;
    const row = shelf.get(book);
    if (row === undefined) {
      // Placed but not on any shelf: the patron removed it, or never added it.
      out.push({
        productId: title.productId,
        storeRef: book,
        finished: "unknown",
        readingStatus: "none",
      });
      continue;
    }
    const changed = row.updatedAtMs;
    const entry: PersonalStateEntry = {
      productId: title.productId,
      storeRef: book,
      finished: "unknown",
      readingStatus: row.status,
      ...(changed === undefined ? {} : { readingStatusChangedAtUnixMs: changed }),
      ratingSteps: row.halves ?? 0,
      ...(changed === undefined ? {} : { ratingsChangedAtUnixMs: changed }),
      ...(row.startedOn === undefined ? {} : { startedOn: row.startedOn }),
      ...(row.finishedOn === undefined ? {} : { finishedOn: row.finishedOn }),
      ...(changed === undefined ? {} : { readingDatesChangedAtUnixMs: changed }),
    };
    if (row.review !== undefined) {
      entry.reviewText = row.review;
      const at = row.reviewedAtMs ?? changed;
      if (at !== undefined) entry.reviewChangedAtUnixMs = at;
    }
    out.push(entry);
  }
  return out;
}

/** One change, resolved against the patron's rows. */
export interface WriteStep {
  /** The change's product id. */
  productId: string;
  /** The book. */
  bookId: string;
  /** What to do with the `user_books` row. */
  row:
    | { kind: "insert"; object: Record<string, unknown> }
    | { kind: "update"; id: string; object: Record<string, unknown> }
    | { kind: "delete"; id: string }
    | { kind: "none" };
  /** What to do with the latest read, once the row exists. */
  dates:
    | { kind: "insert"; dates: Record<string, string | null> }
    | { kind: "update"; id: string; dates: Record<string, string | null> }
    | { kind: "none" };
}

/**
 * Plans the writes for `changes`: a row is added for a book not on a shelf,
 * changed for one that is, and removed when the patron took it off every
 * shelf; dates go to the latest read, or to a new one.
 *
 * @param changes - The host's changes.
 * @param shelf - The patron's rows for the changes' books.
 * @param today - Today, `YYYY-MM-DD`, for a review's date.
 * @returns The steps, and the outcomes of changes refused up front.
 */
export function planWrites(
  changes: readonly PersonalStateChange[],
  shelf: ReadonlyMap<string, ShelfRow>,
  today: string,
): { steps: WriteStep[]; refused: PersonalWriteOutcome[] } {
  const steps: WriteStep[] = [];
  const refused: PersonalWriteOutcome[] = [];
  for (const change of changes.slice(0, MAX_PERSONAL_TITLES)) {
    const { fields, entry } = change;
    const bookId = hardcoverId(entry.storeRef ?? "");
    if (bookId === undefined) {
      refused.push({
        productId: entry.productId,
        status: "refused",
        code: "not_matched",
        message: "Hardcover has not matched this title to a book",
      });
      continue;
    }
    const existing = shelf.get(bookId);
    const object: Record<string, unknown> = {};
    let remove = false;
    if (fields.readingStatus) {
      if (entry.readingStatus === "none") remove = true;
      else if (entry.readingStatus !== "unknown") {
        object["status_id"] = ID_BY_STATUS[entry.readingStatus];
      }
    }
    if (fields.ratings) {
      const steps = entry.ratingSteps ?? 0;
      object["rating"] = steps >= 1 && steps <= 10 ? steps / 2 : null;
    }
    if (fields.review) {
      const review = text(entry.reviewText, MAX_REVIEW_TEXT);
      if (review !== undefined) {
        object["review_markdown"] = review;
        object["reviewed_at"] = today;
      }
    }
    const dates: Record<string, string | null> = {};
    if (fields.readingDates) {
      dates["started_at"] = day(entry.startedOn) ?? null;
      dates["finished_at"] = day(entry.finishedOn) ?? null;
    }
    const hasDates = Object.keys(dates).length > 0;
    let row: WriteStep["row"];
    if (remove) {
      row = existing === undefined ? { kind: "none" } : { kind: "delete", id: existing.id };
    } else if (existing !== undefined) {
      row =
        Object.keys(object).length === 0
          ? { kind: "none" }
          : { kind: "update", id: existing.id, object };
    } else if (Object.keys(object).length > 0 || hasDates) {
      // A new row needs a shelf. Dates with a finish day go on "read";
      // anything else without a shelf is refused rather than shelved by
      // guess (the host sends a finished work as read).
      if (object["status_id"] === undefined) {
        if (!dates["finished_at"]) {
          refused.push({
            productId: entry.productId,
            status: "refused",
            code: "not_shelved",
            message: "Hardcover keeps a rating, review or dates only for a book on a shelf",
          });
          continue;
        }
        object["status_id"] = ID_BY_STATUS.read;
      }
      row = { kind: "insert", object: { ...object, book_id: Number(bookId) } };
    } else {
      row = { kind: "none" };
    }
    const anyDate = dates["started_at"] != null || dates["finished_at"] != null;
    let dateStep: WriteStep["dates"] = { kind: "none" };
    if (!remove && hasDates) {
      if (existing?.readId !== undefined) dateStep = { kind: "update", id: existing.readId, dates };
      else if (anyDate) dateStep = { kind: "insert", dates };
    }
    steps.push({ productId: entry.productId, bookId, row, dates: dateStep });
  }
  return { steps, refused };
}

/**
 * The mutation for the row steps, one aliased field per step that changes
 * a row.
 *
 * @param steps - The planned steps.
 * @returns The request, or `undefined` when no row changes.
 */
export function rowMutation(steps: readonly WriteStep[]): GraphqlRequest | undefined {
  const parts: string[] = [];
  const variables: Record<string, unknown> = {};
  steps.forEach((step, n) => {
    switch (step.row.kind) {
      case "insert":
        variables[`o${n}`] = step.row.object;
        parts.push(`r${n}: insert_user_book(object: $o${n}) { id error }`);
        break;
      case "update":
        variables[`o${n}`] = step.row.object;
        variables[`i${n}`] = Number(step.row.id);
        parts.push(`r${n}: update_user_book(id: $i${n}, object: $o${n}) { id error }`);
        break;
      case "delete":
        variables[`i${n}`] = Number(step.row.id);
        parts.push(`r${n}: delete_user_book(id: $i${n}) { id }`);
        break;
      case "none":
        break;
    }
  });
  if (parts.length === 0) return undefined;
  const declared = Object.keys(variables)
    .map((name) =>
      name.startsWith("o")
        ? `$${name}: ${steps[Number(name.slice(1))]?.row.kind === "insert" ? "UserBookCreateInput!" : "UserBookUpdateInput!"}`
        : `$${name}: Int!`,
    )
    .join(", ");
  return { query: `mutation PersonalRows(${declared}) {\n${parts.join("\n")}\n}`, variables };
}

/**
 * The mutation for the date steps, given each step's row id.
 *
 * @param steps - The planned steps.
 * @param rowIds - The `user_books` id of each step's book, once its row exists.
 * @returns The request, or `undefined` when no dates change.
 */
export function datesMutation(
  steps: readonly WriteStep[],
  rowIds: ReadonlyMap<string, string>,
): GraphqlRequest | undefined {
  const parts: string[] = [];
  const declared: string[] = [];
  const variables: Record<string, unknown> = {};
  steps.forEach((step, n) => {
    if (step.dates.kind === "update") {
      variables[`d${n}`] = step.dates.dates;
      variables[`i${n}`] = Number(step.dates.id);
      declared.push(`$d${n}: DatesReadInput!`, `$i${n}: Int!`);
      parts.push(`d${n}: update_user_book_read(id: $i${n}, object: $d${n}) { id error }`);
    } else if (step.dates.kind === "insert") {
      const rowId = rowIds.get(step.bookId);
      if (rowId === undefined) return;
      variables[`d${n}`] = step.dates.dates;
      variables[`u${n}`] = Number(rowId);
      declared.push(`$d${n}: DatesReadInput!`, `$u${n}: Int!`);
      parts.push(
        `d${n}: insert_user_book_read(user_book_id: $u${n}, user_book_read: $d${n}) { id error }`,
      );
    }
  });
  if (parts.length === 0) return undefined;
  return {
    query: `mutation PersonalDates(${declared.join(", ")}) {\n${parts.join("\n")}\n}`,
    variables,
  };
}

/**
 * The books whose reads to look at again before their dates are written:
 * those with dates for a new read whose row this write also changes.
 *
 * @param steps - The planned steps.
 * @returns Their book ids.
 */
export function booksToReread(steps: readonly WriteStep[]): string[] {
  return steps
    .filter((step) => step.dates.kind === "insert" && step.row.kind !== "none")
    .map((step) => step.bookId);
}

/**
 * The steps with dates planned for a new read moved to the read the book
 * has by now, when it has one.
 *
 * @param steps - The planned steps.
 * @param shelf - The books' rows, read after the row mutation.
 * @returns The steps, in the same order.
 */
export function datesOnReads(
  steps: readonly WriteStep[],
  shelf: ReadonlyMap<string, ShelfRow>,
): WriteStep[] {
  return steps.map((step) => {
    if (step.dates.kind !== "insert") return step;
    const readId = shelf.get(step.bookId)?.readId;
    return readId === undefined
      ? step
      : { ...step, dates: { kind: "update", id: readId, dates: step.dates.dates } };
  });
}

/** What Hardcover said to one aliased mutation. */
export interface MutationAnswer {
  /** The row's id, when it answered one. */
  id: string | undefined;
  /** Hardcover's error text, when it refused. */
  error: string | undefined;
}

/**
 * Reads the aliased answers of a mutation.
 *
 * @param body - Parsed JSON body.
 * @param prefix - The aliases' letter (`r` or `d`).
 * @param count - How many steps there were.
 * @returns The answers by step index; a step with no answer is left out.
 * @throws {ProviderFailure} As {@link graphqlData}.
 */
export function mutationAnswers(
  body: unknown,
  prefix: "r" | "d",
  count: number,
): Map<number, MutationAnswer> {
  const data = graphqlData(body);
  const out = new Map<number, MutationAnswer>();
  for (let n = 0; n < Math.min(count, MAX_PERSONAL_TITLES); n++) {
    const answer = object(data[`${prefix}${n}`]);
    if (answer === undefined) continue;
    const error = text(answer["error"], 200)?.replace(/[^ -~]/g, "?");
    out.set(n, { id: hardcoverId(answer["id"]), error });
  }
  return out;
}

/**
 * One outcome per step from the row and date answers.
 *
 * @param steps - The planned steps.
 * @param rows - The row mutation's answers (empty when none was sent).
 * @param dates - The date mutation's answers (empty when none was sent).
 * @param datesSent - Whether a date mutation was sent.
 * @returns The outcomes, in step order.
 */
export function outcomesOf(
  steps: readonly WriteStep[],
  rows: ReadonlyMap<number, MutationAnswer>,
  dates: ReadonlyMap<number, MutationAnswer>,
  datesSent: boolean,
): PersonalWriteOutcome[] {
  return steps.map((step, n): PersonalWriteOutcome => {
    const parts: (MutationAnswer | undefined | "skipped")[] = [
      step.row.kind === "none" ? "skipped" : rows.get(n),
      step.dates.kind === "none" ? "skipped" : datesSent ? dates.get(n) : undefined,
    ];
    const refusal = parts.find((p) => p !== "skipped" && p?.error !== undefined);
    if (refusal !== undefined && refusal !== "skipped") {
      return {
        productId: step.productId,
        status: "refused",
        code: "hardcover_refused",
        message: `Hardcover refused the change: ${refusal.error ?? ""}`,
      };
    }
    if (parts.some((p) => p === undefined)) {
      return { productId: step.productId, status: "failed", message: "Hardcover did not answer" };
    }
    return { productId: step.productId, status: "applied" };
  });
}

/**
 * Hardcover's logo for Accounts and Settings; the host downloads it and
 * serves its own copy, so the browser never loads it from Google.
 */
export const LOGO_URL = "https://www.google.com/s2/favicons?domain=hardcover.app&sz=128";

/**
 * The parts of a patron's own state Hardcover keeps and the plugin syncs:
 * shelf, half-star rating, review and reading dates. Hardcover has no
 * listening position, narration or story ratings, or finished flag apart
 * from the `read` shelf.
 */
export const PERSONAL_FIELDS: PersonalFields = {
  position: false,
  finished: false,
  ratings: true,
  review: true,
  readingStatus: true,
  readingDates: true,
};

/**
 * An entry with only the asked fields filled; the rest read as not
 * reported.
 *
 * @param entry - The full entry.
 * @param fields - The fields the host asked for.
 * @returns The trimmed entry.
 */
export function onlyFields(entry: PersonalStateEntry, fields: PersonalFields): PersonalStateEntry {
  const out: PersonalStateEntry = {
    productId: entry.productId,
    finished: "unknown",
    readingStatus: fields.readingStatus ? entry.readingStatus : "unknown",
  };
  if (entry.storeRef !== undefined) out.storeRef = entry.storeRef;
  if (fields.readingStatus && entry.readingStatusChangedAtUnixMs !== undefined) {
    out.readingStatusChangedAtUnixMs = entry.readingStatusChangedAtUnixMs;
  }
  if (fields.ratings) {
    if (entry.ratingSteps !== undefined) out.ratingSteps = entry.ratingSteps;
    if (entry.ratingsChangedAtUnixMs !== undefined) {
      out.ratingsChangedAtUnixMs = entry.ratingsChangedAtUnixMs;
    }
  }
  if (fields.review) {
    if (entry.reviewText !== undefined) out.reviewText = entry.reviewText;
    if (entry.reviewChangedAtUnixMs !== undefined) {
      out.reviewChangedAtUnixMs = entry.reviewChangedAtUnixMs;
    }
  }
  if (fields.readingDates) {
    if (entry.startedOn !== undefined) out.startedOn = entry.startedOn;
    if (entry.finishedOn !== undefined) out.finishedOn = entry.finishedOn;
    if (entry.readingDatesChangedAtUnixMs !== undefined) {
      out.readingDatesChangedAtUnixMs = entry.readingDatesChangedAtUnixMs;
    }
  }
  return out;
}
