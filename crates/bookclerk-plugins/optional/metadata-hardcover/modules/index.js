/**
 * Hardcover metadata provider (workerd guest).
 *
 * Exports the `metadata` entrypoint `plugin.toml` declares. The work happens
 * in `client.ts` and `hardcover.ts`; this module only reads the API key and
 * adapts their typed failures to `PluginError`.
 */
import { BookclerkEntrypoint, MetadataEntrypoint, PluginError, } from "@bookclerk/plugin-sdk/workerd";
import { editions, lookup, search } from "./client.js";
import { MISSING_KEY, ProviderFailure, apiToken } from "./hardcover.js";
import { VERSION } from "./version.js";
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
/** `metadata` entrypoint: lookups, title searches and edition placement against Hardcover. */
export class Metadata extends MetadataEntrypoint {
    /**
     * How this isolate reaches Hardcover.
     *
     * @returns Client options from the granted settings.
     */
    options() {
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
    health() {
        const ready = apiToken(this.env.SECRETS?.["api_key"]) !== undefined;
        return Promise.resolve({ ok: true, detail: ready ? "" : MISSING_KEY });
    }
    /**
     * Records for the editions the given ISBNs and ASINs name.
     *
     * @param params - Identifiers, marketplace (ignored) and result cap.
     * @returns Matching records.
     */
    lookup(params) {
        return guarded(() => lookup(this.options(), params));
    }
    /**
     * Records whose title overlaps `params.title`.
     *
     * @param params - Title, author, language (ignored) and result cap.
     * @returns Matching records.
     */
    search(params) {
        return guarded(() => search(this.options(), params));
    }
    /**
     * For each asked ISBN or ASIN, its book's editions in the wanted carriers
     * and the ISBNs of the editions whose carrier Hardcover does not record.
     *
     * @param params - Up to 50 identifiers and the wanted carriers.
     * @returns One group per identifier Hardcover could place.
     */
    editions(params) {
        return guarded(() => editions(this.options(), params));
    }
}
/** Identity the host merges over `plugin.toml`. */
export default class HardcoverPlugin extends BookclerkEntrypoint {
    /**
     * Describes the plugin.
     *
     * @returns Display name.
     */
    async describe() {
        return { displayName: "Hardcover" };
    }
}
