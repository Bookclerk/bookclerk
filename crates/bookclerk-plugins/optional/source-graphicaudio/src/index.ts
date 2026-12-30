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
  type HealthOk,
  type ListDealsParams,
  type ListSeriesParams,
  type LoginParams,
  type LoginResult,
  type PluginDescribe,
  type PluginMigration,
  type PurchaseHint,
  type PurchaseHintAnswer,
  type PurchaseHintParams,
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

import { Catalog, ID, SearchCache } from "./catalog.ts";
import { fetchTitle, login, scan, storeBaseUrl } from "./library.ts";
import { PERSONAL_FIELDS, readPersonalState, writePersonalState } from "./personal.ts";

/** Search pages kept while the guest runs, for the later pages of a search. */
const SEARCHES = new SearchCache();

/** `storefront` entrypoint: one line per storefront method. */
export class Storefront extends StorefrontEntrypoint<Env> {
  /**
   * The public catalog of the store this instance's settings name.
   *
   * @returns The catalog client.
   */
  get #catalog(): Catalog {
    return new Catalog(storeBaseUrl(this.env.CONFIG), SEARCHES);
  }

  /** @inheritDoc */
  override health(): Promise<HealthOk> {
    return Promise.resolve({ ok: true, detail: "graphicaudio source plugin ready" });
  }
  /** @inheritDoc */
  override diagnose(): Promise<string[]> {
    return Promise.resolve(["graphicaudio plugin diagnose: ok"]);
  }
  /** @inheritDoc */
  override login(params: LoginParams): Promise<LoginResult> {
    return login(this.env.CONFIG, params);
  }
  /** @inheritDoc */
  override scan(params: ScanParams): Promise<ScanPage> {
    return scan(this.env.CONFIG, params, this.env.SCAN_STATE);
  }
  /** @inheritDoc */
  override fetchTitle(params: FetchTitleParams): Promise<StreamedFetch> {
    return fetchTitle(decodeExtensibleConfig(params.sourceConfig), params);
  }
  /** @inheritDoc */
  override searchCatalog(params: SearchCatalogParams): Promise<CatalogHit[]> {
    return this.#catalog.search(params);
  }
  /**
   * The full record of a product, read from its page.
   *
   * @param params - The product.
   * @returns The record, or `null`.
   */
  override catalogDetail(params: CatalogDetailParams): Promise<CatalogHit | null> {
    return this.#catalog.detail(params.productId);
  }
  /** @inheritDoc */
  override expandCandidates(params: ExpandCandidatesParams): Promise<CatalogHit[]> {
    return this.#catalog.expand(params);
  }
  /**
   * One title's purchase answer: the hint, and for a title lookup every
   * good match as a priced record.
   *
   * @param params - The title to price.
   * @returns The answer.
   */
  override purchaseHint(params: PurchaseHintParams): Promise<PurchaseHintAnswer> {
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
  override listSeries(params: ListSeriesParams): Promise<EntityListing> {
    return this.#catalog.listSeries(params);
  }
  /** @inheritDoc */
  override readPersonalState(params: ReadPersonalStateParams): Promise<ReadPersonalStateResult> {
    return readPersonalState(this.env.CONFIG, params);
  }
  /** @inheritDoc */
  override writePersonalState(params: WritePersonalStateParams): Promise<WritePersonalStateResult> {
    return writePersonalState(this.env.CONFIG, params);
  }
  /**
   * GraphicAudio lists no deals.
   *
   * @param _params - Unused.
   * @returns No hits.
   */
  override listDeals(_params: ListDealsParams): Promise<CatalogHit[]> {
    return Promise.resolve([]);
  }
}

/** Identity the host merges over `plugin.toml`, and the scan state schema. */
export default class GraphicAudioPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the store: password sign-in, its brand, and a catalog whose
   * product pages answer its own product ids (it has no ISBN or ASIN
   * lookup, so prices come from title searches with records).
   *
   * @returns Presentation and catalog capabilities.
   */
  override describe(): Promise<PluginDescribe> {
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
  override databaseMigrations(binding: string): PluginMigration[] {
    return scanDeltaMigrationsFor(binding);
  }
}
