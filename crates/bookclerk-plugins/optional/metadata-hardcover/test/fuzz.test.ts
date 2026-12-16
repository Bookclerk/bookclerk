/**
 * Fuzzing for the Hardcover response mapping, as the fuzzing ADR asks of
 * boundaries outside the Rust workspace (docs/adr/untrusted-input-fuzzing.md,
 * decision 6).
 *
 * Each seed in `fuzz/lookup_response/`, `fuzz/search_response/` and
 * `fuzz/placement_response/`, and in the sign-in corpora
 * (`fuzz/relay_session/`, `fuzz/callback_target/`, `fuzz/pickup_message/`,
 * `fuzz/token_reply/`, `fuzz/credentials/` and `fuzz/me_response/`), is
 * replayed, then seeded mutations of the seeds
 * (edits to the parsed JSON tree and to its text) are checked against an
 * independent oracle: what a record or group may contain, read from the
 * input and the ABI's rules rather than from the mapping code. `FUZZ_SEED`
 * and `FUZZ_ITERATIONS` pick another run; a failure prints the seed,
 * iteration and input that reproduce it.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import type {
  MetadataEditionGroup,
  MetadataEditionsParams,
  MetadataRecord,
} from "@bookclerk/plugin-sdk/workerd";

import {
  MAX_CREDITS,
  MAX_DESCRIPTION,
  MAX_GENRES,
  MAX_GROUP_EDITIONS,
  MAX_GROUP_IDENTIFIERS,
  MAX_SERIES,
  MAX_TEXT,
  ProviderFailure,
  groupsFromPlacement,
  planEditions,
  planLookup,
  planSearch,
  recordsFromLookup,
  recordsFromSearch,
} from "../src/hardcover.ts";
import {
  ISSUER,
  RELAY_ORIGIN,
  decodeCredentials,
  encodeCredentials,
  parseCallbackTarget,
  parseMe,
  parsePickupMessage,
  parseRelaySession,
  parseTokenReply,
} from "../src/signin.ts";

/** The credential a provider without a lookup account receives. */
const NO_ACCOUNT = { accountId: "", credentials: new Uint8Array(), refreshKeptElsewhere: false };

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x5eed);

/** Mutated inputs checked per corpus. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 3000);

/**
 * Every seed of one corpus directory, by file name, as JSON text.
 *
 * @param dir - Directory under `fuzz/`.
 * @returns The seeds.
 */
function seedsOf(dir: string): ReadonlyMap<string, string> {
  const url = new URL(`../fuzz/${dir}/`, import.meta.url);
  return new Map(
    readdirSync(url)
      .filter((name) => name.endsWith(".json"))
      .sort()
      .map((name) => [name, readFileSync(new URL(name, url), "utf8")]),
  );
}

/** Values a tree mutation puts in place of a node. */
const VALUES: readonly unknown[] = [
  null,
  true,
  0,
  -1,
  1,
  2,
  3,
  4,
  1.5,
  5.0001,
  0xffff_ffff,
  Number.MAX_SAFE_INTEGER,
  1e308,
  "",
  "   ",
  "42",
  "042",
  "9780593135204",
  "0593135202",
  "080442957x",
  "B08G9PRS1K",
  "b08g9prs1k",
  "Narrator",
  "Foreword",
  "https://assets.hardcover.app/x.jpg",
  "http://insecure.example/x.jpg",
  "https://[bad",
  "project-hail-mary",
  "../etc",
  "2021-05-04",
  "en",
  "Audible Audio",
  "Kindle Edition",
  "Paperback",
  "\uD800",
  "a\uDC00b",
  "📚",
  "x".repeat(MAX_TEXT - 1) + "📚",
  "y".repeat(MAX_DESCRIPTION + 3),
  [],
  {},
  [null, "", "A", "A", 3],
  { url: "https://assets.hardcover.app/y.jpg" },
  { name: "Someone", id: 7 },
  { author: { name: "Someone" }, contribution: "Narrator" },
  { Genre: [{ tag: "Fantasy", tagSlug: "fantasy" }] },
  { series: { id: 1, name: "S" }, position: 2, details: "2" },
  { message: "denied", extensions: { code: "access-denied" } },
];

