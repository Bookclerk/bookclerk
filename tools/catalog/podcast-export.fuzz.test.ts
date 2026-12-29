// Rows of Podcast Index's export: seed corpus replay and seeded mutation
// fuzzing.
//
// Each row holds what a feed's publisher typed, so it is untrusted input
// (fuzzing ADR decision 6). parseExportRow must list exactly the rows an
// independent check lists, give the same facts, and never let through an
// address that carries a key.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { EXPORT_COLUMNS, parseExportRow } from "./podcast-export.ts";
import { showEntries } from "./podcast-records.ts";
import { RECORD_BYTES } from "./records.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  ":",
  "0",
  "-1",
  "1.5",
  "1e300",
  "null",
  "?token=abc",
  "?a=1&Feed_Key=2",
  "?monkeys=1",
  "user:pass@",
  "/private/",
  "http://",
  "https://",
  "ftp://",
  ".memberful.com",
  "\\ud800",
  "\\u0000",
  "\u{1F600}",
  "é",
  "x".repeat(2100),
];

/** Endings that make a parameter's name one of a key. */
const KEY_ENDINGS = [
  "key",
  "token",
  "auth",
  "secret",
  "password",
  "passwd",
  "pass",
  "pwd",
  "sig",
  "signature",
];

/** Hosts of services that sell member feeds. */
const MEMBER_HOSTS = [
  "memberful.com",
  "memberfulcontent.com",
  "supercast.com",
  "supportingcast.fm",
  "glow.fm",
];

/**
 * The independent check of an address, over its text rather than the
 * parser's helpers.
 *
 * @param value - The value.
 * @returns The address as written out, or undefined when it may not be listed.
 */
function openAddress(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length > 2048) return undefined;
  let url: URL;
  try {
    url = new URL(value.trim());
  } catch {
    return undefined;
  }
  const { href } = url;
  if (href.length > 2048) return undefined;
  if (!href.startsWith("http://") && !href.startsWith("https://")) return undefined;
  const authority = href.split("/")[2]?.split(/[?#]/)[0] ?? "";
  if (authority.includes("@")) return undefined;
  const host = authority.split(":")[0] ?? "";
  if (MEMBER_HOSTS.some((h) => host === h || host.endsWith(`.${h}`))) return undefined;
  if (url.pathname.toLowerCase().split("/").slice(1).includes("private")) return undefined;
  for (const [name] of new URLSearchParams(url.search)) {
    const letters = [...name.toLowerCase()].filter((c) => c >= "a" && c <= "z").join("");
    if (KEY_ENDINGS.some((end) => letters.endsWith(end))) return undefined;
  }
  return href;
}

/**
 * Whether a value is a number the parser reads as itself.
 *
 * @param v - The value.
 * @returns True for a positive safe whole number.
 */
function counts(v: unknown): v is number {
  return typeof v === "number" && v > 0 && v % 1 === 0 && v <= Number.MAX_SAFE_INTEGER;
}

/**
 * Checks one row.
 *
 * @param text - The row as JSON.
 * @param label - Name for failures.
 */
async function check(text: string, label: string): Promise<void> {
  let row: unknown;
  try {
    row = JSON.parse(text);
  } catch {
    return;
  }
  if (typeof row !== "object" || row === null) return;
  const from = row as Record<string, unknown>;
  const show = parseExportRow(from);
  const feed = openAddress(from["url"]);
  const title = typeof from["title"] === "string" ? from["title"] : "";
  const listable =
    counts(from["id"]) &&
    // Something is left once controls and white space are gone.
    title.replace(/[\s\p{Cc}]/gu, "") !== "" &&
    feed !== undefined &&
    !counts(from["dead"]);
  assert.equal(show !== undefined, listable, `${label}: listed`);
  if (show === undefined) return;
  assert.equal(show.id, from["id"], label);
  assert.equal(show.feed, feed, label);
  const original = from["duplicateOf"];
  assert.equal(show.duplicateOf, counts(original) && original !== show.id ? original : undefined);
  assert.equal(show.site, openAddress(from["link"]), label);
  assert.equal(show.image, openAddress(from["imageUrl"]), label);
  const former = openAddress(from["originalUrl"]);
  assert.equal(show.formerFeed, former === feed ? undefined : former, label);
  assert.equal(show.episodes, counts(from["episodeCount"]) ? from["episodeCount"] : 0, label);
  assert.equal(show.score, counts(from["popularityScore"]) ? from["popularityScore"] : 0, label);
  assert.ok(!/[\p{Cc}\p{Cs}]/u.test(show.title + show.author + show.categories.join("")), label);
  assert.ok(show.title.length <= 500 && show.author.length <= 500, label);
  const made = await showEntries(show, 20_000, false);
  assert.ok(made.records.length >= 1, `${label}: has a record`);
  for (const { name } of made.records)
    assert.ok(new TextEncoder().encode(name).length <= RECORD_BYTES, `${label}: record size`);
}

describe("parseExportRow fuzz", () => {
  it("replays the seed corpus", async () => {
    for (const [name, text] of seeds("podcast_export")) {
      assert.deepEqual(
        Object.keys(JSON.parse(text) as object).sort(),
        [...EXPORT_COLUMNS].sort(),
        `${name} has the columns the import reads`,
      );
      await check(text, name);
    }
  });

  it("survives seeded mutations", async () => {
    const corpus = seeds("podcast_export");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      await check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
