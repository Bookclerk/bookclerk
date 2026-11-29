/**
 * The signed-in side of Chirp: sign-in, library scans (with hash deltas when
 * the `SCAN_STATE` database is granted) and streamed title downloads.
 */

import {
  PluginError,
  ScanDelta,
  resumableBody,
  scanPage,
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

import { ChirpClient, USER_AGENT_VALUE } from "./client.ts";
import { asObject, optString, trim } from "./parse.ts";
import { scanBook } from "./records.ts";
import { ID } from "./catalog.ts";

/** Library entries per page when the host asks for `0`. */
export const DEFAULT_PAGE_SIZE = 20;

/** The credentials the host keeps for a Chirp account, as JSON. */
export interface ChirpAuth {
  /** API bearer token. */
  access_token: string;
  /** Web player token, when Chirp sent one. */
  web_token?: string;
  /** The account's email. */
  email: string;
  /** Chirp's user id, when known. */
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
export function readAuth(bytes: Uint8Array): ChirpAuth {
  let parsed: unknown;
  try {
    parsed = JSON.parse(UTF8_DECODE.decode(bytes));
  } catch (err) {
    throw new PluginError("unauthorized", `invalid credential blob: ${String(err)}`);
  }
  const o = asObject(parsed);
  try {
    if (o === undefined) throw new Error("not an object");
    const token = o["access_token"];
    const email = o["email"];
    if (typeof token !== "string" || typeof email !== "string") {
      throw new Error("missing access_token or email");
    }
    const auth: ChirpAuth = {
      access_token: token,
      email,
      marketplace: optString(o, "marketplace") ?? "us",
    };
    const web = optString(o, "web_token");
    if (web !== undefined) auth.web_token = web;
    const user = optString(o, "user_id");
    if (user !== undefined) auth.user_id = user;
    const label = optString(o, "label");
    if (label !== undefined) auth.label = label;
    return auth;
  } catch (err) {
    throw new PluginError(
      "unauthorized",
      `invalid Chirp credentials: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
}

/**
 * Signs in with email and password and hands the host the account and its
 * credentials.
 *
 * @param graphqlUrl - The API endpoint.
 * @param params - The host's sign-in request.
 * @returns The account (scanning on) and its credential blob.
 * @throws `unauthorized` without an email or password, or when Chirp refuses them.
 */
export async function login(graphqlUrl: string, params: LoginParams): Promise<LoginResult> {
  const email = params.email === undefined ? "" : trim(params.email);
  if (email === "") throw new PluginError("unauthorized", "Chirp login requires email");
  const password = params.password ?? "";
  if (password === "") throw new PluginError("unauthorized", "Chirp login requires password");
  const user = await new ChirpClient(graphqlUrl).login(email, password);
  const market = trim(params.marketplace);
  const marketplace = market === "" ? "us" : market.replace(/[A-Z]/g, (c) => c.toLowerCase());
  const auth: ChirpAuth = {
    access_token: user.token,
    email: user.email,
    user_id: user.id,
    marketplace,
  };
  if (user.webToken !== undefined) auth.web_token = user.webToken;
  if (params.label !== undefined) auth.label = params.label;
  return {
    account: {
      accountId: user.id,
      source: ID,
      marketplace,
      label: params.label ?? user.email,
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
 * One page of the account's library as scan rows (archived titles left out).
 *
 * @param client - A signed-in client.
 * @param accountId - The account.
 * @param marketplace - Its marketplace.
 * @param page - Page number, from 1.
 * @param pageSize - Entries per page.
 * @returns The rows and the next page number, when this page was full.
 */
export async function accountPage(
  client: ChirpClient,
  accountId: string,
  marketplace: string,
  page: number,
  pageSize: number,
): Promise<{ books: ScanBook[]; next?: number }> {
  const size = Math.max(1, pageSize);
  const items = await client.libraryPage(page, size);
  const books = items
    .filter((item) => !item.archived)
    .flatMap((item) => (item.audiobook ? [scanBook(item.audiobook, accountId, marketplace)] : []));
  return items.length >= size ? { books, next: page + 1 } : { books };
}

/**
 * One reply of a library scan.
 *
 * @param graphqlUrl - The API endpoint.
 * @param params - The host's scan request.
 * @param scanState - The `SCAN_STATE` database, when granted.
 * @returns The page.
 * @throws `unauthorized` when the host sent no credentials for the account.
 */
export async function scan(
  graphqlUrl: string,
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
  const client = new ChirpClient(graphqlUrl, auth.access_token);
  const pageSize = params.pageSize === 0 ? DEFAULT_PAGE_SIZE : params.pageSize;
  return scanPage(params, async (storeCursor) => {
    const page = storePage(storeCursor);
    const { books, next } = await accountPage(
      client,
      params.accountId,
      auth.marketplace,
      page,
      pageSize,
    );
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

/**
 * The files of one title: each track as a part with its title and length,
 * then the cover, all streamed from Chirp when the host reads them.
 *
 * @param graphqlUrl - The API endpoint.
 * @param params - The host's fetch request.
 * @returns The files and chapter markers (one per track).
 * @throws `unauthorized` without credentials; `not_found` for a title with
 * no tracks or a track with no audio link.
 */
export async function fetchTitle(
  graphqlUrl: string,
  params: FetchTitleParams,
): Promise<StreamedFetch> {
  if (params.credentials === undefined) {
    throw new PluginError("unauthorized", "fetch_title requires host credentials");
  }
  const auth = readAuth(params.credentials);
  const id = params.titleId;
  const book = await new ChirpClient(graphqlUrl, auth.access_token).audiobook(id);
  if (book.tracks.length === 0) throw new PluginError("not_found", `audiobook ${id} has no tracks`);
  const init: RequestInit = { headers: { "user-agent": USER_AGENT_VALUE } };
  const files: FetchedFile[] = [];
  const chapters: { title: string; startMs: number }[] = [];
  book.tracks.forEach((track, idx) => {
    if (track.mediaUrl === undefined) {
      throw new PluginError("not_found", `track ${track.id} missing mediaUrl (audiobook ${id})`);
    }
    const key = `part-${String(idx + 1).padStart(4, "0")}`;
    const title =
      track.displayName ??
      (track.chapterNumber === undefined ? undefined : `Chapter ${track.chapterNumber}`);
    const file: FetchedFile = {
      key,
      role: "part",
      ...resumableBody(params, key, track.mediaUrl, init),
    };
    if (title !== undefined) file.title = title;
    if (track.durationMs !== undefined) file.durationMs = track.durationMs;
    files.push(file);
    chapters.push({
      title: title ?? `Track ${idx + 1}`,
      startMs: track.offsetFromBookStartMs ?? 0,
    });
  });
  if (book.coverUrl !== undefined) {
    files.push({
      key: "cover",
      role: "cover",
      ...resumableBody(params, "cover", book.coverUrl, init),
    });
  }
  return { mediaKind: "audio", files, chapters, chapterKind: "tracks" };
}
