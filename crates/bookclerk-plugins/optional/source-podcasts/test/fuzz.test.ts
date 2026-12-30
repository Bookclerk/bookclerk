/**
 * Fuzzing for the reader of podcast feeds, as the fuzzing ADR asks of
 * boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * Target `podcast_feed`: the input is a document as a site sent it. Anyone
 * can publish one, and it decides what the library lists and which files the
 * host downloads.
 *
 * Each seed is replayed, then seeded mutations of the seeds are checked
 * against an independent oracle that uses none of the reader's own checks:
 *
 * - every audio address is `http` or `https`, and every link or picture given
 *   to the host names a host by letters and carries no user name;
 * - lengths, dates and numbers are whole and within the bounds the host
 *   keeps, texts are well formed and hold no control characters where they
 *   are one line;
 * - episodes have ids of their own that differ from the show's, are fewer
 *   than the elements `<item` the document holds, and all name the show;
 * - the wait before the next read is 15 minutes to 30 days;
 * - reading the same document twice gives the same result, and nothing
 *   throws.
 *
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input that reproduce it.
 */

import "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import type { ScanBook } from "@bookclerk/plugin-sdk/workerd";

const { documentText } = await import("../src/client.ts");
const { feedLink, parseFeed } = await import("../src/feed.ts");
const { episodeRecord, showRecord } = await import("../src/records.ts");
const { habitOf, nextCheckMs } = await import("../src/schedule.ts");
const { showId } = await import("../src/ids.ts");

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x9053);
/** Mutated inputs checked per run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 4000);
/** Largest input worth parsing. */
const MAX_INPUT_BYTES = 64 * 1024;
/** Where the documents are said to come from. */
const ADDRESS = "https://feeds.example.com/show.xml";
/** The time the schedule is asked at. */
const NOW = Date.UTC(2026, 11, 28);

/**
 * A small deterministic PRNG (mulberry32).
 *
 * @param seed - The seed.
 * @returns A function giving floats in `[0, 1)`.
 */
