/**
 * The network calls the Wikipedia guest makes, one at a time as Wikimedia's
 * API etiquette asks.
 *
 * `fetch` is passed in so the unit tests can answer it; in the isolate it is
 * the global `fetch`, which the host's egress gate limits to the hosts
 * `plugin.toml` declares.
 */

import type {
  MetadataPassages,
  MetadataPassagesParams,
  MetadataPerson,
  MetadataPersonParams,
} from "@bookclerk/plugin-sdk/workerd";
import {
  biographyOf,
  introductionUrl,
  personFacts,
  personFromQuery,
  personQueryUrl,
  pictureFromQuery,
  pictureUrl,
  planPerson,
} from "./people.ts";
import {
  MAX_ITEMS,
  ProviderFailure,
  articleFromQuery,
  articleUrl,
  entitiesUrl,
  factsFromEntities,
  isbnQueryUrl,
  itemsFromIsbnQuery,
  itemsFromSearch,
  openLibrarySearchUrl,
  passageOf,
  pickArticles,
  planItems,
  retryAfterMs,
  userAgent,
  workItems,
  type ItemFacts,
} from "./wikipedia.ts";

/** The subset of `fetch` the client calls. */
export type Fetch = (url: string, init: RequestInit) => Promise<Response>;

/** Longest a request may take before it is abandoned, in milliseconds. */
export const REQUEST_TIMEOUT_MS = 15_000;

/** Largest response body read, in bytes; a long article's plain text is far smaller. */
export const MAX_BODY_BYTES = 4 * 1024 * 1024;

/**
 * Shortest gap between two requests of one call, in milliseconds. Requests
 * go one after another; the gap keeps one call far under Wikimedia's
 * per-client limit.
 */
export const REQUEST_GAP_MS = 500;

/**
 * Reads a response body, stopping as soon as it passes `max` bytes.
 *
 * @param response - The response to read.
 * @param max - Most bytes accepted.
 * @returns The body, or `undefined` when it is larger than `max`.
 */
export async function readCapped(response: Response, max: number): Promise<Uint8Array | undefined> {
  const reader = response.body?.getReader();
  if (reader === undefined) return new Uint8Array();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > max) {
      await reader.cancel();
      return undefined;
    }
    chunks.push(value);
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.byteLength;
  }
  return out;
}

/** How the client reaches Wikimedia. */
export interface ClientOptions {
  /** `fetch` to call. */
  fetch: Fetch;
  /** Plugin version, sent in `User-Agent`. */
  version: string;
  /** The `contact_email` setting, sent in `User-Agent` when plausible. */
  contactEmail: unknown;
  /** Waits `ms` milliseconds; the tests pass one that returns at once. */
  sleep?: (ms: number) => Promise<void>;
}

/**
 * Sends requests one after another with {@link REQUEST_GAP_MS} between
 * them.
 */
class Session {
  /** Requests sent so far. */
  private sent = 0;

  /** How to reach Wikimedia. */
  private readonly options: ClientOptions;

  /**
   * Creates a session.
   *
   * @param options - How to reach Wikimedia.
   */
  constructor(options: ClientOptions) {
    this.options = options;
  }

  /**
   * Sends one GET and reads its JSON body.
   *
   * @param url - The planned URL.
   * @returns The parsed body, or `undefined` on HTTP 404.
   * @throws {ProviderFailure} `rate_limited` on HTTP 429 or 503 (with the
   *   `Retry-After` wait), `unavailable` when the request fails, times out,
   *   gets another error status or a body that is too large or not JSON.
   */
  async getJson(url: string): Promise<unknown> {
    if (this.sent > 0) {
      const sleep = this.options.sleep ?? ((ms: number) => new Promise((r) => setTimeout(r, ms)));
      await sleep(REQUEST_GAP_MS);
    }
    this.sent += 1;
    let response: Response;
    try {
      response = await this.options.fetch(url, {
        method: "GET",
        headers: {
          accept: "application/json",
          "accept-encoding": "gzip",
          "user-agent": userAgent(this.options.version, this.options.contactEmail),
        },
        signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      });
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      throw new ProviderFailure("unavailable", `Wikimedia request failed: ${reason}`);
    }
    if (response.status === 404) return undefined;
    if (response.status === 429 || response.status === 503) {
      throw new ProviderFailure(
        "rate_limited",
        `Wikimedia asked for fewer requests (HTTP ${response.status})`,
        retryAfterMs(response.headers.get("retry-after"), Date.now()),
      );
    }
    if (!response.ok) {
      throw new ProviderFailure("unavailable", `Wikimedia answered HTTP ${response.status}`);
    }
    const declared = Number(response.headers.get("content-length") ?? "0");
    if (declared > MAX_BODY_BYTES) {
      throw new ProviderFailure("unavailable", "Wikimedia sent a response that is too large");
    }
    let bytes: Uint8Array | undefined;
    try {
      bytes = await readCapped(response, MAX_BODY_BYTES);
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      throw new ProviderFailure("unavailable", `Wikimedia response failed: ${reason}`);
    }
    if (bytes === undefined) {
      throw new ProviderFailure("unavailable", "Wikimedia sent a response that is too large");
    }
    try {
      return JSON.parse(new TextDecoder().decode(bytes)) as unknown;
    } catch {
      throw new ProviderFailure("unavailable", "Wikimedia sent a response that is not JSON");
    }
  }
}

