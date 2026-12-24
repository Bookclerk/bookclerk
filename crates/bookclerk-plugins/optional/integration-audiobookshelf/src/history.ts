/**
 * The listening sessions Audiobookshelf keeps, a page at a time.
 *
 * Audiobookshelf lists sessions by page number, the last changed first.
 * One pass walks the pages until it reaches a session no newer than the
 * last pass saw, so a sync of a long history reads only what changed. The
 * host keeps the cursor, which says where the pass is:
 *
 * - `floor`: the newest change the last finished pass saw;
 * - `newest`: the newest change this pass has seen;
 * - `page`: the page to read next.
 *
 * A session added while a pass runs pushes the others down a page. They
 * are read twice, which the host takes as the same session, and the new
 * one is newer than `newest`, so the next pass reads it.
 */

import type { ListeningSession, ListeningSessionsResult } from "@bookclerk/plugin-sdk/workerd";
import type { AbsClient, AbsSession } from "./client.ts";

/** Sessions asked for at a time; below the host's most in one reply (256). */
export const HISTORY_PAGE_SIZE = 200;

/** Where a pass over the history is. */
export interface HistoryCursor {
  /** Newest change the last finished pass saw, UTC Unix milliseconds. */
  readonly floor: number;
  /** Newest change this pass has seen. */
  readonly newest: number;
  /** The page to read next, from 0. */
  readonly page: number;
}

/** The beginning of the history. */
const BEGINNING: HistoryCursor = { floor: 0, newest: 0, page: 0 };

/**
 * Reads a cursor the host sent back.
 *
 * @param text - The cursor; empty to begin.
 * @returns Where to go on; the beginning for text this version did not
 *   write.
 */
export function parseHistoryCursor(text: string): HistoryCursor {
  const parts = /^1:(\d{1,15}):(\d{1,15}):(\d{1,9})$/.exec(text);
  if (parts === null) return BEGINNING;
  return { floor: Number(parts[1]), newest: Number(parts[2]), page: Number(parts[3]) };
}

/**
 * Writes a cursor for the host to keep.
 *
 * @param cursor - Where the pass is.
 * @returns The text {@link parseHistoryCursor} reads.
 */
export function formatHistoryCursor(cursor: HistoryCursor): string {
  return `1:${cursor.floor}:${cursor.newest}:${cursor.page}`;
}

/**
 * A time as a whole number of milliseconds a cursor and the wire can hold.
 *
 * @param ms - UTC Unix milliseconds as Audiobookshelf sent them.
 * @returns The whole milliseconds, or `null` for a time before 1970 or
 *   past the year 9999.
 */
function wholeMs(ms: number): number | null {
  const whole = Math.trunc(ms);
  return whole >= 0 && whole <= 253_402_300_799_999 ? whole : null;
}

/**
 * The host's record of one session.
 *
 * @param session - The session.
 * @returns The record; `null` for a podcast episode, or a session with no
 *   time, no usable dates or nothing that names its book.
 */
export function hostSession(session: AbsSession): ListeningSession | null {
  const startedAt = wholeMs(session.startedAt);
  const updatedAt = wholeMs(session.updatedAt);
  if (session.podcast || startedAt === null || updatedAt === null) return null;
  if (!(session.timeListening > 0)) return null;
  const asin = session.asin?.trim() ?? "";
  const isbn = session.isbn?.trim() ?? "";
  if (asin === "" && isbn === "") return null;
  return {
    sessionId: session.id,
    externalUserId: session.userId,
    ...(asin === "" ? {} : { asin }),
    ...(isbn === "" ? {} : { isbn }),
    startedAtUnixMs: startedAt,
    endedAtUnixMs: Math.max(startedAt, updatedAt),
    listenedSeconds: session.timeListening,
  };
}

/**
 * Reads the next page of a pass.
 *
 * The pass ends at a page that is not full, or at one that reaches what
 * the last pass saw. The second only counts when the page really is in
 * order of change: a server that sorts otherwise is read to its last page
 * every time.
 *
 * @param client - The Audiobookshelf client.
 * @param text - The host's cursor; empty to begin.
 * @returns The sessions, the cursor after them, and whether the pass goes on.
 * @throws {AbsFailure} When the page cannot be read.
 */
export async function readHistory(
  client: AbsClient,
  text: string,
): Promise<ListeningSessionsResult> {
  const cursor = parseHistoryCursor(text);
  const { sessions, sent } = await client.listSessions(cursor.page, HISTORY_PAGE_SIZE);
  const changes = sessions.map((session) => wholeMs(session.updatedAt) ?? 0);
  const newest = Math.max(cursor.newest, ...changes);
  const inOrder = changes.every((at, i) => i === 0 || at <= (changes[i - 1] ?? at));
  const oldest = changes.at(-1);
  const caughtUp = inOrder && oldest !== undefined && oldest < cursor.floor;
  const more = sent === HISTORY_PAGE_SIZE && !caughtUp;
  return {
    items: sessions
      .map(hostSession)
      .filter((session): session is ListeningSession => session !== null),
    cursor: formatHistoryCursor(
      more
        ? { ...cursor, newest, page: cursor.page + 1 }
        : { floor: Math.max(cursor.floor, newest), newest: 0, page: 0 },
    ),
    more,
  };
}