/** Keys a tree mutation may add to an object. */
const KEYS: readonly string[] = [
  "data",
  "errors",
  "byIsbn",
  "byAsin",
  "editions",
  "search",
  "results",
  "hits",
  "document",
  "id",
  "title",
  "subtitle",
  "isbn_10",
  "isbn_13",
  "asin",
  "audio_seconds",
  "release_date",
  "reading_format_id",
  "edition_format",
  "cached_image",
  "cached_contributors",
  "cached_tags",
  "language",
  "publisher",
  "book",
  "slug",
  "description",
  "release_year",
  "rating",
  "ratings_count",
  "book_series",
  "contributions",
  "author_names",
  "genres",
  "featured_series",
  "image",
];

/** Fragments a text mutation splices into the JSON. */
const FRAGMENTS: readonly string[] = [
  ",",
  ":",
  "[",
  "]",
  "{",
  "}",
  '"',
  "null",
  "0",
  "-",
  "\\u0000",
];

/**
 * Seeds a small deterministic PRNG (mulberry32).
 *
 * @param seed - Any 32-bit integer.
 * @returns A generator of floats in [0, 1).
 */
function prng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * Picks one entry of a list.
 *
 * @param list - A non-empty list.
 * @param rand - The PRNG.
 * @returns The entry.
 */
function pick<T>(list: readonly T[], rand: () => number): T {
  return list[Math.floor(rand() * list.length)] as T;
}

/**
 * Every object and array inside a JSON value, the value itself included.
 *
 * @param value - Parsed JSON.
 * @returns The containers.
 */
function containers(value: unknown): (Record<string, unknown> | unknown[])[] {
  const out: (Record<string, unknown> | unknown[])[] = [];
  const stack: unknown[] = [value];
  while (stack.length > 0) {
    const v = stack.pop();
    if (typeof v !== "object" || v === null) continue;
    const c = v as Record<string, unknown> | unknown[];
    out.push(c);
    stack.push(...Object.values(c));
  }
  return out;
}

/**
 * Applies one to four random edits to a parsed JSON tree, in place.
 *
 * @param root - The tree.
 * @param donors - Other parsed seeds, whose subtrees may be grafted in.
 * @param rand - The PRNG.
 * @returns The edited tree.
 */
function mutateTree(root: unknown, donors: readonly unknown[], rand: () => number): unknown {
  let out = root;
  for (let n = 1 + Math.floor(rand() * 4); n > 0; n--) {
    const all = containers(out);
    if (all.length === 0 || rand() < 0.02) {
      out = structuredClone(pick(VALUES, rand));
      continue;
    }
    const target = pick(all, rand);
    const donor = pick(containers(pick(donors, rand)), rand) ?? null;
    const replacement = rand() < 0.7 ? structuredClone(pick(VALUES, rand)) : structuredClone(donor);
    if (Array.isArray(target)) {
      const at = Math.floor(rand() * (target.length + 1));
      switch (Math.floor(rand() * 4)) {
        case 0:
          target.splice(at, 1);
          break;
        case 1:
          if (target.length > 0)
            target.push(...Array.from({ length: 30 }, () => structuredClone(target[0])));
          break;
        default:
          target.splice(at, 0, replacement);
      }
    } else {
      const keys = Object.keys(target);
      const key = keys.length > 0 && rand() < 0.7 ? pick(keys, rand) : pick(KEYS, rand);
      if (rand() < 0.2) delete target[key];
      else target[key] = replacement;
    }
  }
  return out;
}

/**
 * Applies one to three random edits to JSON text.
 *
 * @param input - The text.
 * @param rand - The PRNG.
 * @returns The edited text, which may no longer be JSON.
 */
