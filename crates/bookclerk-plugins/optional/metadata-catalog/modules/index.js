/**
 * Global catalog provider (workerd guest).
 *
 * Exports the `metadata` and `cli` entrypoints `plugin.toml` declares. The work happens
 * in `books.ts`, `client.ts` and `protocol.ts`; this module only keeps the
 * connection and adapts typed failures to `PluginError`. Its schedule runs
 * `claims.ts` and `contribute.ts`, which share neither connection nor key
 * with the lookups.
 */
import { BookclerkEntrypoint, CliEntrypoint, cliArgs, jsonPayload, MetadataEntrypoint, PluginError, normalizeLanguage, } from "@bookclerk/plugin-sdk/workerd";
import { editions, lookup, passages, person, search } from "./books.js";
import { claimListings } from "./claims.js";
import { CatalogClient } from "./client.js";
import { contribute } from "./contribute.js";
import { Intake, signerOf } from "./intake.js";
import { ProviderFailure } from "./protocol.js";
import { RUN_MS } from "./walk.js";
/** Private prefix lookups share the isolate's background sign-in. */
const client = new CatalogClient({ fetch: (url, init) => fetch(url, init) });
/** Keep the bearer used for explicit public text separate from automatic prefix lookups. */
const publicSearch = new CatalogClient({ fetch: (url, init) => fetch(url, init) });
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
     * Contributes what stores say about their editions and then audio
     * fingerprints, unless the `contribute` setting is off. Each needs its own
     * part of the library, and one that fails does not stop the other.
     *
     * @param fire - The hourly fire; it stops the run when the host cancels it.
     * @throws What the library failed the first of them with.
     */
    async scheduled(fire) {
        const { CONFIG, KV, LIBRARY, SECRETS } = this.env;
        const secret = SECRETS?.signing_key;
        const { fingerprints: prints, listings } = LIBRARY ?? {};
        if (CONFIG.contribute === false || !KV || !(prints || listings) || !secret)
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
        if (listings)
            try {
                const { end, stated, skipped = 0, } = await claimListings({
                    ...options,
                    listings,
                    language: normalizeLanguage,
                });
                if (end !== "resting")
                    console.info(`contributed store facts: ${end}, ${stated} stated, ${skipped} skipped`);
            }
            catch (err) {
                failures.push(err);
            }
        if (prints)
            try {
                const { end, offered, uploaded, skipped = 0 } = await contribute({ ...options, prints });
                if (end !== "resting")
                    console.info(`contributed fingerprints: ${end}, ${offered} offered, ${uploaded} uploaded, ${skipped} skipped`);
            }
            catch (err) {
                failures.push(err);
            }
        if (failures.length > 0)
            throw failures[0];
    }
}
/** Explicit global discovery, separate from the host's private metadata calls. */
export class Cli extends CliEntrypoint {
    /** Explain the destination before a user enters any text. */
    async describe() {
        return {
            commands: [
                {
                    name: "search",
                    about: "Send a query to Bookclerk’s global catalog and print ranked books as JSON",
                    args: [
                        { name: "query", long: "query", kind: "string", required: true, positional: false },
                        {
                            name: "limit",
                            long: "limit",
                            kind: "string",
                            required: false,
                            positional: false,
                            default: "10",
                        },
                    ],
                },
            ],
        };
    }
    /** Reject malformed arguments before signing in or sending any query. */
    async invoke(params) {
        const { query, limit = "10" } = cliArgs(params);
        if (params.command !== "search" ||
            !query ||
            query.length > 1600 ||
            !/[\p{L}\p{N}]/u.test(query) ||
            !/^(?:[1-9]|[1-4][0-9]|50)$/.test(limit)) {
            return {
                exitCode: 2,
                stdout: "",
                stderr: "Expected search --query TEXT [--limit 1..50]\n",
                payload: {
                    schemaVersion: 1,
                    mediaType: "application/octet-stream",
                    payload: new Uint8Array(),
                },
            };
        }
        const answer = await guarded(() => publicSearch.search(query, Number(limit)));
        return {
            exitCode: 0,
            stdout: JSON.stringify(answer) + "\n",
            stderr: "",
            payload: jsonPayload(answer),
        };
    }
}
