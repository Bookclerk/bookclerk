/**
 * Hardcover metadata provider (workerd guest).
 *
 * Exports the `metadata` entrypoint `plugin.toml` declares. The work happens
 * in `client.ts` and `hardcover.ts`; this module only reads the API key and
 * adapts their typed failures to `PluginError`.
 */

import {
  BookclerkEntrypoint,
  MetadataEntrypoint,
  PluginError,
  type HealthOk,
  type MetadataEditions,
  type MetadataEditionsParams,
  type MetadataLookupParams,
  type MetadataRecord,
  type MetadataSearchParams,
  type PluginDescribe,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";
import { editions, lookup, search, type ClientOptions } from "./client.ts";
import { MISSING_KEY, ProviderFailure, apiToken } from "./hardcover.ts";
import { VERSION } from "./version.ts";

/**
 * Runs `call`, turning a `ProviderFailure` into a `PluginError` with its code.
 *
 * @param call - The provider work.
 * @returns What `call` returns.
 * @throws {PluginError} When `call` fails.
 */
async function guarded<T>(call: () => Promise<T>): Promise<T> {
  try {
    return await call();
  } catch (err) {
    if (err instanceof ProviderFailure) {
      const details =
        err.retryAfterMs === undefined ? "" : JSON.stringify({ retryAfterMs: err.retryAfterMs });
      throw PluginError.fromWire(err.code, err.message, details);
    }
    throw err;
  }
}

/** `metadata` entrypoint: lookups, title searches and edition placement against Hardcover. */
export class Metadata extends MetadataEntrypoint<Env> {
  /**
   * How this isolate reaches Hardcover.
   *
   * @returns Client options from the granted settings.
   */
  private options(): ClientOptions {
    return {
      fetch: (url, init) => fetch(url, init),
      version: VERSION,
      apiKey: this.env.SECRETS?.["api_key"],
    };
  }

  /**
   * Reports ready without a request, so a probe never spends the key's
   * rate budget. Without a usable API key the plugin is still up, and says
   * so: every lookup then fails as unauthorized until the operator sets one.
   *
   * @returns Always ready; the detail names a missing key.
   */
  override health(): Promise<HealthOk> {
    const ready = apiToken(this.env.SECRETS?.["api_key"]) !== undefined;
    return Promise.resolve({ ok: true, detail: ready ? "" : MISSING_KEY });
  }

  /**
   * Records for the editions the given ISBNs and ASINs name.
   *
   * @param params - Identifiers, marketplace (ignored) and result cap.
   * @returns Matching records.
   */
  override lookup(params: MetadataLookupParams): Promise<MetadataRecord[]> {
    return guarded(() => lookup(this.options(), params));
  }

  /**
   * Records whose title overlaps `params.title`.
   *
   * @param params - Title, author, language (ignored) and result cap.
   * @returns Matching records.
   */
  override search(params: MetadataSearchParams): Promise<MetadataRecord[]> {
    return guarded(() => search(this.options(), params));
  }

  /**
   * For each asked ISBN or ASIN, its book's editions in the wanted carriers
   * and the ISBNs of the editions whose carrier Hardcover does not record.
   *
   * @param params - Up to 50 identifiers and the wanted carriers.
   * @returns One group per identifier Hardcover could place.
   */
  override editions(params: MetadataEditionsParams): Promise<MetadataEditions> {
    return guarded(() => editions(this.options(), params));
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class HardcoverPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "Hardcover" };
  }
}
