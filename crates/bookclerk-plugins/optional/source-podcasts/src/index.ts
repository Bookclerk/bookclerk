/**
 * Podcasts storefront (workerd guest): shows by the address of their feed.
 *
 * Exports the `storefront` entrypoint `plugin.toml` declares. It has no
 * catalog and no accounts: a patron follows a show by its address, the host
 * asks for the show's episodes when they are due, and downloads the ones its
 * rules pick. See `docs/adr/followed-shows.md`.
 */

import {
  BookclerkEntrypoint,
  FEATURE_SCALAR_LIMITS,
  FEATURE_STREAMS,
  StorefrontEntrypoint,
  type CatalogHit,
  type EpisodePage,
  type FetchTitleParams,
  type HealthOk,
  type ListEpisodesParams,
  type PersonalFields,
  type PluginDescribe,
  type StreamedFetch,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";

import { listEpisodes } from "./episodes.ts";
import { fetchTitle } from "./fetch.ts";

/** This store's plugin id. */
const ID = "podcasts";

/** A feed keeps nothing about a listener. */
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
    return Promise.resolve({ ok: true, detail: "podcasts source plugin ready" });
  }
  /** @inheritDoc */
  override diagnose(): Promise<string[]> {
    return Promise.resolve(["podcasts plugin diagnose: ok"]);
  }
  /** @inheritDoc */
  override fetchTitle(params: FetchTitleParams): Promise<StreamedFetch> {
    return fetchTitle(params);
  }
  /** @inheritDoc */
  override listEpisodes(params: ListEpisodesParams): Promise<EpisodePage> {
    return listEpisodes(params);
  }
  /**
   * Nothing: feeds have no directory to search.
   *
   * @returns No hits.
   */
  override searchCatalog(): Promise<CatalogHit[]> {
    return Promise.resolve([]);
  }
  /**
   * Nothing: a feed names no related shows.
   *
   * @returns No hits.
   */
  override expandCandidates(): Promise<CatalogHit[]> {
    return Promise.resolve([]);
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class PodcastsPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the store: no sign-in, and shows followed by their address.
   *
   * @returns Presentation and catalog capabilities.
   */
  override describe(): Promise<PluginDescribe> {
    return Promise.resolve({
      displayName: "Podcasts",
      rpcFeatures: [FEATURE_SCALAR_LIMITS, FEATURE_STREAMS],
      portalAuthMode: "none",
      sortKey: 6,
      brand: { id: ID, name: "Podcasts", bg: "#5B2A86", fg: "#FFFFFF", accent: "#9D5CC9" },
      catalog: {
        detailByIsbn: false,
        priceByIsbn: false,
        priceByAsin: false,
        detailByProductId: false,
        qualityOffers: false,
        seriesListing: false,
        contributorListing: false,
        relatedListing: false,
        feeds: false,
        personalReads: NO_FIELDS,
        personalWrites: NO_FIELDS,
        personalMatch: "products",
        wantedTitles: false,
        // A show is followed, not added like a book.
        openTitles: false,
        storeRecords: false,
        episodeListing: true,
        showAddresses: true,
        ratingScale: { kind: "wholeStars", steps: 0, dimensions: false },
      },
    });
  }
}
