// The `catalog` plugin's contributions against this Worker
// (docs/adr/global-catalog.md#fingerprint-intake, #edition-claims and
// #content-vectors).
//
// The plugin signs, offers, uploads and states with code of its own, so this
// test runs its hourly runs against the Worker's real routes and database,
// and reads what it states of mutated listings with the Worker's parser.

import assert from "node:assert/strict";
import { beforeEach, describe, it } from "vitest";

import {
  CLAIM_LIMITS,
  LABEL_SOURCES as LISTED_LABELS,
  claimListings,
  claimOf,
  type ClaimResult,
  type StoredListing,
} from "../../crates/bookclerk-plugins/optional/metadata-catalog/src/claims.ts";
import {
  contribute,
  type RunResult,
  type StoredCopy,
} from "../../crates/bookclerk-plugins/optional/metadata-catalog/src/contribute.ts";
import {
  contributeHeard,
  heardOf,
  type HeardResult,
  type StoredVector,
} from "../../crates/bookclerk-plugins/optional/metadata-catalog/src/heard.ts";
import * as plugin from "../../crates/bookclerk-plugins/optional/metadata-catalog/src/intake.ts";
import { ORIGIN } from "../../crates/bookclerk-plugins/optional/metadata-catalog/src/protocol.ts";
import { WALK_MS } from "../../crates/bookclerk-plugins/optional/metadata-catalog/src/walk.ts";
import { CONTENT_SPACES, MAX_CONTENT_VECTORS, parseContentRequest } from "./content-vector.ts";
import {
  KEY_HEADER,
  REGISTRATION_WORK_BITS,
  registrationText,
  signedText,
  SIGNATURE_HEADER,
  TIME_HEADER,
} from "./contributor.ts";
import {
  MAX_CLAIM_AUTHORS,
  MAX_CLAIM_IDS,
  MAX_CLAIM_MINUTES,
  MAX_CLAIM_NAME,
  MAX_CLAIM_NARRATORS,
  MAX_CLAIM_POSITION,
  MAX_CLAIM_SERIES,
  MAX_CLAIM_TITLE,
  LABEL_SOURCES,
  MAX_CLAIMS,
  MAX_FACTS_JSON,
  parseClaimRequest,
  statementJson,
} from "./edition-claim.ts";
import { MAX_OFFER_IDS, MAX_OFFERS } from "./fingerprint-offer.ts";
import { MAX_SOURCE_ID } from "./identifiers.ts";
import { inboxKey } from "./intake.ts";
import { HASH_MICROS, MAX_PRINT_BODY, PRINT_ALGORITHM, printBytes } from "./prints.ts";
import { base64Url } from "./session.ts";
import { choose, rng } from "./test-support/fuzz.ts";
import { emptyIntake } from "./test-support/intake-db.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import {
  CLAIMS_PATH,
  CONTENT_PATH,
  handle,
  KEYS_PATH,
  OFFER_PATH,
  PRINTS_PATH,
  type Deps,
  type Env,
} from "./worker.ts";

/** When the test starts, whole seconds. */
const NOW = 1_796_800_000;

/** The library's secret: the bytes 0 to 31. */
const SEED = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

/**
 * The nonce that proves SEED's key's work at NOW. Finding one takes a
 * minute, so it is written down.
 */
const NONCE = 9_715_418;

/** Objects of the bucket. */
let objects: Map<string, Uint8Array>;

/** The Worker's bindings. */
let env: Env;

/** The clock, milliseconds. */
let clock: number;

/**
 * Sends the plugin's request to the Worker.
 *
 * @param url - Its address.
 * @param init - The request.
 * @returns The Worker's answer.
 */
function send(url: string, init: RequestInit): Promise<Response> {
  const deps = {
    bucket: memoryBucket(objects),
    readBlock: () => assert.fail("no route here reads a block"),
    readRange: () => assert.fail("no route here reads a range"),
    now: () => Math.floor(clock / 1000),
  } satisfies Deps;
  return handle(new Request(url, init), env, deps);
}

/**
 * Waits without taking time.
 *
 * @param ms - How long.
 */
async function sleep(ms: number): Promise<void> {
  clock += ms;
}

