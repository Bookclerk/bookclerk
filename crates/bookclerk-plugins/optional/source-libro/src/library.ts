/**
 * The signed-in side of Libro.fm: sign-in, library scans (with hash deltas
 * when the `SCAN_STATE` database is granted) and streamed title downloads.
 */

import {
  PluginError,
  ScanDelta,
  abridgementFromFlag,
  creditsFromNames,
  identifier,
  resumableBody,
  scanPage,
  seriesEntries,
  type DatabaseBinding,
  type FetchTitleParams,
  type FetchedFile,
  type GenreLabel,
  type LoginParams,
  type LoginResult,
  type ScanBook,
  type ScanPage,
  type ScanParams,
  type StreamedFetch,
} from "@bookclerk/plugin-sdk/workerd";

import {
  LibroClient,
  isLibroHost,
  type DownloadManifest,
  type DownloadPart,
  type LibraryBook,
  type ManifestTrack,
} from "./client.ts";
import {
  absoluteUrl,
  asObject,
  integerText,
  pointer,
  text,
  trim,
  type JsonObject,
} from "./parse.ts";

/** The plugin's id, which every account it signs in names. */
export const ID = "libro";

/** The credentials the host keeps for a Libro.fm account, as JSON. */
export interface LibroAuth {
  /** Bearer token. */
  access_token: string;
  /** Token type (`Bearer`). */
  token_type: string;
  /** When the token expires (RFC 3339), when known. */
  expires_at?: string;
  /** The account's email, its id when Libro.fm sends no user id. */
  email: string;
  /** Libro.fm's user id, when known. */
  user_id?: string;
  /** Marketplace (`us`). */
  marketplace: string;
  /** The person's label for the account. */
  label?: string;
}

/** Encodes credential JSON for the host. */
const UTF8 = new TextEncoder();

/** Decodes credential bytes from the host. */
const UTF8_DECODE = new TextDecoder("utf-8", { fatal: true });

/**
 * Reads the credential blob the host holds for an account.
 *
 * @param bytes - The blob (JSON written by {@link login}, or by the Rust guest).
 * @returns The credentials.
 * @throws `unauthorized` when the blob is not credentials this plugin wrote.
 */
export function readAuth(bytes: Uint8Array): LibroAuth {
  let parsed: unknown;
  try {
    parsed = JSON.parse(UTF8_DECODE.decode(bytes));
  } catch (err) {
    throw new PluginError("unauthorized", `invalid credential blob: ${String(err)}`);
  }
  const o = asObject(parsed);
  const token = o?.["access_token"];
  const email = o?.["email"];
  if (o === undefined || typeof token !== "string" || typeof email !== "string") {
    throw new PluginError(
      "unauthorized",
      "invalid Libro credentials: missing access_token or email",
    );
  }
  const str = (key: string): string | undefined => {
    const value = o[key];
    return typeof value === "string" ? value : undefined;
  };
  const auth: LibroAuth = {
    access_token: token,
    token_type: str("token_type") ?? "Bearer",
    email,
    marketplace: str("marketplace") ?? "us",
  };
  const expires = str("expires_at");
  if (expires !== undefined) auth.expires_at = expires;
  const user = str("user_id");
  if (user !== undefined) auth.user_id = user;
  const label = str("label");
  if (label !== undefined) auth.label = label;
  return auth;
}

/**
 * A time as RFC 3339 UTC with a `Z` and fractional seconds only when present.
 *
 * @param at - The time.
 * @returns E.g. `2005-10-03T00:00:00Z`.
 */
function rfc3339(at: Date): string {
  return at.toISOString().replace(".000Z", "Z");
}

/**
 * Signs in with email and password and hands the host the account and its
 * credentials.
 *
 * @param base - The API origin.
 * @param params - The host's sign-in request.
 * @returns The account (scanning on) and its credential blob.
 * @throws `unauthorized` without an email or password, or when Libro.fm refuses them.
 */
export async function login(base: string, params: LoginParams): Promise<LoginResult> {
  const email = params.email === undefined ? "" : trim(params.email);
  if (email === "") throw new PluginError("unauthorized", "Libro.fm login requires email");
  const password = params.password ?? "";
  if (password === "") throw new PluginError("unauthorized", "Libro.fm login requires password");
  const token = await new LibroClient(base).login(email, password);
  const market = trim(params.marketplace);
  const marketplace = market === "" ? "us" : market.replace(/[A-Z]/g, (c) => c.toLowerCase());
  const auth: LibroAuth = {
    access_token: token.accessToken,
    token_type: token.tokenType,
    email,
    marketplace,
  };
  if (token.expiresIn !== undefined) {
    const issued = token.createdAt === undefined ? Date.now() : token.createdAt * 1000;
    const at = new Date(issued + token.expiresIn * 1000);
    if (!Number.isNaN(at.getTime())) auth.expires_at = rfc3339(at);
  }
  if (params.label !== undefined) auth.label = params.label;
  return {
    account: {
      accountId: auth.user_id ?? auth.email,
      source: ID,
      marketplace,
      label: params.label ?? email,
      scanEnabled: true,
    },
    credentials: UTF8.encode(JSON.stringify(auth)),
  };
}

