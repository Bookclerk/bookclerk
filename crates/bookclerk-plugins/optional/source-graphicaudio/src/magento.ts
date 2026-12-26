/**
 * The Magento storefront signed in as the customer: sign-in, the Browser
 * Player library and its stream, and the **My Downloadable Products** ZIPs.
 *
 * A Magento session lives in cookies the store sets across redirects (the
 * sign-in answer is a `302` that sets the session), and the Browser Player
 * page sets the CloudFront cookies its stream needs. So a {@link MagentoClient}
 * follows redirects itself, keeping every cookie in a {@link CookieJar}, and
 * sends a cookie only to the hosts and paths it was set for.
 *
 * The page readers below are sans-IO over the SDK's HTML reader, so the
 * unit tests drive the same code the guest runs. The path constants are
 * read by the API probe (`scripts/source-probes/check_client_constants.py`).
 */

import {
  HtmlElement,
  PluginError,
  decodeHtmlEntities,
  parseHtml,
} from "@bookclerk/plugin-sdk/workerd";

import { asciiLower, rateLimited, storeError, trim } from "./util.ts";

/** Default Magento storefront origin (no `/access` suffix). */
export const DEFAULT_STORE_URL = "https://www.graphicaudio.net";

/** Customer sign-in page (holds the `form_key`). */
export const LOGIN_PAGE_PATH = "/customer/account/login/";

/** Customer sign-in form target. */
export const LOGIN_POST_PATH = "/customer/account/loginPost/";

/** Customer account page, which bounces to sign-in without a session. */
export const ACCOUNT_PATH = "/customer/account/";

/** My Downloadable Products. */
export const DOWNLOADABLE_PATH = "/downloadable/customer/products/";

/** The Browser Player library fragment. */
export const CONTENT_LIBRARY_PATH = "/library/index/content_library";

/** Browser-like user agent sent on Magento and CloudFront requests. */
export const BROWSER_UA =
  "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36 Bookclerk/GraphicAudio";

/** Most redirects one request follows. */
const MAX_REDIRECTS = 10;

/** One cookie the store set. */
interface Cookie {
  /** Its name. */
  name: string;
  /** Its value. */
  value: string;
  /** The host (or domain) it belongs to, lower case, no leading dot. */
  domain: string;
  /** Whether only that exact host gets it (no `Domain` attribute). */
  hostOnly: boolean;
  /** The path prefix it is sent under. */
  path: string;
  /** Whether it is sent over `https` only. */
  secure: boolean;
  /** When it expires (ms since the epoch), or `undefined` for the session. */
  expires: number | undefined;
}

/**
 * Whether `host` is `domain` or a subdomain of it.
 *
 * @param host - The request host, lower case.
 * @param domain - The cookie domain, lower case.
 * @returns Whether they match.
 */
function domainMatches(host: string, domain: string): boolean {
  return host === domain || (host.endsWith(`.${domain}`) && domain.includes("."));
}

/**
 * The default cookie path of a request URL: its directory.
 *
 * @param url - The request URL.
 * @returns The path up to its last `/`, or `/`.
 */
function defaultPath(url: URL): string {
  const path = url.pathname;
  const slash = path.lastIndexOf("/");
  return slash <= 0 ? "/" : path.slice(0, slash);
}

/**
 * Whether a request path falls under a cookie path.
 *
 * @param requestPath - The request's path.
 * @param cookiePath - The cookie's path.
 * @returns Whether the cookie is sent.
 */
function pathMatches(requestPath: string, cookiePath: string): boolean {
  if (requestPath === cookiePath) return true;
  if (!requestPath.startsWith(cookiePath)) return false;
  return cookiePath.endsWith("/") || requestPath[cookiePath.length] === "/";
}

/** The cookies of one Magento session, set from answers and sent on requests. */
export class CookieJar {
  /** Cookies by domain, path and name. */
  readonly #cookies = new Map<string, Cookie>();

  /**
   * Keeps the cookies one answer set.
   *
   * @param url - The URL the answer came from.
   * @param response - The answer.
   * @param now - The time, ms since the epoch.
   */
  capture(url: URL, response: Response, now = Date.now()): void {
    for (const line of response.headers.getSetCookie()) this.set(url, line, now);
  }