/**
 * A fingerprint a library stores.
 *
 * @param seed - Which one.
 * @returns Its bytes and how the library lists it.
 */
async function print(
  seed: number,
): Promise<{ bytes: Uint8Array<ArrayBuffer>; file: StoredCopy["files"][number] }> {
  const hashes = Uint32Array.from({ length: 2000 }, (_, i) => Math.imul(seed + i, 0x9e3779b1));
  const bytes = printBytes(hashes);
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return {
    bytes,
    file: {
      algorithm: PRINT_ALGORITHM,
      digest: [...digest].map((byte) => byte.toString(16).padStart(2, "0")).join(""),
      hashes: hashes.length,
      durationMs: Math.round((hashes.length * HASH_MICROS) / 1000),
    },
  };
}

/**
 * Registers a key.
 *
 * @param signer - The key.
 * @param nonce - The nonce it proves its work with.
 * @returns The Worker's answer.
 */
async function register(signer: plugin.Signer, nonce: number): Promise<Response> {
  const url = `${ORIGIN}${KEYS_PATH}`;
  const text = new TextEncoder().encode(plugin.registrationText(url, signer.key, NOW, nonce));
  return send(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ v: 1, key: signer.key, at: NOW, nonce, sig: await signer.sign(text) }),
  });
}

/** An Audible listing with every fact. */
const LISTING: StoredListing = {
  identifiers: [
    { scheme: "asin", value: "B0036I54I6" },
    { scheme: "isbn", value: "9780593135204" },
    { scheme: "sourceEdition", value: "shop:12" },
  ],
  sourcePackage: "bookclerk/bookclerk-plugin-source-audible",
  mediaKind: "audio",
  title: "The Hobbit",
  subtitle: "Or There and Back Again",
  authors: ["J. R. R. Tolkien"],
  narrators: ["Rob Inglis", "Andy Serkis"],
  series: [{ name: "Middle-earth", position: "1" }],
  publisher: "Recorded Books",
  publishedAt: "2012-10-08",
  lengthMinutes: 666,
  language: "en",
  abridgement: "unabridged",
};

/**
 * A recording's vector as a library with the embedder lists it.
 *
 * @param values - The vector's numbers.
 * @param change - What differs from a whole book of two files.
 * @returns The vector.
 */
function heardBook(values: readonly number[], change: Partial<StoredVector> = {}): StoredVector {
  return {
    editionId: "e1",
    revision: "r1",
    store: "libro",
    files: ["ab".repeat(32), "cd".repeat(32)],
    model: `@embedder/${CONTENT_SPACES[0]?.model ?? ""}`,
    format: CONTENT_SPACES[0]?.format ?? 0,
    sampled: false,
    coveredMs: 36_000_000,
    vector: new Uint8Array(Float32Array.from(values).buffer),
    ...change,
  };
}

beforeEach(async () => {
  objects = new Map();
  clock = NOW * 1000;
  const limiter = { limit: () => Promise.resolve({ success: true }) };
  env = {
    TOKEN_SECRET: "c".repeat(40),
    LIMIT_BASIC: limiter,
    LIMIT_CONTRIBUTOR: limiter,
    LIMIT_STEWARD: limiter,
    B2_BUCKET: "unused",
    B2_KEY_ID: "unused",
    B2_APPLICATION_KEY: "unused",
    INTAKE: await emptyIntake(),
  };
});

