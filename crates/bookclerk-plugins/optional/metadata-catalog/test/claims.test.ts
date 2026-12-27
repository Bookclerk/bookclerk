/** Unit tests for the run that contributes what stores say about editions. */

import assert from "node:assert/strict";
import { test } from "node:test";

import { createTestKv, type TestKv } from "@bookclerk/plugin-sdk/testkit";

import {
  claimListings,
  claimOf,
  CLAIM_LIMITS,
  parseSaid,
  type ClaimResult,
  type StoredListing,
} from "../src/claims.ts";
import { INTAKE_PATHS, IntakeFailure, MAX_CLAIMS, parseClaimAnswers } from "../src/intake.ts";
import { MAX_SKIPS, RUN_MS, SETTLED_SECONDS, SKIPPED_SECONDS, WALK_MS } from "../src/walk.ts";
import { HOBBIT, isbn, KEY, languageOf, standin, type Standin } from "./support/intake.ts";

/** A library's store listings. */
class Shelf {
  /** The listings, in the order it gives them. */
  readonly listings: StoredListing[] = [];
  /** The cursors it was asked with; the first page's is empty. */
  readonly asked: string[] = [];
  /** The plugin's notes. */
  readonly notes: TestKv;
  /** Listings on a page. */
  readonly page: number;

  /**
   * Creates an empty shelf.
   *
   * @param now - The clock its notes expire by.
   * @param page - Listings on a page.
   */
  constructor(now: () => number, page = 100) {
    this.notes = createTestKv({ now });
    this.page = page;
  }

  /**
   * Adds editions that differ by their ISBN.
   *
   * @param count - How many.
   */
  add(count: number): void {
    for (let n = 0; n < count; n++) {
      const value = isbn(this.listings.length);
      this.listings.push({ ...HOBBIT, identifiers: [{ scheme: "isbn", value }] });
    }
  }

  /**
   * Lists the listings.
   *
   * @param query - Where to continue.
   * @returns One page.
   */
  async list(query: {
    cursor?: string;
  }): Promise<{ readonly listings: readonly StoredListing[]; readonly cursor?: string }> {
    this.asked.push(query.cursor ?? "");
    const at = Number(query.cursor ?? 0);
    const next = at + this.page;
    return {
      listings: this.listings.slice(at, next),
      ...(next < this.listings.length ? { cursor: String(next) } : {}),
    };
  }
}

/**
 * Runs once.
 *
 * @param service - The catalog.
 * @param shelf - The library.
 * @param stopped - Whether the host asked the run to stop.
 * @returns What the run did.
 */
function run(
  service: Standin,
  shelf: Shelf,
  stopped: () => boolean = () => false,
): Promise<ClaimResult> {
  return claimListings({
    intake: service.intake,
    key: KEY,
    listings: shelf,
    language: languageOf,
    notes: shelf.notes,
    now: service.now,
    sleep: service.sleep,
    stopped,
  });
}

/**
 * What a listing states, by the facts that differ from {@link HOBBIT}.
 *
 * @param change - The differing fields.
 * @returns The claim, or `undefined`.
 */
function stated(change: Partial<StoredListing>): ReturnType<typeof claimOf> {
  return claimOf({ ...HOBBIT, ...change }, languageOf);
}

test("a listing is stated with all its facts", () => {
  assert.deepEqual(claimOf(HOBBIT, languageOf), {
    kind: "edition",
    source: "bookclerk/bookclerk-plugin-source-audible",
    ids: [
      ["asin", "B0036I54I6"],
      ["isbn", "9780593135204"],
    ],
    data: {
      title: "The Hobbit",
      subtitle: "Or There and Back Again",
      authors: ["J. R. R. Tolkien"],
      narrators: ["Rob Inglis"],
      publisher: "Recorded Books",
      published: "2012-10-08",
      minutes: 666,
      language: "en",
      abridged: false,
      media: "audio",
      series: [{ name: "Middle-earth", position: "1" }],
    },
  });
});