  /**
   * Keeps one `Set-Cookie` line. A line without `name=`, or for a domain
   * the URL is not under, is ignored; one already expired removes the cookie.
   *
   * @param url - The URL the answer came from.
   * @param line - The header value.
   * @param now - The time, ms since the epoch.
   */
  set(url: URL, line: string, now = Date.now()): void {
    const [pair = "", ...attributes] = line.split(";");
    const eq = pair.indexOf("=");
    if (eq <= 0) return;
    const name = trim(pair.slice(0, eq));
    const value = trim(pair.slice(eq + 1));
    if (name === "") return;
    const host = asciiLower(url.hostname);
    const cookie: Cookie = {
      name,
      value,
      domain: host,
      hostOnly: true,
      path: defaultPath(url),
      secure: false,
      expires: undefined,
    };
    let maxAge: number | undefined;
    for (const attribute of attributes) {
      const at = attribute.indexOf("=");
      const key = asciiLower(trim(at < 0 ? attribute : attribute.slice(0, at)));
      const raw = at < 0 ? "" : trim(attribute.slice(at + 1));
      if (key === "domain" && raw !== "") {
        const domain = asciiLower(raw.replace(/^\.+/, ""));
        if (!domainMatches(host, domain)) return;
        cookie.domain = domain;
        cookie.hostOnly = false;
      } else if (key === "path" && raw.startsWith("/")) {
        cookie.path = raw;
      } else if (key === "secure") {
        cookie.secure = true;
      } else if (key === "max-age" && /^-?[0-9]{1,12}$/.test(raw)) {
        maxAge = Number(raw);
      } else if (key === "expires") {
        const at = Date.parse(raw);
        if (!Number.isNaN(at)) cookie.expires = at;
      }
    }
    if (maxAge !== undefined) cookie.expires = now + maxAge * 1000;
    const key = `${cookie.domain}|${cookie.path}|${name}`;
    if (cookie.expires !== undefined && cookie.expires <= now) this.#cookies.delete(key);
    else this.#cookies.set(key, cookie);
  }

  /**
   * The `Cookie` header for a request.
   *
   * @param url - The request URL.
   * @param now - The time, ms since the epoch.
   * @returns The header value, or `undefined` when no cookie applies.
   */
  header(url: URL, now = Date.now()): string | undefined {
    const host = asciiLower(url.hostname);
    const pairs: string[] = [];
    for (const cookie of this.#cookies.values()) {
      if (cookie.expires !== undefined && cookie.expires <= now) continue;
      if (cookie.hostOnly ? host !== cookie.domain : !domainMatches(host, cookie.domain)) continue;
      if (!pathMatches(url.pathname, cookie.path)) continue;
      if (cookie.secure && url.protocol !== "https:") continue;
      pairs.push(`${cookie.name}=${cookie.value}`);
    }
    return pairs.length === 0 ? undefined : pairs.join("; ");
  }
}

/** An answer and the URL it finally came from. */
export interface Fetched {
  /** The answer (a redirect itself when not following). */
  response: Response;
  /** The URL that answered. */
  url: URL;
}

/** One row of My Downloadable Products. */
export interface DownloadableProduct {
  /** The product's title as the row shows it. */
  title: string;
  /** The link's label (`M4B Zip Download, …`). */
  optionLabel: string;
  /** The Magento download link (spends an attempt when opened). */
  downloadUrl: string;
  /** Attempts left, when the row shows them. */
  remaining: number | undefined;
  /** `Available` when the row says so, else empty. */
  status: string;
}

/** One owned title from the Browser Player library. */
export interface LibraryItem {
  /** The store's product id. */
  productId: string;
  /** The title, from the listen link or the card. */
  title: string | undefined;
  /** The Browser Player listen link. */
  listenPath: string | undefined;
  /** The card's cover image URL, when it shows one that is no placeholder. */
  coverUrl: string | undefined;
}

/** Which ZIP edition `zip` access prefers (the `container` setting). */
export type Container = "auto" | "m4b" | "mp3" | "flac";

/**
 * The rank of a downloadable row's label under a preference (lower is better).
 *
 * @param preference - The `container` setting.
 * @param optionLabel - The row's link label.
 * @returns `auto`: M4B 0, MP3 1, FLAC 2, else 3; a named format: 0 when the
 *   label names it, else 10.
 */
