/**
 * Wikipedia plot summary provider (workerd guest).
 *
 * Exports the `metadata` entrypoint `plugin.toml` declares. It answers only
 * `passages`; the work happens in `client.ts` and `wikipedia.ts`, and this
 * module only adapts their typed failures to `PluginError`.
 */
import { BookclerkEntrypoint, MetadataEntrypoint, PluginError, } from "@bookclerk/plugin-sdk/workerd";
import { passages } from "./client.js";
import { ProviderFailure } from "./wikipedia.js";
import { VERSION } from "./version.js";
/**
 * Runs `call`, turning a `ProviderFailure` into a `PluginError` with its code.
 *
 * @param call - The provider work.
 * @returns What `call` returns.
 * @throws {PluginError} When `call` fails.
 */
export async function guarded(call) {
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
/** `metadata` entrypoint: plot summaries from Wikipedia, found through Wikidata ids. */
export class Metadata extends MetadataEntrypoint {
    /**
     * How this isolate reaches Wikimedia.
     *
     * @returns Client options from the granted settings.
     */
    options() {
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
    health() {
        return Promise.resolve({ ok: true, detail: "" });
    }
    /**
     * The plot section of the work's Wikipedia article in each wanted
     * language.
     *
     * @param params - The work's identifiers and the wanted languages.
     * @returns Up to one passage per language.
     */
    passages(params) {
        return guarded(() => passages(this.options(), params));
    }
}
/** Identity the host merges over `plugin.toml`. */
export default class WikipediaPlugin extends BookclerkEntrypoint {
    /**
     * Describes the plugin.
     *
     * @returns Display name.
     */
    async describe() {
        return { displayName: "Wikipedia" };
    }
}