test("a fact the store does not give, or the catalog would not take, is left out", () => {
  const { identifiers, sourcePackage } = HOBBIT;
  const bare: StoredListing = {
    identifiers,
    ...(sourcePackage === undefined ? {} : { sourcePackage }),
    mediaKind: "unspecified",
    title: "  The \u00a0Hobbit\u200b\n",
    subtitle: " ",
    authors: ["", " "],
    narrators: [],
    series: [{ name: " " }],
    publisher: "x".repeat(CLAIM_LIMITS.name + 1),
    publishedAt: "October 2012",
    lengthMinutes: 0,
    language: "Quenya",
    abridgement: "unknown",
  };
  assert.deepEqual(claimOf(bare, languageOf)?.data, { title: "The Hobbit" });
  const facts = (change: Partial<StoredListing>) => stated(change)?.data;
  for (const [publishedAt, published] of [
    ["2012", "2012"],
    ["2012-10", "2012-10"],
    ["2012-10-08 00:00", "2012-10-08"],
    ["2012-13-01", undefined],
    ["2012-10-08x", undefined],
  ] as const)
    assert.equal(facts({ publishedAt })?.published, published, publishedAt);
  assert.equal(facts({ abridgement: "abridged" })?.abridged, true);
  assert.equal(facts({ lengthMinutes: 1.5 })?.minutes, undefined);
  assert.equal(facts({ lengthMinutes: CLAIM_LIMITS.minutes + 1 })?.minutes, undefined);
  // Part of a cast is not what the store says.
  assert.equal(facts({ authors: Array(17).fill("A") })?.authors, undefined);
  assert.equal(facts({ narrators: ["A", "x".repeat(201)] })?.narrators, undefined);
  assert.equal(facts({ narrators: ["A", "\ud800"] })?.narrators, undefined);
  assert.equal(facts({ series: Array(9).fill({ name: "A" }) })?.series, undefined);
  assert.deepEqual(facts({ series: [{ name: "A", position: "volume the seventeenth" }] })?.series, [
    { name: "A" },
  ]);
  const cast = Array.from({ length: 64 }, (_, n) => `${n}${'"'.repeat(150)}`);
  const long = facts({ narrators: cast });
  assert.equal(long?.narrators, undefined);
  assert.deepEqual(long?.authors, HOBBIT.authors);
});

test("a listing without a public source, an id of the store's or a title is not stated", () => {
  const { sourcePackage: _, ...local } = HOBBIT;
  assert.equal(claimOf(local, languageOf), undefined);
  assert.equal(stated({ sourcePackage: "path:/home/me/plugin" }), undefined);
  assert.equal(stated({ title: " " }), undefined);
  assert.equal(stated({ title: "x".repeat(CLAIM_LIMITS.title + 1) }), undefined);
  const ids = (...pairs: [string, string][]) =>
    stated({ identifiers: pairs.map(([scheme, value]) => ({ scheme, value })) })?.ids;
  assert.equal(ids(), undefined);
  assert.equal(ids(["isbn", "9780593135205"], ["openLibraryEdition", "OL1M"]), undefined);
  assert.equal(ids(["sourceEdition", "olid:OL1M"], ["sourceEdition", "librarything:5"]), undefined);
  assert.equal(ids(["sourceEdition", "librivox:x"], ["sourceEdition", "-a:5"]), undefined);
  assert.equal(ids(["sourceEdition", "shop:a\u200bb"], ["sourceEdition", "shop"]), undefined);
  assert.equal(ids(["sourceEdition", `shop:${"x".repeat(129)}`]), undefined);
  assert.deepEqual(
    ids(
      ["sourceEdition", "shop:7:b"],
      ["sourceEdition", "librivox:12"],
      ["isbn", "1-60393-547-9"],
      ["asin", "b0036i54i6"],
      ["asin", "B0036I54I6"],
    )?.map((id) => id.join(" ")),
    ["asin B0036I54I6", "isbn 9781603935470", "shop 7:b"],
    "LibriVox's numbers are its own plugin's to state",
  );
  assert.deepEqual(
    stated({
      sourcePackage: "bookclerk/bookclerk-plugin-source-librivox",
      identifiers: [{ scheme: "sourceEdition", value: "librivox:12" }],
    })?.ids,
    [["librivox", "12"]],
  );
  const many = Array.from({ length: 9 }, (_, n): [string, string] => ["isbn", isbn(n)]);
  assert.equal(ids(...many)?.length, CLAIM_LIMITS.ids);
});

test("a first run registers and states every listing once, and the next only what changed", async () => {
  const service = await standin();
  const shelf = new Shelf(service.now, 60);
  shelf.add(MAX_CLAIMS + 1);
  // The same book on a second marketplace says nothing new.
  shelf.listings.splice(1, 0, shelf.listings[0] as StoredListing);
  assert.deepEqual(await run(service, shelf), { end: "walked", stated: MAX_CLAIMS + 1 });
  assert.deepEqual(
    service.taken.map(({ path, claims }) => [path, claims.length]),
    [
      [INTAKE_PATHS.keys, 0],
      [INTAKE_PATHS.claims, 59],
      [INTAKE_PATHS.claims, 42],
    ],
  );
  assert.deepEqual(await run(service, shelf), { end: "resting", stated: 0 });
  service.pass(WALK_MS);
  shelf.listings[5] = { ...(shelf.listings[5] as StoredListing), narrators: ["Andy Serkis"] };
  assert.deepEqual(await run(service, shelf), { end: "walked", stated: 1 });
  assert.deepEqual(service.taken.at(-1)?.claims[0]?.data.narrators, ["Andy Serkis"]);
  service.pass(SETTLED_SECONDS * 1000);
  assert.deepEqual(await run(service, shelf), { end: "walked", stated: MAX_CLAIMS + 1 });
});