export function formatRank(preference: Container, optionLabel: string): number {
  const label = asciiLower(optionLabel);
  if (preference === "auto") {
    if (label.includes("m4b")) return 0;
    if (label.includes("mp3")) return 1;
    if (label.includes("flac")) return 2;
    return 3;
  }
  return label.includes(preference) ? 0 : 10;
}

/**
 * A title folded to its lower-case ASCII letters and digits, for comparing
 * store titles.
 *
 * @param s - The title.
 * @returns The folded title.
 */
export function normalizeTitle(s: string): string {
  return asciiLower(s.replace(/[^A-Za-z0-9]/g, ""));
}

/**
 * Whether two titles are the same once folded, or one holds the other.
 *
 * @param a - One title.
 * @param b - The other.
 * @returns Whether they match; never for a title with no letters or digits.
 */
export function titlesMatch(a: string, b: string): boolean {
  const na = normalizeTitle(a);
  const nb = normalizeTitle(b);
  if (na === "" || nb === "") return false;
  return na === nb || na.includes(nb) || nb.includes(na);
}

/**
 * The best downloadable row for a title: attempts left, a matching title,
 * and the preferred format.
 *
 * @param rows - The rows.
 * @param productTitle - The title to match.
 * @param container - The format preference.
 * @returns The row, or `undefined`.
 */
export function selectDownloadable(
  rows: readonly DownloadableProduct[],
  productTitle: string,
  container: Container,
): DownloadableProduct | undefined {
  const matched = rows.filter(
    (row) =>
      (row.remaining === undefined || row.remaining > 0) && titlesMatch(row.title, productTitle),
  );
  // Stable, so equally ranked rows keep the page's order.
  matched.sort(
    (a, b) => formatRank(container, a.optionLabel) - formatRank(container, b.optionLabel),
  );
  return matched[0];
}

/**
 * The trimmed, non-empty value of an attribute.
 *
 * @param el - The element.
 * @param name - The attribute.
 * @returns The value, or `undefined`.
 */
function attrValue(el: HtmlElement, name: string): string | undefined {
  const value = el.attr(name);
  if (value === undefined) return undefined;
  const trimmed = trim(value);
  return trimmed === "" ? undefined : trimmed;
}

/**
 * The Magento `form_key` the sign-in form posts back.
 *
 * @param html - The sign-in page.
 * @returns The key, or `undefined`.
 */
export function extractFormKey(html: string): string | undefined {
  for (const input of parseHtml(html).select('input[name="form_key"]')) {
    const value = attrValue(input, "value");
    if (value !== undefined) return value;
  }
  return undefined;
}

/**
 * Attempts left on a downloadable row: the first one- or two-digit number
 * (at most 10) after the last `available` in its text.
 *
 * @param text - The row's text.
 * @returns The count, or `undefined`.
 */
export function remainingFromText(text: string): number | undefined {
  const lower = asciiLower(text);
  const at = lower.lastIndexOf("available");
  if (at < 0) return undefined;
  for (const token of lower.slice(at).split(/[^0-9]+/)) {
    if (token.length >= 1 && token.length <= 2) {
      const n = Number(token);
      if (n <= 10) return n;
    }
  }
  return undefined;
}

/**
 * The rows of My Downloadable Products: each download link with the title,
 * attempts and status of the nearest enclosing row that shows them.
 *
 * @param html - The page.
 * @returns The rows, in page order.
 */
export function parseDownloadableProducts(html: string): DownloadableProduct[] {
  const out: DownloadableProduct[] = [];
  for (const link of parseHtml(html).select('a[href*="/downloadable/download/link/id/"]')) {
    const href = link.attr("href") ?? "";
    if (href === "") continue;
    const ancestors = link.ancestors();
    let title = "";
    for (const ancestor of ancestors) {
      const name = ancestor.selectFirst(".product-name, strong.product-name");
      if (name !== undefined) {
        title = trim(name.text());
        break;
      }
    }
    let remaining: number | undefined;
    for (const ancestor of ancestors) {
      remaining = remainingFromText(ancestor.text());
      if (remaining !== undefined) break;
    }
    const available = ancestors.some((el) => asciiLower(el.text()).includes("available"));
    out.push({
      title,
      optionLabel: trim(link.text()),
      downloadUrl: href,
      remaining,
      status: available ? "Available" : "",
    });
  }
  return out;
}

