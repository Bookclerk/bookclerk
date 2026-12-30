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

import {
  BookclerkEntrypoint,
  FEATURE_SCALAR_LIMITS,
  FEATURE_STREAMS,
  StorefrontEntrypoint,
  decodeExtensibleConfig,
  type CatalogDetailParams,
  type CatalogHit,
  type FeedList,
  type FeedPage,
  type FetchTitleParams,
  type HealthOk,
  type PersonalFields,
  type PluginDescribe,
  type PurchaseHintAnswer,
  type PurchaseHintParams,
  type PurchaseHintsParams,
  type ReadFeedParams,
  type SearchCatalogParams,
  type StreamedFetch,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";

import { catalogDetail, listFeeds, purchaseAnswers, readFeed, searchCatalog } from "./catalog.ts";
import { fetchTitle, qualityOf } from "./fetch.ts";

/** This store's plugin id. */
const ID = "librivox";

/** LibriVox keeps nothing about a listener. */
const NO_FIELDS: PersonalFields = {
  position: false,
  finished: false,
  ratings: false,
  review: false,
  readingStatus: false,
  readingDates: false,
};

/** `storefront` entrypoint: one line per storefront method. */
export class Storefront extends StorefrontEntrypoint<Env> {
  /** @inheritDoc */
  override health(): Promise<HealthOk> {
    return Promise.resolve({ ok: true, detail: "librivox source plugin ready" });
  }
  /** @inheritDoc */
  override diagnose(): Promise<string[]> {
    return Promise.resolve(["librivox plugin diagnose: ok"]);
  }
  /** @inheritDoc */
  override fetchTitle(params: FetchTitleParams): Promise<StreamedFetch> {
    return fetchTitle(params, qualityOf(decodeExtensibleConfig(params.sourceConfig)));
  }
  /** @inheritDoc */
  override searchCatalog(params: SearchCatalogParams): Promise<CatalogHit[]> {
    return searchCatalog(params);
  }
  /** @inheritDoc */
  override catalogDetail(params: CatalogDetailParams): Promise<CatalogHit | null> {
    return catalogDetail(params.productId);
  }
  /**
   * Nothing: LibriVox publishes no lists of related books.
   *
   * @returns No hits.
   */
  override expandCandidates(): Promise<CatalogHit[]> {
    return Promise.resolve([]);
  }
  /**
   * One book's price: free.
   *
   * @param params - The book to price.
   * @returns The answer.
   */
  override purchaseHint(params: PurchaseHintParams): Promise<PurchaseHintAnswer> {
    const [answer] = purchaseAnswers([params]);
    return Promise.resolve(answer ?? { hint: null, records: [] });
  }
  /**
   * A page of prices: free for every LibriVox book.
   *
   * @param params - The books to price, in order.
   * @returns One answer per book.
   */
  override purchaseHints(params: PurchaseHintsParams): Promise<PurchaseHintAnswer[]> {
    return Promise.resolve(purchaseAnswers(params.queries));
  }
  /**
   * LibriVox's feeds.
   *
   * @returns Its newly finished recordings.
   */
  override listFeeds(): Promise<FeedList> {
    return Promise.resolve(listFeeds());
  }
  /**
   * The recordings finished in the last month.
   *
   * @param params - Which feed.
   * @returns The page.
   */
  override readFeed(params: ReadFeedParams): Promise<FeedPage> {
    return readFeed(params);
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class LibriVoxPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the store: no sign-in, every title free (`openTitles`), and a
   * catalog that looks books up by LibriVox's own id.
   *
   * @returns Presentation and catalog capabilities.
   */
  override describe(): Promise<PluginDescribe> {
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