/**
 * The store page a scan cursor names: `""` for the first, else a page
 * number from 2 that this plugin wrote.
 *
 * @param cursor - The store cursor.
 * @returns The page number.
 * @throws `invalid_cursor` for anything else.
 */
export function storePage(cursor: string): number {
  if (cursor === "") return 1;
  const page = /^[1-9][0-9]{0,9}$/.test(cursor) ? Number(cursor) : 0;
  if (page < 2 || page > 0xffff_ffff) {
    throw new PluginError("invalid_cursor", "not a store page this plugin wrote");
  }
  return page;
}

/**
 * A Libro.fm date as RFC 3339 UTC: a full timestamp (normalized to UTC), or
 * a `YYYY-MM-DD` day at midnight.
 *
 * @param raw - The date as Libro.fm sends it.
 * @returns The timestamp, or `undefined` when it is neither form.
 */
export function libroDate(raw: string): string | undefined {
  const day = /^(\d{4})-(\d{2})-(\d{2})$/.exec(raw);
  if (day) {
    const [, y, m, d] = day;
    const at = new Date(Date.UTC(Number(y), Number(m) - 1, Number(d)));
    // A day that does not exist (2023-02-30) rolls over; refuse it.
    if (at.getUTCDate() !== Number(d) || at.getUTCMonth() !== Number(m) - 1) return undefined;
    return rfc3339(at);
  }
  if (!/^\d{4}-\d{2}-\d{2}[Tt]\d{2}:\d{2}:\d{2}(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$/.test(raw)) {
    return undefined;
  }
  const at = new Date(raw);
  return Number.isNaN(at.getTime()) ? undefined : rfc3339(at);
}

/**
 * The strings of a list field, kept when they are strings.
 *
 * @param value - The field.
 * @returns The strings, in order.
 */
function strings(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((v): v is string => typeof v === "string") : [];
}

/**
 * The authors a library row lists: one string, strings, or `{name}` objects.
 *
 * @param value - The `authors` field.
 * @returns The names, in order.
 */
function authorNames(value: unknown): string[] {
  if (typeof value === "string") return [value];
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    if (typeof item === "string") return [item];
    const name = asObject(item)?.["name"];
    return typeof name === "string" ? [name] : [];
  });
}

/**
 * Genre names as one-piece genre labels (Libro.fm's genres are flat).
 *
 * @param value - The `genres` field: `{name}` objects.
 * @returns A label per non-blank name.
 */
function flatGenres(value: unknown): GenreLabel[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    const name = text(asObject(item)?.["name"]);
    return name === undefined ? [] : [{ path: [{ name }] }];
  });
}

/**
 * One library title as the scan row the host stores.
 *
 * @param book - The title.
 * @param accountId - The account that holds it.
 * @param marketplace - The account's marketplace.
 * @returns The row.
 */
export function scanBook(book: LibraryBook, accountId: string, marketplace: string): ScanBook {
  const row = book.row;
  const info: JsonObject = asObject(row["audiobook_info"]) ?? {};
  const isbnId = identifier("isbn", book.isbn);
  const seriesNum = row["series_num"];
  const position =
    integerText(seriesNum) ??
    (typeof seriesNum === "number" && Number.isFinite(seriesNum) ? String(seriesNum) : undefined) ??
    (typeof seriesNum === "string" && seriesNum !== "" ? seriesNum : undefined);
  const series = row["series"];
  const abridged = row["abridged"];
  const out: ScanBook = {
    accountId,
    productId: book.isbn,
    title: book.title,
    marketplace,
    workKind: "book",
    expressionKind: "narration",
    mediaKind: "audio",
    identifiers: isbnId === undefined ? [] : [isbnId],
    credits: [
      ...creditsFromNames(authorNames(row["authors"]), "author"),
      ...creditsFromNames(strings(info["narrators"]), "narrator"),
    ],
    seriesEntries: seriesEntries(typeof series === "string" ? series : undefined, position),
    abridgement: abridgementFromFlag(typeof abridged === "boolean" ? abridged : undefined),
    genres: flatGenres(row["genres"]),
    explicitness: "unknown",
    // Bought titles: the account keeps them and can always download them.
    entitlement: "purchase",
    access: "available",
  };
  const publisher = row["publisher"];
  if (typeof publisher === "string") out.publisher = publisher;
  const subtitle = row["subtitle"];
  if (typeof subtitle === "string") out.subtitle = subtitle;
  const duration = info["duration"];
  if (typeof duration === "number" && Number.isSafeInteger(duration) && duration >= 0) {
    out.lengthMinutes = BigInt(Math.floor(duration / 60));
  }
  const published = row["publication_date"];
  const publishedAt = typeof published === "string" ? libroDate(published) : undefined;
  if (publishedAt !== undefined) out.publishedAt = publishedAt;
  const added = pointer(row, "user_metadata", "added_at");
  const purchasedAt = typeof added === "string" ? libroDate(added) : undefined;
  if (purchasedAt !== undefined) out.purchasedAt = purchasedAt;
  const cover = text(row["cover_url"]);
  if (cover !== undefined) out.coverUrl = absoluteUrl(cover);
  return out;
}

