/**
 * The GraphicAudio Access App API (the Android app's Retrofit API under
 * `/access`): device sign-in, the owned library and the Hi/Lo stream links.
 *
 * Only the `device` access mode uses it, because signing in registers a
 * device slot on the account. The path and user-agent constants below are
 * read by the API probe (`scripts/source-probes/`), which diffs them
 * against the current Android app; keep each a one-line string literal.
 */

import { PluginError } from "@bookclerk/plugin-sdk/workerd";

import { asObject, asciiLower, rateLimited, storeError, trim, type JsonObject } from "./util.ts";

/** Default API origin (no trailing slash after `/access`). */
export const DEFAULT_BASE_URL = "https://www.graphicaudio.net/access";

/** Device activation / password login. */
export const LOGIN_PATH = "/activation/login";

/** Forget a device activation (`client_id` form field); tracked by the API probe. */
export const REMOVE_PATH = "/activation/remove";

/** Library and sample products listing. */
export const PRODUCTS_PATH = "/api/products";

/** Download URL lookup (`?product=`). */
export const LINKS_PATH = "/api/links";

/**
 * The listening position of one product (`GET`, answering `bookmark` in
 * milliseconds and `timestamp` in unix seconds) and its write-back (`PUT`
 * with `value` in milliseconds).
 */
export const BOOKMARK_PATH = "/api/bookmark";

/** OkHttp-style user agent the Android API accepts. */
export const USER_AGENT_VALUE = "okhttp/4.12.0 GraphicAudio/Bookclerk";

/** One library or sample product from `api/products`. */
export interface Product {
  /** The store's product id. */
  id: string;
  /** `owned` or `sample`, as the app labels the row. */
  productType?: string;
  /** The product name (often a volume label such as `Volume 1`). */
  productName?: string;
  /** The edition label (`MP3 (256kbps)`) or the title. */
  title?: string;
  /** The author line. */
  author?: string;
  /** The series name. */
  series?: string;
  /** The episode (position in the series). */
  episode?: string;
  /** The genre line (`Fantasy, Science Fiction`). */
  genre?: string;
  /** The running time in hours, minutes and seconds (`4:29:11`). */
  runningTime?: string;
  /** When the account bought it (unix seconds or a date). */
  purchasedDate?: string;
  /** When it was released (unix seconds or a date). */
  releaseDate?: string;
}

/** The Hi and Lo stream URLs from `api/links`. */
export interface DownloadLinks {
  /** The low-bitrate URL. */
  lo?: string;
  /** The high-bitrate URL. */
  hi?: string;
}

/**
 * A field the app writes as a string, or as a number (dates are epoch
 * integers), as text.
 *
 * @param value - The field.
 * @returns The text, or `undefined` for `null`, a missing field or another type.
 */
function stringish(value: unknown): string | undefined {
  if (typeof value === "string") return value;
  if (typeof value === "number" && Number.isFinite(value)) return String(value);
  return undefined;
}

/**
 * One `api/products` row as a product.
 *
 * @param value - The row.
 * @returns The product, or `undefined` for a row without a string or
 *   integer `Id`.
 */
export function parseProduct(value: unknown): Product | undefined {
  const row = asObject(value);
  if (row === undefined) return undefined;
  const rawId = row["Id"];
  const id =
    typeof rawId === "string"
      ? rawId
      : typeof rawId === "number" && Number.isSafeInteger(rawId)
        ? String(rawId)
        : undefined;
  if (id === undefined) return undefined;
  const product: Product = { id };
  const field = (key: string): string | undefined => {
    const v = row[key];
    return typeof v === "string" ? v : undefined;
  };
  const set = <K extends keyof Product>(key: K, v: Product[K] | undefined): void => {
    if (v !== undefined) product[key] = v;
  };
  set("productType", field("Type"));
  set("productName", field("ProductName"));
  set("title", field("Title"));
  set("author", field("Author"));
  set("series", field("Series"));
  set("episode", field("Episode"));
  set("genre", field("Genre"));
  set("runningTime", field("Running Time"));
  set("purchasedDate", stringish(row["Purchased Date"]));
  set("releaseDate", stringish(row["Release Date"]));
  return product;
}

/**
 * Whether a product is a promotional sample, not an owned title.
 *
 * @param product - The product.
 * @returns Whether its type is `sample` (any case).
 */