describe("the catalog plugin's contributions", () => {
  it("share the Worker's constants and signed texts", () => {
    assert.deepEqual(plugin.INTAKE_PATHS, {
      keys: KEYS_PATH,
      offer: OFFER_PATH,
      prints: PRINTS_PATH,
      claims: CLAIMS_PATH,
      heard: CONTENT_PATH,
    });
    assert.equal(plugin.MAX_CLAIMS, MAX_CLAIMS);
    assert.equal(plugin.MAX_HEARD, MAX_CONTENT_VECTORS);
    assert.deepEqual(LISTED_LABELS, LABEL_SOURCES);
    assert.deepEqual(CLAIM_LIMITS, {
      ids: MAX_CLAIM_IDS,
      title: MAX_CLAIM_TITLE,
      name: MAX_CLAIM_NAME,
      authors: MAX_CLAIM_AUTHORS,
      narrators: MAX_CLAIM_NARRATORS,
      series: MAX_CLAIM_SERIES,
      position: MAX_CLAIM_POSITION,
      minutes: MAX_CLAIM_MINUTES,
      json: MAX_FACTS_JSON,
      sourceId: MAX_SOURCE_ID,
    });
    assert.equal(plugin.REGISTRATION_WORK_BITS, REGISTRATION_WORK_BITS);
    assert.equal(plugin.MAX_OFFERS, MAX_OFFERS);
    assert.equal(plugin.MAX_OFFER_IDS, MAX_OFFER_IDS);
    assert.equal(plugin.MAX_PRINT_BYTES, MAX_PRINT_BODY);
    assert.deepEqual(
      [KEY_HEADER, TIME_HEADER, SIGNATURE_HEADER],
      ["x-catalog-key", "x-catalog-at", "x-catalog-signature"],
    );
    const digest = Uint8Array.from({ length: 32 }, (_, i) => i);
    assert.equal(
      plugin.registrationText("u", "k", 5, 7),
      registrationText("u", { key: "k", at: 5, nonce: 7 }),
    );
    assert.equal(
      plugin.signedText("u", "k", 5, digest),
      signedText("u", { key: "k", at: 5 }, digest),
    );
  });

  it("are registered, offered and uploaded once, then only counted", async () => {
    const signer = await plugin.signerOf(SEED);
    const stored = await Promise.all([print(1), print(2), print(3)]);
    const copies: StoredCopy[] = [
      {
        store: "libro",
        storeIdentifiers: [
          { scheme: "isbn", value: "9780593135204" },
          { scheme: "asin", value: "B08G9PRS1K" },
          { scheme: "openLibraryEdition", value: "OL32091245M" },
        ],
        files: stored.slice(0, 2).map(({ file }) => file),
      },
      {
        storeIdentifiers: [{ scheme: "isbn", value: "9781603935470" }],
        files: stored.slice(2).map(({ file }) => file),
      },
    ];
    const run = async (notes: Map<string, string>): Promise<RunResult> =>
      contribute({
        intake: new plugin.Intake({ fetch: send, signer, now: () => clock, sleep }),
        key: signer.key,
        prints: {
          list: async () => ({ copies }),
          get: async ({ digest, offset }) => {
            const whole = stored.find(({ file }) => file.digest === digest)?.bytes;
            assert.ok(whole !== undefined);
            return { bytes: whole.slice(offset, offset + 5000), size: whole.length };
          },
        },
        notes: {
          get: async (key) => notes.get(key) ?? null,
          put: async (key, value) => void notes.set(key, value),
        },
        now: () => clock,
        sleep,
        stopped: () => false,
      });

    await assert.rejects(
      new plugin.Intake({ fetch: send, signer, now: () => clock, sleep }).offer([]),
      (err) => err instanceof plugin.IntakeFailure && err.reason === "unregistered",
    );
    assert.equal((await register(signer, NONCE + 1)).status, 403);
    assert.equal((await register(signer, NONCE)).status, 200);

    const notes = new Map<string, string>();
    assert.deepEqual(await run(notes), { end: "walked", offered: 2, uploaded: 2 });
    for (const { bytes } of stored.slice(0, 2)) {
      const digest = base64Url(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)));
      assert.deepEqual(objects.get(inboxKey(digest)), bytes);
    }
    assert.equal(objects.size, 2, "the upload without a store stays home");

    clock += WALK_MS;
    assert.deepEqual(await run(notes), { end: "walked", offered: 0, uploaded: 0 });
    // A library that lost its notes offers again and is told `counted`.
    clock += WALK_MS;
    assert.deepEqual(await run(new Map()), { end: "walked", offered: 2, uploaded: 0 });
  });

  it("state what stores say once, and again only what changed", async () => {
    const signer = await plugin.signerOf(SEED);
    assert.equal((await register(signer, NONCE)).status, 200);
    const listings = [LISTING, { ...LISTING, identifiers: [], title: "Nameless" }];
    const notes = new Map<string, string>();
    const run = (): Promise<ClaimResult> =>
      claimListings({
        intake: new plugin.Intake({ fetch: send, signer, now: () => clock, sleep }),
        key: signer.key,
        listings: { list: async () => ({ listings }) },
        language: (raw) => raw,
        notes: {
          get: async (key) => notes.get(key) ?? null,
          put: async (key, value) => void notes.set(key, value),
        },
        now: () => clock,
        sleep,
        stopped: () => false,
      });
    const kept = async (): Promise<{ facts: { minutes: number } }[]> => {
      assert.ok(env.INTAKE !== undefined);
      const { results } = await env.INTAKE.prepare("SELECT statement FROM edition_claims").all<{
        statement: string;
      }>();
      return results.map(
        ({ statement }) => JSON.parse(statement) as { facts: { minutes: number } },
      );
    };
    assert.deepEqual(await run(), { end: "walked", stated: 1 });
    const claim = claimOf(LISTING, (raw) => raw);
    assert.deepEqual(await kept(), [{ ids: claim?.ids, facts: claim?.data }]);
    clock += WALK_MS;
    assert.deepEqual(await run(), { end: "walked", stated: 0 });
    listings[0] = { ...LISTING, lengthMinutes: 667 };
    clock += WALK_MS;
    assert.deepEqual(await run(), { end: "walked", stated: 1 });
    assert.deepEqual(
      (await kept()).map(({ facts }) => facts.minutes),
      [667],
    );
  });

  it("state only what the Worker takes, and reads the same", () => {
    const odd = [
      "",
      " ",
      " A\u00a0 B\u200b ",
      "e\u0301",
      "\ud800",
      "\u0000x",
      "\u200d",
      '"'.repeat(200),
      "x".repeat(201),
      "\ufdfa".repeat(120),
      "x".repeat(501),
      "x".repeat(3000),
      "2012",
      "2012-02-31T00:00:00Z",
      "0000-13",
      "0-593-13520-2",
      "b0036i54i6",
      "librivox:12",
      "bookclerk/bookclerk-plugin-source-librivox",
      "goodreads:012",
      "librarything:5",
      "isbn:9780593135204",
      "openlibrary:OL1M",
      "-shop:1",
      "shop:e\u0301",
      `shop:${"\u00e9".repeat(65)}`,
      "npm/@scope/name",
      "npm/@scope/",
      "path:/home/me",
      "bookclerk/",
      "eng",
      "en-US",
    ];
    const numbers = [0, -1, 1, 1.5, 1e6, NaN, Infinity];
    const schemes = ["asin", "isbn", "sourceEdition", "sourceWork", "openLibraryEdition"];
    const seed = Number(process.env["FUZZ_SEED"] ?? 0x5eed);
    let taken = 0;
    for (let i = 0; i < 5000; i++) {
      const rand = rng(seed + i);
      const text = (): string => choose(rand, odd);
      const texts = (): string[] => Array.from({ length: Math.floor(rand() * 70) }, text);
      const changes: Partial<StoredListing>[] = [
        { title: text() },
        { subtitle: text() },
        { authors: rand() < 0.5 ? texts().slice(0, 3) : texts() },
        { narrators: rand() < 0.5 ? texts().slice(0, 3) : texts() },
        { narrators: Array<string>(60).fill('"'.repeat(100)) },
        { publisher: text() },
        { publishedAt: text() },
        { lengthMinutes: choose(rand, numbers) },
        { language: text() },
        { abridgement: choose(rand, ["abridged", "unknown", "?"]) },
        { mediaKind: choose(rand, ["ebook", "print", "unspecified"]) },
        { sourcePackage: text() },
        { series: texts().map((name) => ({ name, position: text() })) },
        { identifiers: texts().map((value) => ({ scheme: choose(rand, schemes), value })) },
      ];
      const listing = { ...LISTING };
      for (let k = Math.floor(rand() * 5); k > 0; k--)
        Object.assign(listing, choose(rand, changes));
      const claim = claimOf(listing, (raw) => raw);
      if (claim === undefined) continue;
      taken += 1;
      const parsed = parseClaimRequest(JSON.stringify({ v: 1, claims: [claim] }));
      const where = `seed ${seed} iteration ${i}: ${JSON.stringify(claim).slice(0, 3000)}`;
      assert.ok(parsed.ok, where);
      const [read] = parsed.claims;
      assert.ok(read !== undefined && !("fault" in read), where);
      assert.equal(read.source, claim.source);
      const { ids, facts } = JSON.parse(statementJson(read)) as Record<string, unknown>;
      assert.deepEqual({ ids, facts }, { ids: claim.ids, facts: claim.data }, where);
    }
    assert.ok(taken > 1000, `${taken} listings were stated`);
  });

  it("send what was heard once, and again only what changed", async () => {
    const signer = await plugin.signerOf(SEED);
    assert.equal((await register(signer, NONCE)).status, 200);
    const values = Array.from({ length: CONTENT_SPACES[0]?.dims ?? 0 }, (_, i) => Math.sin(i) / 14);
    const vectors = [
      heardBook(values, { sampled: true, coveredMs: 1_920_000 }),
      heardBook(values, { files: ["ef".repeat(32)], model: "@embedder/another" }),
      heardBook(values, { files: ["01".repeat(32)], store: undefined as unknown as string }),
    ];
    const notes = new Map<string, string>();
    const run = (): Promise<HeardResult> =>
      contributeHeard({
        intake: new plugin.Intake({ fetch: send, signer, now: () => clock, sleep }),
        key: signer.key,
        vectors: { list: async () => ({ vectors }) },
        notes: {
          get: async (key) => notes.get(key) ?? null,
          put: async (key, value) => void notes.set(key, value),
        },
        now: () => clock,
        sleep,
        stopped: () => false,
      });
    const kept = async (): Promise<Record<string, unknown>[]> => {
      assert.ok(env.INTAKE !== undefined);
      const { results } = await env.INTAKE.prepare(
        "SELECT sampled, covered_ms, parts, length(vector) AS dims FROM content_vectors",
      ).all<Record<string, unknown>>();
      return results;
    };
    // The one of a model the catalog does not list is refused, not kept.
    assert.deepEqual(await run(), { end: "walked", sent: 2 });
    const row = { sampled: 1, covered_ms: 1_920_000, parts: 2, dims: values.length };
    assert.deepEqual(await kept(), [row]);
    clock += WALK_MS;
    assert.deepEqual(await run(), { end: "walked", sent: 0 });
    vectors[0] = heardBook(values);
    clock += WALK_MS;
    assert.deepEqual(await run(), { end: "walked", sent: 1 });
    const { results } =
      (await env.INTAKE?.prepare("SELECT sampled, covered_ms FROM content_vectors").all()) ?? {};
    assert.deepEqual(results, [{ sampled: 0, covered_ms: 36_000_000 }]);
  });

  it("send only vectors the Worker takes, pointing the same way", () => {
    const seed = Number(process.env["FUZZ_SEED"] ?? 0x5eed);
    const dims = CONTENT_SPACES[0]?.dims ?? 0;
    for (let i = 0; i < 500; i++) {
      const rand = rng(seed + i);
      const scale = 10 ** (rand() * 60 - 30);
      const values = Array.from({ length: dims }, () =>
        Math.fround((rand() - 0.5) * scale * (rand() < 0.02 ? 40 : 1)),
      );
      const heard = heardOf(heardBook(values));
      assert.ok(heard !== undefined);
      const parsed = parseContentRequest(JSON.stringify({ v: 1, vectors: [heard] }));
      const where = `seed ${seed} iteration ${i}`;
      assert.ok(parsed.ok, where);
      const [read] = parsed.vectors;
      assert.ok(read !== undefined && !("fault" in read), where);
      const dot = values.reduce((sum, value, at) => sum + value * (read.vector[at] ?? 0), 0);
      const cosine = dot / Math.hypot(...values) / Math.hypot(...read.vector);
      assert.ok(cosine > 0.97, `${where}: ${cosine}`);
    }
  });

  it("wait while the Worker takes none", async () => {
    env = { ...env, INTAKE: undefined } as unknown as Env;
    const intake = new plugin.Intake({
      fetch: send,
      signer: await plugin.signerOf(SEED),
      now: () => clock,
      sleep,
    });
    await assert.rejects(
      intake.offer([]),
      (err) => err instanceof plugin.IntakeFailure && err.reason === "closed",
    );
  });
});
