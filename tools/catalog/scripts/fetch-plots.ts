// Reads the plot section of each book's English Wikipedia article
// (docs/adr/global-catalog.md#wikidata-import).
//
// Usage: node scripts/fetch-plots.ts <books.jsonl> <plots.jsonl>
//        node scripts/fetch-plots.ts <linked.jsonl> <bios.jsonl> bios
//
// In `bios` mode it takes the people (instances of Q5) of the filter's
// second pass and keeps each article's introduction, the text before its
// first heading, in the same {"title", "plot"} lines.
//
// Takes the distinct article titles of filter-wikidata.ts's books, asks
// Wikipedia's action API for each one's plain text, one request at a
// time as Wikimedia's API etiquette asks, and appends each plot found to
// <plots.jsonl> as {"title", "plot"}, keyed by the sitelink's title.
// Requests carry `maxlag`, and a `maxlag` or rate-limit answer or a 429
// waits as long as Wikipedia asks before the same article is asked again.
// An article that fails is skipped; after MAX_FAILURES failures in a row
// the script stops with an error, keeping the plots it has written, and
// the job packs the facts with those.

import { createReadStream, createWriteStream } from "node:fs";
import { createInterface } from "node:readline";
import { setTimeout as sleep } from "node:timers/promises";

import type { WikidataEntity } from "../wikidata-dump.ts";
import { bioFact, parseArticleReply, plotFact, plotUrl, titleOk } from "../wikipedia-plot.ts";

/** Wikidata's class of human beings. */
const HUMAN = "Q5";

/** Who is asking, as Wikimedia's User-Agent policy wants: name, site and contact. */
const USER_AGENT = "Bookclerk-Catalog/1 (https://bookclerk.app; contact@bookclerk.app)";

/** Failed articles in a row after which the script gives up. */
const MAX_FAILURES = 20;

/** Times one article is asked again after being told to wait. */
const MAX_RETRIES = 5;

/** Wait when Wikipedia asks for one without saying how long, in milliseconds. */
const DEFAULT_WAIT = 5_000;

/** Longest wait honoured, in milliseconds. */
const MAX_WAIT = 300_000;

/** Pause between requests, in milliseconds. */
const PAUSE = 100;

/** Longest one request may take, in milliseconds. */
const TIMEOUT = 30_000;

/** Largest reply read, in bytes: a long article's plain text is under 1 MB. */
const MAX_REPLY = 4 * 1024 * 1024;

const [booksPath, outPath, mode] = process.argv.slice(2);
if (booksPath === undefined || outPath === undefined)
  throw new Error("usage: fetch-plots.ts <books.jsonl> <plots.jsonl>");
if (mode !== undefined && mode !== "bios") throw new Error("the only mode is `bios`");

/** Whether people's introductions are fetched instead of books' plots. */
const bios = mode === "bios";

/**
 * Reads a `Retry-After` header: delay seconds or an HTTP date.
 *
 * @param value - The header, when sent.
 * @returns The wait in milliseconds, at most MAX_WAIT.
 */
function retryAfter(value: string | null): number {
  if (value === null) return DEFAULT_WAIT;
  const trimmed = value.trim();
  const wait = /^\d{1,10}$/.test(trimmed)
    ? Number(trimmed) * 1000
    : Date.parse(trimmed) - Date.now();
  return Number.isFinite(wait) ? Math.min(Math.max(wait, 0), MAX_WAIT) : DEFAULT_WAIT;
}

/**
 * Reads a reply body up to MAX_REPLY bytes.
 *
 * @param response - The response.
 * @returns The text, or undefined when it is longer.
 */
async function bodyOf(response: Response): Promise<string | undefined> {
  const declared = Number(response.headers.get("content-length") ?? "0");
  if (declared > MAX_REPLY) return undefined;
  const bytes = new Uint8Array(await response.arrayBuffer());
  return bytes.length > MAX_REPLY ? undefined : new TextDecoder().decode(bytes);
}

/**
 * Reads one article's plot.
 *
 * @param title - The sitelink's title.
 * @returns The plot fact, null when the article has none, or undefined
 *   when the article could not be read.
 */
async function read(title: string): Promise<ReturnType<typeof plotFact> | null | undefined> {
  const wanted = bios ? bioFact : plotFact;
  for (let attempt = 0; attempt <= MAX_RETRIES; attempt++) {
    let response: Response;
    try {
      response = await fetch(plotUrl(title, bios), {
        headers: { "user-agent": USER_AGENT },
        redirect: "error",
        signal: AbortSignal.timeout(TIMEOUT),
      });
    } catch {
      await sleep(DEFAULT_WAIT);
      continue;
    }
    if (response.status === 429 || response.status === 503) {
      await response.body?.cancel().catch(() => undefined);
      await sleep(retryAfter(response.headers.get("retry-after")));
      continue;
    }
    if (!response.ok) {
      await response.body?.cancel().catch(() => undefined);
      return undefined;
    }
    let text: string | undefined;
    try {
      text = await bodyOf(response);
    } catch {
      // The body stalled past the timeout or the connection dropped: ask again.
      await sleep(DEFAULT_WAIT);
      continue;
    }
    if (text === undefined) return undefined;
    const reply = parseArticleReply(text);
    if (reply.kind === "retry") {
      await sleep(retryAfter(response.headers.get("retry-after")));
      continue;
    }
    // An API error or a reply that is not JSON counts as a failed article;
    // a missing page or one without a plot section is read, with no plot.
    if (reply.kind === "error") return undefined;
    return wanted(reply) ?? null;
  }
  return undefined;
}

const titles = new Set<string>();
for await (const line of createInterface({
  input: createReadStream(booksPath),
  crlfDelay: Infinity,
})) {
  if (line.trim() === "") continue;
  const entity = JSON.parse(line) as WikidataEntity;
  if (bios && !entity.instanceOf.includes(HUMAN)) continue;
  const title = entity.wikipedia;
  if (titleOk(title)) titles.add(title);
}

const out = createWriteStream(outPath);
let failures = 0;
let found = 0;
let asked = 0;
for (const title of titles) {
  const plot = await read(title);
  asked++;
  if (plot === undefined) {
    if (++failures >= MAX_FAILURES) {
      out.end();
      throw new Error(`${MAX_FAILURES} articles in a row could not be read; stopped at ${asked}`);
    }
  } else {
    failures = 0;
    if (plot !== null) {
      found++;
      out.write(JSON.stringify({ title, plot }) + "\n");
    }
  }
  await sleep(PAUSE);
}
await new Promise<void>((resolve) => out.end(resolve));
console.log(`${asked} articles, ${found} ${bios ? "bios" : "plots"}`);