export function isSample(product: Product): boolean {
  return asciiLower(product.productType ?? "") === "sample";
}

/**
 * The title a product is shown under.
 *
 * Owned rows often carry a short `ProductName` (`Volume 1`) with the work
 * in `Series`: the two are joined, unless one holds the other, when the
 * longer is kept. Without either, the `Title`, else the id.
 *
 * @param product - The product.
 * @returns The title.
 */
export function displayTitle(product: Product): string {
  const series = product.series === undefined ? "" : trim(product.series);
  const name = product.productName === undefined ? "" : trim(product.productName);
  if (series !== "" && name !== "") {
    const s = asciiLower(series);
    const n = asciiLower(name);
    if (n.includes(s) || s.includes(n)) return name.length >= series.length ? name : series;
    return `${series} ${name}`;
  }
  if (series !== "") return series;
  if (name !== "") return name;
  return product.title !== undefined && product.title !== "" ? product.title : product.id;
}

/**
 * The stream URL for a quality preference: the preferred one, else the other.
 *
 * @param links - The links.
 * @param preferHi - Whether the high bitrate is preferred.
 * @returns The URL, or `undefined` when neither is set.
 */
export function urlForQuality(links: DownloadLinks, preferHi: boolean): string | undefined {
  const hi = links.hi === "" ? undefined : links.hi;
  const lo = links.lo === "" ? undefined : links.lo;
  return preferHi ? (hi ?? lo) : (lo ?? hi);
}

/**
 * The message of an activation error body (`message`, else `title`, either
 * case), else the body itself.
 *
 * @param body - The error body.
 * @returns The message.
 */
function errorMessage(body: string): string {
  let parsed: JsonObject | undefined;
  try {
    parsed = asObject(JSON.parse(body));
  } catch {
    parsed = undefined;
  }
  for (const key of ["message", "Message", "title", "Title"]) {
    const v = parsed?.[key];
    if (typeof v === "string") return v;
  }
  return body;
}

/**
 * Reads a JSON body.
 *
 * @param body - The text.
 * @param what - What it is, for the error.
 * @returns The value.
 * @throws `unavailable` when it is not JSON.
 */
function parseJson(body: string, what: string): unknown {
  try {
    return JSON.parse(body) as unknown;
  } catch {
    throw storeError(`${what} is not JSON`);
  }
}

/** A client for the Access App API, signed in or not. */
export class AccessClient {
  /** API origin with no trailing slash. */
  readonly base: string;
  /** Activation token, once signed in. */
  token: string | undefined;

  /**
   * Makes a client.
   *
   * @param base - The API origin (a trailing slash is dropped).
   * @param token - An activation token from an earlier sign-in.
   */
  constructor(base: string, token?: string) {
    this.base = base.replace(/\/+$/, "");
    this.token = token;
  }

  /**
   * Request headers: the app's user agent, JSON, and the token when asked.
   *
   * @param withAuth - Whether to send the token.
   * @returns The headers.
   * @throws `unauthorized` when the token is asked for and missing.
   */
  headers(withAuth: boolean): Record<string, string> {
    const headers: Record<string, string> = {
      "user-agent": USER_AGENT_VALUE,
      accept: "application/json",
    };
    if (withAuth) {
      if (this.token === undefined || this.token === "") {
        throw new PluginError("unauthorized", "GraphicAudio device access needs a device sign-in");
      }
      headers["authorization"] = this.token;
    }
    return headers;
  }