/**
 * Finds the Wikidata items for the plan's ids: one search for the Open
 * Library ids, then, when that finds nothing, one Query Service query for
 * the ISBNs.
 *
 * @param session - The call's session.
 * @param plan - The call's plan.
 * @returns Item ids, best first.
 */
async function findItems(session: Session, plan: ReturnType<typeof planItems>): Promise<string[]> {
  const olUrl = openLibrarySearchUrl(plan);
  if (olUrl !== undefined) {
    const body = await session.getJson(olUrl);
    const found = body === undefined ? [] : itemsFromSearch(body);
    if (found.length > 0) return found;
  }
  const isbnUrl = isbnQueryUrl(plan);
  if (isbnUrl === undefined) return [];
  const body = await session.getJson(isbnUrl);
  return body === undefined ? [] : itemsFromIsbnQuery(body, plan);
}

/**
 * Reads the facts of `ids`.
 *
 * @param session - The call's session.
 * @param ids - Item ids.
 * @param languages - Wanted languages.
 * @returns Facts by item id.
 */
async function readFacts(
  session: Session,
  ids: readonly string[],
  languages: readonly string[],
): Promise<Map<string, ItemFacts>> {
  if (ids.length === 0) return new Map();
  const body = await session.getJson(entitiesUrl(ids.slice(0, MAX_ITEMS), languages));
  return body === undefined ? new Map() : factsFromEntities(body, languages);
}

/**
 * Answers `MetadataProvider.passages`: finds the work's Wikidata item by
 * its identifiers, then reads the plot section of its Wikipedia article in
 * each wanted language.
 *
 * @param options - How to reach Wikimedia.
 * @param params - The work's identifiers and the wanted languages.
 * @returns The plot passages found, in language order.
 * @throws {ProviderFailure} When a request fails or Wikimedia asks for fewer requests.
 */
export async function passages(
  options: ClientOptions,
  params: MetadataPassagesParams,
): Promise<MetadataPassages> {
  const plan = planItems(params);
  const session = new Session(options);
  const found = await findItems(session, plan);
  if (found.length === 0) return { passages: [] };
  const facts = await readFacts(session, found, plan.languages);
  const { works, unread } = workItems(found, facts);
  for (const [id, item] of await readFacts(session, unread, plan.languages)) facts.set(id, item);
  const out = [];
  for (const pick of pickArticles(works, facts, plan.languages)) {
    const body = await session.getJson(articleUrl(pick));
    const article = body === undefined ? undefined : articleFromQuery(body);
    const passage = article === undefined ? undefined : passageOf(pick.lang, article);
    if (passage !== undefined) out.push(passage);
  }
  return { passages: out };
}

/**
 * Answers `MetadataProvider.person`: finds the person on Wikidata, then
 * reads the introduction of their Wikipedia article in the most preferred
 * language that has one, and their picture's address and credit on Wikimedia
 * Commons.
 *
 * @param options - How to reach Wikimedia.
 * @param params - The person's name, roles, ids and works, and the wanted languages.
 * @returns At most one biography and one picture; both lists are empty when
 *   the person is not found for certain.
 * @throws {ProviderFailure} When a request fails or Wikimedia asks for fewer requests.
 */
export async function person(
  options: ClientOptions,
  params: MetadataPersonParams,
): Promise<MetadataPerson> {
  const out: MetadataPerson = { biographies: [], pictures: [] };
  const plan = planPerson(params);
  const queryUrl = personQueryUrl(plan);
  if (queryUrl === undefined) return out;
  const session = new Session(options);
  const id = personFromQuery(await session.getJson(queryUrl));
  if (id === undefined) return out;
  const languages = plan.works.languages;
  const facts = personFacts(await session.getJson(entitiesUrl([id], languages)), id, languages);
  if (facts === undefined) return out;
  for (const { lang, title } of facts.articles) {
    const article = articleFromQuery(await session.getJson(introductionUrl(lang, title)));
    const biography = article === undefined ? undefined : biographyOf(lang, article);
    if (biography !== undefined) {
      out.biographies.push(biography);
      break;
    }
  }
  if (facts.picture !== undefined) {
    const picture = pictureFromQuery(await session.getJson(pictureUrl(facts.picture)));
    if (picture !== undefined) out.pictures.push(picture);
  }
  return out;
}