function mutateText(input: string, rand: () => number): string {
  let out = input;
  for (let n = 1 + Math.floor(rand() * 3); n > 0; n--) {
    const at = Math.floor(rand() * (out.length + 1));
    out =
      rand() < 0.5
        ? out.slice(0, at) + pick(FRAGMENTS, rand) + out.slice(at)
        : out.slice(0, at) + out.slice(at + 1 + Math.floor(rand() * 8));
  }
  return out;
}

/**
 * Whether a value is a JSON object (not an array or null).
 *
 * @param value - Any value.
 * @returns `true` for a plain object.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Whether every surrogate in a string is half of a pair.
 *
 * @param value - Any string.
 * @returns `true` when the string is well-formed UTF-16.
 */
function wellFormed(value: string): boolean {
  for (let i = 0; i < value.length; i++) {
    const c = value.charCodeAt(i);
    if (c >= 0xdc00 && c <= 0xdfff) return false;
    if (c >= 0xd800 && c <= 0xdbff) {
      const next = value.charCodeAt(i + 1);
      if (!(next >= 0xdc00 && next <= 0xdfff)) return false;
      i++;
    }
  }
  return true;
}

/**
 * Checks a string field: non-empty, trimmed, well-formed UTF-16, within `max`.
 *
 * @param value - The field.
 * @param what - Its name, for the message.
 * @param max - Longest allowed, in UTF-16 code units.
 */
function checkText(value: string, what: string, max: number = MAX_TEXT): void {
  assert.ok(value.length > 0 && value.trim() === value, `${what} is empty or untrimmed`);
  assert.ok(value.length <= max, `${what} is too long`);
  assert.ok(wellFormed(value), `${what} has a lone surrogate`);
}

/**
 * Every string anywhere in a JSON value, upper-cased with separators dropped,
 * as the oracle compares identifiers.
 *
 * @param body - Parsed body.
 * @returns The strings.
 */
function mentionedStrings(body: unknown): Set<string> {
  const out = new Set<string>();
  const stack: unknown[] = [body];
  while (stack.length > 0) {
    const v = stack.pop();
    if (typeof v === "string") out.add(v.replace(/[\s-]/g, "").toUpperCase());
    else if (typeof v === "object" && v !== null) stack.push(...Object.values(v));
  }
  return out;
}

/**
 * The ISBN-10 that an ISBN-13 starting `978` converts back to.
 *
 * @param isbn - An ISBN-13.
 * @returns The ISBN-10, or `undefined` when it has none.
 */
function isbn10Of(isbn: string): string | undefined {
  if (!isbn.startsWith("978")) return undefined;
  const body = isbn.slice(3, 12);
  let sum = 0;
  for (let i = 0; i < 9; i++) sum += Number(body[i]) * (10 - i);
  const check = (11 - (sum % 11)) % 11;
  return body + (check === 10 ? "X" : String(check));
}

/**
 * Checks one record against the ABI's rules and the body it came from.
 *
 * @param record - The record.
 * @param mentioned - The body's strings, as {@link mentionedStrings} reads them.
 * @param needsIdentifier - Whether the record must carry an identifier.
 */
