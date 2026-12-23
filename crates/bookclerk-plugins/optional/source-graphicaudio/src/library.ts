/**
 * The signed-in side of GraphicAudio: sign-in, library scans (with hash
 * deltas when the `SCAN_STATE` database is granted) and streamed title
 * downloads, over one of three access paths the `access` setting picks:
 *
 * 1. `web` (default): the Browser Player, a Magento session plus the
 *    CloudFront cookies its stream needs.
 * 2. `zip`: **My Downloadable Products**, a ZIP the host expands.
 * 3. `device`: the Access App API, which registers a device slot.
 *
 * The Magento paths sign in again for each job with the password sealed in
 * the account's credentials when it was connected.
 */

import {
  PluginError,
  ScanDelta,
  creditsFromDisplay,
  resumableBody,
  scanPage,
  seriesEntries,
  type DatabaseBinding,
  type FetchTitleParams,
  type FetchedFile,
  type LoginParams,
  type LoginResult,
  type ScanBook,
  type ScanPage,
  type ScanParams,
  type StreamedFetch,
} from "@bookclerk/plugin-sdk/workerd";

import {
  AccessClient,
  DEFAULT_BASE_URL,
  USER_AGENT_VALUE,
  displayTitle,
  isSample,
  urlForQuality,
  type Product,
} from "./client.ts";
import { ID } from "./catalog.ts";
import { PUBLISHER, genreLabels } from "./detail.ts";
import {
  DEFAULT_STORE_URL,
  MagentoClient,
  selectDownloadable,
  type Container,
  type LibraryItem,
} from "./magento.ts";
import { asObject, asciiLower, trim } from "./util.ts";

/** Which store path a job uses (the `access` setting). */
export type Access = "web" | "zip" | "device";

/** Settings a job reads, from the instance or the fetch request. */
export type Config = Readonly<Record<string, unknown>> | undefined;

/** The credentials the host keeps for a GraphicAudio account, as JSON. */
export interface GraphicAudioAuth {
  /** Access App activation token; empty until a device sign-in. */
  token: string;
  /** The device id registered (or reserved) at sign-in. */
  client_id: string;
  /** The account email, which is also its id. */
  email: string;
  /** Marketplace (`us`). */
  marketplace: string;
  /** The person's label for the account. */
  label?: string;
  /** The account password, for the Magento sign-in each job makes. */
  password?: string;
}

/** Encodes credential JSON for the host. */
const UTF8 = new TextEncoder();

/** Decodes credential bytes from the host. */
const UTF8_DECODE = new TextDecoder("utf-8", { fatal: true });

/**
 * A string setting, trimmed with trailing slashes dropped.
 *
 * @param config - The settings.
 * @param keys - The setting and its older aliases, in order.
 * @returns The first non-blank value, or `undefined`.
 */
function origin(config: Config, ...keys: string[]): string | undefined {
  for (const key of keys) {
    const raw = config?.[key];
    if (typeof raw !== "string") continue;
    const value = trim(raw).replace(/\/+$/, "");
    if (value !== "") return value;
  }
  return undefined;
}

/**
 * The Access App origin the settings name (`base_url`).
 *
 * @param config - The settings.
 * @returns The origin.
 */
export function accessBaseUrl(config: Config): string {
  return origin(config, "base_url", "access_base_url") ?? DEFAULT_BASE_URL;
}

/**
 * The Magento store origin the settings name (`store_url`).
 *
 * @param config - The settings.
 * @returns The origin.
 */
export function storeBaseUrl(config: Config): string {
  return origin(config, "store_url", "store_base_url") ?? DEFAULT_STORE_URL;
}

/**
 * A word setting, trimmed and lower-cased.
 *
 * @param config - The settings.
 * @param key - The setting.
 * @returns The value, or `""`.
 */
function word(config: Config, key: string): string {
  const raw = config?.[key];
  return typeof raw === "string" ? asciiLower(trim(raw)) : "";
}

/**
 * The access path the settings pick, with the older spellings.
 *
 * @param config - The settings.
 * @returns The path; `web` when unset or unknown.
 */
export function access(config: Config): Access {
  const value = word(config, "access");
  if (["zip", "magento", "m4b"].includes(value)) return "zip";
  if (["device", "app", "access", "api"].includes(value)) return "device";
  return "web";
}

/**
 * Whether the settings prefer the high bitrate for device streams.
 *
 * @param config - The settings.
 * @returns `false` only for `lo` or `low`.
 */