/** Browser Player listen links, the titled form first in the selector. */
const LISTEN_LINK = 'a[href*="/library/player/listen/title/"], a[href*="/library/player/listen/"]';

/**
 * The first Browser Player listen link under an element.
 *
 * @param el - A library card.
 * @returns The link's `href`, or `undefined`.
 */
function listenPathIn(el: HtmlElement): string | undefined {
  for (const a of el.select(LISTEN_LINK)) {
    const href = a.attr("href");
    if (href !== undefined) return href;
  }
  return undefined;
}

/**
 * The title a listen link names in its `/listen/title/<slug>` segment.
 *
 * @param path - The link.
 * @returns The slug with `-` read as spaces, or `undefined` without one.
 */
export function titleFromListenPath(path: string): string | undefined {
  const marker = "/library/player/listen/title/";
  const at = path.indexOf(marker);
  if (at < 0) return undefined;
  const rest = path.slice(at + marker.length).replace(/^[/"']+|[/"']+$/g, "");
  const slug = rest.split("/")[0] ?? "";
  if (slug === "") return undefined;
  return decodeHtmlEntities(slug.replaceAll("-", " "));
}

/**
 * The original of a Magento product image. Pages link copies scaled for
 * their own layout (200 pixels in a grid, 600 on a product page) under
 * `/media/catalog/product/cache/<hash>/`; the uploaded image, 1200 pixels
 * square for a cover, is at the same path without that folder.
 *
 * @param url - An image URL from a page.
 * @returns The original's URL, or `url` when it names no scaled copy.
 */
export function fullSizeImage(url: string): string {
  return url.replace(/(\/media\/catalog\/product)\/cache\/[0-9a-f]{32}(?=\/)/, "$1");
}

/**
 * The cover of a grid item or library card at full size: the first image
 * source that is not a placeholder.
 *
 * @param el - The grid item or card.
 * @returns The URL, or `undefined`.
 */
export function itemCover(el: HtmlElement): string | undefined {
  const imgs = el.select(
    "img.product-image-photo, .product-item-photo img, .product-image-wrapper img, img",
  );
  for (const img of imgs) {
    const src = trim(img.attr("data-src") ?? img.attr("src") ?? "");
    if (
      src !== "" &&
      !src.startsWith("data:") &&
      !src.includes("placeholder") &&
      !src.includes("blank.gif")
    ) {
      return fullSizeImage(src);
    }
  }
  return undefined;
}

/**
 * The owned titles of the Browser Player library fragment, each product once.
 *
 * @param html - The `content_library` fragment.
 * @returns The titles, in page order.
 */
export function parseLibraryItems(html: string): LibraryItem[] {
  const out: LibraryItem[] = [];
  const seen = new Set<string>();
  for (const item of parseHtml(html).select("[data-product-id]")) {
    const productId = attrValue(item, "data-product-id");
    if (productId === undefined || seen.has(productId)) continue;
    seen.add(productId);
    const listenPath = listenPathIn(item);
    let title = listenPath === undefined ? undefined : titleFromListenPath(listenPath);
    if (title === undefined) {
      for (const el of item.select(".product-name, .library-title, .my-library-title")) {
        const t = trim(el.text());
        if (t !== "") {
          title = t;
          break;
        }
      }
    }
    out.push({ productId, title, listenPath, coverUrl: itemCover(item) });
  }
  return out;
}

/**
 * The listen link for a product: under its library card, else (a library
 * of one title) the page's first titled listen link.
 *
 * @param html - The `content_library` fragment.
 * @param productId - The product.
 * @returns The link, or `undefined`.
 */
export function findPlayerListenUrl(html: string, productId: string): string | undefined {
  const doc = parseHtml(html);
  const card = doc
    .select("[data-product-id]")
    .find((el) => el.attr("data-product-id") === productId);
  const inCard = card === undefined ? undefined : listenPathIn(card);
  if (inCard !== undefined) return inCard;
  for (const a of doc.select('a[href*="/library/player/listen/title/"]')) {
    const href = a.attr("href");
    if (href !== undefined) return href;
  }
  return undefined;
}

/**
 * The stream URL on a Browser Player page: the player's `src` or
 * `data-src`, else the first media CDN link anywhere in the page.
 *
 * @param html - The player page.
 * @returns The URL, or `undefined`.
 */
export function extractAudioSrc(html: string): string | undefined {
  for (const audio of parseHtml(html).select("audio#audio-player, #audio-player, audio")) {
    for (const name of ["src", "data-src"]) {
      const src = audio.attr(name);
      if (src?.startsWith("http")) return src;
    }
  }
  for (const prefix of ["https://media.graphicaudio.net/", "http://media.graphicaudio.net/"]) {
    const at = html.indexOf(prefix);
    if (at < 0) continue;
    const from = html.slice(at);
    const end = from.search(/["'\s<>]/);
    return end < 0 ? from : from.slice(0, end);
  }
  return undefined;
}

/** A customer session on the Magento store. */
export class MagentoClient {
  /** Storefront origin with no trailing slash. */
  readonly base: string;
  /** The session's cookies. */
  readonly jar = new CookieJar();

  /**
   * Makes a signed-out client.
   *
   * @param base - The storefront origin (a trailing slash is dropped).
   */
  constructor(base: string) {
    this.base = base.replace(/\/+$/, "");
  }

  /**
   * A store-relative or absolute link as a URL.
   *
   * @param pathOrUrl - The link.
   * @returns The URL.
   * @throws `unavailable` when it is not a URL.
   */
  url(pathOrUrl: string): URL {
    try {
      return new URL(pathOrUrl, `${this.base}/`);
    } catch {
      throw storeError(`link is not a URL: ${pathOrUrl.slice(0, 120)}`);
    }
  }

  /**
   * Request options for a media download from `url`: the browser agent and
   * the cookies set for that host and path.
   *
   * @param url - The media URL.
   * @returns The options.
   */
  mediaInit(url: string): RequestInit {
    const headers: Record<string, string> = { "user-agent": BROWSER_UA };
    const cookie = this.jar.header(this.url(url));
    if (cookie !== undefined) headers["cookie"] = cookie;
    return { headers };
  }

  /**
   * One request with the session's cookies, following redirects itself so
   * the cookies each hop sets are kept.
   *
   * @param target - Store path or absolute URL.
   * @param init - Method, body and extra headers.
   * @param follow - Whether to follow redirects.
   * @returns The answer and the URL that gave it.
   * @throws `rate_limited` for a 429; `unavailable` after too many redirects.
   */
  async send(
    target: string | URL,
    init: { method?: string; body?: string; headers?: Record<string, string> } = {},
    follow = true,
  ): Promise<Fetched> {
    let url = typeof target === "string" ? this.url(target) : target;
    let method = init.method ?? "GET";
    let body = init.body;
    for (let hop = 0; ; hop++) {
      const headers: Record<string, string> = { "user-agent": BROWSER_UA, ...init.headers };
      const cookie = this.jar.header(url);
      if (cookie !== undefined) headers["cookie"] = cookie;
      const request: RequestInit = { method, headers, redirect: "manual" };
      if (body !== undefined) request.body = body;
      const response = await fetch(url, request);
      this.jar.capture(url, response);
      const limited = rateLimited(response);
      if (limited) throw limited;
      const location = response.headers.get("location");
      if (!follow || response.status < 300 || response.status > 399 || location === null) {
        return { response, url };
      }
      if (hop >= MAX_REDIRECTS) throw storeError("store redirected too many times");
      await response.body?.cancel();
      url = this.url(new URL(location, url).toString());
      if (
        response.status === 303 ||
        ((response.status === 301 || response.status === 302) && method === "POST")
      ) {
        method = "GET";
        body = undefined;
        delete init.headers?.["content-type"];
      }
    }
  }

  /**
   * Signs in with the customer's email and password and checks the session.
   *
   * @param email - The account email.
   * @param password - The account password.
   * @throws `unauthorized` when the store refuses the sign-in; `rate_limited`
   *   for a 429; `unavailable` when the sign-in page cannot be read.
   */
  async login(email: string, password: string): Promise<void> {
    const loginUrl = this.url(LOGIN_PAGE_PATH);
    const page = await this.send(loginUrl);
    const html = await page.response.text();
    if (!page.response.ok) {
      throw storeError(`Magento login page failed (${page.response.status})`);
    }
    const formKey = extractFormKey(html);
    if (formKey === undefined) throw storeError("Magento login page missing form_key");
    const posted = await this.send(LOGIN_POST_PATH, {
      method: "POST",
      headers: {
        referer: loginUrl.toString(),
        "content-type": "application/x-www-form-urlencoded",
      },
      body: new URLSearchParams({
        form_key: formKey,
        "login[username]": email,
        "login[password]": password,
      }).toString(),
    });
    await posted.response.body?.cancel();
    if (!posted.response.ok) {
      throw new PluginError("unauthorized", `Magento loginPost failed (${posted.response.status})`);
    }
    const account = await this.send(ACCOUNT_PATH);
    const accountHtml = await account.response.text();
    if (
      account.url.pathname.includes("/customer/account/login") ||
      (accountHtml.includes("customer/account/login") &&
        !accountHtml.includes("customer/account/logout"))
    ) {
      throw new PluginError(
        "unauthorized",
        "Magento login failed (still on the login page; check the email and password)",
      );
    }
  }

  /**
   * A signed-in page's HTML.
   *
   * @param path - The store path.
   * @param what - What it is, for errors.
   * @param headers - Extra request headers.
   * @returns The HTML.
   * @throws `unavailable` for a failed answer; what {@link MagentoClient.send} throws.
   */
  async #page(path: string, what: string, headers: Record<string, string> = {}): Promise<string> {
    const { response } = await this.send(path, { headers });
    const html = await response.text();
    if (!response.ok) throw storeError(`${what} failed (${response.status})`);
    return html;
  }

  /**
   * My Downloadable Products, read into rows.
   *
   * @returns The rows.
   * @throws `unauthorized` when the session has lapsed; what
   *   {@link MagentoClient.#page} throws.
   */
  async listDownloadable(): Promise<DownloadableProduct[]> {
    const html = await this.#page(DOWNLOADABLE_PATH, "downloadable products");
    if (
      html.includes("/customer/account/login") &&
      !asciiLower(html).includes("my downloadable products")
    ) {
      throw new PluginError(
        "unauthorized",
        "Magento session expired; sign in again for ZIP downloads",
      );
    }
    return parseDownloadableProducts(html);
  }

  /**
   * Where a downloadable link leads (its CDN URL), spending one of the
   * row's download attempts.
   *
   * @param downloadUrl - The row's link.
   * @returns The redirect's target, or the link itself when the store
   *   answers with the file directly.
   * @throws `unavailable` when the store refuses the link.
   */
  async resolveDownloadUrl(downloadUrl: string): Promise<string> {
    const start = this.url(downloadUrl);
    const { response, url } = await this.send(start, {}, false);
    const location = response.headers.get("location");
    if (response.status >= 300 && response.status <= 399) {
      await response.body?.cancel();
      if (location === null) throw storeError("downloadable link redirect missing Location");
      return this.url(new URL(location, url).toString()).toString();
    }
    await response.body?.cancel();
    if (response.ok) return start.toString();
    throw storeError(`downloadable link failed (${response.status})`);
  }

  /**
   * The Browser Player library fragment.
   *
   * @returns Its HTML.
   * @throws What {@link MagentoClient.#page} throws.
   */
  contentLibraryHtml(): Promise<string> {
    return this.#page(CONTENT_LIBRARY_PATH, "content_library", {
      "x-requested-with": "XMLHttpRequest",
    });
  }

  /**
   * The owned titles of the Browser Player library.
   *
   * @returns The titles.
   * @throws What {@link MagentoClient.contentLibraryHtml} throws.
   */
  async listLibrary(): Promise<LibraryItem[]> {
    return parseLibraryItems(await this.contentLibraryHtml());
  }

  /**
   * Opens a product's Browser Player page (which sets the CloudFront
   * cookies its stream needs) and reads the stream URL.
   *
   * @param productId - The product.
   * @returns The stream URL.
   * @throws `not_found` when the library or the page has no stream for it;
   *   what {@link MagentoClient.#page} throws.
   */
  async playerAudioUrl(productId: string): Promise<string> {
    const listen = findPlayerListenUrl(await this.contentLibraryHtml(), productId);
    if (listen === undefined) {
      throw new PluginError("not_found", `no Browser Player listen link for product ${productId}`);
    }
    const { response } = await this.send(listen);
    const html = await response.text();
    if (!response.ok) throw storeError(`Browser Player page failed (${response.status})`);
    const src = extractAudioSrc(html);
    if (src === undefined) {
      throw new PluginError("not_found", `Browser Player page for ${productId} has no audio src`);
    }
    return src;
  }
}
