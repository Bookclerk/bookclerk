/**
 * HTTP client for Libro.fm's unofficial mobile API.
 *
 * Endpoints and headers follow community clients
 * ([jedwards1230/libro-client](https://github.com/jedwards1230/libro-client),
 * [burntcookie90/librofm-downloader](https://github.com/burntcookie90/librofm-downloader),
 * [bfordham/librofm](https://codeberg.org/bfordham/librofm)) and the notes in
 * audiobookshelf [#2112](https://github.com/advplyr/audiobookshelf/issues/2112).
 *
 * Keep the constants below in sync with the Android app via
 * `scripts/librofm-apk-probe/` (CI workflow `librofm-apk-probe.yml`). The
 * absolute `/api/vN/…` paths are the last prefix extracted from the Play
 * Store APK, not a lock: when Libro.fm ships `v13`, the probe reports drift
 * and its fix pull request rewrites these constants.
 */

import { PluginError } from "@bookclerk/plugin-sdk/workerd";

import { asObject, integerText, parseJson, trim, type JsonObject } from "./parse.ts";

/** Default API origin. */
export const DEFAULT_BASE_URL = "https://libro.fm";

/** OAuth password-grant path. */
export const OAUTH_TOKEN_PATH = "/oauth/token";

/** Paginated library listing (`/api/vN/library` from the Android app prefix). */
export const LIBRARY_PATH = "/api/v12/library";

/**
 * Download manifest (`parts` and chapter `tracks`). The app sends `isbn`,
 * `client_version` and an optional `format` (`m4b`; omitted for ZIP).
 */
export const DOWNLOAD_MANIFEST_PATH = "/api/v12/download-manifest";

/**
 * One title's personal metadata (`user_metadata`: finished, hidden, the
 * listening position as a track and seconds into it).
 */
export const USER_METADATA_PATH = "/api/v12/users/metadata/by_isbn/{isbn}";

/**
 * The app's write-back of personal metadata: a list of titles, each with
 * its hidden flag, finished mark (`"true"`, `"false"` or `null` for no
 * change) and position. Libro.fm answers with the ISBNs it took.
 */
export const SYNC_LIBRARY_PATH = "/api/v12/library/sync_library";

/** Packaged single-file M4B, when Libro.fm offers one. */
export const PACKAGED_M4B_PATH = "/api/v12/audiobooks/{isbn}/packaged_m4b";

/** Android app version header (`X-LibroFm-AppVer`). */
export const APP_VER = "7.37.4";

/** User agent of the official Android HTTP stack. */
export const USER_AGENT_VALUE = "okhttp/4.12.0";

/**
 * Optional OAuth `client_id`. Current community tools omit it and post JSON;
 * set one here if Libro.fm starts requiring it again.
 */
export const CLIENT_ID = "";

/**
 * The API origin a settings document names: `base_url` trimmed, without
 * trailing slashes, or Libro.fm's own.
 *
 * @param config - The settings, if any.
 * @returns The origin.
 */
export function baseUrl(config: Readonly<Record<string, unknown>> | undefined): string {
  const raw = config?.["base_url"];
  const url = typeof raw === "string" ? trim(raw).replace(/\/+$/, "") : "";
  return url === "" ? DEFAULT_BASE_URL : url;
}

/**
 * The error the host reads as "slow down" for a `429`, with the store's
 * `Retry-After` seconds when it sent them.
 *
 * @param response - The answer.
 * @returns The error, or `undefined` for any other status.
 */
export function rateLimited(response: Response): PluginError | undefined {
  if (response.status !== 429) return undefined;
  const header = trim(response.headers.get("retry-after") ?? "");
  const seconds = /^[0-9]{1,9}$/.test(header) ? Number(header) : undefined;
  return new PluginError(
    "rate_limited",
    "Libro.fm asked to slow down",
    seconds === undefined ? undefined : { retryAfterMs: seconds * 1000 },
  );
}

/**
 * Whether `url` is on `libro.fm` or a subdomain, so it may carry the
 * account's token.
 *
 * @param url - Any URL.
 * @returns True for an `https` (or `http`) URL on Libro.fm.
 */
export function isLibroHost(url: string): boolean {
  let host: string;
  try {
    const parsed = new URL(url);
    if (parsed.protocol !== "https:" && parsed.protocol !== "http:") return false;
    host = parsed.hostname.toLowerCase();
  } catch {
    return false;
  }
  return host === "libro.fm" || host.endsWith(".libro.fm");
}

