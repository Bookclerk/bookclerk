/**
 * Bestseller lists (workerd guest): a catalog-only storefront that sells
 * nothing and publishes weekly bestseller lists as feeds.
 *
 * Exports the `storefront` entrypoint `plugin.toml` declares, answering
 * only `health`, `listFeeds` and `readFeed`; the SDK defaults refuse the
 * rest. Each source is a setting the operator turns on: the New York Times
 * lists (with an API key) and the American Booksellers Association's
 * national Indie Bestseller lists. Entries are print editions named by
 * their ISBN-13; the host places them under their works and finds their
 * audiobooks (see `docs/adr/storefront-feeds.md`).
 */

import {
  BookclerkEntrypoint,
  PluginError,
  StorefrontEntrypoint,
  type FeedList,
  type FeedPage,
  type HealthOk,
  type PluginDescribe,
  type ReadFeedParams,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";

import { ABA_URL, MAX_PAGE_BYTES, abaLists } from "./aba.ts";
import { feedEntry, feedsOf, parseFeedId, type ListEntry, type SourceId } from "./lists.ts";
import { nytList, nytListUrl } from "./nyt.ts";
import { VERSION } from "./version.ts";

/** How one request is made; tests pass their own. */
export type Fetcher = (url: string, init: RequestInit) => Promise<Response>;

/** The instance's settings, read from `CONFIG` and `SECRETS`. */
export interface Settings {
  /** Whether the New York Times lists are on. */
  nyt: boolean;
  /** The New York Times API key, when set. */
  nytApiKey?: string;
  /** Whether the ABA lists are on. */
  aba: boolean;
}

/**
 * The settings `env` carries. A source is on only when its setting is
 * `true`; the New York Times also needs its key.
 *
 * @param env - The bindings.
 * @returns The settings.
 */
export function settingsOf(env: {
  CONFIG?: Record<string, unknown>;
  SECRETS?: Record<string, string>;
}): Settings {
  const config = env.CONFIG ?? {};
  const key = env.SECRETS?.["nyt_api_key"]?.trim();
  const out: Settings = {
    nyt: config["nyt_enabled"] === true,
    aba: config["aba_enabled"] === true,
  };
  if (key !== undefined && key !== "") out.nytApiKey = key;
  return out;
}

/**
 * The sources the settings turn on and can read.
 *
 * @param settings - The settings.
 * @returns The sources, in order.
 */
export function enabledSources(settings: Settings): SourceId[] {
  const out: SourceId[] = [];
  if (settings.nyt && settings.nytApiKey !== undefined) out.push("nyt");
  if (settings.aba) out.push("aba");
  return out;
}

/**
 * The failure a non-success HTTP status is.
 *
 * @param source - Which source answered.
 * @param status - The status.
 * @returns The error.
 */
export function statusError(source: string, status: number): PluginError {
  if (status === 401 || status === 403) {
    return PluginError.fromWire("unauthorized", `${source} refused the request (${status})`);
  }
  if (status === 404) return PluginError.fromWire("not_found", `${source} has no such list`);
  if (status === 429) return PluginError.fromWire("rate_limited", `${source} asks to slow down`);
  return PluginError.fromWire("unavailable", `${source} answered ${status}`);
}

/**
 * The body of `response`, refused past `limit` bytes.
 *
 * @param response - The response.
 * @param limit - Most bytes read.
 * @returns The body text.
 * @throws {PluginError} `payload_too_large` past the limit.
 */
async function bodyText(response: Response, limit: number): Promise<string> {
  const declared = Number(response.headers.get("content-length") ?? "0");
  if (declared > limit) throw PluginError.fromWire("payload_too_large", "list page too large");
  const bytes = new Uint8Array(await response.arrayBuffer());
  if (bytes.length > limit) throw PluginError.fromWire("payload_too_large", "list page too large");
  return new TextDecoder().decode(bytes);
}

/**
 * Reads one feed whole: one request to its source.
 *
 * @param settings - The instance's settings.
 * @param params - Which feed; only the first page exists.
 * @param fetcher - How the request is made.
 * @returns The feed's single page.
 * @throws {PluginError} `invalid_cursor` for any cursor, `not_found` for a
 *   feed this plugin does not publish or whose source is off, and the
 *   source's HTTP failures.
 */
export async function readList(
  settings: Settings,
  params: ReadFeedParams,
  fetcher: Fetcher,
): Promise<FeedPage> {
  if (params.cursor !== "") throw PluginError.fromWire("invalid_cursor", "lists have one page");
  const feed = parseFeedId(params.feedId);
  if (feed === undefined || !enabledSources(settings).includes(feed.source)) {
    throw PluginError.fromWire("not_found", `no feed ${params.feedId}`);
  }
  const init: RequestInit = {
    headers: { "user-agent": `Bookclerk-bestsellers/${VERSION}` },
    redirect: "follow",
  };
  let entries: ListEntry[];
  let date: string | undefined;
  if (feed.source === "nyt") {
    const response = await fetcher(nytListUrl(feed.list.name, settings.nytApiKey ?? ""), init);
    if (!response.ok) throw statusError("The New York Times", response.status);
    let body: unknown;
    try {
      body = JSON.parse(await bodyText(response, MAX_PAGE_BYTES));
    } catch (err) {
      if (err instanceof PluginError) throw err;
      throw PluginError.fromWire("unavailable", "The New York Times answered no JSON");
    }
    const list = nytList(body);
    if (list === undefined) {
      throw PluginError.fromWire("unavailable", "The New York Times answered no list");
    }
    entries = list.entries;
    date = list.listDate;
  } else {
    const response = await fetcher(ABA_URL, init);
    if (!response.ok) throw statusError("IndieBound", response.status);
    const lists = abaLists(await bodyText(response, MAX_PAGE_BYTES));
    const list = lists.lists.get(feed.list.name);
    // A page without the list is a page whose layout changed: a failure,
    // so the last stored list stays rather than an empty one.
    if (list === undefined)
      throw PluginError.fromWire("unavailable", "IndieBound has no such list");
    entries = list;
    date = lists.listDate;
  }
  const page: FeedPage = { entries: entries.map((e) => feedEntry(e, feed.list.title)) };
  if (date !== undefined) page.listDate = date;
  return page;
}

/** `storefront` entrypoint: feeds only. */
export class Storefront extends StorefrontEntrypoint<Env> {
  /** @inheritDoc */
  override health(): Promise<HealthOk> {
    const on = enabledSources(settingsOf(this.env));
    return Promise.resolve({
      ok: true,
      detail: on.length === 0 ? "no list source is turned on" : `lists from ${on.join(", ")}`,
    });
  }

  /**
   * The lists of every source turned on.
   *
   * @returns The feeds; none until a source is turned on.
   */
  override listFeeds(): Promise<FeedList> {
    return Promise.resolve({ feeds: feedsOf(enabledSources(settingsOf(this.env))) });
  }

  /**
   * One list, whole, in rank order.
   *
   * @param params - Which list.
   * @returns Its page.
   */
  override readFeed(params: ReadFeedParams): Promise<FeedPage> {
    return readList(settingsOf(this.env), params, (url, init) => fetch(url, init));
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class BestsellersPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes a catalog-only store: no sign-in, no lookups, feeds only.
   *
   * @returns Presentation and catalog capabilities.
   */
  override describe(): Promise<PluginDescribe> {
    return Promise.resolve({
      displayName: "Bestseller lists",
      portalAuthMode: "none",
      sortKey: 90,
      brand: {
        id: "bestsellers",
        name: "Bestseller lists",
        bg: "#1F2937",
        fg: "#FFFFFF",
        accent: "#B91C1C",
        iconUrl: "",
      },
      catalog: {
        detailByIsbn: false,
        priceByIsbn: false,
        priceByAsin: false,
        detailByProductId: false,
        qualityOffers: false,
        seriesListing: false,
        contributorListing: false,
        relatedListing: false,
        feeds: true,
      },
    });
  }
}
