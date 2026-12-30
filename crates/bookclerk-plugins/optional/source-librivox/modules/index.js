/**
 * LibriVox storefront (workerd guest): free audiobooks of public domain
 * books, read by volunteers.
 *
 * Exports the `storefront` entrypoint `plugin.toml` declares: catalog search,
 * one book's details, the feed of new recordings, and downloads. LibriVox
 * has no accounts, so there is no sign-in and nothing to scan; the host adds
 * a book to a patron's library straight from its catalog record
 * (`catalog.openTitles`).
 */
import { BookclerkEntrypoint, FEATURE_SCALAR_LIMITS, FEATURE_STREAMS, StorefrontEntrypoint, decodeExtensibleConfig, } from "@bookclerk/plugin-sdk/workerd";
import { catalogDetail, listFeeds, purchaseAnswers, readFeed, searchCatalog } from "./catalog.js";
import { fetchTitle, qualityOf } from "./fetch.js";
/** This store's plugin id. */
const ID = "librivox";
/** LibriVox keeps nothing about a listener. */
const NO_FIELDS = {
    position: false,
    finished: false,
    ratings: false,
    review: false,
    readingStatus: false,
    readingDates: false,
};
/** `storefront` entrypoint: one line per storefront method. */
export class Storefront extends StorefrontEntrypoint {
    /** @inheritDoc */
    health() {
        return Promise.resolve({ ok: true, detail: "librivox source plugin ready" });
    }
    /** @inheritDoc */
    diagnose() {
        return Promise.resolve(["librivox plugin diagnose: ok"]);
    }
    /** @inheritDoc */
    fetchTitle(params) {
        return fetchTitle(params, qualityOf(decodeExtensibleConfig(params.sourceConfig)));
    }
    /** @inheritDoc */
    searchCatalog(params) {
        return searchCatalog(params);
    }
    /** @inheritDoc */
    catalogDetail(params) {
        return catalogDetail(params.productId);
    }
    /**
     * Nothing: LibriVox publishes no lists of related books.
     *
     * @returns No hits.
     */
    expandCandidates() {
        return Promise.resolve([]);
    }
    /**
     * One book's price: free.
     *
     * @param params - The book to price.
     * @returns The answer.
     */
    purchaseHint(params) {
        const [answer] = purchaseAnswers([params]);
        return Promise.resolve(answer ?? { hint: null, records: [] });
    }
    /**
     * A page of prices: free for every LibriVox book.
     *
     * @param params - The books to price, in order.
     * @returns One answer per book.
     */
    purchaseHints(params) {
        return Promise.resolve(purchaseAnswers(params.queries));
    }
    /**
     * LibriVox's feeds.
     *
     * @returns Its newly finished recordings.
     */
    listFeeds() {
        return Promise.resolve(listFeeds());
    }
    /**
     * The recordings finished in the last month.
     *
     * @param params - Which feed.
     * @returns The page.
     */
    readFeed(params) {
        return readFeed(params);
    }
}
/** Identity the host merges over `plugin.toml`. */
export default class LibriVoxPlugin extends BookclerkEntrypoint {
    /**
     * Describes the store: no sign-in, every title free (`openTitles`), and a
     * catalog that looks books up by LibriVox's own id.
     *
     * @returns Presentation and catalog capabilities.
     */
    describe() {
        return Promise.resolve({
            displayName: "LibriVox",
            rpcFeatures: [FEATURE_SCALAR_LIMITS, FEATURE_STREAMS],
            portalAuthMode: "none",
            sortKey: 5,
            brand: {
                id: ID,
                name: "LibriVox",
                bg: "#1B4F72",
                fg: "#FFFFFF",
                accent: "#2E86C1",
                iconUrl: "https://www.google.com/s2/favicons?domain=librivox.org&sz=128",
            },
            catalog: {
                // LibriVox gives its recordings no ISBN or ASIN.
                detailByIsbn: false,
                priceByIsbn: false,
                priceByAsin: false,
                detailByProductId: true,
                qualityOffers: false,
                seriesListing: false,
                contributorListing: false,
                relatedListing: false,
                feeds: true,
                personalReads: NO_FIELDS,
                personalWrites: NO_FIELDS,
                personalMatch: "products",
                wantedTitles: false,
                openTitles: true,
                storeRecords: false,
                detailByAsin: false,
                customerReviews: false,
                ratingScale: { kind: "wholeStars", steps: 0, dimensions: false },
            },
        });
    }
}