/**
 * One page of the account's library as scan rows (hidden titles left out).
 *
 * @param client - A signed-in client.
 * @param accountId - The account.
 * @param marketplace - Its marketplace.
 * @param page - Page number, from 1.
 * @returns The rows and the next page number, when there is one.
 */
export async function accountPage(
  client: LibroClient,
  accountId: string,
  marketplace: string,
  page: number,
): Promise<{ books: ScanBook[]; next?: number }> {
  const listed = await client.libraryPage(page);
  const books = listed.audiobooks
    .filter((book) => pointer(book.row, "user_metadata", "hidden") !== true)
    .map((book) => scanBook(book, accountId, marketplace));
  const total = Math.max(1, listed.totalPages);
  return page < total && listed.audiobooks.length > 0 ? { books, next: page + 1 } : { books };
}

/**
 * One reply of a library scan. Libro.fm has no delta API, so every pass
 * reads the whole library; with `SCAN_STATE`, only new or changed titles
 * (and the ids that went) reach the host.
 *
 * @param base - The API origin.
 * @param params - The host's scan request.
 * @param scanState - The `SCAN_STATE` database, when granted.
 * @returns The page.
 * @throws `unauthorized` when the host sent no credentials for the account.
 */
export async function scan(
  base: string,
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
  const client = new LibroClient(base, auth.access_token);
  return scanPage(params, async (storeCursor) => {
    const page = storePage(storeCursor);
    const { books, next } = await accountPage(client, params.accountId, auth.marketplace, page);
    const nextCursor = next === undefined ? "" : String(next);
    const filtered = await delta.page(storeCursor, books, nextCursor === "");
    return {
      books: filtered.books,
      removed: filtered.removed,
      next: nextCursor,
      syncToken: filtered.syncToken,
      complete: filtered.complete,
    };
  });
}

/** Which packaging a download prefers (the `container` setting). */
export type Container = "m4b" | "zip";

/**
 * The packaging a settings document asks for.
 *
 * @param config - The settings, if any.
 * @returns `zip` for `zip`, `mp3` or `parts`; `m4b` otherwise.
 */
export function container(config: Readonly<Record<string, unknown>> | undefined): Container {
  const raw = config?.["container"];
  const value = typeof raw === "string" ? trim(raw).toLowerCase() : "";
  return value === "zip" || value === "mp3" || value === "parts" ? "zip" : "m4b";
}

/**
 * The path of a URL, lower case, without its query or fragment.
 *
 * @param url - The URL.
 * @returns The path part.
 */
