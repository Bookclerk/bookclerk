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
import * as fetchStream from "../node_modules/@bookclerk/plugin-sdk/dist/fetch-stream.js";
import * as html from "../node_modules/@bookclerk/plugin-sdk/dist/html.js";
import * as scanDelta from "../node_modules/@bookclerk/plugin-sdk/dist/scan-delta.js";
import * as scanPage from "../node_modules/@bookclerk/plugin-sdk/dist/scan-page.js";
import * as storefront from "../node_modules/@bookclerk/plugin-sdk/dist/storefront.js";

/**
 * Stand-in for the SDK's `decodeExtensibleConfig` (it lives in the module
 * that imports `cloudflare:workers`): a JSON payload as an object.
 *
 * @param cfg - The wire config.
 * @returns The decoded object, `{}` when empty or not JSON.
 */
function decodeExtensibleConfig(cfg: unknown): Record<string, unknown> {
  const payload = (cfg as { payload?: unknown } | undefined)?.payload;
  if (!(payload instanceof Uint8Array) || payload.length === 0) return {};
  try {
    const parsed: unknown = JSON.parse(new TextDecoder().decode(payload));
    return parsed !== null && typeof parsed === "object" ? (parsed as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

/** The SDK's real exports the guest uses. */
const sdk = {
  ...abi,
  ...errors,
  ...fetchStream,
  ...html,
  ...scanDelta,
  ...scanPage,
  ...storefront,
  decodeExtensibleConfig,
};

/** The SDK's error class, as the guest sees it. */
export const { PluginError } = errors;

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
  namedExports: { ...sdk, BookclerkEntrypoint: Entrypoint, StorefrontEntrypoint: Entrypoint },
});
