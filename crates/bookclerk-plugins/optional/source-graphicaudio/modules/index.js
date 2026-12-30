/**
 * GraphicAudio storefront (workerd guest).
 *
 * Exports the `storefront` entrypoint `plugin.toml` declares: sign-in with
 * email and password, whole-library scans (hash deltas in the `SCAN_STATE`
 * database), streamed title downloads over the access path the settings
 * pick, and the public Magento catalog (search, product records, Discover
 * candidates and purchase lookups), and, for a device sign-in, the
 * patron's listening position both ways. This module only reads the instance's
 * settings and hands each call to its module.
 */
import { BookclerkEntrypoint, FEATURE_SCALAR_LIMITS, FEATURE_STREAMS, StorefrontEntrypoint, decodeExtensibleConfig, scanDeltaMigrationsFor, } from "@bookclerk/plugin-sdk/workerd";
import { Catalog, ID, SearchCache } from "./catalog.js";
import { fetchTitle, login, scan, storeBaseUrl } from "./library.js";
import { PERSONAL_FIELDS, readPersonalState, writePersonalState } from "./personal.js";
/** Search pages kept while the guest runs, for the later pages of a search. */
const SEARCHES = new SearchCache();
/** `storefront` entrypoint: one line per storefront method. */
export class Storefront extends StorefrontEntrypoint {
    /**
     * The public catalog of the store this instance's settings name.
     *
     * @returns The catalog client.
     */
    get #catalog() {
        return new Catalog(storeBaseUrl(this.env.CONFIG), SEARCHES);
    }
    /** @inheritDoc */
    health() {
        return Promise.resolve({ ok: true, detail: "graphicaudio source plugin ready" });
    }
    /** @inheritDoc */
    diagnose() {
        return Promise.resolve(["graphicaudio plugin diagnose: ok"]);
    }
    /** @inheritDoc */
    login(params) {
        return login(this.env.CONFIG, params);
    }
    /** @inheritDoc */
    scan(params) {
        return scan(this.env.CONFIG, params, this.env.SCAN_STATE);
    }
    /** @inheritDoc */
    fetchTitle(params) {
        return fetchTitle(decodeExtensibleConfig(params.sourceConfig), params);
    }
    /** @inheritDoc */
    searchCatalog(params) {
        return this.#catalog.search(params);
    }
    /**
     * The full record of a product, read from its page.
     *
     * @param params - The product.
     * @returns The record, or `null`.
     */
    catalogDetail(params) {
        return this.#catalog.detail(params.productId);
    }
    /** @inheritDoc */
    expandCandidates(params) {
        return this.#catalog.expand(params);
    }
    /**
     * One title's purchase answer: the hint, and for a title lookup every
     * good match as a priced record.
     *
     * @param params - The title to price.
     * @returns The answer.
     */
    purchaseHint(params) {
        return this.#catalog.purchaseAnswer(params);
    }
    // A page of purchase answers comes from the SDK's default
    // `purchaseHints`: four lookups at a time, known product ids first, and
    // none started past its budget. Each title costs a search and a product
    // page here, so one after another let a page of cards outrun the host's
    // batch deadline and show no prices.
    /**
     * One page of a series by its page's path.
     *
     * @param params - The series and page.
     * @returns The page.
     */
    listSeries(params) {
        return this.#catalog.listSeries(params);
    }
    /** @inheritDoc */
    readPersonalState(params) {
        return readPersonalState(this.env.CONFIG, params);
    }
    /** @inheritDoc */
    writePersonalState(params) {
        return writePersonalState(this.env.CONFIG, params);
    }
    /**
     * GraphicAudio lists no deals.
     *
     * @param _params - Unused.
     * @returns No hits.
     */
    listDeals(_params) {
        return Promise.resolve([]);
    }
}
/** Identity the host merges over `plugin.toml`, and the scan state schema. */
export default class GraphicAudioPlugin extends BookclerkEntrypoint {
    /**
     * Describes the store: password sign-in, its brand, and a catalog whose
     * product pages answer its own product ids (it has no ISBN or ASIN
     * lookup, so prices come from title searches with records).
     *
     * @returns Presentation and catalog capabilities.
     */
    describe() {
        return Promise.resolve({
            displayName: "GraphicAudio",
            rpcFeatures: [FEATURE_SCALAR_LIMITS, FEATURE_STREAMS],
            portalAuthMode: "password",
            aliases: ["ga", "graphic-audio"],
            sortKey: 2,
            brand: {
                id: ID,
                name: "GraphicAudio",
                bg: "#111827",
                fg: "#F9FAFB",
                accent: "#DC2626",
                iconUrl: "https://www.google.com/s2/favicons?domain=graphicaudio.com&sz=128",
            },
            catalog: {
                detailByIsbn: false,
                priceByIsbn: false,
                priceByAsin: false,
                detailByProductId: true,
                qualityOffers: false,
                // Series pages answer by path; authors have no store page.
                seriesListing: true,
                contributorListing: false,
                relatedListing: true,
                feeds: false,
                personalReads: PERSONAL_FIELDS,
                personalWrites: PERSONAL_FIELDS,
                personalMatch: "products",
                wantedTitles: false,
                openTitles: false,
                storeRecords: false,
                episodeListing: false,
                showAddresses: false,
                ratingScale: { kind: "wholeStars", steps: 0, dimensions: false },
            },
        });
    }
    /**
     * The schema of the scan delta tables, for the `SCAN_STATE` database.
     *
     * @param binding - The database's binding name.
     * @returns Its migrations (none for another binding).
     */
    databaseMigrations(binding) {
        return scanDeltaMigrationsFor(binding);
    }
}
