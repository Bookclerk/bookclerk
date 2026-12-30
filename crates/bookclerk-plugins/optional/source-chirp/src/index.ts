/**
 * Chirp storefront (workerd guest).
 *
 * Exports the `storefront` entrypoint `plugin.toml` declares: sign-in with
 * email and password, paged library scans (hash deltas in the `SCAN_STATE`
 * database), streamed title downloads, and the public catalog (search,
 * detail, Discover candidates, batched purchase lookups and deal feeds) and
 * the account holder's own listening state, rating and review. This
 * module only reads the instance's settings and hands each call to its
 * module.
 */

import {
  BookclerkEntrypoint,
  FEATURE_SCALAR_LIMITS,
  FEATURE_STREAMS,
  StorefrontEntrypoint,
  decodeExtensibleConfig,
  scanDeltaMigrationsFor,
  type CatalogDetailParams,
  type CatalogHit,
  type EntityListing,
  type ExpandCandidatesParams,
  type FetchTitleParams,
  type FeedList,
  type FeedPage,
  type HealthOk,
  type ListSeriesParams,
  type LoginParams,
  type LoginResult,
  type PluginDescribe,
  type PluginMigration,
  type PurchaseHint,
  type PurchaseHintAnswer,
  type PurchaseHintParams,
  type PurchaseHintsParams,
  type ReadFeedParams,
  type ReadPersonalStateParams,
  type ReadPersonalStateResult,
  type ScanPage,
  type ScanParams,
  type SearchCatalogParams,
  type StreamedFetch,
  type WritePersonalStateParams,
  type WritePersonalStateResult,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";

import {
  ID,
  catalogDetail,
  expandCandidates,
  listFeeds,
  listSeries,
  purchaseAnswers,
  readFeed,
  searchCatalog,
} from "./catalog.ts";
import { ChirpClient, graphqlUrl } from "./client.ts";
import { fetchTitle, login, scan } from "./library.ts";
import { PERSONAL_FIELDS, readPersonalState, writePersonalState } from "./personal.ts";

/** `storefront` entrypoint: one line per storefront method. */
export class Storefront extends StorefrontEntrypoint<Env> {
  /**
   * The endpoint this instance's settings name.
   *
   * @returns The URL.
   */
  get #url(): string {
    return graphqlUrl(this.env.CONFIG);
  }

  /**
   * A client for the public catalog (no token).
   *
   * @returns The client.
   */
  #catalog(): ChirpClient {
    return new ChirpClient(this.#url);
  }

  /** @inheritDoc */
  override health(): Promise<HealthOk> {
    return Promise.resolve({ ok: true, detail: "chirp source plugin ready" });
  }
  /** @inheritDoc */
  override diagnose(): Promise<string[]> {
    return Promise.resolve(["chirp plugin diagnose: ok"]);
  }
  /** @inheritDoc */
  override login(params: LoginParams): Promise<LoginResult> {
    return login(this.#url, params);
  }
  /** @inheritDoc */
  override scan(params: ScanParams): Promise<ScanPage> {
    return scan(this.#url, params, this.env.SCAN_STATE);
  }
  /** @inheritDoc */
  override fetchTitle(params: FetchTitleParams): Promise<StreamedFetch> {
    return fetchTitle(graphqlUrl(decodeExtensibleConfig(params.sourceConfig)), params);
  }
  /** @inheritDoc */
  override searchCatalog(params: SearchCatalogParams): Promise<CatalogHit[]> {
    return searchCatalog(this.#catalog(), params);
  }
  /** @inheritDoc */
  override catalogDetail(params: CatalogDetailParams): Promise<CatalogHit | null> {
    return catalogDetail(this.#catalog(), params.productId);
  }
  /** @inheritDoc */
  override expandCandidates(params: ExpandCandidatesParams): Promise<CatalogHit[]> {
    return expandCandidates(this.#catalog(), params);
  }
  /**
   * One title's purchase answer: the hint and every title-search match as a
   * priced record.
   *
   * @param params - The title to price.
   * @returns The answer.
   */
  override async purchaseHint(params: PurchaseHintParams): Promise<PurchaseHintAnswer> {
    const [answer] = await purchaseAnswers(this.#catalog(), [params]);
    return answer ?? { hint: null, records: [] };
  }
  /**
   * A page of purchase answers, priced together in one aliased request.
   *
   * @param params - The titles to price, in order.
   * @returns One answer per title.
   */
  override purchaseHints(
    params: PurchaseHintsParams,
  ): Promise<Array<PurchaseHint | PurchaseHintAnswer | null>> {
    return purchaseAnswers(this.#catalog(), params.queries);
  }
  /**
   * One page of a series by its slug.
   *
   * @param params - The series and page.
   * @returns The page.
   */
  override listSeries(params: ListSeriesParams): Promise<EntityListing> {
    return listSeries(this.#catalog(), params);
  }
  /**
   * Chirp's deal feeds.
   *
   * @returns Its top deals and its free titles.
   */
  override listFeeds(): Promise<FeedList> {
    return Promise.resolve(listFeeds());
  }
  /**
   * One deal feed, whole, in Chirp's order.
   *
   * @param params - Which feed.
   * @returns The page.
   */
  override readFeed(params: ReadFeedParams): Promise<FeedPage> {
    return readFeed(this.#catalog(), params);
  }
  /**
   * The account holder's position, finished mark, rating and review.
   *
   * @param params - The account and titles.
   * @returns The entries.
   */
  override readPersonalState(params: ReadPersonalStateParams): Promise<ReadPersonalStateResult> {
    return readPersonalState(this.#url, params);
  }
  /**
   * Saves the account holder's position, finished mark, rating and review.
   *
   * @param params - The account and changes.
   * @returns One outcome per change.
   */
  override writePersonalState(params: WritePersonalStateParams): Promise<WritePersonalStateResult> {
    return writePersonalState(this.#url, params);
  }
}

/** Identity the host merges over `plugin.toml`, and the scan state schema. */
export default class ChirpPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the store: password sign-in, its brand, and a catalog that
   * looks titles up by Chirp's own id (it knows no ISBN or ASIN, so prices
   * come from title searches with records).
   *
   * @returns Presentation and catalog capabilities.
   */
  override describe(): Promise<PluginDescribe> {
    return Promise.resolve({
      displayName: "Chirp",
      rpcFeatures: [FEATURE_SCALAR_LIMITS, FEATURE_STREAMS],
      portalAuthMode: "password",
      sortKey: 3,
      brand: {
        id: ID,
        name: "Chirp",
        bg: "#E85D04",
        fg: "#FFFFFF",
        accent: "#F48C06",
        iconUrl: "https://www.google.com/s2/favicons?domain=chirpbooks.com&sz=128",
      },
      catalog: {
        detailByIsbn: false,
        priceByIsbn: false,
        priceByAsin: false,
        detailByProductId: true,
        qualityOffers: false,
        // Series pages answer by slug; author pages need a slug the
        // display-name credits do not carry.
        seriesListing: true,
        contributorListing: false,
        relatedListing: true,
        // Its top deals and free titles, each a Discover shelf.
        feeds: true,
        // Position, finished, one overall rating and a review with no
        // headline, both ways.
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
  override databaseMigrations(binding: string): PluginMigration[] {
    return scanDeltaMigrationsFor(binding);
  }
}