function checkRecord(
  record: MetadataRecord,
  mentioned: Set<string>,
  needsIdentifier: boolean,
): void {
  checkText(record.title, "title", 1024);
  if (record.subtitle !== undefined) {
    checkText(record.subtitle, "subtitle", 1024);
    assert.notEqual(record.subtitle, record.title);
  }
  if (record.description !== undefined)
    checkText(record.description, "description", MAX_DESCRIPTION);
  if (record.publisher !== undefined) checkText(record.publisher, "publisher", 512);
  if (record.coverUrl !== undefined) assert.equal(new URL(record.coverUrl).protocol, "https:");
  if (record.url !== undefined) {
    assert.match(record.url, /^https:\/\/hardcover\.app\/books\/[a-z0-9][a-z0-9-]*$/i);
  }
  if (record.language !== undefined) assert.match(record.language, /^[a-z]{2,3}$/);
  if (record.publishedAt !== undefined)
    assert.match(record.publishedAt, /^\d{4}(-\d{2}(-\d{2})?)?$/);
  if (record.ratingOverall !== undefined) {
    assert.ok(record.ratingOverall > 0 && record.ratingOverall <= 5);
  }
  if (record.ratingCount !== undefined) {
    assert.ok(Number.isInteger(record.ratingCount) && record.ratingCount >= 1);
  }
  if (record.lengthMinutes !== undefined) {
    assert.equal(record.mediaKind, "audio");
    assert.ok(Number.isInteger(record.lengthMinutes) && record.lengthMinutes >= 1);
  }
  const kinds: Record<string, string> = {
    audio: "narration",
    ebook: "text",
    print: "text",
  };
  assert.equal(record.expressionKind, kinds[record.mediaKind]);
  if (needsIdentifier) assert.ok(record.identifiers.length > 0, "record without identifier");
  for (const id of record.identifiers) {
    if (id.scheme === "isbn") {
      assert.match(id.value, /^\d{13}$/);
      const ten = isbn10Of(id.value);
      assert.ok(
        mentioned.has(id.value) || (ten !== undefined && mentioned.has(ten)),
        `ISBN ${id.value} is not in the body`,
      );
    } else {
      assert.equal(id.scheme, "asin");
      assert.match(id.value, /^[A-Z0-9]{10}$/);
      assert.ok(mentioned.has(id.value), `ASIN ${id.value} is not in the body`);
    }
  }
  assert.ok(record.credits.length <= MAX_CREDITS);
  const pairs = new Set<string>();
  for (const credit of record.credits) {
    checkText(credit.name, "credit name", 256);
    const pair = `${credit.role}\u0000${credit.name}`;
    assert.ok(!pairs.has(pair), "repeated credit");
    pairs.add(pair);
    if (credit.storeContributorId !== undefined) {
      assert.match(credit.storeContributorId, /^[1-9]\d*$/);
    }
  }
  assert.ok(record.genres.length <= MAX_GENRES);
  for (const genre of record.genres) {
    assert.equal(genre.path.length, 1);
    checkText(genre.path[0]?.name ?? "", "genre", 128);
  }
  assert.ok(record.seriesEntries.length <= MAX_SERIES);
  for (const series of record.seriesEntries) checkText(series.name, "series", 512);
}

/**
 * Runs `map` on a body; a refusal must be a `ProviderFailure`.
 *
 * @param map - The mapping under test.
 * @param body - Parsed body.
 * @returns The mapped value, or `undefined` when refused.
 */
function attempt<T>(map: (body: unknown) => T, body: unknown): T | undefined {
  try {
    return map(body);
  } catch (err) {
    assert.ok(err instanceof ProviderFailure, `unexpected ${String(err)}`);
    assert.ok(err.code === "unavailable" || err.code === "unauthorized");
    return undefined;
  }
}

/**
 * Whether the oracle expects a body to be refused: it is not an object, or
 * it has no `data` object.
 *
 * @param body - Parsed body.
 * @returns `true` when the mapping must throw.
 */
function refused(body: unknown): boolean {
  return !isObject(body) || !isObject(body["data"]);
}

/** The lookup plan the corpus is mapped under. */
const LOOKUP = planLookup({
  credential: NO_ACCOUNT,
  identifiers: [
    { scheme: "isbn", value: "9780593135204" },
    { scheme: "asin", value: "B08G9PRS1K", marketplace: "us" },
  ],
  limit: 20,
});

/**
 * Checks a lookup answer against the oracle.
 *
 * @param body - Parsed body.
 */