export function prefersHi(config: Config): boolean {
  const value = word(config, "bitrate");
  return value !== "lo" && value !== "low";
}

/**
 * Whether the settings import the Access App's free samples
 * (`import_samples`), apart from the titles the account owns.
 *
 * @param config - The settings.
 * @returns `true` only when the setting is on.
 */
export function importsSamples(config: Config): boolean {
  const raw = config?.["import_samples"];
  return raw === true || (typeof raw === "string" && asciiLower(trim(raw)) === "true");
}

/**
 * The ZIP edition the settings prefer.
 *
 * @param config - The settings.
 * @returns The preference; `auto` when unset or unknown.
 */
export function container(config: Config): Container {
  const value = word(config, "container");
  return value === "m4b" || value === "mp3" || value === "flac" ? value : "auto";
}

/**
 * Reads the credential blob the host holds for an account.
 *
 * @param bytes - The blob (JSON written by {@link login}, or by the Rust guest).
 * @returns The credentials.
 * @throws `unauthorized` when the blob is not credentials this plugin wrote.
 */
export function readAuth(bytes: Uint8Array): GraphicAudioAuth {
  let parsed: unknown;
  try {
    parsed = JSON.parse(UTF8_DECODE.decode(bytes));
  } catch (err) {
    throw new PluginError("unauthorized", `invalid credential blob: ${String(err)}`);
  }
  const o = asObject(parsed);
  const email = o?.["email"];
  if (o === undefined || typeof email !== "string") {
    throw new PluginError("unauthorized", "invalid GraphicAudio credentials: missing email");
  }
  const str = (key: string): string | undefined => {
    const value = o[key];
    return typeof value === "string" ? value : undefined;
  };
  const auth: GraphicAudioAuth = {
    token: str("token") ?? "",
    client_id: str("client_id") ?? "",
    email,
    marketplace: str("marketplace") ?? "us",
  };
  const label = str("label");
  if (label !== undefined) auth.label = label;
  const password = str("password");
  if (password !== undefined && password !== "") auth.password = password;
  return auth;
}

/**
 * Whether the credentials hold an Access App token.
 *
 * @param auth - The credentials.
 * @returns Whether the token is non-blank.
 */
export function hasDeviceToken(auth: GraphicAudioAuth): boolean {
  return trim(auth.token) !== "";
}

/**
 * The password a Magento path needs.
 *
 * @param auth - The credentials.
 * @param what - The path, for the error.
 * @returns The password.
 * @throws `unauthorized` when the account was connected without one kept.
 */
function magentoPassword(auth: GraphicAudioAuth, what: string): string {
  if (auth.password === undefined) {
    throw new PluginError(
      "unauthorized",
      `GraphicAudio ${what} needs the account password: reconnect the account in Accounts`,
    );
  }
  return auth.password;
}

/**
 * Signs in and hands the host the account and its credentials. A `device`
 * sign-in registers a device slot and keeps its token; the Magento paths
 * check the password against the store.
 *
 * @param config - The instance settings.
 * @param params - The host's sign-in request.
 * @returns The account (scanning on) and its credential blob.
 * @throws `unauthorized` without an email or password, or when the store
 *   refuses them.
 */
export async function login(config: Config, params: LoginParams): Promise<LoginResult> {
  const email = params.email === undefined ? "" : trim(params.email);
  if (email === "") throw new PluginError("unauthorized", "GraphicAudio login requires email");
  const password = params.password ?? "";
  if (password === "")
    throw new PluginError("unauthorized", "GraphicAudio login requires password");
  const market = trim(params.marketplace);
  const marketplace = market === "" ? "us" : asciiLower(market);
  const clientId = `bookclerk-${crypto.randomUUID()}`;
  let token = "";
  if (access(config) === "device") {
    token = await new AccessClient(accessBaseUrl(config)).login(email, password, clientId);
  } else {
    await new MagentoClient(storeBaseUrl(config)).login(email, password);
  }
  const auth: GraphicAudioAuth = { token, client_id: clientId, email, marketplace, password };
  if (params.label !== undefined) auth.label = params.label;
  return {
    account: {
      accountId: email,
      source: ID,
      marketplace,
      label: params.label ?? email,
      scanEnabled: true,
    },
    credentials: UTF8.encode(JSON.stringify(auth)),
  };
}

