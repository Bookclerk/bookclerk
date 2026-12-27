// Downloads LibriVox's public catalog
// (docs/adr/global-catalog.md#librivox-import).
//
// Usage: node scripts/fetch-librivox.ts <pages folder>
//
// LibriVox's API page (https://librivox.org/api/info) lets a client page
// through the whole catalog, at most 500 books at a time, and asks for a
// delay between requests. This script asks for one page at a time, waits
// PAUSE between them, and waits longer when it is told to (a 429 or 503).
//
// Each page is kept as LibriVox sent it, gzipped as page-<offset>.json.gz,
// so the import can be rerun without asking again. A page already in the
// folder is not fetched twice: a stopped run goes on where it was, and a
// fresh copy needs an empty folder. `complete.json` is written once the
// list has ended; pack-librivox.ts refuses a folder without it.

import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { gunzipSync, gzipSync } from "node:zlib";

import {
  COMPLETE_FILE,
  librivoxPageUrl,
  pageFileName,
  PAGE_BOOKS,
  parseLibrivoxPage,
} from "../librivox-feed.ts";

/** Who is asking: a plain client name, with nothing about who runs it. */
const USER_AGENT = "audiobook-catalog-import/1";

/** Pause between requests, in milliseconds. */
const PAUSE = 10_000;

/** Wait when LibriVox asks for one without saying how long, in milliseconds. */
const DEFAULT_WAIT = 60_000;

/** Longest wait honoured, in milliseconds. */
const MAX_WAIT = 900_000;

/** Times one page is asked again. */
const MAX_RETRIES = 5;

/** Longest one request may take, in milliseconds. */
const TIMEOUT = 300_000;

/** Largest page read, in bytes; a full page is about 4 to 20 MB. */
const MAX_PAGE = 128 * 1024 * 1024;

/** Most pages read: a list that never ends is a fault, not a catalog. */
const MAX_PAGES = 400;

const [folder] = process.argv.slice(2);
if (folder === undefined) throw new Error("usage: fetch-librivox.ts <pages folder>");
mkdirSync(folder, { recursive: true });

/**
 * Reads a `Retry-After` header given in seconds.
 *
 * @param value - The header, when sent.
 * @returns The wait in milliseconds, at most MAX_WAIT.
 */
function retryAfter(value: string | null): number {
  const trimmed = value?.trim() ?? "";
  return /^\d{1,6}$/.test(trimmed) ? Math.min(Number(trimmed) * 1000, MAX_WAIT) : DEFAULT_WAIT;
}

/**
 * Reads a body, giving up as soon as it passes MAX_PAGE bytes.
 *
 * @param response - The response.
 * @returns The body.
 * @throws {Error} When it is longer.
 */
async function bodyOf(response: Response): Promise<string> {
  const pieces: Uint8Array[] = [];
  let size = 0;
  for await (const piece of response.body ?? []) {
    size += piece.length;
    if (size > MAX_PAGE) throw new Error("a page is larger than MAX_PAGE");
    pieces.push(piece);
  }
  return new TextDecoder().decode(Buffer.concat(pieces));
}

/**
 * Fetches one page.
 *
 * @param offset - Books before it.
 * @returns Its text, or undefined past the end of the list (LibriVox
 *   answers 404 there).
 * @throws {Error} When the page cannot be read after MAX_RETRIES retries.
 */
async function fetchPage(offset: number): Promise<string | undefined> {
  let last = "";
  for (let attempt = 0; attempt <= MAX_RETRIES; attempt++) {
    if (attempt > 0) await sleep(DEFAULT_WAIT);
    let response: Response;
    try {
      response = await fetch(librivoxPageUrl(offset), {
        headers: { "user-agent": USER_AGENT },
        redirect: "error",
        signal: AbortSignal.timeout(TIMEOUT),
      });
      if (response.ok) {
        const text = await bodyOf(response);
        if (parseLibrivoxPage(text) !== undefined) return text;
        last = "the answer is not a page of books";
        continue;
      }
    } catch (error) {
      last = String(error);
      continue;
    }
    await response.body?.cancel().catch(() => undefined);
    // An empty first page is a fault; later ones end the list.
    if (response.status === 404 && offset > 0) return undefined;
    last = `status ${response.status}`;
    if (response.status === 429 || response.status === 503)
      await sleep(retryAfter(response.headers.get("retry-after")));
  }
  throw new Error(`offset ${offset} could not be read: ${last}`);
}

if (existsSync(join(folder, COMPLETE_FILE)))
  throw new Error("this folder already holds a whole catalog; use an empty one");
let books = 0;
let pages = 0;
for (; ; pages++) {
  if (pages >= MAX_PAGES) throw new Error(`the list did not end within ${MAX_PAGES} pages`);
  const offset = pages * PAGE_BOOKS;
  const path = join(folder, pageFileName(offset));
  let text: string | undefined;
  if (existsSync(path)) text = gunzipSync(readFileSync(path)).toString("utf8");
  else {
    text = await fetchPage(offset);
    if (text !== undefined) {
      writeFileSync(`${path}.part`, gzipSync(text));
      renameSync(`${path}.part`, path);
    }
    await sleep(PAUSE);
  }
  if (text === undefined) break;
  const page = parseLibrivoxPage(text);
  if (page === undefined) throw new Error(`${path} is not a page of books`);
  books += page.books.length + page.skipped;
  console.log(`offset ${offset}: ${page.books.length} books, ${page.skipped} skipped`);
}
writeFileSync(
  join(folder, COMPLETE_FILE),
  JSON.stringify({ pages, books, fetched: new Date().toISOString() }) + "\n",
);
console.log(`${books} books in ${pages} pages`);