function checkLookup(body: unknown): void {
  const records = attempt((b) => recordsFromLookup(b, LOOKUP), body);
  assert.equal(records === undefined, refused(body));
  if (records === undefined) return;
  assert.ok(records.length <= LOOKUP.limit);
  const mentioned = mentionedStrings(body);
  for (const record of records) {
    checkRecord(record, mentioned, true);
    for (const id of record.identifiers) {
      if (id.scheme === "asin" && id.marketplace !== undefined)
        assert.equal(id.value, "B08G9PRS1K");
    }
  }
  assert.deepEqual(recordsFromLookup(structuredClone(body), LOOKUP), records, "not deterministic");
}

/** The search plan the corpus is mapped under. */
const SEARCH = planSearch({ credential: NO_ACCOUNT, title: "Project Hail Mary", limit: 5 });

/**
 * Checks a search answer against the oracle.
 *
 * @param body - Parsed body.
 */
function checkSearch(body: unknown): void {
  const records = attempt((b) => recordsFromSearch(b, SEARCH), body);
  const data = isObject(body) ? body["data"] : undefined;
  const search = isObject(data) ? data["search"] : undefined;
  const badSearch = search !== null && search !== undefined && !isObject(search);
  assert.equal(records === undefined, refused(body) || badSearch);
  if (records === undefined) return;
  assert.ok(records.length <= SEARCH.limit);
  const mentioned = mentionedStrings(body);
  for (const record of records) {
    checkRecord(record, mentioned, false);
    assert.deepEqual(record.identifiers, []);
    const have = record.title.toLowerCase();
    assert.ok(have.includes(SEARCH.titleFilter) || SEARCH.titleFilter.includes(have));
  }
}

/** The `editions` request the corpus is mapped under. */
const EDITIONS: MetadataEditionsParams = {
  credential: NO_ACCOUNT,
  identifiers: [
    { scheme: "isbn", value: "0593135202" },
    { scheme: "isbn", value: "9780593135204" },
    { scheme: "asin", value: "B08G9PRS1K" },
    { scheme: "openLibraryWork", value: "OL1W" },
  ],
  mediaKinds: ["audio", "ebook"],
};

/** Its plan. */
const PLACEMENT = planEditions(EDITIONS);

/**
 * Checks groups against the host's own `editions` reply rules.
 *
 * @param groups - The groups.
 * @param mentioned - The body's strings.
 */
function checkGroups(groups: MetadataEditionGroup[], mentioned: Set<string>): void {
  assert.ok(groups.length <= EDITIONS.identifiers.length);
  const answered: unknown[] = [];
  for (const group of groups) {
    assert.ok(EDITIONS.identifiers.includes(group.identifier), "group for an unasked identifier");
    assert.ok(!answered.includes(group.identifier), "identifier answered twice");
    answered.push(group.identifier);
    assert.deepEqual(group.workIdentifiers, []);
    assert.ok(group.editions.length <= MAX_GROUP_EDITIONS);
    for (const edition of group.editions) {
      assert.ok(EDITIONS.mediaKinds.includes(edition.mediaKind), "unwanted carrier");
      checkRecord(edition, mentioned, true);
    }
    assert.ok(group.otherIdentifiers.length <= MAX_GROUP_IDENTIFIERS);
    const others = new Set(group.otherIdentifiers.map((id) => id.value));
    assert.equal(others.size, group.otherIdentifiers.length, "repeated other identifier");
    for (const id of group.otherIdentifiers) {
      assert.equal(id.scheme, "isbn");
      assert.match(id.value, /^\d{13}$/);
    }
  }
}

/**
 * Checks a placement answer against the oracle.
 *
 * @param body - Parsed body.
 */
function checkPlacement(body: unknown): void {
  const groups = attempt((b) => groupsFromPlacement(b, PLACEMENT), body);
  assert.equal(groups === undefined, refused(body));
  if (groups === undefined) return;
  checkGroups(groups, mentionedStrings(body));
}

/**
 * Replays a corpus, then fuzzes it.
 *
 * @param dir - Corpus directory under `fuzz/`.
 * @param check - The oracle for one parsed body.
 * @param salt - Mixed into the seed so corpora get different streams.
 */
