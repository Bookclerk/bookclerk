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

import {
  BookclerkEntrypoint,
  FEATURE_SCALAR_LIMITS,
  FEATURE_STREAMS,
  StorefrontEntrypoint,
  decodeExtensibleConfig,
  scanDeltaMigrationsFor,
  type CatalogDetailParams,
  type CatalogHit,
  type ExpandCandidatesParams,
  type FetchTitleParams,
  type HealthOk,
  type ListDealsParams,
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

import { catalogDetail, expandCandidates, purchaseAnswer, searchCatalog } from "./catalog.ts";
import { baseUrl } from "./client.ts";
import { ID, container, fetchTitle, login, scan } from "./library.ts";
import { trim } from "./parse.ts";
import { PERSONAL_FIELDS, readPersonalState, writePersonalState } from "./personal.ts";

/** `storefront` entrypoint: one line per storefront method. */
export class Storefront extends StorefrontEntrypoint<Env> {
  /**
   * The API origin this instance's settings name.
   *
   * @returns The origin.
   */
  get #base(): string {
    return baseUrl(this.env.CONFIG);
  }

  /** @inheritDoc */
  override health(): Promise<HealthOk> {
    return Promise.resolve({ ok: true, detail: "libro source plugin ready" });
  }
  /** @inheritDoc */
  override diagnose(): Promise<string[]> {
    return Promise.resolve(["libro plugin diagnose: ok"]);
  }
  /** @inheritDoc */
  override login(params: LoginParams): Promise<LoginResult> {
    return login(this.#base, params);
  }
  /** @inheritDoc */
  override scan(params: ScanParams): Promise<ScanPage> {
    return scan(this.#base, params, this.env.SCAN_STATE);
  }
  /** @inheritDoc */
  override fetchTitle(params: FetchTitleParams): Promise<StreamedFetch> {
    const config = decodeExtensibleConfig(params.sourceConfig);
    return fetchTitle(baseUrl(config), params, container(config));
  }
  /** @inheritDoc */
  override searchCatalog(params: SearchCatalogParams): Promise<CatalogHit[]> {
    return searchCatalog(this.#base, params);
  }
  /**
   * The catalog record for an ISBN (preferred) or a product id.
   *
   * @param params - The title.
   * @returns The record, or `null`.
   */
  override catalogDetail(params: CatalogDetailParams): Promise<CatalogHit | null> {
    const isbn = params.isbn === undefined ? "" : trim(params.isbn);
    return catalogDetail(this.#base, isbn === "" ? trim(params.productId) : isbn);
  }
  /** @inheritDoc */
  override expandCandidates(params: ExpandCandidatesParams): Promise<CatalogHit[]> {
    return expandCandidates(this.#base, params);
  }
  /**
   * One title's purchase answer: the hint and every title-search match as a
   * priced record.
   *
   * @param params - The title to price.
   * @returns The answer.
   */
  override purchaseHint(params: PurchaseHintParams): Promise<PurchaseHintAnswer> {
    return purchaseAnswer(this.#base, params);
  }
  // A page of purchase answers comes from the SDK's default
  // `purchaseHints`: four lookups at a time, known product ids first, and
  // none started past its budget. One after another let a page of cards
  // outrun the host's batch deadline and show no prices.
  /** @inheritDoc */
  override readPersonalState(params: ReadPersonalStateParams): Promise<ReadPersonalStateResult> {
    return readPersonalState(this.#base, params);
  }
  /** @inheritDoc */
  override writePersonalState(params: WritePersonalStateParams): Promise<WritePersonalStateResult> {
    return writePersonalState(this.#base, params);
  }
  /**
   * Libro.fm lists no deals.
   *
   * @param _params - Unused.
   * @returns No hits.
   */
  override listDeals(_params: ListDealsParams): Promise<CatalogHit[]> {
    return Promise.resolve([]);
  }
}

/** Identity the host merges over `plugin.toml`, and the scan state schema. */
export default class LibroPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the store: password sign-in, its brand, and a catalog that
   * looks titles up and prices them by ISBN.
   *
   * @returns Presentation and catalog capabilities.
   */
  override describe(): Promise<PluginDescribe> {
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
