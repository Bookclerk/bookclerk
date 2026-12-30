/**
 * Libro.fm storefront (workerd guest).
 *
 * Exports the `storefront` entrypoint `plugin.toml` declares: sign-in with
 * email and password, paged library scans (hash deltas in the `SCAN_STATE`
 * database), streamed title downloads (an M4B, or ZIP parts the host
 * expands), and the signed-out catalog (search, detail, Discover candidates
 * and purchase lookups), and the patron's listening position and finished
 * mark, both ways. This module only reads the instance's settings and
 * hands each call to its module.
 */
import { BookclerkEntrypoint, FEATURE_SCALAR_LIMITS, FEATURE_STREAMS, StorefrontEntrypoint, decodeExtensibleConfig, scanDeltaMigrationsFor, } from "@bookclerk/plugin-sdk/workerd";
import { catalogDetail, expandCandidates, purchaseAnswer, searchCatalog } from "./catalog.js";
import { baseUrl } from "./client.js";
import { ID, container, fetchTitle, login, scan } from "./library.js";
import { trim } from "./parse.js";
import { PERSONAL_FIELDS, readPersonalState, writePersonalState } from "./personal.js";
/** `storefront` entrypoint: one line per storefront method. */
export class Storefront extends StorefrontEntrypoint {
    /**
     * The API origin this instance's settings name.
     *
     * @returns The origin.
     */
    get #base() {
        return baseUrl(this.env.CONFIG);
    }
    /** @inheritDoc */
    health() {
        return Promise.resolve({ ok: true, detail: "libro source plugin ready" });
    }
    /** @inheritDoc */
    diagnose() {
        return Promise.resolve(["libro plugin diagnose: ok"]);
    }
    /** @inheritDoc */
    login(params) {
        return login(this.#base, params);
    }
    /** @inheritDoc */
    scan(params) {
        return scan(this.#base, params, this.env.SCAN_STATE);
    }
    /** @inheritDoc */
    fetchTitle(params) {
        const config = decodeExtensibleConfig(params.sourceConfig);
        return fetchTitle(baseUrl(config), params, container(config));
    }
    /** @inheritDoc */
    searchCatalog(params) {
        return searchCatalog(this.#base, params);
    }
    /**
     * The catalog record for an ISBN (preferred) or a product id.
     *
     * @param params - The title.
     * @returns The record, or `null`.
     */
    catalogDetail(params) {
        const isbn = params.isbn === undefined ? "" : trim(params.isbn);
        return catalogDetail(this.#base, isbn === "" ? trim(params.productId) : isbn);
    }
    /** @inheritDoc */
    expandCandidates(params) {
        return expandCandidates(this.#base, params);
    }
    /**
     * One title's purchase answer: the hint and every title-search match as a
     * priced record.
     *
     * @param params - The title to price.
     * @returns The answer.
     */
    purchaseHint(params) {
        return purchaseAnswer(this.#base, params);
    }
    // A page of purchase answers comes from the SDK's default
    // `purchaseHints`: four lookups at a time, known product ids first, and
    // none started past its budget. One after another let a page of cards
    // outrun the host's batch deadline and show no prices.
    /** @inheritDoc */
    readPersonalState(params) {
        return readPersonalState(this.#base, params);
    }
    /** @inheritDoc */
    writePersonalState(params) {
        return writePersonalState(this.#base, params);
    }
    /**
     * Libro.fm lists no deals.
     *
     * @param _params - Unused.
     * @returns No hits.
     */
    listDeals(_params) {
        return Promise.resolve([]);
    }
}
/** Identity the host merges over `plugin.toml`, and the scan state schema. */
export default class LibroPlugin extends BookclerkEntrypoint {
    /**
     * Describes the store: password sign-in, its brand, and a catalog that
     * looks titles up and prices them by ISBN.
     *
     * @returns Presentation and catalog capabilities.
     */
    describe() {
        return Promise.resolve({
            displayName: "Libro.fm",
            rpcFeatures: [FEATURE_SCALAR_LIMITS, FEATURE_STREAMS],
            portalAuthMode: "password",
            aliases: ["libro.fm", "librofm"],
            sortKey: 1,
            brand: {
                id: ID,
                name: "Libro.fm",
                bg: "#1F4E3D",
                fg: "#F4F1EA",
                accent: "#2F6B53",
                iconUrl: "https://www.google.com/s2/favicons?domain=libro.fm&sz=128",
            },
            catalog: {
                detailByIsbn: true,
                priceByIsbn: true,
                priceByAsin: false,
                detailByProductId: true,
                qualityOffers: false,
                seriesListing: false,
                contributorListing: false,
                relatedListing: true,
                feeds: false,
                personalReads: PERSONAL_FIELDS,
                personalWrites: PERSONAL_FIELDS,
                personalMatch: "products",
                wantedTitles: false,
                openTitles: false,
                storeRecords: false,
                detailByAsin: false,
                customerReviews: false,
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
