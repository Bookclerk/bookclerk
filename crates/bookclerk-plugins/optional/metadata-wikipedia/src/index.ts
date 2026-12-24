/**
 * Wikipedia provider of plot summaries, biographies and pictures (workerd
 * guest).
 *
 * Exports the `metadata` entrypoint `plugin.toml` declares. It answers only
 * `passages` and `person`; the work happens in `client.ts`, `wikipedia.ts`
 * and `people.ts`, and this module only adapts their typed failures to
 * `PluginError`.
 */

import {
  BookclerkEntrypoint,
  MetadataEntrypoint,
  PluginError,
  type HealthOk,
  type MetadataPassages,
  type MetadataPassagesParams,
  type MetadataPerson,
  type MetadataPersonParams,
  type PluginDescribe,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";
import { passages, person, type ClientOptions } from "./client.ts";
import { ProviderFailure } from "./wikipedia.ts";
import { VERSION } from "./version.ts";

/**
 * Runs `call`, turning a `ProviderFailure` into a `PluginError` with its code.
 *
 * @param call - The provider work.
 * @returns What `call` returns.
 * @throws {PluginError} When `call` fails.
 */
export async function guarded<T>(call: () => Promise<T>): Promise<T> {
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

/** `metadata` entrypoint: plot summaries and people from Wikipedia, found through Wikidata. */
export class Metadata extends MetadataEntrypoint<Env> {
  /**
   * How this isolate reaches Wikimedia.
   *
   * @returns Client options from the granted settings.
   */
  private options(): ClientOptions {
    return {
      fetch: (url, init) => fetch(url, init),
      version: VERSION,
      contactEmail: this.env.CONFIG.contact_email,
    };
  }

  /**
   * Reports ready without a request, so a probe never spends Wikimedia's
   * rate budget.
   *
   * @returns Always ready.
   */
  override health(): Promise<HealthOk> {
    return Promise.resolve({ ok: true, detail: "" });
  }

  /**
   * The plot section of the work's Wikipedia article in each wanted
   * language.
   *
   * @param params - The work's identifiers and the wanted languages.
   * @returns Up to one passage per language.
   */
  override passages(params: MetadataPassagesParams): Promise<MetadataPassages> {
    return guarded(() => passages(this.options(), params));
  }

  /**
   * The introduction of the person's Wikipedia article and their picture on
   * Wikimedia Commons.
   *
   * @param params - The person's name, roles, ids and works, and the wanted languages.
   * @returns At most one biography and one picture.
   */
  override person(params: MetadataPersonParams): Promise<MetadataPerson> {
    return guarded(() => person(this.options(), params));
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class WikipediaPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "Wikipedia" };
  }
}
