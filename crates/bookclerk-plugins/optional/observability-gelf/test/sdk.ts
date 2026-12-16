/**
 * Replaces the SDK's isolate module for tests. The helpers the guest uses
 * are the SDK's real modules, loaded one by one (the package's entries
 * import `cloudflare:workers`, which only exists inside workerd), and the
 * entrypoint base classes are stand-ins that keep their bindings.
 *
 * Import this module before importing anything from `src/`.
 */

import { mock } from "node:test";

import * as abi from "../node_modules/@bookclerk/plugin-sdk/dist/abi.js";
import * as errors from "../node_modules/@bookclerk/plugin-sdk/dist/errors.js";
import * as otlp from "../node_modules/@bookclerk/plugin-sdk/dist/otlp.js";
import * as records from "../node_modules/@bookclerk/plugin-sdk/dist/records.js";

/** Stand-in for the SDK's entrypoint base classes. */
export class Entrypoint {
  /** Bindings. */
  readonly env: unknown;

  /**
   * Keeps the bindings, as `WorkerEntrypoint` does.
   *
   * @param _ctx - Execution context (unused).
   * @param env - Bindings.
   */
  constructor(_ctx: unknown, env: unknown) {
    this.env = env;
  }
}

mock.module("@bookclerk/plugin-sdk/workerd", {
  namedExports: {
    MAX_OBSERVABILITY_BATCH_BYTES: abi.MAX_OBSERVABILITY_BATCH_BYTES,
    MAX_OBSERVABILITY_MESSAGE_BYTES: abi.MAX_OBSERVABILITY_MESSAGE_BYTES,
    MAX_OBSERVABILITY_RETRY_AFTER_MS: abi.MAX_OBSERVABILITY_RETRY_AFTER_MS,
    ...errors,
    ...otlp,
    ...records,
    BookclerkEntrypoint: Entrypoint,
    connect: () => {
      throw new Error("tests replace ObservabilityDestination.connect");
    },
    ObservabilityDestinationEntrypoint: Entrypoint,
  },
});