test("a listing that changes back is stated again after a week", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const shelf = new Shelf(service.now);
  shelf.add(1);
  const [first] = shelf.listings as [StoredListing];
  const other = { ...first, narrators: ["Andy Serkis"] };
  const next = async (...listings: StoredListing[]): Promise<number> => {
    shelf.listings.splice(0, shelf.listings.length, ...listings);
    const { stated: count } = await run(service, shelf);
    service.pass(WALK_MS);
    return count;
  };
  assert.equal(await next(first), 1);
  assert.equal(await next(other), 1);
  assert.equal(await next(first), 0, "said a day ago");
  service.pass(SKIPPED_SECONDS * 1000);
  assert.equal(await next(first), 1);
  assert.deepEqual(service.taken.at(-1)?.claims[0]?.data.narrators, HOBBIT.narrators);
  assert.equal(await next(first, other), 0, "the first of two on a page speaks");
  assert.equal(await next(other, first), 1);
});

test("two listings of one edition that disagree do not replace each other every day", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const shelf = new Shelf(service.now, 1);
  shelf.add(1);
  shelf.listings.push({ ...(shelf.listings[0] as StoredListing), narrators: ["Andy Serkis"] });
  const counts: number[] = [];
  for (let day = 0; day < 7; day++) {
    counts.push((await run(service, shelf)).stated);
    service.pass(WALK_MS);
  }
  assert.deepEqual(counts, [2, 0, 0, 0, 0, 0, 0]);
});

test("what was said of an edition is read with care", () => {
  for (const text of [null, "1", "{", "{}", "null", '[1,["a"],["a","b"],[1,2]]'])
    assert.deepEqual(parseSaid(text), [], String(text));
  assert.deepEqual(parseSaid('[["a",1],["b"]]'), [["a", 1]]);
});

test("a page of more than one request goes out in batches", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const shelf = new Shelf(service.now, 250);
  shelf.add(201);
  await run(service, shelf);
  assert.deepEqual(
    service.taken.map(({ claims }) => claims.length),
    [100, 100, 1],
  );
});

test("a claim there is no room for is stated again in a week, the rest in ninety days", async () => {
  let answers: string[] | undefined = ["later", "known", "refused", "new word"];
  const service = await standin((path) =>
    path === INTAKE_PATHS.claims && answers ? Response.json({ answers }) : undefined,
  );
  service.keys.add(KEY);
  const shelf = new Shelf(service.now);
  shelf.add(4);
  assert.deepEqual(await run(service, shelf), { end: "walked", stated: 4 });
  answers = undefined;
  service.pass(WALK_MS);
  assert.deepEqual(await run(service, shelf), { end: "walked", stated: 0 });
  service.pass(SKIPPED_SECONDS * 1000);
  assert.deepEqual(await run(service, shelf), { end: "walked", stated: 1 });
  assert.deepEqual(service.taken[0]?.claims[0]?.ids, [["isbn", isbn(0)]]);
});

test("a listing the catalog does not understand holds no other back", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const shelf = new Shelf(service.now);
  shelf.add(10);
  const { intake } = service;
  const claim = intake.claim.bind(intake);
  intake.claim = (claims) =>
    claims.some(({ ids }) => ids[0]?.[1] === isbn(4))
      ? Promise.reject(new IntakeFailure("rejected", "odd claim"))
      : claim(claims);
  assert.deepEqual(await run(service, shelf), { end: "walked", stated: 9, skipped: 1 });
  intake.claim = () => Promise.reject(new IntakeFailure("rejected", "another language"));
  shelf.add(MAX_SKIPS + 2);
  service.pass(WALK_MS);
  assert.deepEqual(await run(service, shelf), { end: "rejected", stated: 0, skipped: MAX_SKIPS });
});

test("a run ends at the host's word, at its time and when the catalog is closed", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const shelf = new Shelf(service.now, 1);
  shelf.add(3);
  assert.deepEqual(await run(service, shelf, () => service.taken.length > 0), {
    end: "paused",
    stated: 1,
  });
  const late = claimListings({
    intake: service.intake,
    key: KEY,
    listings: shelf,
    language: languageOf,
    notes: shelf.notes,
    now: service.now,
    sleep: service.sleep,
    stopped: () => false,
    until: service.now(),
  });
  assert.deepEqual(await late, { end: "paused", stated: 0 });
  assert.deepEqual(shelf.asked, [""], "a run without time asks for nothing");
  const { list } = shelf;
  shelf.list = (query) => {
    service.pass(RUN_MS);
    return list.call(shelf, query);
  };
  assert.deepEqual(await run(service, shelf), { end: "paused", stated: 0 });

  const closed = await standin(() => new Response("", { status: 503 }));
  const other = new Shelf(closed.now);
  other.add(1);
  assert.deepEqual(await run(closed, other), { end: "closed", stated: 0 });
  assert.equal(closed.taken.length, 0);
});

test("claim answers are read with care", () => {
  assert.deepEqual(parseClaimAnswers({ answers: ["accepted", "send", 3] }, 3), [
    "accepted",
    "refused",
    "refused",
  ]);
  for (const body of [null, {}, { answers: [] }, { answers: "accepted" }])
    assert.throws(
      () => parseClaimAnswers(body, 1),
      (err) => err instanceof IntakeFailure && err.reason === "rejected",
    );
});