/** What `oauth/token` answers. */
export interface TokenResponse {
  /** Bearer token. */
  accessToken: string;
  /** Token type (`Bearer` when omitted). */
  tokenType: string;
  /** Unix seconds the token was issued, when sent. */
  createdAt?: number;
  /** Seconds it lives, when sent. */
  expiresIn?: number;
}

/** One title of the account's library, as the library page lists it. */
export interface LibraryBook {
  /** The raw row, read by the scan mapping. */
  readonly row: JsonObject;
  /** ISBN (sent as a string or a number). */
  readonly isbn: string;
  /** Title. */
  readonly title: string;
}

/** One page of the account's library. */
export interface LibraryPage {
  /** Total pages, as Libro.fm counts them. */
  totalPages: number;
  /** The titles on this page, in order. */
  audiobooks: LibraryBook[];
}

/** One download part of a manifest. */
export interface DownloadPart {
  /** Where the part is. */
  url: string;
  /** Its size in bytes, when sent. */
  sizeBytes?: number;
}

/** One chapter track of a manifest. */
export interface ManifestTrack {
  /** Track number, when sent. */
  number?: number;
  /** Track length in milliseconds (0 when unknown). */
  durationMs: number;
  /** Chapter title, when sent. */
  chapterTitle?: string;
}

/** A download manifest: the parts to fetch and the chapter tracks. */
export interface DownloadManifest {
  /** Parts, in order. */
  parts: DownloadPart[];
  /** Tracks, in order. */
  tracks: ManifestTrack[];
}

/** Which packaging a download manifest is asked for. */
export type ManifestFormat = "m4b" | "zip";

/**
 * A non-negative whole number field.
 *
 * @param object - The object.
 * @param key - The field.
 * @returns The number, or `undefined` when absent or not one.
 */
function count(object: JsonObject, key: string): number | undefined {
  const value = object[key];
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
}

/**
 * An ISBN Libro.fm sends as a string or an integer.
 *
 * @param value - The field.
 * @returns Its text, or `undefined` for another type.
 */
export function isbnText(value: unknown): string | undefined {
  return typeof value === "string" ? value : integerText(value);
}

/**
 * Reads a download manifest.
 *
 * @param value - The parsed answer.
 * @returns The manifest.
 * @throws `unavailable` when it is not the documented shape.
 */
export function readManifest(value: unknown): DownloadManifest {
  const o = asObject(value);
  if (o === undefined) throw new PluginError("unavailable", "download-manifest is not an object");
  const list = (key: string): unknown[] => {
    const field = o[key];
    if (field === undefined || field === null) return [];
    if (!Array.isArray(field)) throw new PluginError("unavailable", `${key} is not a list`);
    return field;
  };
  const parts = list("parts").map((item): DownloadPart => {
    const part = asObject(item);
    const url = part?.["url"];
    if (part === undefined || typeof url !== "string") {
      throw new PluginError("unavailable", "download part without a url");
    }
    const size = count(part, "size_bytes");
    return size === undefined ? { url } : { url, sizeBytes: size };
  });
  const tracks = list("tracks").map((item): ManifestTrack => {
    const track = asObject(item) ?? {};
    const ms = count(track, "length_msec");
    const secs = count(track, "length_sec");
    const out: ManifestTrack = { durationMs: ms ?? (secs === undefined ? 0 : secs * 1000) };
    const number = count(track, "number");
    if (number !== undefined) out.number = number;
    const title = track["chapter_title"];
    if (typeof title === "string") out.chapterTitle = title;
    return out;
  });
  return { parts, tracks };
}

/** An authenticated Libro.fm client for the signed-in API. */
export class LibroClient {
  /** API origin without a trailing slash. */
  readonly baseUrl: string;
  /** Bearer token, once signed in. */
  token: string | undefined;

  /**
   * @param baseUrl - API origin.
   * @param token - Bearer token, when already signed in.
   */
  constructor(baseUrl: string, token?: string) {
    this.baseUrl = baseUrl.replace(/\/+$/, "");
    this.token = token;
  }