function fuzz(dir: string, check: (body: unknown) => void, salt: number): void {
  const seeds = seedsOf(dir);
  test(`${dir}: every seed passes the oracle`, () => {
    assert.ok(seeds.size > 0);
    for (const [name, json] of seeds) {
      try {
        check(JSON.parse(json) as unknown);
      } catch (err) {
        assert.fail(`seed ${name}: ${String(err)}`);
      }
    }
  });
  test(`${dir}: mutated seeds pass the oracle`, () => {
    const rand = prng(SEED ^ salt);
    const parsed = [...seeds.values()].map((s) => JSON.parse(s) as unknown);
    for (let i = 0; i < ITERATIONS; i++) {
      const base = pick([...seeds.values()], rand);
      let input: string;
      let body: unknown;
      if (rand() < 0.75) {
        body = mutateTree(JSON.parse(base) as unknown, parsed, rand);
        input = JSON.stringify(body) ?? "null";
      } else {
        input = mutateText(base, rand);
        try {
          body = JSON.parse(input) as unknown;
        } catch {
          continue;
        }
      }
      try {
        check(body);
      } catch (err) {
        assert.fail(
          `FUZZ_SEED=${SEED} iteration ${i} input ${input.slice(0, 4000)}: ${String(err)}`,
        );
      }
    }
  });
}

/** What a token, code or id may be, restated for the oracle. */
const TOKEN = /^[!-~]{1,4096}$/;

/**
 * The origin of `text` as a URL, or `undefined`.
 *
 * @param text - Candidate.
 * @returns The origin.
 */
function originOf(text: unknown): string | undefined {
  if (typeof text !== "string") return undefined;
  try {
    return new URL(text).origin;
  } catch {
    return undefined;
  }
}

/**
 * Checks a relay registration answer: an accepted session repeats the
 * body, its `state` is its id, and every URL it follows is on the relay.
 *
 * @param body - Parsed body.
 */
function checkRelaySession(body: unknown): void {
  for (const pickup of [false, true]) {
    const session = parseRelaySession(body, pickup);
    if (session === undefined) continue;
    const raw = body as Record<string, unknown>;
    assert.equal(session.session, raw["session"]);
    assert.equal(raw["state"], session.session, "state is not the session id");
    assert.equal(raw["issuer"], ISSUER);
    assert.equal(session.redirectUri, `${RELAY_ORIGIN}/v1/hardcover`);
    assert.equal(session.startUrl, raw["startUrl"]);
    assert.equal(originOf(session.startUrl), RELAY_ORIGIN, "start URL off the relay");
    assert.match(session.clientId, TOKEN);
    assert.equal(session.pickup !== undefined, pickup);
    if (session.pickup !== undefined) {
      assert.equal(session.pickup.url, raw["pickupUrl"]);
      assert.equal(originOf(session.pickup.url), RELAY_ORIGIN, "pickup URL off the relay");
      assert.match(session.pickup.secret, TOKEN);
    }
  }
}

/**
 * Checks a redirect-mode callback: an accepted one is this session's
 * callback path, carries its state, and a code names Hardcover as issuer.
 *
 * @param body - Parsed `{target, path, state}`.
 */
function checkCallbackTarget(body: unknown): void {
  if (typeof body !== "object" || body === null) return;
  const { target, path, state } = body as Record<string, unknown>;
  if (typeof target !== "string" || typeof path !== "string" || typeof state !== "string") return;
  const callback = parseCallbackTarget(target, path, state);
  if (callback === undefined) return;
  assert.ok(target.startsWith(`${path}/callback?`), "callback for another path");
  const query = new URLSearchParams(target.slice(target.indexOf("?") + 1));
  assert.equal(query.get("state"), state, "callback for another state");
  if (callback.kind === "error") {
    assert.equal(callback.error, query.get("error"));
  } else {
    assert.equal(query.get("error"), null);
    assert.equal(query.get("iss"), ISSUER, "code from another issuer");
    assert.equal(callback.code, query.get("code"));
  }
  const tokenLike = callback.kind === "error" ? callback.error : callback.code;
  assert.match(tokenLike, TOKEN);
}

