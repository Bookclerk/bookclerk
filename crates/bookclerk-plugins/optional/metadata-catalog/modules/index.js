/**
 * Global catalog provider (workerd guest).
 *
 * Exports the `metadata` entrypoint `plugin.toml` declares. The work happens
 * in `books.ts`, `client.ts` and `protocol.ts`; this module only keeps the
 * connection and adapts typed failures to `PluginError`. Its schedule runs
 * `claims.ts`, `contribute.ts` and `heard.ts`, which share neither
 * connection nor key with the lookups.
 */
import { BookclerkEntrypoint, MetadataEntrypoint, PluginError, normalizeLanguage, } from "@bookclerk/plugin-sdk/workerd";
import { editions, lookup, passages, person, search } from "./books.js";
import { claimListings } from "./claims.js";
import { CatalogClient } from "./client.js";
import { contribute } from "./contribute.js";
import { contributeHeard } from "./heard.js";
import { Intake, signerOf } from "./intake.js";
import { ProviderFailure } from "./protocol.js";
import { RUN_MS } from "./walk.js";
/** The isolate's connection, so its calls share one sign-in. */
const client = new CatalogClient({ fetch: (url, init) => fetch(url, init) });
/**
 * Runs `call`, turning a `ProviderFailure` into a `PluginError` with its code.
 *
 * @param call - The provider work.
 * @returns What `call` returns.
 * @throws {PluginError} When `call` fails.
 */
async function guarded(call) {
    try {
        return await call();
    }
    catch (err) {
        if (err instanceof ProviderFailure) {
            const details = err.retryAfterMs === undefined ? "" : JSON.stringify({ retryAfterMs: err.retryAfterMs });
            throw PluginError.fromWire(err.code, err.message, details);
        }
        throw err;
    }
}
/** `metadata` entrypoint: book records, plot summaries and biographies from the global catalog. */
export class Metadata extends MetadataEntrypoint {
    /**
     * Reports ready without a request, so a probe never spends the catalog's
     * rate budget.
     *
     * @returns Always ready.
     */
    health() {
        return Promise.resolve({ ok: true, detail: "" });
    }
    /**
     * The record of an edition or work, by ISBN, ASIN, Open Library id or catalog id.
     *
     * @param params - Identifiers; the marketplace and result cap change nothing.
     * @returns At most one record.
     */
    lookup(params) {
        return guarded(() => lookup(client, params));
    }
    /**
     * The works that carry a title and have an author of the given name.
     *
     * @param params - Title, author and result cap; the language and
     *   marketplace change nothing.
     * @returns Matching records without identifiers; none when no author is given.
     */
    search(params) {
        return guarded(() => search(client, params));
    }
    /**
     * The work each asked identifier belongs to, with its audio editions.
     *
     * @param params - The identifiers to place and the wanted carriers.
     * @returns A group for each identifier the catalog can place.
     */
    editions(params) {
        return guarded(() => editions(client, params));
    }
    /**
     * The work's plot summary in English.
     *
     * @param params - The work's identifiers and the wanted languages.
     * @returns At most one passage.
     */
    passages(params) {
        return guarded(() => passages(client, params));
    }
    /**
     * The person's biography in English.
     *
     * @param params - The person's name, roles, ids and books, and the wanted languages.
     * @returns At most one biography and no picture.
     */
    person(params) {
        return guarded(() => person(client, params));
    }
}
/** Identity the host merges over `plugin.toml`. */
export default class CatalogPlugin extends BookclerkEntrypoint {
    /**
     * Describes the plugin.
     *
     * @returns Display name.
     */
    async describe() {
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
    async scheduled(fire) {
        const { CONFIG, KV, LIBRARY, SECRETS } = this.env;
        const secret = SECRETS?.signing_key;
        const { fingerprints: prints, listings, vectors } = LIBRARY ?? {};
        if (CONFIG.contribute === false || !KV || !(prints || listings || vectors) || !secret)
            return;
        const signer = await signerOf(secret);
        const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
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
        const failures = [];
        /** Runs one of them, and logs what it did unless its walk was not due. */
        const attempt = async (run) => {
            try {
                const line = await run();
                if (line !== undefined)
                    console.info(line);
            }
            catch (err) {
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
        if (failures.length > 0)
            throw failures[0];
    }
}
