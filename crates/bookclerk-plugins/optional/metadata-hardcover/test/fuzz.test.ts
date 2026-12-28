/**
 * Fuzzing for the Hardcover response mapping, as the fuzzing ADR asks of
 * boundaries outside the Rust workspace (docs/adr/untrusted-input-fuzzing.md,
 * decision 6).
 *
 * Each seed in `fuzz/lookup_response/`, `fuzz/search_response/` and
 * `fuzz/placement_response/`, and in the sign-in corpora
 * (`fuzz/relay_session/`, `fuzz/finish_form/`, `fuzz/pickup_reply/`,
 * `fuzz/pickup_message/`,
 * `fuzz/token_reply/`, `fuzz/credentials/` and `fuzz/me_response/`), and in
 * the personal-state corpora (`fuzz/match_response/`,
 * `fuzz/shelf_response/`, `fuzz/wanted_rows/`, `fuzz/wanted_books/` and
 * `fuzz/mutation_response/`), is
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
  MAX_PERSONAL_TITLES,
  MAX_REVIEW_TEXT,
  booksFromMatch,
  knownBook,
  mutationAnswers,
  planMatch,
  shelfFromBody,
} from "../src/personal.ts";
import {
  MAX_WANTED_IDENTIFIERS,
  MAX_WANTED_TITLE,
  WANTED_PAGE,
  wantedRowsFromBody,
  wantedTitlesFromBody,
} from "../src/wanted.ts";
import {
  ISSUER,
  RELAY_ORIGIN,
  decodeCredentials,
  encodeCredentials,
  parseFinishForm,
  parseMe,
  parsePickupMessage,
  parsePickupReply,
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
  "byEdition",
  "book_id",
  "me",
  "user_books",
  "status_id",
  "review_markdown",
  "review_raw",
  "reviewed_at",
  "updated_at",
  "user_book_reads",
  "started_at",
  "finished_at",
  "books",
  "audio",
  "other",
  "r0",
  "r1",
  "r2",
  "error",
  "form",
  "status",
  "sealed",
  "left",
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
  "code=",
  "&",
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

/**
 * Whether the oracle expects a shelf read to fail: not a GraphQL answer,
 * any error beside the data, or no `me.user_books` list (`me` may be a
 * one-row list).
 *
 * @param body - Parsed body.
 * @returns True when the read must throw.
 */
function refusedShelf(body: unknown): boolean {
  if (refused(body) || !isObject(body)) return true;
  const errors = body["errors"];
  if (Array.isArray(errors) && errors.length > 0) return true;
  const data = body["data"];
  if (!isObject(data)) return true;
  const raw = data["me"];
  const me = Array.isArray(raw) ? raw[0] : raw;
  return !isObject(me) || !Array.isArray(me["user_books"]);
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
  const session = parseRelaySession(body);
  if (session === undefined) return;
  const raw = body as Record<string, unknown>;
  assert.equal(session.session, raw["session"]);
  assert.equal(raw["state"], session.session, "state is not the session id");
  assert.equal(raw["issuer"], ISSUER);
  assert.equal(session.redirectUri, `${RELAY_ORIGIN}/v1/hardcover`);
  assert.equal(session.startUrl, raw["startUrl"]);
  assert.equal(originOf(session.startUrl), RELAY_ORIGIN, "start URL off the relay");
  assert.match(session.clientId, TOKEN);
  assert.equal(session.pickup.url, raw["pickupUrl"]);
  assert.equal(originOf(session.pickup.url), RELAY_ORIGIN, "pickup URL off the relay");
  assert.match(session.pickup.secret, TOKEN);
}

/**
 * Checks the finish-code form: a code comes from exactly one `code` field
 * and has its letters in order, with only spaces and hyphens between them.
 *
 * @param body - Parsed `{form}`.
 */
function checkFinishForm(body: unknown): void {
  if (typeof body !== "object" || body === null) return;
  const { form } = body as Record<string, unknown>;
  if (typeof form !== "string") return;
  const code = parseFinishForm(new TextEncoder().encode(form));
  const fields = [...new URLSearchParams(form)].filter(([name]) => name === "code");
  const typed = fields.length === 1 ? (fields[0]?.[1] ?? "") : "";
  let letters = "";
  for (const ch of typed) if (ch !== "-" && ch.trim() !== "") letters += ch.toUpperCase();
  const valid =
    letters.length === 8 &&
    [...letters].every((ch) => ch >= "A" && ch <= "Z" && !"AEIOUY".includes(ch));
  if (new TextEncoder().encode(form).length <= 1024 && wellFormed(form))
    assert.equal(code, valid ? letters : undefined);
  else if (code !== undefined) assert.match(code, /^[A-Z]{8}$/);
}

/**
 * Checks the relay's answer to a finish code: a sealed message only from a
 * 200 that has one, and a count of tries only from a 422 with a small one.
 *
 * @param body - Parsed `{status, body}`.
 */
