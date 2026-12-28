/**
 * Global catalog provider (workerd guest).
 *
 * Exports the `metadata` entrypoint `plugin.toml` declares. The work happens
 * in `books.ts`, `client.ts` and `protocol.ts`; this module only keeps the
 * connection and adapts typed failures to `PluginError`. Its schedule runs
 * `claims.ts`, `contribute.ts` and `heard.ts`, which share neither
 * connection nor key with the lookups.
 */

import {
  BookclerkEntrypoint,
  MetadataEntrypoint,
  PluginError,
  normalizeLanguage,
  type HealthOk,
  type MetadataEditions,
  type MetadataEditionsParams,
  type MetadataLookupParams,
  type MetadataPassages,
  type MetadataPassagesParams,
  type MetadataPerson,
  type MetadataPersonParams,
  type MetadataRecord,
  type MetadataSearchParams,
  type PluginDescribe,
  type ScheduledFire,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";
import { editions, lookup, passages, person, search } from "./books.ts";
import { claimListings } from "./claims.ts";
import { CatalogClient } from "./client.ts";
import { contribute } from "./contribute.ts";
import { contributeHeard } from "./heard.ts";
import { Intake, signerOf } from "./intake.ts";
import { ProviderFailure } from "./protocol.ts";
import { RUN_MS } from "./walk.ts";

/** The isolate's connection, so its calls share one sign-in. */
const client = new CatalogClient({ fetch: (url, init) => fetch(url, init) });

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

/** `metadata` entrypoint: book records, plot summaries and biographies from the global catalog. */
export class Metadata extends MetadataEntrypoint<Env> {
  /**
   * Reports ready without a request, so a probe never spends the catalog's
   * rate budget.
   *
   * @returns Always ready.
   */
  override health(): Promise<HealthOk> {
    return Promise.resolve({ ok: true, detail: "" });
  }

  /**
   * The record of an edition or work, by ISBN, ASIN, Open Library id or catalog id.
   *
   * @param params - Identifiers; the marketplace and result cap change nothing.
   * @returns At most one record.
   */
  override lookup(params: MetadataLookupParams): Promise<MetadataRecord[]> {
    return guarded(() => lookup(client, params));
  }

  /**
   * The works that carry a title and have an author of the given name.
   *
   * @param params - Title, author and result cap; the language and
   *   marketplace change nothing.
   * @returns Matching records without identifiers; none when no author is given.
   */
  override search(params: MetadataSearchParams): Promise<MetadataRecord[]> {
    return guarded(() => search(client, params));
  }

  /**
   * The work each asked identifier belongs to, with its audio editions.
   *
   * @param params - The identifiers to place and the wanted carriers.
   * @returns A group for each identifier the catalog can place.
   */
  override editions(params: MetadataEditionsParams): Promise<MetadataEditions> {
    return guarded(() => editions(client, params));
  }

  /**
   * The work's plot summary in English.
   *
   * @param params - The work's identifiers and the wanted languages.
   * @returns At most one passage.
   */
  override passages(params: MetadataPassagesParams): Promise<MetadataPassages> {
    return guarded(() => passages(client, params));
  }

  /**
   * The person's biography in English.
   *
   * @param params - The person's name, roles, ids and books, and the wanted languages.
   * @returns At most one biography and no picture.
   */
  override person(params: MetadataPersonParams): Promise<MetadataPerson> {
    return guarded(() => person(client, params));
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class CatalogPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Display name.
   */
  override async describe(): Promise<PluginDescribe> {
    return { displayName: "Bookclerk catalog" };
  }

  /**
   * Contributes what stores say about their editions, then audio
   * fingerprints, then what was heard in books, unless the `contribute`
   * setting is off. Each needs its own part of the library, and one that
   * fails does not stop the others.
   *
   * @param fire - The hourly fire; it stops the run when the host cancels it.
   * @throws What the library failed the first of them with.
   */
  override async scheduled(fire: ScheduledFire): Promise<void> {
    const { CONFIG, KV, LIBRARY, SECRETS } = this.env;
    const secret = SECRETS?.signing_key;
    const { fingerprints: prints, listings, vectors } = LIBRARY ?? {};
    if (CONFIG.contribute === false || !KV || !(prints || listings || vectors) || !secret) return;
    const signer = await signerOf(secret);
    const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));
    const options = {
      intake: new Intake({
        fetch: (url, init) => fetch(url, init),
        signer,
        now: Date.now,
        sleep,
      }),
      key: signer.key,
      notes: KV,
      now: Date.now,
      sleep,
      stopped: () => fire.signal.aborted,
      until: Date.now() + RUN_MS,
    };
    const failures: unknown[] = [];
    /** Runs one of them, and logs what it did unless its walk was not due. */
    const attempt = async (run: () => Promise<string | undefined>): Promise<void> => {
      try {
        const line = await run();
        if (line !== undefined) console.info(line);
      } catch (err) {
        failures.push(err);
      }
    };
    if (listings)
      await attempt(async () => {
        const run = { ...options, listings, language: normalizeLanguage };
        const { end, stated, skipped = 0 } = await claimListings(run);
        return end === "resting"
          ? undefined
          : `contributed store facts: ${end}, ${stated} stated, ${skipped} skipped`;
      });
    if (prints)
      await attempt(async () => {
        const { end, offered, uploaded, skipped = 0 } = await contribute({ ...options, prints });
        return end === "resting"
          ? undefined
          : `contributed fingerprints: ${end}, ${offered} offered, ${uploaded} uploaded, ${skipped} skipped`;
      });
    if (vectors)
      await attempt(async () => {
        const { end, sent, skipped = 0 } = await contributeHeard({ ...options, vectors });
        return end === "resting"
          ? undefined
          : `contributed what was heard: ${end}, ${sent} sent, ${skipped} skipped`;
      });
    if (failures.length > 0) throw failures[0];
  }
}