  /**
   * The Android app's headers.
   *
   * @param withAuth - Whether to send the bearer token.
   * @returns The headers.
   * @throws `unauthorized` when the token is asked for and there is none.
   */
  headers(withAuth: boolean): Record<string, string> {
    const headers: Record<string, string> = {
      "content-type": "application/json",
      accept: "application/json",
      "user-agent": USER_AGENT_VALUE,
      "x-librofm-appver": APP_VER,
      // As the Android AuthInterceptor sends them.
      "x-librofm-device": "bookclerk",
      "x-librofm-osver": "Android 34",
    };
    if (withAuth) {
      if (this.token === undefined) throw new PluginError("unauthorized", "not logged in");
      headers["authorization"] = `Bearer ${this.token}`;
    }
    return headers;
  }

  /**
   * One signed-in GET, answered as JSON.
   *
   * @param path - Path and query on the origin.
   * @param what - What is asked for, for errors.
   * @returns The parsed body.
   * @throws `rate_limited` for a 429; `unauthorized` for a 401; `unavailable`
   *   for another failure or a body naming an error.
   */
  async #getJson(path: string, what: string): Promise<unknown> {
    const response = await fetch(`${this.baseUrl}${path}`, { headers: this.headers(true) });
    const limited = rateLimited(response);
    if (limited) throw limited;
    if (response.status === 401) {
      await response.body?.cancel().catch(() => undefined);
      throw new PluginError("unauthorized", `${what}: HTTP 401`);
    }
    const body = await response.text();
    if (!response.ok) {
      throw new PluginError("unavailable", `${what}: HTTP ${response.status}: ${body}`);
    }
    const parsed = parseJson(body, what);
    const o = asObject(parsed);
    const error = o?.["error"] ?? o?.["message"];
    if (typeof error === "string" && error !== "") {
      throw new PluginError("unavailable", `${what}: ${error}`);
    }
    return parsed;
  }

  /**
   * Signs in with the password grant and keeps the token.
   *
   * @param email - Account email.
   * @param password - Account password.
   * @returns The token.
   * @throws `unauthorized` when Libro.fm refuses or answers without a token.
   */
  async login(email: string, password: string): Promise<TokenResponse> {
    const body: Record<string, string> = { grant_type: "password", username: email, password };
    if (CLIENT_ID !== "") body["client_id"] = CLIENT_ID;
    const response = await fetch(`${this.baseUrl}${OAUTH_TOKEN_PATH}`, {
      method: "POST",
      headers: this.headers(false),
      body: JSON.stringify(body),
    });
    const limited = rateLimited(response);
    if (limited) throw limited;
    const text = await response.text();
    if (!response.ok) {
      throw new PluginError("unauthorized", `oauth/token failed (${response.status}): ${text}`);
    }
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      throw new PluginError("unauthorized", "oauth/token answer is not JSON");
    }
    const o = asObject(parsed) ?? {};
    const token = o["access_token"];
    if (typeof token !== "string" || token === "") {
      throw new PluginError("unauthorized", "oauth/token returned empty access_token");
    }
    const error = o["error"];
    if (typeof error === "string") throw new PluginError("unauthorized", error);
    const type = o["token_type"];
    const out: TokenResponse = {
      accessToken: token,
      tokenType: typeof type === "string" ? type : "Bearer",
    };
    const created = o["created_at"];
    if (typeof created === "number" && Number.isSafeInteger(created)) out.createdAt = created;
    const expires = o["expires_in"];
    if (typeof expires === "number" && Number.isSafeInteger(expires)) out.expiresIn = expires;
    this.token = token;
    return out;
  }

  /**
   * One page of the account's library.
   *
   * @param page - Page number, from 1.
   * @returns The page.
   * @throws As {@link LibroClient.#getJson}; `unavailable` for a page that is
   *   not the documented shape.
   */
  async libraryPage(page: number): Promise<LibraryPage> {
    const value = await this.#getJson(`${LIBRARY_PATH}?page=${page}`, "library");
    const o = asObject(value);
    if (o === undefined) throw new PluginError("unavailable", "library page is not an object");
    const list = o["audiobooks"] ?? [];
    if (!Array.isArray(list)) throw new PluginError("unavailable", "audiobooks is not a list");
    const audiobooks = list.map((item): LibraryBook => {
      const row = asObject(item);
      const isbn = row === undefined ? undefined : isbnText(row["isbn"]);
      const title = row?.["title"];
      if (row === undefined || isbn === undefined || typeof title !== "string") {
        throw new PluginError("unavailable", "library title without an isbn or title");
      }
      return { row, isbn, title };
    });
    return { totalPages: count(o, "total_pages") ?? 0, audiobooks };
  }

  /**
   * A title's download manifest.
   *
   * @param isbn - The title.
   * @param format - `m4b` asks for one M4B part; `zip` (no `format`) for MP3 ZIPs.
   * @returns The manifest.
   * @throws As {@link LibroClient.#getJson}.
   */
  async downloadManifest(isbn: string, format: ManifestFormat): Promise<DownloadManifest> {
    const query = new URLSearchParams({ isbn, client_version: APP_VER });
    if (format === "m4b") query.set("format", "m4b");
    return readManifest(
      await this.#getJson(`${DOWNLOAD_MANIFEST_PATH}?${query}`, "download-manifest"),
    );
  }

  /**
   * One title's personal metadata.
   *
   * @param isbn - The title.
   * @returns The parsed body, or `undefined` when Libro.fm answers 404 (a
   *   title the account does not have).
   * @throws `rate_limited` for a 429; `unauthorized` for a 401; `unavailable`
   *   for another failure or a body that is not JSON.
   */
  async userMetadata(isbn: string): Promise<unknown> {
    const path = USER_METADATA_PATH.replace("{isbn}", encodeURIComponent(isbn));
    const response = await fetch(`${this.baseUrl}${path}`, { headers: this.headers(true) });
    return this.#answer(response, "user metadata", true);
  }

  /**
   * Sends personal metadata for several titles at once.
   *
   * @param audiobooks - The rows, as the app sends them.
   * @returns The parsed answer.
   * @throws `rate_limited` for a 429; `unauthorized` for a 401; `unavailable`
   *   for another failure or a body that is not JSON.
   */
  async syncLibrary(audiobooks: readonly JsonObject[]): Promise<unknown> {
    const response = await fetch(`${this.baseUrl}${SYNC_LIBRARY_PATH}`, {
      method: "POST",
      headers: this.headers(true),
      body: JSON.stringify({ audiobooks, ebooks: [] }),
    });
    return this.#answer(response, "sync_library", false);
  }

  /**
   * Reads an answer to a personal-state call.
   *
   * @param response - The answer.
   * @param what - The call, for errors.
   * @param missingIsNone - Whether a 404 means "no such title".
   * @returns The parsed body, or `undefined` for a 404 when that means none.
   * @throws As {@link LibroClient.userMetadata}.
   */
  async #answer(response: Response, what: string, missingIsNone: boolean): Promise<unknown> {
    const limited = rateLimited(response);
    if (limited) throw limited;
    // These two answer without their bodies, so a body that breaks off
    // cannot turn them into another error.
    if (response.status === 401 || (response.status === 404 && missingIsNone)) {
      await response.body?.cancel().catch(() => undefined);
      if (response.status === 401) {
        throw new PluginError("unauthorized", `${what}: Libro.fm refused the account's token`);
      }
      return undefined;
    }
    const body = await response.text();
    if (!response.ok) {
      throw new PluginError("unavailable", `${what}: HTTP ${response.status}: ${body}`);
    }
    return parseJson(body, what);
  }

  /**
   * A title's packaged M4B link, when Libro.fm offers one.
   *
   * @param isbn - The title.
   * @returns The link, or `undefined` on a 4xx or an empty answer.
   * @throws `rate_limited` for a 429; `unavailable` for a server failure or
   *   an answer that is not JSON.
   */
  async packagedM4b(isbn: string): Promise<string | undefined> {
    const path = PACKAGED_M4B_PATH.replace("{isbn}", encodeURIComponent(isbn));
    const response = await fetch(`${this.baseUrl}${path}`, { headers: this.headers(true) });
    const limited = rateLimited(response);
    if (limited) throw limited;
    const text = await response.text();
    if (response.status >= 400 && response.status < 500) return undefined;
    if (!response.ok) {
      throw new PluginError("unavailable", `packaged_m4b failed (${response.status}): ${text}`);
    }
    if (trim(text) === "" || trim(text) === "{}") return undefined;
    const url = asObject(parseJson(text, "packaged_m4b"))?.["m4b_url"];
    return typeof url === "string" && url !== "" ? url : undefined;
  }
}