function checkPickupReply(body: unknown): void {
  if (typeof body !== "object" || body === null) return;
  const { status, body: value } = body as Record<string, unknown>;
  if (typeof status !== "number") return;
  const reply = parsePickupReply(status, value);
  const raw = isObject(value) ? value : {};
  switch (reply.kind) {
    case "sealed":
      assert.equal(status, 200);
      assert.equal(reply.sealed, raw["sealed"]);
      assert.match(reply.sealed, TOKEN);
      break;
    case "wrong":
      assert.equal(status, 422);
      assert.equal(reply.left, raw["left"]);
      assert.ok([0, 1, 2, 3, 4].includes(reply.left));
      break;
    case "pending":
      assert.equal(status, 409);
      break;
    case "gone":
      assert.ok(status === 403 || status === 404);
      break;
    case "busy":
      assert.ok(![403, 404, 409].includes(status));
      break;
  }
}

/**
 * Checks an opened pickup message: a code names Hardcover as issuer.
 *
 * @param body - Parsed body.
 */
function checkPickupMessage(body: unknown): void {
  const code = parsePickupMessage(body);
  if (code === undefined) return;
  const raw = body as Record<string, unknown>;
  assert.equal(raw["iss"], ISSUER, "code from another issuer");
  assert.equal(code, raw["code"]);
  assert.match(code, TOKEN);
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

/** The titles the match corpus is mapped under. */
const MATCH = planMatch([
  { productId: "e", identifiers: [{ scheme: "hardcoverEdition", value: "31" }], storeRef: "" },
  { productId: "i", identifiers: [{ scheme: "isbn", value: "9780143127741" }], storeRef: "" },
  { productId: "a", identifiers: [{ scheme: "asin", value: "B00ABC1234" }], storeRef: "" },
  { productId: "k", identifiers: [{ scheme: "isbn", value: "9780143127741" }], storeRef: "5" },
]);

/** A Hardcover id as the mappings give it: a positive decimal safe integer. */
const ID = /^[1-9]\d{0,15}$/;

/**
 * Checks a match answer: only asked titles are named, a title with a known
 * book keeps it, every other book is one the answer listed, and no book
 * answers for two titles.
 *
 * @param body - Parsed body.
 */
function checkMatch(body: unknown): void {
  const books = attempt((b) => booksFromMatch(b, MATCH), body);
  assert.equal(books === undefined, refused(body));
  if (books === undefined) return;
  const mentioned = new Set<string>();
  const stack: unknown[] = [body];
  while (stack.length > 0) {
    const v = stack.pop();
    if (typeof v === "number" || typeof v === "string") mentioned.add(String(v));
    else if (typeof v === "object" && v !== null) stack.push(...Object.values(v));
  }
  for (const [productId, book] of books) {
    const title = MATCH.titles.find((t) => t.productId === productId);
    assert.ok(title !== undefined, `unasked ${productId}`);
    assert.match(book, ID);
    const known = knownBook(title);
    if (known !== undefined) assert.equal(book, known);
    else assert.ok(mentioned.has(book), `book ${book} is not in the answer`);
  }
  const values = [...books.values()];
  assert.equal(new Set(values).size, values.length, "a book answers for two titles");
  assert.equal(books.get("k"), "5");
}

/**
 * Checks a shelf answer: rows are keyed by their book, ids are Hardcover
 * ids, ratings are half stars, days are real dates, and texts are capped.
 *
 * @param body - Parsed body.
 */
function checkShelf(body: unknown): void {
  const shelf = attempt(shelfFromBody, body);
  assert.equal(shelf === undefined, refusedShelf(body));
  if (shelf === undefined) return;
  assert.ok(shelf.size <= MAX_PERSONAL_TITLES * 4);
  for (const [book, row] of shelf) {
    assert.equal(row.bookId, book);
    assert.match(row.id, ID);
    assert.match(book, ID);
    if (row.readId !== undefined) assert.match(row.readId, ID);
    assert.ok(["unknown", "wantToRead", "reading", "read", "didNotFinish"].includes(row.status));
    if (row.halves !== undefined)
      assert.ok(Number.isInteger(row.halves) && row.halves >= 1 && row.halves <= 10);
    for (const d of [row.startedOn, row.finishedOn]) {
      if (d === undefined) continue;
      assert.match(d, /^\d{4}-\d{2}-\d{2}$/);
      assert.equal(new Date(`${d}T00:00:00Z`).toISOString().slice(0, 10), d, "not a real date");
    }
    if (row.review !== undefined) {
      assert.ok(row.review.length > 0 && row.review.length <= MAX_REVIEW_TEXT);
      assert.ok(wellFormed(row.review));
      assert.equal(row.review, row.review.trim());
    }
    for (const at of [row.updatedAtMs, row.reviewedAtMs]) {
      if (at !== undefined) assert.ok(Number.isFinite(at) && at > 0);
    }
  }
}

/** The cursor the fuzzed shelf page was asked with. */
const WANTED_CURSOR = "69";

/**
 * Checks a want-to-read page: only books the rows name, each once, and a
 * next page exactly after a full one, further on than the last.
 *
 * @param body - Parsed body.
 */
function checkWantedRows(body: unknown): void {
  const page = attempt((b) => wantedRowsFromBody(b, WANTED_CURSOR), body);
  if (refusedShelf(body)) assert.equal(page, undefined);
  if (page === undefined) return;
  assert.ok(page.books.length <= WANTED_PAGE);
  assert.equal(new Set(page.books).size, page.books.length);
  for (const book of page.books) assert.match(book, ID);
  const data = (body as { data: { me: unknown } }).data;
  const me = (Array.isArray(data.me) ? data.me[0] : data.me) as { user_books: unknown[] };
  assert.equal(page.nextCursor !== "", me.user_books.length >= WANTED_PAGE);
  if (page.nextCursor !== "") {
    assert.match(page.nextCursor, ID);
    assert.ok(Number(page.nextCursor) > Number(WANTED_CURSOR));
  }
}

/**
 * Checks the titles of a want-to-read page against the ABI's rules for a
 * wanted title: the host refuses a whole page that breaks one.
 *
 * @param body - Parsed body.
 */
function checkWantedBooks(body: unknown): void {
  const asked = ["7", "8", "9"];
  const titles = attempt((b) => wantedTitlesFromBody(b, asked), body);
  const answer = body as { data?: { books?: unknown }; errors?: unknown } | null;
  const errors = answer?.errors;
  if (!Array.isArray(answer?.data?.books) || (Array.isArray(errors) && errors.length > 0)) {
    assert.equal(titles, undefined);
  }
  if (titles === undefined) return;
  const bytes = (value: string): number => new TextEncoder().encode(value).byteLength;
  const checkLine = (value: string, max: number): void => {
    assert.ok(value.trim() !== "" && bytes(value) <= max && wellFormed(value));
    assert.ok(!/[\u0000-\u001F\u007F-\u009F]/.test(value), "a control character");
  };
  const refs = titles.map((title) => title.storeRef);
  assert.deepEqual(
    refs,
    asked.filter((book) => refs.includes(book)),
    "not in shelf order, each once",
  );
  for (const title of titles) {
    checkLine(title.title, MAX_WANTED_TITLE);
    assert.ok(title.authors.length <= MAX_CREDITS);
    for (const name of title.authors) checkLine(name, 256);
    assert.deepEqual(title.identifiers[0], { scheme: "hardcoverBook", value: title.storeRef });
    for (const ids of [title.identifiers, title.otherIdentifiers]) {
      assert.ok(ids.length <= MAX_WANTED_IDENTIFIERS);
      for (const id of ids) {
        const shape =
          id.scheme === "isbn" ? /^\d{13}$/ : id.scheme === "asin" ? /^[A-Z0-9]{10}$/ : ID;
        assert.match(id.value, shape);
      }
    }
    if (title.coverUrl !== undefined) {
      assert.match(title.coverUrl, /^https:\/\/[a-z0-9.-]*[a-z-][a-z0-9-]*(?::\d+)?\//);
      assert.ok(bytes(title.coverUrl) <= 2048);
    }
  }
}

/**
 * Checks a mutation answer: answers only for the steps sent, ids are
 * Hardcover ids, errors are short and printable.
 *
 * @param body - Parsed body.
 */
function checkMutation(body: unknown): void {
  const answers = attempt((b) => mutationAnswers(b, "r", 3), body);
  assert.equal(answers === undefined, refused(body));
  if (answers === undefined) return;
  for (const [n, answer] of answers) {
    assert.ok(n >= 0 && n < 3);
    if (answer.id !== undefined) assert.match(answer.id, ID);
    if (answer.error !== undefined) assert.match(answer.error, /^[ -~]{1,200}$/);
  }
}

fuzz("lookup_response", checkLookup, 0x11);
fuzz("search_response", checkSearch, 0x22);
fuzz("placement_response", checkPlacement, 0x33);
fuzz("relay_session", checkRelaySession, 0x44);
fuzz("finish_form", checkFinishForm, 0x55);
fuzz("pickup_reply", checkPickupReply, 0x5a);
fuzz("pickup_message", checkPickupMessage, 0x66);
fuzz("token_reply", checkTokenReply, 0x77);
fuzz("credentials", checkCredentials, 0x88);
fuzz("me_response", checkMe, 0x99);
fuzz("match_response", checkMatch, 0xaa);
fuzz("shelf_response", checkShelf, 0xbb);
fuzz("mutation_response", checkMutation, 0xcc);
fuzz("wanted_rows", checkWantedRows, 0xdd);
fuzz("wanted_books", checkWantedBooks, 0xee);
