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

/** One title's purchase lookup, as a storefront answers it. */
type HintLookup = (query: { productId?: string }) => Promise<unknown>;

/**
 * Stand-in for `StorefrontEntrypoint`: keeps the SDK default of
 * `purchaseHints` the guest relies on, which asks `purchaseHint` for each
 * query four at a time, those with a product id first.
 */
export class Storefront extends Entrypoint {
  /**
   * A page of purchase answers, one per query in order.
   *
   * @param params - The queries.
   * @returns The answers.
   */
  async purchaseHints(params: { queries: Array<{ productId?: string }> }): Promise<unknown[]> {
    const lookup = (this as unknown as { purchaseHint: HintLookup }).purchaseHint.bind(this);
    const out: unknown[] = params.queries.map(() => null);
    const order = params.queries
      .map((query, i) => ({ i, direct: Boolean(query.productId?.trim()) }))
      .sort((a, b) => Number(b.direct) - Number(a.direct))
      .map((entry) => entry.i);
    let next = 0;
    const lane = async (): Promise<void> => {
      while (next < order.length) {
        const i = order[next++] as number;
        out[i] = await lookup(params.queries[i] ?? {});
      }
    };
    await Promise.all(Array.from({ length: Math.min(4, order.length) }, lane));
    return out;
  }
}

mock.module("@bookclerk/plugin-sdk/workerd", {
  namedExports: { ...sdk, BookclerkEntrypoint: Entrypoint, StorefrontEntrypoint: Storefront },
});