/**
 * Seconds of an Access App running time. The live API sends hours, minutes
 * and seconds (`4:29:11`); `10 hrs 30 mins`, `10:30` (hours and minutes)
 * and `630` (minutes) are read too.
 *
 * @param raw - The running time.
 * @returns The seconds, or `undefined` when unreadable or out of range. A
 *   seconds part that is not 0 to 59 counts as 0.
 */
export function runningTimeSeconds(raw: string): number | undefined {
  const lower = asciiLower(raw);
  const int = (s: string | undefined): number | undefined =>
    s !== undefined && /^[+-]?[0-9]{1,9}$/.test(s) ? Number(s) : undefined;
  const lastWord = (s: string): string | undefined => {
    const parts = trim(s).split(/\s+/u);
    return parts[parts.length - 1];
  };
  let minutes: number | undefined;
  let seconds = 0;
  const hrs = lower.indexOf("hr");
  if (hrs >= 0) {
    const hours = int(lastWord(lower.slice(0, hrs)));
    if (hours !== undefined) {
      minutes = hours * 60;
      const mins = lower.indexOf("min");
      const m = mins >= 0 ? int(lastWord(lower.slice(0, mins))) : undefined;
      if (m !== undefined) minutes += m;
    }
  } else if (lower.includes(":")) {
    const [h, m, s] = lower.split(":");
    const hh = int(trim(h ?? ""));
    const mm = int(trim(m ?? ""));
    if (hh !== undefined && mm !== undefined) minutes = hh * 60 + mm;
    const ss = trim(s ?? "");
    if (/^[0-5]?[0-9]$/.test(ss)) seconds = Number(ss);
  } else {
    minutes = int(trim(raw));
  }
  return minutes !== undefined && minutes >= 0 && minutes <= 0xffff_ffff
    ? minutes * 60 + seconds
    : undefined;
}

/**
 * Whole minutes of an Access App running time, as a scan row lists it.
 *
 * @param raw - The running time, in a form {@link runningTimeSeconds} reads.
 * @returns The minutes with the seconds dropped, or `undefined` when
 *   unreadable or out of range.
 */
export function runningTimeMinutes(raw: string): number | undefined {
  const seconds = runningTimeSeconds(raw);
  return seconds === undefined ? undefined : Math.floor(seconds / 60);
}

/**
 * A time as RFC 3339 UTC with a `Z`.
 *
 * @param at - The time.
 * @returns E.g. `2023-11-14T22:13:20Z`.
 */
function rfc3339(at: Date): string {
  return at.toISOString().replace(".000Z", "Z");
}

/**
 * An Access App date as RFC 3339 UTC: unix seconds, an RFC 3339 time, a
 * `YYYY-MM-DD` day or a `MM/DD/YYYY` day.
 *
 * @param raw - The date.
 * @returns The time, or `undefined`.
 */
export function gaDate(raw: string): string | undefined {
  const s = trim(raw);
  if (/^[+-]?[0-9]{1,18}$/.test(s)) {
    const secs = Number(s);
    if (secs >= 1_000_000_000 && secs < 4_000_000_000) return rfc3339(new Date(secs * 1000));
  }
  if (/^\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2}(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$/.test(s)) {
    const at = new Date(s.replace(" ", "T"));
    return Number.isNaN(at.getTime()) ? undefined : rfc3339(at);
  }
  const day = (y: number, m: number, d: number): string | undefined => {
    const at = new Date(Date.UTC(y, m - 1, d));
    return at.getUTCFullYear() === y && at.getUTCMonth() === m - 1 && at.getUTCDate() === d
      ? rfc3339(at)
      : undefined;
  };
  const iso = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(s);
  if (iso !== null) return day(Number(iso[1]), Number(iso[2]), Number(iso[3]));
  const us = /^(\d{1,2})\/(\d{1,2})\/(\d{4})$/.exec(s);
  if (us !== null) return day(Number(us[3]), Number(us[1]), Number(us[2]));
  return undefined;
}

/**
 * The fields every GraphicAudio scan row shares.
 *
 * @param accountId - The account.
 * @param productId - The product.
 * @param title - The title.
 * @param marketplace - The account's marketplace.
 * @returns The row.
 */