  /**
   * `POST activation/login`: signs in and registers a device slot.
   *
   * @param username - The account email.
   * @param password - The account password.
   * @param clientId - The device id to register.
   * @returns The activation token (also kept on the client).
   * @throws `unauthorized` when the store refuses or sends no token;
   *   `rate_limited` for a 429.
   */
  async login(username: string, password: string, clientId: string): Promise<string> {
    const response = await fetch(`${this.base}${LOGIN_PATH}`, {
      method: "POST",
      headers: { ...this.headers(false), "content-type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({ username, password, client_id: clientId }).toString(),
    });
    const limited = rateLimited(response);
    if (limited) throw limited;
    const body = await response.text();
    if (!response.ok) {
      throw new PluginError(
        "unauthorized",
        `GraphicAudio login failed (${response.status}): ${errorMessage(body)}`,
      );
    }
    const parsed = asObject(parseJson(body, "login answer"));
    const token = parsed?.["token"] ?? parsed?.["Token"];
    if (typeof token !== "string" || token === "") {
      throw new PluginError("unauthorized", "GraphicAudio login response missing token");
    }
    this.token = token;
    return token;
  }

  /**
   * An authenticated `GET` of the API.
   *
   * @param pathAndQuery - Path and query under the origin.
   * @param what - What is asked, for errors.
   * @returns The parsed JSON body.
   * @throws `unauthorized` without a token; `rate_limited` for a 429;
   *   `unavailable` for another failure or a body that is not JSON.
   */
  async #get(pathAndQuery: string, what: string): Promise<unknown> {
    const response = await fetch(`${this.base}${pathAndQuery}`, { headers: this.headers(true) });
    const limited = rateLimited(response);
    if (limited) throw limited;
    const body = await response.text();
    if (!response.ok) throw storeError(`${what} failed (${response.status})`);
    return parseJson(body, what);
  }

  /**
   * `GET api/products`: the owned titles plus promotional samples.
   *
   * @returns The products; rows without an id are skipped.
   * @throws What {@link AccessClient.#get} throws, and `unavailable` when
   *   the answer is not a list.
   */
  async products(): Promise<Product[]> {
    const parsed = await this.#get(PRODUCTS_PATH, "products");
    if (!Array.isArray(parsed)) throw storeError("products answer is not a list");
    return parsed.flatMap((row) => {
      const product = parseProduct(row);
      return product === undefined ? [] : [product];
    });
  }

  /**
   * `GET api/links?product=`: the Hi and Lo stream URLs of one product.
   *
   * @param productId - The product.
   * @returns The links.
   * @throws What {@link AccessClient.#get} throws.
   */
  async links(productId: string): Promise<DownloadLinks> {
    const query = new URLSearchParams({ product: productId }).toString();
    const parsed = asObject(await this.#get(`${LINKS_PATH}?${query}`, "links"));
    const links: DownloadLinks = {};
    const lo = parsed?.["Lo"];
    const hi = parsed?.["Hi"];
    if (typeof lo === "string") links.lo = lo;
    if (typeof hi === "string") links.hi = hi;
    return links;
  }

  /**
   * `GET api/bookmark?product=`: one product's listening position.
   *
   * @param productId - The product.
   * @returns The parsed answer, or `undefined` for a 404.
   * @throws `unauthorized` without a token or for a 401; `rate_limited` for
   *   a 429; `unavailable` for another failure or a body that is not JSON.
   */
  async bookmark(productId: string): Promise<unknown> {
    const query = new URLSearchParams({ product: productId }).toString();
    return this.#bookmarkCall("GET", query, "bookmark");
  }

  /**
   * `PUT api/bookmark?product=&value=`: sets one product's listening position.
   *
   * @param productId - The product.
   * @param positionMs - The position in milliseconds.
   * @returns The parsed answer, or `undefined` for a 404.
   * @throws As {@link AccessClient.bookmark}.
   */
  async putBookmark(productId: string, positionMs: number): Promise<unknown> {
    const query = new URLSearchParams({
      product: productId,
      value: String(positionMs),
    }).toString();
    return this.#bookmarkCall("PUT", query, "bookmark write");
  }

  /**
   * One bookmark call.
   *
   * @param method - `GET` or `PUT`.
   * @param query - The query.
   * @param what - What is asked, for errors.
   * @returns The parsed answer, or `undefined` for a 404.
   * @throws As {@link AccessClient.bookmark}.
   */
  async #bookmarkCall(method: string, query: string, what: string): Promise<unknown> {
    const response = await fetch(`${this.base}${BOOKMARK_PATH}?${query}`, {
      method,
      headers: this.headers(true),
    });
    const limited = rateLimited(response);
    if (limited) throw limited;
    const body = await response.text();
    if (response.status === 401) {
      throw new PluginError("unauthorized", "GraphicAudio refused the device token");
    }
    if (response.status === 404) return undefined;
    if (!response.ok) throw storeError(`${what} failed (${response.status})`);
    return trim(body) === "" ? {} : parseJson(body, what);
  }
}
