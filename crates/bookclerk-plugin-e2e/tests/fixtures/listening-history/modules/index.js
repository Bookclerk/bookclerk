/**
 * A remote library with a listening history of two pages (test fixture).
 *
 * The first page holds one usable session and one the host must leave out,
 * and says there is more; the second holds the rest. A cursor past the end
 * answers nothing new, so a second sync shows the host kept its place.
 */
import { RemoteLibraryEntrypoint } from "@bookclerk/plugin-sdk/workerd";

export { default } from "without.js";

/** When the first session began: 2026-03-01T10:00:00Z. */
const START = Date.UTC(2026, 2, 1, 10);

/** One hour in milliseconds. */
const HOUR = 60 * 60 * 1000;

/** The pages, by the cursor that asks for them. */
const PAGES = {
  "": {
    items: [
      {
        sessionId: "s1",
        externalUserId: "u1",
        asin: "B00HISTORY",
        startedAtUnixMs: START,
        endedAtUnixMs: START + HOUR,
        listenedSeconds: 1800,
      },
      {
        // Ends before it begins, which counts for nothing.
        sessionId: "s2",
        externalUserId: "u1",
        asin: "B00HISTORY",
        startedAtUnixMs: START + HOUR,
        endedAtUnixMs: START,
        listenedSeconds: 1800,
      },
    ],
    cursor: "one",
    more: true,
  },
  one: {
    items: [
      {
        sessionId: "s3",
        externalUserId: "u1",
        isbn: "9780000000002",
        asin: "B00HISTORY",
        startedAtUnixMs: START + 24 * HOUR,
        endedAtUnixMs: START + 25 * HOUR,
        listenedSeconds: 600.5,
      },
    ],
    cursor: "two",
    more: false,
  },
};

/** `remoteLibrary` entrypoint that answers {@link PAGES}. */
export class RemoteLibrary extends RemoteLibraryEntrypoint {
  /**
   * Reports no positions.
   *
   * @returns An empty list.
   */
  syncListening() {
    return Promise.resolve([]);
  }

  /**
   * Answers the page the cursor asks for.
   *
   * @param params - The cursor of the last page the host stored.
   * @returns The page, or an empty one past the end.
   */
  listeningSessions({ cursor }) {
    return Promise.resolve(PAGES[cursor] ?? { items: [], cursor, more: false });
  }
}
