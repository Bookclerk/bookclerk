/**
 * A notifier that stalls (test fixture).
 *
 * `send` and `validateDestination` wait far longer than the host's limits
 * (30 s and 6 s), on a timer rather than a promise nothing can settle, so
 * the runtime keeps the call open instead of failing it as hung. `health`
 * answers at once, which shows the session is free again after the host
 * gives up on a stalled call.
 */
import { BookclerkEntrypoint, NotifierEntrypoint } from "@bookclerk/plugin-sdk/workerd";

/** How long a stalled call waits, in milliseconds (ten minutes). */
const STALL_MS = 10 * 60 * 1000;

/**
 * Waits `STALL_MS`, then fails.
 *
 * @returns Never settles within any host limit.
 */
function stall() {
  return new Promise((_resolve, reject) => {
    setTimeout(() => reject(new Error("stalled call finished")), STALL_MS);
  });
}

/** `notifier` entrypoint whose sends and checks never answer in time. */
export class Notifier extends NotifierEntrypoint {
  /**
   * Answers at once.
   *
   * @returns Ready.
   */
  health() {
    return Promise.resolve({ ok: true, detail: "" });
  }

  /**
   * Stalls.
   *
   * @returns Never settles in time.
   */
  send() {
    return stall();
  }

  /**
   * Stalls.
   *
   * @returns Never settles in time.
   */
  validateDestination() {
    return stall();
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class StallPlugin extends BookclerkEntrypoint {
  /**
   * Describes the fixture.
   *
   * @returns Display name.
   */
  async describe() {
    return { displayName: "Stalling notifier" };
  }
}