/**
 * Checks an opened pickup message: a code names Hardcover as issuer.
 *
 * @param body - Parsed body.
 */
function checkPickupMessage(body: unknown): void {
  const callback = parsePickupMessage(body);
  if (callback === undefined) return;
  const raw = body as Record<string, unknown>;
  if (callback.kind === "error") {
    assert.equal(callback.error, raw["error"]);
  } else {
    assert.ok(!("error" in raw));
    assert.equal(raw["iss"], ISSUER, "code from another issuer");
    assert.equal(callback.code, raw["code"]);
  }
}

/** The clock the token oracle reads. */
const NOW_MS = 1_765_000_000_000;

/**
 * Checks a token answer: an accepted one is a bearer token that has not
 * expired, lives at most a year, and keeps the old refresh token only when
 * Hardcover sent none.
 *
 * @param body - Parsed body.
 */
function checkTokenReply(body: unknown): void {
  for (const previous of [undefined, "refresh-old"]) {
    const creds = parseTokenReply(body, "client-1", NOW_MS, previous);
    if (creds === undefined) continue;
    const raw = body as Record<string, unknown>;
    assert.equal(String(raw["token_type"]).toLowerCase(), "bearer");
    assert.equal(creds.accessToken, raw["access_token"]);
    assert.equal(creds.refreshToken, raw["refresh_token"] ?? previous);
    assert.match(creds.accessToken, TOKEN);
    assert.match(creds.refreshToken, TOKEN);
    assert.equal(creds.clientId, "client-1");
    assert.ok(typeof raw["expires_in"] === "number" && raw["expires_in"] > 0);
    assert.ok(creds.expiresAtMs > NOW_MS - 1000 && Number.isSafeInteger(creds.expiresAtMs));
    assert.ok(creds.expiresAtMs <= NOW_MS + 366 * 24 * 3600 * 1000, "lifetime over a year");
  }
}

/**
 * Checks the credential blob: an accepted one is version 1, repeats its
 * fields, and survives a round trip.
 *
 * @param body - Parsed body.
 */
function checkCredentials(body: unknown): void {
  const bytes = new TextEncoder().encode(JSON.stringify(body) ?? "null");
  const creds = decodeCredentials(bytes);
  if (creds === undefined) return;
  const raw = body as Record<string, unknown>;
  assert.equal(raw["v"], 1);
  for (const field of ["accessToken", "refreshToken", "clientId"] as const) {
    assert.equal(creds[field], raw[field]);
    assert.match(creds[field], TOKEN);
  }
  assert.equal(creds.expiresAtMs, raw["expiresAtMs"]);
  assert.deepEqual(decodeCredentials(encodeCredentials(creds)), creds, "round trip changed it");
}

/**
 * Checks a `me` answer: the account id is Hardcover's positive user id in
 * decimal.
 *
 * @param body - Parsed body.
 */
function checkMe(body: unknown): void {
  const me = parseMe(body);
  if (me === undefined) return;
  assert.match(me.id, /^[1-9]\d*$/);
  const data = (body as { data: { me: unknown } }).data.me;
  const first = (Array.isArray(data) ? data[0] : data) as Record<string, unknown>;
  assert.equal(me.id, String(first["id"]));
  assert.ok(me.username === "" || me.username === first["username"]);
  assert.ok(me.username.length <= 256);
}

fuzz("lookup_response", checkLookup, 0x11);
fuzz("search_response", checkSearch, 0x22);
fuzz("placement_response", checkPlacement, 0x33);
fuzz("relay_session", checkRelaySession, 0x44);
fuzz("callback_target", checkCallbackTarget, 0x55);
fuzz("pickup_message", checkPickupMessage, 0x66);
fuzz("token_reply", checkTokenReply, 0x77);
fuzz("credentials", checkCredentials, 0x88);
fuzz("me_response", checkMe, 0x99);