function baseRow(
  accountId: string,
  productId: string,
  title: string,
  marketplace: string,
): ScanBook {
  return {
    accountId,
    productId,
    title,
    marketplace,
    publisher: PUBLISHER,
    workKind: "book",
    expressionKind: "dramatisation",
    mediaKind: "audio",
    identifiers: [],
    credits: [],
    seriesEntries: [],
    abridgement: "unknown",
    genres: [],
    explicitness: "unknown",
    // Bought titles: the account keeps them and can always download them.
    entitlement: "purchase",
    access: "available",
  };
}

/**
 * One Access App product as a scan row.
 *
 * @param product - The product.
 * @param accountId - The account.
 * @param marketplace - Its marketplace.
 * @returns The row.
 */
export function productScanBook(
  product: Product,
  accountId: string,
  marketplace: string,
): ScanBook {
  const row = baseRow(accountId, product.id, displayTitle(product), marketplace);
  if (product.title !== undefined) row.subtitle = product.title;
  row.credits = creditsFromDisplay(product.author, "author");
  row.seriesEntries = seriesEntries(product.series, product.episode);
  row.genres = genreLabels(product.genre);
  const minutes =
    product.runningTime === undefined ? undefined : runningTimeMinutes(product.runningTime);
  if (minutes !== undefined) row.lengthMinutes = BigInt(minutes);
  const published = product.releaseDate === undefined ? undefined : gaDate(product.releaseDate);
  if (published !== undefined) row.publishedAt = published;
  const purchased = product.purchasedDate === undefined ? undefined : gaDate(product.purchasedDate);
  if (purchased !== undefined) row.purchasedAt = purchased;
  // A sample (imported only with `import_samples`) is given away, not bought.
  if (isSample(product)) row.entitlement = "free";
  return row;
}

/**
 * One Browser Player title as a scan row.
 *
 * @param item - The title.
 * @param accountId - The account.
 * @param marketplace - Its marketplace.
 * @returns The row; a blank title becomes `GraphicAudio <id>`.
 */
export function libraryScanBook(
  item: LibraryItem,
  accountId: string,
  marketplace: string,
): ScanBook {
  const title = item.title !== undefined && trim(item.title) !== "" ? item.title : undefined;
  const row = baseRow(
    accountId,
    item.productId,
    title ?? `GraphicAudio ${item.productId}`,
    marketplace,
  );
  if (item.coverUrl !== undefined) row.coverUrl = item.coverUrl;
  return row;
}

/**
 * The whole library of an account as scan rows: the Access App's products
 * with `device` access (or with a token and no password kept), else the
 * Browser Player library.
 *
 * @param config - The instance settings.
 * @param auth - The account's credentials.
 * @param params - The host's scan request.
 * @returns The rows.
 * @throws `unauthorized` when the store refuses the account.
 */
async function accountBooks(
  config: Config,
  auth: GraphicAudioAuth,
  params: ScanParams,
): Promise<ScanBook[]> {
  const viaDevice =
    hasDeviceToken(auth) && (access(config) === "device" || auth.password === undefined);
  if (viaDevice) {
    const products = await new AccessClient(accessBaseUrl(config), auth.token).products();
    return products
      .filter((p) => importsSamples(config) || !isSample(p))
      .map((p) => productScanBook(p, params.accountId, auth.marketplace));
  }
  const store = new MagentoClient(storeBaseUrl(config));
  await store.login(auth.email, magentoPassword(auth, "library scan"));
  return (await store.listLibrary()).map((item) =>
    libraryScanBook(item, params.accountId, auth.marketplace),
  );
}

/**
 * One reply of a library scan. GraphicAudio has no delta API, so every pass
 * reads the whole library; with `SCAN_STATE`, only new or changed titles
 * (and the ids that went) reach the host.
 *
 * @param config - The instance settings.
 * @param params - The host's scan request.
 * @param scanState - The `SCAN_STATE` database, when granted.
 * @returns The page.
 * @throws `unauthorized` when the host sent no credentials for the account.
 */
export async function scan(
  config: Config,
  params: ScanParams,
  scanState: DatabaseBinding | undefined,
): Promise<ScanPage> {
  if (params.accountId === "" || params.credential.accountId !== params.accountId) {
    throw new PluginError(
      "unauthorized",
      `no credentials for account \`${params.accountId}\` from host; run login first`,
    );
  }
  const auth = readAuth(params.credential.credentials);
  const delta = await ScanDelta.open(scanState, params);
  return scanPage(params, async (storeCursor) => {
    const books = await accountBooks(config, auth, params);
    const filtered = await delta.page(storeCursor, books, true);
    return {
      books: filtered.books,
      removed: filtered.removed,
      next: "",
      syncToken: filtered.syncToken,
      complete: filtered.complete,
      storePages: 1,
    };
  });
}

