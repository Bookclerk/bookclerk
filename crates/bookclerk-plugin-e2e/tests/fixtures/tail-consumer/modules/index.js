/**
 * A tail consumer that reports what it received (test fixture).
 *
 * `tail` reads the batch with the SDK's `parseTailItems` and answers
 * `partial` with no rejected records and, as the message, a JSON summary of
 * each item: its kind, outcome, log messages and exception names. The test
 * reads the summary from the answer, so the fixture needs no network.
 */
import {
  BookclerkEntrypoint,
  ObservabilityDestinationEntrypoint,
  observabilityOutcome,
  parseTailItems,
} from "@bookclerk/plugin-sdk/workerd";

/** `observabilityDestination` entrypoint that summarises tail batches. */
export class ObservabilityDestination extends ObservabilityDestinationEntrypoint {
  /**
   * Summarises one batch of tail items.
   *
   * @param batch - The tail batch.
   * @returns `partial` with zero rejected records and the summary.
   */
  tail(batch) {
    const items = parseTailItems(batch.body);
    const summary = items.map((item) => ({
      script: item.scriptName,
      kind: item.event.kind,
      job: item.event.jobKind ?? null,
      outcome: item.outcome,
      logs: item.logs.map((log) => log.message),
      exceptions: item.exceptions.map((error) => error.name),
    }));
    return Promise.resolve(observabilityOutcome.partial(0, JSON.stringify(summary)));
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class TailProbe extends BookclerkEntrypoint {
  /**
   * Describes the fixture.
   *
   * @returns Display name.
   */
  async describe() {
    return { displayName: "Tail probe" };
  }
}