function lowerPath(url: string): string {
  return (url.split(/[?#]/)[0] ?? "").toLowerCase();
}

/**
 * Chapter markers from a manifest's tracks: each track's title (or
 * `Chapter n`) at the sum of the lengths before it.
 *
 * @param tracks - The tracks, in order.
 * @returns The markers.
 */
export function chaptersFromTracks(tracks: ManifestTrack[]): { title: string; startMs: number }[] {
  let offset = 0;
  return tracks.map((track, idx) => {
    const title =
      track.chapterTitle !== undefined && track.chapterTitle !== ""
        ? track.chapterTitle
        : `Chapter ${track.number ?? idx + 1}`;
    const marker = { title, startMs: offset };
    offset += track.durationMs;
    return marker;
  });
}

/**
 * Request headers for a download: the account's token on Libro.fm hosts,
 * nothing on another CDN.
 *
 * @param client - The signed-in client.
 * @param url - The download.
 * @returns The request options.
 */
function downloadInit(client: LibroClient, url: string): RequestInit {
  return isLibroHost(url) ? { headers: client.headers(true) } : {};
}

/**
 * The parts of a manifest as files: a `.zip` part as an `archive` the host
 * expands into its MP3s, any other part as an audio `part`.
 *
 * @param client - The signed-in client.
 * @param params - The host's fetch request.
 * @param parts - The manifest's parts.
 * @returns The files, keyed `part-0001`, `part-0002`, ….
 */
function partFiles(
  client: LibroClient,
  params: FetchTitleParams,
  parts: DownloadPart[],
): FetchedFile[] {
  return parts.map((part, idx): FetchedFile => {
    const key = `part-${String(idx + 1).padStart(4, "0")}`;
    const file: FetchedFile = {
      key,
      role: lowerPath(part.url).endsWith(".zip") ? "archive" : "part",
      ...resumableBody(params, key, part.url, downloadInit(client, part.url)),
    };
    if (part.sizeBytes !== undefined) file.size = part.sizeBytes;
    return file;
  });
}

/**
 * The reply for one M4B download.
 *
 * @param client - The signed-in client.
 * @param params - The host's fetch request.
 * @param url - The M4B.
 * @param tracks - The chapter tracks.
 * @returns The reply.
 */
function wholeReply(
  client: LibroClient,
  params: FetchTitleParams,
  url: string,
  tracks: ManifestTrack[],
): StreamedFetch {
  return {
    mediaKind: "audio",
    files: [
      {
        key: "whole",
        role: "whole",
        ...resumableBody(params, "whole", url, downloadInit(client, url)),
      },
    ],
    chapters: chaptersFromTracks(tracks),
    chapterKind: "tracks",
  };
}

/**
 * The reply for a manifest's parts.
 *
 * @param client - The signed-in client.
 * @param params - The host's fetch request.
 * @param manifest - The manifest.
 * @returns The reply.
 * @throws `not_found` for a manifest with no parts.
 */
function partsReply(
  client: LibroClient,
  params: FetchTitleParams,
  manifest: DownloadManifest,
): StreamedFetch {
  if (manifest.parts.length === 0) {
    throw new PluginError("not_found", "download-manifest returned no parts");
  }
  return {
    mediaKind: "audio",
    files: partFiles(client, params, manifest.parts),
    chapters: chaptersFromTracks(manifest.tracks),
    chapterKind: "tracks",
  };
}

/**
 * The files of one title, streamed from Libro.fm when the host reads them.
 *
 * With `m4b` (the default): the `format=m4b` manifest's M4B, else its parts
 * when Libro.fm answered with ZIPs anyway, else the packaged M4B, else the
 * ZIP manifest. With `zip`: the ZIP manifest's parts. ZIP parts reach the
 * host as archives, which it expands into their MP3s.
 *
 * @param base - The API origin.
 * @param params - The host's fetch request.
 * @param preferred - The packaging the settings prefer.
 * @returns The reply.
 * @throws `unauthorized` without credentials; `not_found` for a title with
 *   nothing to download; what the API calls throw.
 */
export async function fetchTitle(
  base: string,
  params: FetchTitleParams,
  preferred: Container,
): Promise<StreamedFetch> {
  if (params.credentials === undefined) {
    throw new PluginError("unauthorized", "fetch_title requires host credentials");
  }
  const auth = readAuth(params.credentials);
  const client = new LibroClient(base, auth.access_token);
  const isbn = params.titleId;
  if (preferred === "m4b") {
    // The app's own download manager asks for `format=m4b`.
    const manifest = await client.downloadManifest(isbn, "m4b").catch((err: unknown) => {
      if (err instanceof PluginError && err.code === "rate_limited") throw err;
      return undefined;
    });
    if (manifest !== undefined) {
      const m4b = manifest.parts.find((part) => lowerPath(part.url).endsWith(".m4b"));
      if (m4b !== undefined) return wholeReply(client, params, m4b.url, manifest.tracks);
      // Libro.fm ignored the format and answered with ZIPs: use them.
      if (manifest.parts.some((part) => lowerPath(part.url).endsWith(".zip"))) {
        return partsReply(client, params, manifest);
      }
    }
    const packaged = await client.packagedM4b(isbn);
    if (packaged !== undefined) {
      const tracks = await client
        .downloadManifest(isbn, "zip")
        .then((zip) => zip.tracks)
        .catch((err: unknown) => {
          if (err instanceof PluginError && err.code === "rate_limited") throw err;
          return [];
        });
      return wholeReply(client, params, packaged, tracks);
    }
  }
  return partsReply(client, params, await client.downloadManifest(isbn, "zip"));
}