/**
 * Whether a URL's path ends `.m4b` (any case).
 *
 * @param url - The URL.
 * @returns Whether it names an M4B.
 */
function isM4b(url: string): boolean {
  return asciiLower(url.split(/[?#]/)[0] ?? "").endsWith(".m4b");
}

/**
 * The reply for one audio stream: an M4B as the whole book, anything else
 * as its one part.
 *
 * @param params - The host's fetch request.
 * @param url - The stream.
 * @param init - Its request options.
 * @returns The reply.
 */
function streamReply(params: FetchTitleParams, url: string, init: RequestInit): StreamedFetch {
  const key = isM4b(url) ? "whole" : "part-0001";
  const file: FetchedFile = {
    key,
    role: isM4b(url) ? "whole" : "part",
    ...resumableBody(params, key, url, init),
  };
  return { mediaKind: "audio", files: [file], chapters: [], chapterKind: "unknown" };
}

/**
 * The title a product goes by in My Downloadable Products: the Access App's
 * name for it when the account has a token, else the Browser Player's.
 *
 * @param config - The settings.
 * @param auth - The credentials.
 * @param store - A signed-in store session.
 * @param productId - The product.
 * @returns The title, or `undefined`.
 * @throws `rate_limited` when a store asks to slow down.
 */
async function zipTitle(
  config: Config,
  auth: GraphicAudioAuth,
  store: MagentoClient,
  productId: string,
): Promise<string | undefined> {
  if (hasDeviceToken(auth)) {
    try {
      const products = await new AccessClient(accessBaseUrl(config), auth.token).products();
      const product = products.find((p) => p.id === productId);
      if (product !== undefined) return displayTitle(product);
    } catch (err) {
      if (err instanceof PluginError && err.code === "rate_limited") throw err;
    }
  }
  const item = (await store.listLibrary()).find((i) => i.productId === productId);
  const title = item?.title === undefined ? "" : trim(item.title);
  return title === "" ? undefined : title;
}

/**
 * The files of one title, streamed from the store when the host reads them.
 *
 * - `web`: the Browser Player stream, with the session's cookies.
 * - `zip`: the best My Downloadable Products ZIP for the title (one of its
 *   download attempts is spent), as an archive the host expands.
 * - `device`: the Access App's Hi or Lo stream.
 *
 * @param config - The fetch request's settings.
 * @param params - The host's fetch request.
 * @returns The reply.
 * @throws `unauthorized` without credentials or a kept password;
 *   `not_found` when the store has nothing to download; what the store
 *   calls throw.
 */
export async function fetchTitle(config: Config, params: FetchTitleParams): Promise<StreamedFetch> {
  if (params.credentials === undefined) {
    throw new PluginError("unauthorized", "fetch_title requires host credentials");
  }
  const auth = readAuth(params.credentials);
  const productId = params.titleId;
  const mode = access(config);
  if (mode === "device") {
    const client = new AccessClient(accessBaseUrl(config), auth.token);
    const url = urlForQuality(await client.links(productId), prefersHi(config));
    if (url === undefined) {
      throw new PluginError("not_found", `no Lo/Hi download URL for product ${productId}`);
    }
    return streamReply(params, url, { headers: { "user-agent": USER_AGENT_VALUE } });
  }
  const store = new MagentoClient(storeBaseUrl(config));
  await store.login(auth.email, magentoPassword(auth, `access=${mode}`));
  if (mode === "web") {
    const url = await store.playerAudioUrl(productId);
    return streamReply(params, url, store.mediaInit(url));
  }
  const title = await zipTitle(config, auth, store, productId);
  if (title === undefined) {
    throw new PluginError("not_found", `no title to match a Magento ZIP for product ${productId}`);
  }
  const row = selectDownloadable(await store.listDownloadable(), title, container(config));
  if (row === undefined) {
    throw new PluginError("not_found", `no Magento ZIP download with attempts left for “${title}”`);
  }
  const url = await store.resolveDownloadUrl(row.downloadUrl);
  return {
    mediaKind: "audio",
    files: [
      {
        key: "archive",
        role: "archive",
        ...resumableBody(params, "archive", url, store.mediaInit(url)),
      },
    ],
    chapters: [],
    chapterKind: "unknown",
  };
}
