/**
 * What plays without a press: the next book in Up next when one ends, and
 * the last unfinished book when the full player is opened by its address.
 *
 * @module
 */
import { fetchWork } from "@/lib/api";
import { fetchPlaybackProgress } from "@/lib/playback";
import type { Player } from "@/lib/player";
import { playerSettings } from "@/lib/playerSettings";
import { audioEditions, rowOffersPlay, targetFor } from "@/lib/playTarget";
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
   * Takes a book out of Up next as soon as it is heard. One that is asked
   * for but fails to open stays in it.
   *
   * @param workId - The book.
   */
  removeOnceHeard(workId: string): void;
}

/**
 * Plays the first book in Up next that can be played here, and has it
 * taken out once it is heard. Books that cannot be played yet stay in it.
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
      deps.removeOnceHeard(workId);
      return workId;
    }
  }
  return null;
}

/**
 * Calls back once, when a book that was asked for is playing. Another book
 * in its place ends the wait.
 *
 * @param player - The player that was asked.
 * @param workId - The book.
 * @param heard - Called when it plays.
 */
export function oncePlaying(
  player: Pick<Player, "state" | "subscribe">,
  workId: string,
  heard: () => void,
): void {
  let stop = () => {};
  const look = (): boolean => {
    const { target, status } = player.state;
    const plays = target?.workId === workId && status === "playing";
    const over = plays || (target !== null && target.workId !== workId);
    if (over) stop();
    if (plays) heard();
    return over;
  };
  if (!look()) stop = player.subscribe(look);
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
      removeOnceHeard: (workId) =>
        oncePlaying(player, workId, () => void upNext.remove(workId).catch(() => {})),
    })
      .catch(() => {
        // The finished book stays loaded and Up next as it was.
      })
      .finally(() => player.drop(latest));
  });
  return () => whenBookEnds(() => {});
}

/**
 * Loads the last book the listener has not finished, paused where they
 * were. A finished one is passed over: opening it would start it over and
 * take its finished mark away, which a reload must not do. A book they
 * start meanwhile is left alone.
 *
 * @param wanted - Whether it is still asked for once the answer is there.
 * @returns Whether a book is loaded now.
 */
export async function resumeLastBook(wanted: () => boolean): Promise<boolean> {
  const player = webPlayer();
  const latest = player.claim();
  // Asked again once the book was read: the player may be closed by then.
  const still = () => wanted() && latest();
  try {
    const { items } = await fetchPlaybackProgress({ limit: 1 });
    const last = items[0];
    if (last?.work_id && still()) {
      const work = await fetchWork(last.work_id);
      // That edition or none: the one Play picks may be another they
      // finished since.
      const edition = audioEditions(work).find(({ id }) => id === last.edition_id);
      if (edition && still()) {
        void player.play(targetFor(work, edition));
        // A reload is no press on Play.
        player.pause();
      }
    }
  } catch {
    // Nothing to show, unless the listener started something.
  } finally {
    player.drop(latest);
  }
  return player.state.target !== null;
}
