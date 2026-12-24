/**
 * What plays without a press: the next book in Up next when one ends, and
 * the book heard last when the full player is opened by its address.
 *
 * @module
 */
import { fetchPlaybackProgress } from "@/lib/playback";
import { playerSettings } from "@/lib/playerSettings";
import { rowOffersPlay } from "@/lib/playTarget";
import { upNext } from "@/lib/upNext";
import { startWork, webPlayer, whenBookEnds, type StartedWork } from "@/lib/webPlayer";

/** Most books that turn out to have no audio here that are passed over. */
const MOST_PASSED = 5;

/** What {@link playFirst} needs. */
export interface GoOnDeps {
  /** Whether the listener still wants to go on, and chose nothing else. */
  wanted(): boolean;
  /**
   * Reads the books in Up next that the library lists as playable here.
   *
   * @returns Their work ids, the next one first.
   */
  list(): Promise<string[]>;
  /**
   * Plays a book.
   *
   * @param workId - The book.
   * @returns How that ended.
   */
  play(workId: string): Promise<StartedWork>;
  /**
   * Takes a book out of Up next.
   *
   * @param workId - The book.
   */
  remove(workId: string): Promise<void>;
}

/**
 * Plays the first book in Up next that can be played here, and takes it
 * out once it was started. Books that cannot be played yet stay in it.
 *
 * @param deps - Where the books come from.
 * @returns The book started; `null` when there was none.
 */
export async function playFirst(deps: GoOnDeps): Promise<string | null> {
  if (!deps.wanted()) return null;
  const works = await deps.list();
  for (const workId of works.slice(0, MOST_PASSED)) {
    if (!deps.wanted()) return null;
    const { outcome } = await deps.play(workId);
    if (outcome === "overtaken") return null;
    if (outcome === "started") {
      await deps.remove(workId);
      return workId;
    }
  }
  return null;
}

/**
 * Goes on to the next book in Up next when one ends by itself.
 *
 * @returns Stops doing so.
 */
export function goOnWhenBookEnds(): () => void {
  whenBookEnds(() => {
    if (!playerSettings().goOn) return;
    const player = webPlayer();
    // Whatever the listener presses from here on comes first.
    const latest = player.claim();
    const wanted = () => playerSettings().goOn && latest();
    void playFirst({
      wanted,
      list: async () => (await upNext.read()).filter(rowOffersPlay).map((work) => work.id),
      play: (workId) => startWork(workId, wanted),
      remove: (workId) => upNext.remove(workId),
    })
      .catch(() => {
        // The finished book stays loaded and Up next as it was.
      })
      .finally(() => player.drop(latest));
  });
  return () => whenBookEnds(() => {});
}

/**
 * Loads the book the listener heard last, paused where they were. A book
 * they start meanwhile is left alone.
 *
 * @param wanted - Whether it is still asked for once the answer is there.
 * @returns Whether a book is loaded now.
 */
export async function resumeLastBook(wanted: () => boolean): Promise<boolean> {
  const player = webPlayer();
  const latest = player.claim();
  try {
    const { items } = await fetchPlaybackProgress({ limit: 1 });
    const workId = items[0]?.work_id;
    if (workId && wanted() && latest()) {
      const { outcome } = await startWork(workId, latest);
      // A reload is no press on Play.
      if (outcome === "started") player.pause();
    }
  } catch {
    // Nothing to show, unless the listener started something.
  } finally {
    player.drop(latest);
  }
  return player.state.target !== null;
}