function prng(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * Checks a link that is shown to everyone.
 *
 * @param link - The link, if any.
 */
function checkLink(link: string | undefined): void {
  if (link === undefined) return;
  const host = /^https?:\/\/([^/?#]*)/.exec(link)?.[1] ?? "";
  assert.ok(host !== "" && !host.includes("@"), `not a plain link: ${link}`);
  const name = host.replace(/:[0-9]+$/, "");
  assert.ok(/[a-z]/i.test(name.split(".").at(-1) ?? ""), `a host of numbers: ${link}`);
  assert.ok(!name.startsWith("["), `a host of numbers: ${link}`);
  assert.ok(link.length <= 2048 && !/\s/.test(link), `not a link the host takes: ${link}`);
}

/**
 * Checks one record.
 *
 * @param book - The record.
 */
function checkRecord(book: ScanBook): void {
  // eslint-disable-next-line no-control-regex -- finding them is the point.
  assert.ok(book.title.length > 0 && !/[\u0000-\u001f\u007f]/.test(book.title));
  for (const text of [book.title, book.description ?? "", ...book.credits.map((c) => c.name)]) {
    assert.ok(text.isWellFormed(), "a lone surrogate");
    assert.ok(text.length <= 20_000, "too long");
  }
  assert.match(book.productId, /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/);
  if (book.publishedAt !== undefined) {
    assert.match(book.publishedAt, /^(?:19|20)[0-9]{2}-[0-9]{2}-[0-9]{2}T[0-9:.]{12}Z$/);
  }
  checkLink(book.coverUrl);
}

/**
 * Reads a document and checks what comes of it.
 *
 * @param bytes - The document.
 */
function check(bytes: Uint8Array): void {
  const text = documentText(bytes, null);
  const feed = parseFeed(text, ADDRESS);
  assert.deepEqual(parseFeed(text, ADDRESS), feed, "not deterministic");
  const link = feedLink(text, ADDRESS);
  if (link !== undefined) assert.match(link.href, /^https?:\/\/[^/]/);
  if (feed === undefined) return;
  const show = showId(ADDRESS);
  const items = text.toLowerCase().split("<item").length - 1;
  assert.ok(feed.episodes.length <= items, "more episodes than items");
  checkRecord(showRecord(feed, show));
  const seen = new Set([show]);
  for (const episode of feed.episodes) {
    assert.match(episode.audio.href, /^https?:\/\/[^/]/);
    const made = episodeRecord(feed, show, episode);
    checkRecord(made.record);
    checkLink(made.url);
    assert.equal(made.record.parentProductId, show);
    assert.ok(!seen.has(made.record.productId), "an id twice");
    seen.add(made.record.productId);
    for (const number of [made.season, made.number, made.durationMs]) {
      assert.ok(Number.isSafeInteger(number) && number >= 0 && number <= 3_600_000_000);
    }
  }
  const wait = nextCheckMs(habitOf(feed, 0), NOW);
  assert.ok(wait >= 900_000 && wait <= 30 * 86_400_000, `waits ${wait} ms`);
}

/** Pieces that take a feed apart in interesting ways. */
const PIECES = [
  "<item>",
  "</item>",
  "</channel>",
  "<![CDATA[",
  "]]>",
  "<!--",
  "-->",
  "&#x202e;",
  "&#0;",
  "&#xDFFF;",
  "\ud800",
  '"',
  "'",
  ">",
  "<",
  "/>",
  'url="http://127.0.0.1/a.mp3"',
  'url="//[::1]/a.mp3"',
  'url="https://u:p@example.com/a.mp3"',
  'href="javascript:alert(1)"',
  "<link>https://10.0.0.1/</link>",
  "<itunes:duration>999999999:59:59</itunes:duration>",
  "<itunes:season>-1</itunes:season>",
  "<pubDate>Tue, 31 Feb 2099 25:61:00 +9999</pubDate>",
  '<podcast:updateFrequency rrule="FREQ=DAILY;INTERVAL=999999999;BYDAY=,,,,">',
  "<ttl>999999999</ttl>",
  '<itunes:category text="a">',
];

/**
 * A mutation of a seed.
 *
 * @param seeds - The seeds.
 * @param random - The PRNG.
 * @returns The document.
 */
function mutate(seeds: readonly Buffer[], random: () => number): Uint8Array {
  const pick = <T>(from: readonly T[]): T => from[Math.floor(random() * from.length)] as T;
  let bytes = Buffer.from(pick(seeds));
  for (let left = 1 + Math.floor(random() * 6); left > 0; left -= 1) {
    const at = Math.floor(random() * (bytes.length + 1));
    const to = Math.min(bytes.length, at + Math.floor(random() * 60));
    const kind = random();
    if (kind < 0.4) {
      bytes = Buffer.concat([bytes.subarray(0, at), Buffer.from(pick(PIECES)), bytes.subarray(at)]);
    } else if (kind < 0.6) {
      bytes = Buffer.concat([bytes.subarray(0, at), bytes.subarray(to)]);
    } else if (kind < 0.8) {
      bytes = Buffer.concat([bytes.subarray(0, to), bytes.subarray(at)]);
    } else if (at < bytes.length) {
      bytes[at] = Math.floor(random() * 256);
    }
  }
  return bytes.subarray(0, MAX_INPUT_BYTES);
}

/** The seeds, by name. */
const FOLDER = new URL("../fuzz/podcast_feed/", import.meta.url);
const NAMES = readdirSync(FOLDER).sort();
const SEEDS = NAMES.map((name) => readFileSync(new URL(name, FOLDER)));

test("podcast_feed: every seed holds", () => {
  assert.ok(SEEDS.length > 0);
  for (const [at, seed] of SEEDS.entries()) {
    try {
      check(seed);
    } catch (err) {
      throw new Error(`seed ${NAMES[at]} fails`, { cause: err });
    }
  }
});

test("podcast_feed: mutated documents hold", () => {
  const random = prng(SEED);
  for (let iteration = 0; iteration < ITERATIONS; iteration += 1) {
    const input = mutate(SEEDS, random);
    try {
      check(input);
    } catch (err) {
      const shown = Buffer.from(input).toString("base64");
      throw new Error(`FUZZ_SEED=${SEED} iteration ${iteration} fails on ${shown}`, { cause: err });
    }
  }
});
