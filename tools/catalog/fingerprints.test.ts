// The published fingerprint set end to end: its files, the fold that
// writes them from the intake database, lookups by digest prefix, clip
// matching, and the routes and the tool that answer with them.

import assert from "node:assert/strict";
import { env as bindings } from "cloudflare:workers";
import { beforeEach, describe, it } from "vitest";

import { importSecret, signToken } from "./access.ts";
import { CONTEXT } from "./test-support/context.ts";
import type { CatalogBucket } from "./bucket.ts";
import { CatalogClaims } from "./claims.ts";
import {
  FINGERPRINT_MANIFEST_KEY,
  MAX_LAYERS,
  MAX_ROW_SUBJECTS,
  SILENCE_HASH,
  digestBytes,
  digestPrefix,
  fingerprintManifestBytes,
  hashRest,
  hashShard,
  layerName,
  parseFingerprintManifest,
  postingsPath,
  printPath,
  printsPath,
  readPostings,
  readPrintPrefix,
  readPrintRow,
  writePostingsFile,
  writePrintsFile,
  type FingerprintManifest,
  type Layer,
} from "./fingerprint-files.ts";
import {
  foldFingerprints,
  QUEUE_DAYS,
  readFingerprintManifest,
  shardBits,
  TARGET_SHARD_ROWS,
  type FoldResult,
} from "./fingerprint-fold.ts";
import {
  FIRST_LOOKUPS,
  lookupOrder,
  lookupPrints,
  matchClip,
  MAX_ANSWER_SUBJECTS,
  MAX_CLIP_LOOKUPS,
} from "./fingerprint-match.ts";
import { subjectFile, type Offer } from "./fingerprint-offer.ts";
import { answerOffers, ASK_SECONDS, inboxKey, RAMP_DAYS, takePrint } from "./intake.ts";
import { formatPrefix } from "./lookup-request.ts";
import { answerMcp } from "./mcp-server.ts";
import { readIndexFooter } from "./parquet-index.ts";
import {
  clipError,
  HASH_MICROS,
  MAX_CLIP_HASHES,
  MIN_CLIP_HASHES,
  parseClip,
  printBytes,
} from "./prints.ts";
import { base64Url } from "./session.ts";
import { BLOCK, blockFile, FooterCache, type BlockReader } from "./storage.ts";
import { rng } from "./test-support/fuzz.ts";
import { emptyIntake } from "./test-support/intake-db.ts";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";
import worker, {
  CLAIM_CRON,
  CONTENT_CRON,
  FOLD_CRON,
  handle,
  MATCH_PATH,
  MCP_PATH,
  MERGE_CRON,
  PRINT_LOOKUP_PATH,
  runFold,
  runMerge,
  type Deps,
  type Env,
} from "./worker.ts";

/** Fixed clock. */
const NOW = 1_796_800_000;

/** The day NOW falls in. */
const TODAY = Math.floor(NOW / 86_400);

/** Token signing secret for the route tests. */
const SECRET = "0123456789abcdef0123456789abcdef";

/** A print and its digest. */
interface TestPrint {
  /** Its hashes. */
  readonly hashes: Uint32Array;
  /** Its bytes as uploaded. */
  readonly body: Uint8Array<ArrayBuffer>;
  /** SHA-256 of the bytes, base64url. */
  readonly digest: string;
}

/**
 * Builds a print from hashes.
 *
 * @param hashes - The hashes.
 * @returns The print.
 */
async function printOf(hashes: Uint32Array): Promise<TestPrint> {
  const body = printBytes(hashes);
  const digest = base64Url(new Uint8Array(await crypto.subtle.digest("SHA-256", body)));
  return { hashes, body, digest };
}

/**
 * A random print.
 *
 * @param seed - PRNG seed.
 * @param length - Hashes.
 * @returns The print.
 */
function randomPrint(seed: number, length = 2000): Promise<TestPrint> {
  const rand = rng(seed);
  return printOf(Uint32Array.from({ length }, () => Math.floor(rand() * 2 ** 32)));
}

/**
 * A stretch of a print as another copy of the recording would hash it:
 * one bit flipped in some of the hashes.
 *
 * @param print - The print.
 * @param from - First hash of the stretch.
 * @param length - Hashes in the stretch.
 * @param every - Flip a bit in every nth hash; 0 for an exact copy.
 * @returns The clip.
 */
function clipOf(print: TestPrint, from: number, length: number, every = 0): Uint32Array {
  return print.hashes
    .slice(from, from + length)
    .map((hash, i) => (every > 0 && i % every === 0 ? (hash ^ (1 << (i % 32))) >>> 0 : hash));
}

/** The intake database, emptied before each test. */
let db: D1Database;

/** The bucket's objects. */
let objects: Map<string, Uint8Array>;

/** The bucket. */
let bucket: CatalogBucket;

/** Reads blocks from the bucket's objects. */
const readBlock: BlockReader = async (path, index) => {
  const bytes = objects.get(path);
  if (bytes === undefined) throw new Error(`missing ${path}`);
  return bytes.subarray(index * BLOCK, (index + 1) * BLOCK);
};

/**
 * Registers a key some days ago.
 *
 * @param keyId - The key's id.
 * @param age - Days since it registered.
 */
async function key(keyId: string, age: number = RAMP_DAYS): Promise<void> {
  await db
    .prepare("INSERT INTO contributor_keys (key_id, public_key, registered_day) VALUES (?, ?, ?)")
    .bind(keyId, keyId, TODAY - age)
    .run();
}

/**
 * Puts a print in the intake as an upload would: its row and its bytes.
 *
 * @param print - The print.
 */
async function hold(print: TestPrint): Promise<void> {
  await db
    .prepare(
      "INSERT OR IGNORE INTO fingerprint_prints (digest, hashes, received_day) VALUES (?, ?, ?)",
    )
    .bind(print.digest, print.hashes.length, TODAY)
    .run();
  objects.set(inboxKey(print.digest), print.body);
}

/**
 * Records keys' witness of a print for a subject.
 *
 * @param subject - The subject.
 * @param print - The print.
 * @param keys - The witnessing keys.
 */
async function witness(subject: string, print: TestPrint, ...keys: string[]): Promise<void> {
  await hold(print);
  for (const keyId of keys)
    await db
      .prepare(
        "INSERT INTO fingerprint_witnesses (subject, digest, key_id, duration_ms, witnessed_day) VALUES (?, ?, ?, ?, ?)",
      )
      .bind(subject, print.digest, keyId, 1000, TODAY)
      .run();
  await queue(subject);
}

/**
 * Queues a subject for the fold, as the intake does with each witness.
 *
 * @param subject - The subject.
 */
async function queue(subject: string): Promise<void> {
  await db
    .prepare(
      `INSERT INTO fold_queue (subject, due_day, queued_day, version) VALUES (?1, 0, ?2, 0)
       ON CONFLICT (subject) DO UPDATE SET due_day = 0, queued_day = ?2, version = version + 1`,
    )
    .bind(subject, TODAY)
    .run();
}

/**
 * The queue as it stands.
 *
 * @returns Each queued subject's due day, by subject.
 */
async function queued(): Promise<Record<string, number>> {
  const { results } = await db
    .prepare("SELECT subject, due_day FROM fold_queue ORDER BY subject")
    .all<{ subject: string; due_day: number }>();
  return Object.fromEntries(results.map((row) => [row.subject, row.due_day]));
}

/**
 * Runs the fold with a lease that is always free.
 *
 * @param now - The run's time.
 * @returns What the run did.
 */
function fold(now: number = NOW): Promise<FoldResult> {
  return foldFingerprints({ db, bucket, now, lease: async () => true });
}

/**
 * The manifest in the bucket.
 *
 * @returns The manifest.
 */
function manifest(): Promise<FingerprintManifest> {
  return readFingerprintManifest(bucket);
}

beforeEach(async () => {
  db = await emptyIntake();
  objects = new Map();
  bucket = memoryBucket(objects);
  await key("k1");
  await key("k2");
});

describe("fingerprint files", () => {
  it("reads prints back by digest prefix and by row", async () => {
    const rand = rng(1);
    const rows = Array.from({ length: 700 }, (_, i) => ({
      digest: Uint8Array.from({ length: 32 }, () => Math.floor(rand() * 256)),
      hashes: 100 + i,
      subjects: [`isbn:${i}#0/1`],
    })).sort((a, b) => (base64Hex(a.digest) < base64Hex(b.digest) ? -1 : 1));
    const bytes = new Uint8Array(writePrintsFile(rows));
    objects.set("p", bytes);
    const file = blockFile("p", bytes.length, readBlock);
    const metadata = await readIndexFooter(file);
    assert.equal(metadata.row_groups.length, 3);
    const want = rows[400];
    assert.ok(want !== undefined);
    const budget = { groups: 2 };
    const found = await readPrintPrefix(file, metadata, digestPrefix(want.digest), budget);
    assert.ok(
      found.some((row) => row.hashes === want.hashes && row.subjects[0] === want.subjects[0]),
    );
    assert.ok(found.every((row) => digestPrefix(row.digest) === digestPrefix(want.digest)));
    assert.equal(budget.groups, 1);
    assert.deepEqual(await readPrintRow(file, metadata, 400), want);
    assert.equal(await readPrintRow(file, metadata, 700), undefined);
    assert.equal(await readPrintRow(file, metadata, -1), undefined);
    // A spent budget reads nothing and says so.
    const spent: { groups: number; stopped?: boolean } = { groups: 0 };
    assert.deepEqual(await readPrintPrefix(file, metadata, digestPrefix(want.digest), spent), []);
    assert.equal(spent.stopped, true);
    await assert.rejects(readPrintPrefix(file, metadata, 1 << 20, { groups: 1 }), RangeError);
  });

  it("refuses prints files that are out of order or malformed", () => {
    const low = new Uint8Array(32);
    const high = new Uint8Array(32).fill(1);
    const row = (digest: Uint8Array, subjects = ["isbn:1#0/1"]) => ({
      digest,
      hashes: 1,
      subjects,
    });
    assert.throws(() => writePrintsFile([row(high), row(low)]), RangeError);
    assert.throws(() => writePrintsFile([row(low), row(low)]), RangeError);
    assert.throws(() => writePrintsFile([row(new Uint8Array(31))]), RangeError);
    assert.throws(() => writePrintsFile([row(low, [])]), RangeError);
  });

  it("finds every place a hash occurs, across row groups", async () => {
    const rest = Int32Array.from({ length: 10_000 }, (_, i) => Math.floor(i / 3));
    const print = Int32Array.from(rest, (_, i) => i % 7);
    const position = Int32Array.from(rest, (_, i) => i);
    const bytes = new Uint8Array(writePostingsFile(rest, print, position, 1000));
    objects.set("s", bytes);
    const file = blockFile("s", bytes.length, readBlock);
    const metadata = await readIndexFooter(file);
    // Hash 333 is rows 999 to 1001: the end of one row group and the start of the next.
    const budget = { groups: 8 };
    assert.deepEqual(await readPostings(file, metadata, 333, budget, 8), [
      { print: 999 % 7, position: 999 },
      { print: 1000 % 7, position: 1000 },
      { print: 1001 % 7, position: 1001 },
    ]);
    assert.equal(budget.groups, 6);
    assert.deepEqual(await readPostings(file, metadata, 5000, { groups: 8 }, 8), []);
    const spent: { groups: number; stopped?: boolean } = { groups: 0 };
    assert.deepEqual(await readPostings(file, metadata, 333, spent, 8), []);
    assert.equal(spent.stopped, true);
    // At its limit a read stops, without the row group that holds the rest.
    const capped = { groups: 8 };
    assert.deepEqual(await readPostings(file, metadata, 333, capped, 1), [
      { print: 999 % 7, position: 999 },
    ]);
    assert.equal(capped.groups, 7);
    // A hash that fills whole row groups is read only as far as the limit.
    const same = new Int32Array(5000).fill(9);
    const long = new Uint8Array(writePostingsFile(same, same, position.subarray(0, 5000), 1000));
    objects.set("r", long);
    const repeats = blockFile("r", long.length, readBlock);
    const few = { groups: 8 };
    const first = await readPostings(repeats, await readIndexFooter(repeats), 9, few, 1500);
    assert.equal(first.length, 1500);
    assert.equal(few.groups, 6);
    assert.throws(
      () => writePostingsFile(Int32Array.of(2, 1), new Int32Array(2), new Int32Array(2)),
      RangeError,
    );
    assert.throws(
      () => writePostingsFile(new Int32Array(2), new Int32Array(1), new Int32Array(2)),
      RangeError,
    );
  });

  it("splits a hash into its shard and the rest", () => {
    assert.equal(hashShard(0xffffffff, 1), 1);
    assert.equal(hashRest(0xffffffff, 1), 0x7fffffff);
    assert.equal(hashShard(0x12345678, 12), 0x123);
    assert.equal(hashRest(0x12345678, 12), 0x45678);
    assert.equal(shardBits(0), 1);
    assert.equal(shardBits(2 * TARGET_SHARD_ROWS), 1);
    assert.equal(shardBits(2 * TARGET_SHARD_ROWS + 1), 2);
    assert.equal(shardBits(Number.MAX_SAFE_INTEGER), 12);
  });

  it("accepts the manifests it writes and refuses malformed ones", () => {
    const layer: Layer = {
      name: layerName(0),
      printsSize: 10,
      prints: 1,
      bits: 1,
      shards: [0, 5],
      postings: 3,
    };
    const good = { sequence: 1, layers: [layer], merges: [], retired: [] };
    const text = new TextDecoder().decode(fingerprintManifestBytes(good));
    assert.deepEqual(parseFingerprintManifest(JSON.parse(text)), good);
    assert.deepEqual(parseFingerprintManifest({ version: 1, sequence: 0, layers: [] }), {
      sequence: 0,
      layers: [],
      merges: [],
      retired: [],
    });
    const bad: unknown[] = [
      null,
      [],
      { version: 2, sequence: 1, layers: [layer] },
      { version: 1, sequence: 0, layers: [layer] },
      { version: 1, sequence: 1.5, layers: [] },
      { version: 1, sequence: 1, layers: {} },
      { version: 1, sequence: 2, layers: [layer, layer] },
      { version: 1, sequence: 1, layers: [null] },
      { version: 1, sequence: 1, layers: [{ ...layer, name: "../x" }] },
      { version: 1, sequence: 1, layers: [{ ...layer, printsSize: 0 }] },
      { version: 1, sequence: 1, layers: [{ ...layer, prints: 0 }] },
      { version: 1, sequence: 1, layers: [{ ...layer, bits: 0 }] },
      { version: 1, sequence: 1, layers: [{ ...layer, postings: -1 }] },
      { version: 1, sequence: 1, layers: [{ ...layer, apart: false }] },
      { version: 1, sequence: 1, layers: [layer], merges: {} },
      { version: 1, sequence: 1, layers: [layer], retired: null },
      { version: 1, sequence: 1, layers: [{ ...layer, bits: 13 }] },
      { version: 1, sequence: 1, layers: [{ ...layer, shards: [0] }] },
      { version: 1, sequence: 1, layers: [{ ...layer, shards: [0, -1] }] },
      { version: 1, sequence: 1, layers: [{ ...layer, shards: "ab" }] },
      {
        version: 1,
        sequence: MAX_LAYERS + 1,
        layers: Array.from({ length: MAX_LAYERS + 1 }, (_, i) => ({ ...layer, name: `l${i}` })),
      },
    ];
    for (const value of bad) assert.equal(parseFingerprintManifest(value), undefined);
  });

  it("names files by layer, shard and digest", () => {
    assert.equal(layerName(7), "l00000007");
    assert.equal(printsPath("l00000007"), "fingerprints/l00000007/prints.parquet");
    assert.equal(postingsPath("l00000007", 255), "postings/l00000007/0ff.parquet");
    assert.equal(printPath("abc"), "fingerprints/prints/abc");
    assert.equal(digestBytes("abc"), undefined);
    assert.deepEqual(subjectFile("isbn:9780261102217#3/40"), {
      scheme: "isbn",
      value: "9780261102217",
      part: 3,
      parts: 40,
    });
    assert.equal(subjectFile("isbn:9780261102217"), undefined);
  });
});

/**
 * Bytes as hex, to sort digests the way their bytes sort.
 *
 * @param bytes - The bytes.
 * @returns Two hex digits a byte.
 */
function base64Hex(bytes: Uint8Array): string {
  return [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
}

describe("the fold", () => {
  it("publishes a print two established keys witnessed, once", async () => {
    const print = await randomPrint(1);
    await witness("isbn:9780261102217#0/1", print, "k1", "k2");
    const done = await fold();
    assert.deepEqual(done, {
      swept: 0,
      layer: "l00000000",
      prints: 1,
      pairs: 1,
      postings: 2000,
    });
    const published = await manifest();
    assert.equal(published.sequence, 1);
    assert.equal(published.layers.length, 1);
    assert.deepEqual(objects.get(printPath(print.digest)), print.body);
    const again = await fold();
    assert.equal(again.stopped, "nothing");
    assert.equal((await manifest()).sequence, 1);
    const found = await lookupPrints(
      [digestPrefix(digestBytes(print.digest) ?? new Uint8Array())],
      published,
      readBlock,
      new FooterCache(),
    );
    assert.deepEqual(
      [...found.values()],
      [
        {
          prints: [
            {
              digest: print.digest,
              hashes: 2000,
              subjects: ["isbn:9780261102217#0/1"],
              more: false,
            },
          ],
          truncated: false,
        },
      ],
    );
  });

  it("queues the subjects witnessed before the queue existed, by its migration", async () => {
    const print = await randomPrint(9);
    await witness("isbn:9780261102217#0/1", print, "k1", "k2");
    await witness("isbn:9780261102224#0/1", print, "k1");
    await db.prepare("DELETE FROM fold_queue").run();
    // The statement of migrations/0002_fold.sql that fills the new queue.
    const schema = (bindings as unknown as { INTAKE_SCHEMA: string }).INTAKE_SCHEMA;
    const backfill = schema
      .replaceAll(/^--.*$/gm, "")
      .split(";")
      .map((text) => text.trim())
      .find((text) => text.startsWith("INSERT INTO fold_queue"));
    assert.ok(backfill !== undefined);
    await db.prepare(backfill).run();
    assert.deepEqual(await queued(), {
      "isbn:9780261102217#0/1": 0,
      "isbn:9780261102224#0/1": 0,
    });
    assert.equal((await fold()).prints, 1);
  });

  it("leaves a print whose keys are new, or alone, unpublished", async () => {
    await key("young1", 10);
    await key("young2", 10);
    await witness("isbn:1#0/1", await randomPrint(1), "young1", "young2");
    await witness("isbn:2#0/1", await randomPrint(2), "k1");
    assert.equal((await fold()).stopped, "nothing");
    assert.equal(objects.has(FINGERPRINT_MANIFEST_KEY), false);
    // One key vests nothing until another comes; two new keys are looked
    // at again the next day.
    assert.deepEqual(await queued(), { "isbn:1#0/1": TODAY + 1 });
    assert.equal((await fold()).stopped, "nothing");
    // Five days on the two keys' weights add up to one.
    const later = await fold(NOW + 5 * 86_400);
    assert.equal(later.prints, 1);
    assert.deepEqual(await queued(), {});
  });

  it("counts prints that are one recording together", async () => {
    const one = await randomPrint(1);
    const two = await printOf(one.hashes.map((hash, i) => (i % 3 === 0 ? hash ^ 1 : hash)));
    await witness("isbn:1#0/1", one, "k1");
    await witness("isbn:1#0/1", two, "k2");
    assert.equal((await fold()).stopped, "nothing");
    const [low, high] = one.digest < two.digest ? [one, two] : [two, one];
    await db
      .prepare("INSERT INTO fingerprint_comparisons (low, high, same) VALUES (?, ?, 1)")
      .bind(low.digest, high.digest)
      .run();
    // The subject waits a day for its verdict; here it lands sooner.
    assert.deepEqual(await queued(), { "isbn:1#0/1": TODAY + 1 });
    const done = await fold(NOW + 86_400);
    assert.equal(done.prints, 2);
    assert.equal(done.pairs, 2);
    assert.equal(done.postings, 4000);
  });

  it("lists a print that vests for another subject without indexing it twice", async () => {
    const print = await randomPrint(1);
    await witness("isbn:1#0/1", print, "k1", "k2");
    await fold();
    await witness("asin:B000000001#0/1", print, "k1", "k2");
    const second = await fold();
    assert.deepEqual(
      {
        layer: second.layer,
        prints: second.prints,
        pairs: second.pairs,
        postings: second.postings,
      },
      { layer: "l00000001", prints: 1, pairs: 1, postings: 0 },
    );
    const published = await manifest();
    assert.deepEqual(published.layers[1]?.shards, [0, 0]);
    const found = await lookupPrints(
      [digestPrefix(digestBytes(print.digest) ?? new Uint8Array())],
      published,
      readBlock,
      new FooterCache(),
    );
    assert.deepEqual(
      [...found.values()][0]?.prints.map((p) => p.subjects),
      [["asin:B000000001#0/1", "isbn:1#0/1"]],
    );
    // A clip found through the first layer's postings names both subjects.
    const matched = await matchClip(
      clipOf(print, 500, 162),
      published,
      readBlock,
      new FooterCache(),
    );
    assert.deepEqual(matched.matches[0]?.subjects, ["asin:B000000001#0/1", "isbn:1#0/1"]);
  });

  it("does not index silence", async () => {
    const rand = rng(3);
    const print = await printOf(
      Uint32Array.from({ length: 500 }, (_, i) =>
        i % 5 === 0 ? SILENCE_HASH : Math.floor(rand() * 2 ** 32),
      ),
    );
    await witness("isbn:1#0/1", print, "k1", "k2");
    assert.equal((await fold()).postings, 400);
    const [layer] = (await manifest()).layers;
    assert.ok(layer !== undefined);
    const shard = hashShard(SILENCE_HASH, layer.bits);
    const size = layer.shards[shard] ?? 0;
    const file = blockFile(postingsPath(layer.name, shard), size, readBlock);
    assert.deepEqual(
      await readPostings(
        file,
        await readIndexFooter(file),
        hashRest(SILENCE_HASH, layer.bits),
        { groups: 99 },
        8,
      ),
      [],
    );
  });

  it("leaves out a print it cannot read and publishes it on a later day", async () => {
    const lost = await randomPrint(1);
    const kept = await randomPrint(2);
    await witness("isbn:1#0/1", lost, "k1", "k2");
    await witness("isbn:2#0/1", kept, "k1", "k2");
    objects.delete(inboxKey(lost.digest));
    const first = await fold();
    assert.equal(first.prints, 1);
    // Due again tomorrow, behind what is due now, not at the head of every run.
    assert.deepEqual(await queued(), { "isbn:1#0/1": TODAY + 1 });
    objects.set(inboxKey(lost.digest), lost.body);
    assert.equal((await fold()).stopped, "nothing");
    // Another print's bytes under its name are not the print either.
    objects.set(inboxKey(lost.digest), (await randomPrint(9)).body);
    assert.equal((await fold(NOW + 86_400)).stopped, "nothing");
    assert.deepEqual(await queued(), { "isbn:1#0/1": TODAY + 2 });
    objects.set(inboxKey(lost.digest), lost.body);
    const second = await fold(NOW + 2 * 86_400);
    assert.equal(second.prints, 1);
    assert.equal(second.layer, "l00000001");
  });

  it("stops for another run's lease, before and after its work", async () => {
    await witness("isbn:1#0/1", await randomPrint(1), "k1", "k2");
    const busy = await foldFingerprints({ db, bucket, now: NOW, lease: async () => false });
    assert.equal(busy.stopped, "busy");
    let asked = 0;
    const lost = await foldFingerprints({ db, bucket, now: NOW, lease: async () => asked++ === 0 });
    assert.equal(lost.stopped, "busy");
    assert.equal(objects.has(FINGERPRINT_MANIFEST_KEY), false);
    // Nothing was recorded as folded, so the next run publishes it.
    assert.equal((await fold()).prints, 1);
  });

  it("adds no layer past the most a manifest may name", async () => {
    const layer: Layer = {
      name: "x",
      printsSize: 1,
      prints: 1,
      bits: 1,
      shards: [0, 0],
      postings: 0,
    };
    objects.set(
      FINGERPRINT_MANIFEST_KEY,
      fingerprintManifestBytes({
        sequence: MAX_LAYERS,
        layers: Array.from({ length: MAX_LAYERS }, (_, i) => ({ ...layer, name: `l${i}` })),
        merges: [],
        retired: [],
      }),
    );
    await witness("isbn:1#0/1", await randomPrint(1), "k1", "k2");
    assert.equal((await fold()).stopped, "full");
  });

  it("refuses to replace a manifest it cannot read", async () => {
    objects.set(FINGERPRINT_MANIFEST_KEY, new TextEncoder().encode("{"));
    await assert.rejects(fold(), /malformed/);
    objects.set(FINGERPRINT_MANIFEST_KEY, new TextEncoder().encode('{"version":3}'));
    await assert.rejects(fold(), /malformed/);
  });

  it("removes asks that lapsed over an hour ago, whoever asked", async () => {
    const ask = (digest: string, expires: number) =>
      db.batch([
        db
          .prepare(
            "INSERT INTO fingerprint_asks (key_id, digest, hashes, duration_ms, expires_at) VALUES ('k1', ?, 1, 1, ?)",
          )
          .bind(digest, expires),
        db
          .prepare(
            "INSERT INTO fingerprint_ask_subjects (key_id, digest, subject) VALUES ('k1', ?, 's')",
          )
          .bind(digest),
      ]);
    await ask("old", NOW - ASK_SECONDS);
    await ask("lapsed", NOW - 1);
    await ask("open", NOW + 60);
    assert.equal((await fold()).swept, 1);
    const left = await db.prepare("SELECT digest FROM fingerprint_asks ORDER BY digest").all();
    assert.deepEqual(
      left.results.map((row) => row["digest"]),
      ["lapsed", "open"],
    );
    const subjects = await db.prepare("SELECT COUNT(*) AS n FROM fingerprint_ask_subjects").first();
    assert.equal(subjects?.["n"], 2);
  });

  it("cuts the weight of a key a quorum contradicted, until others uphold it", async () => {
    await key("k3");
    await key("bad");
    /**
     * The marks the fold recorded, as text lines.
     *
     * @returns One line a mark: subject, key and whether contradicted.
     */
    const marked = async (): Promise<string[]> =>
      (
        await db
          .prepare(
            "SELECT subject, key_id, edition, contradicted FROM fingerprint_key_marks ORDER BY subject, key_id",
          )
          .all<{ subject: string; key_id: string; edition: string; contradicted: number }>()
      ).results.map((r) => `${r.subject} ${r.key_id} ${r.edition} ${r.contradicted}`);
    // Three keys agree on one recording of an edition; one key has another.
    const right = await randomPrint(1);
    await witness("isbn:1#0/1", right, "k1", "k2", "k3");
    await witness("isbn:1#0/1", await randomPrint(2), "bad");
    assert.equal((await fold()).pairs, 1);
    assert.deepEqual(await marked(), [
      "isbn:1#0/1 bad isbn:1 1",
      "isbn:1#0/1 k1 isbn:1 0",
      "isbn:1#0/1 k2 isbn:1 0",
      "isbn:1#0/1 k3 isbn:1 0",
    ]);
    // Contradicted on the only edition it is known for, that key is no
    // longer one of the two a recording needs.
    const next = await randomPrint(3);
    await witness("isbn:2#0/1", next, "k1", "bad");
    assert.equal((await fold()).stopped, "nothing");
    assert.equal((await marked()).length, 4);
    // Four editions where others vest what it witnessed give it some
    // weight back: one contradiction in five leaves a fifth.
    for (let i = 3; i <= 6; i++)
      await witness(`isbn:${i}#0/1`, await randomPrint(10 + i), "k1", "k2", "bad");
    assert.equal((await fold()).pairs, 4);
    assert.equal((await marked()).filter((line) => line.includes(" bad ")).length, 5);
    await queue("isbn:2#0/1");
    const late = await fold();
    assert.equal(late.pairs, 1);
    assert.ok((await marked()).includes("isbn:2#0/1 bad isbn:2 0"));
    // A mark follows the subject: once the other recording is found to be
    // the same one after all, the key is upheld there.
    const [low, high] = [right.digest, (await randomPrint(2)).digest].sort();
    await db
      .prepare("INSERT INTO fingerprint_comparisons (low, high, same) VALUES (?, ?, 1)")
      .bind(low, high)
      .run();
    await queue("isbn:1#0/1");
    await fold();
    assert.ok((await marked()).includes("isbn:1#0/1 bad isbn:1 0"));
  });

  it("counts an edition with a contradicted part once, as contradicted", async () => {
    await key("k3");
    await key("bad");
    // Upheld on four editions, the key is contradicted on the second file
    // of one of them: a quarter of its editions, which leaves it nothing.
    await witness("isbn:1#0/2", await randomPrint(1), "k1", "k2", "bad");
    await witness("isbn:1#1/2", await randomPrint(2), "k1", "k2", "k3");
    await witness("isbn:1#1/2", await randomPrint(3), "bad");
    for (let i = 2; i <= 4; i++)
      await witness(`isbn:${i}#0/1`, await randomPrint(10 + i), "k1", "k2", "bad");
    assert.equal((await fold()).pairs, 5);
    await witness("isbn:9#0/1", await randomPrint(20), "k1", "bad");
    assert.equal((await fold()).stopped, "nothing");
  });

  it("never leaves a subject without its marks when a run dies while recording", async () => {
    // Enough marks that recording them takes more than one batch.
    const keys = Array.from({ length: 30 }, (_, i) => `w${i}`);
    const subjects = Array.from({ length: 36 }, (_, i) => `isbn:${i}#0/1`);
    for (const keyId of keys) await key(keyId);
    const print = await randomPrint(1);
    await hold(print);
    const rows = subjects.flatMap((subject) => keys.map((keyId) => [subject, keyId]));
    const inserts: D1PreparedStatement[] = [];
    for (let i = 0; i < rows.length; i += 15) {
      const run = rows.slice(i, i + 15);
      inserts.push(
        db
          .prepare(
            `INSERT INTO fingerprint_witnesses (subject, digest, key_id, duration_ms, witnessed_day) VALUES ${run.map(() => "(?, ?, ?, ?, ?)").join(", ")}`,
          )
          .bind(...run.flatMap(([subject, keyId]) => [subject, print.digest, keyId, 1000, TODAY])),
      );
    }
    await db.batch(inserts);
    for (const subject of subjects) await queue(subject);
    /**
     * How many marks the database holds.
     *
     * @returns The count.
     */
    const count = async (): Promise<number> =>
      (await db.prepare("SELECT COUNT(*) AS n FROM fingerprint_key_marks").first<{ n: number }>())
        ?.n ?? 0;
    assert.equal((await fold()).pairs, subjects.length);
    assert.equal(await count(), rows.length);

    // One key's witness goes, and the next run is lost after its first
    // full batch of statements: every mark it had is still there.
    await db
      .prepare("DELETE FROM fingerprint_witnesses WHERE subject = ? AND key_id = ?")
      .bind("isbn:0#0/1", "w0")
      .run();
    for (const subject of subjects) await queue(subject);
    let lost = 0;
    const dying = new Proxy(db, {
      get(target, property): unknown {
        if (property === "batch")
          return async (statements: D1PreparedStatement[]): Promise<D1Result[]> => {
            const results = await target.batch(statements);
            if (statements.length === 50 && lost++ === 0) throw new Error("lost");
            return results;
          };
        const value: unknown = Reflect.get(target, property, target);
        return typeof value === "function"
          ? (value as (...args: unknown[]) => unknown).bind(target)
          : value;
      },
    });
    await assert.rejects(
      foldFingerprints({ db: dying, bucket, now: NOW, lease: async () => true }),
      /lost/,
    );
    assert.equal(lost, 1);
    assert.equal(await count(), rows.length);
    // The run after it finishes the work, and drops the mark of the key
    // that no longer witnesses the subject.
    await fold();
    assert.equal(await count(), rows.length - 1);
  });

  it("gives up on a print that has not vested long after its last witness", async () => {
    const one = await randomPrint(1);
    const two = await randomPrint(2);
    await witness("isbn:1#0/1", one, "k1");
    await witness("isbn:1#0/1", two, "k2");
    assert.equal((await fold()).stopped, "nothing");
    assert.equal((await fold(NOW + QUEUE_DAYS * 86_400)).stopped, "nothing");
    assert.deepEqual(await queued(), { "isbn:1#0/1": TODAY + QUEUE_DAYS + 1 });
    assert.equal((await fold(NOW + (QUEUE_DAYS + 1) * 86_400)).stopped, "nothing");
    assert.deepEqual(await queued(), {});
  });

  it("keeps a subject queued when a witness arrives while it works", async () => {
    const print = await randomPrint(1);
    await witness("isbn:1#0/1", print, "k1", "k2");
    // The lease is asked for twice; a witness lands before the second time.
    let asked = 0;
    const done = await foldFingerprints({
      db,
      bucket,
      now: NOW,
      lease: async () => {
        if (asked++ === 1) await queue("isbn:1#0/1");
        return true;
      },
    });
    assert.equal(done.prints, 1);
    assert.deepEqual(await queued(), { "isbn:1#0/1": 0 });
    assert.equal((await fold()).stopped, "nothing");
    assert.deepEqual(await queued(), {});
  });

  it("is fed by the intake: an upload and a second key's offer queue the subject", async () => {
    const print = await randomPrint(1, 300);
    const offer: Offer = {
      ids: [{ scheme: "isbn", value: "9780261102217" }],
      part: 0,
      parts: 1,
      digest: print.digest,
      hashes: 300,
      durationMs: Math.round((300 * HASH_MICROS) / 1000),
    };
    assert.deepEqual(await answerOffers(db, bucket, "k1", [offer], NOW), ["send"]);
    assert.deepEqual(await queued(), {});
    assert.equal(
      await takePrint(db, bucket, "k1", print.digest, print.body, print.hashes, NOW),
      true,
    );
    assert.deepEqual(await queued(), { "isbn:9780261102217#0/1": 0 });
    assert.equal((await fold()).stopped, "nothing");
    assert.deepEqual(await queued(), {});
    assert.deepEqual(await answerOffers(db, bucket, "k2", [offer], NOW), ["counted"]);
    assert.deepEqual(await queued(), { "isbn:9780261102217#0/1": 0 });
    const done = await fold();
    assert.equal(done.pairs, 1);
    assert.equal(done.postings, 300);
  });

  it("reads the whole queue over its pages, a row's worth of subjects at a time", async () => {
    const print = await randomPrint(1, 100);
    await hold(print);
    const statements = [];
    for (let i = 0; i < 950; i++)
      for (const keyId of ["k1", "k2"])
        statements.push(
          db
            .prepare(
              "INSERT INTO fingerprint_witnesses (subject, digest, key_id, duration_ms, witnessed_day) VALUES (?, ?, ?, 1, 1)",
            )
            .bind(`isbn:${String(i).padStart(4, "0")}#0/1`, print.digest, keyId),
        );
    for (let i = 0; i < 950; i++)
      statements.push(
        db
          .prepare(
            "INSERT INTO fold_queue (subject, due_day, queued_day, version) VALUES (?, 0, ?, 0)",
          )
          .bind(`isbn:${String(i).padStart(4, "0")}#0/1`, TODAY),
      );
    for (let i = 0; i < statements.length; i += 50) await db.batch(statements.slice(i, i + 50));
    // A row lists so many subjects; the rest follow in later layers.
    const done = await fold();
    assert.equal(done.prints, 1);
    assert.equal(done.pairs, MAX_ROW_SUBJECTS);
    assert.equal(done.postings, 100);
    assert.equal(Object.keys(await queued()).length, 950 - MAX_ROW_SUBJECTS);
    let pairs = done.pairs;
    for (let run = 0; run < 3; run++) {
      const next = await fold();
      assert.equal(next.postings, 0);
      pairs += next.pairs;
    }
    assert.equal(pairs, 950);
    assert.equal((await fold()).stopped, "nothing");
    assert.deepEqual(await queued(), {});
    const found = await lookupPrints(
      [digestPrefix(digestBytes(print.digest) ?? new Uint8Array())],
      await manifest(),
      readBlock,
      new FooterCache(),
    );
    const [answer] = [...found.values()][0]?.prints ?? [];
    assert.equal(answer?.subjects.length, MAX_ANSWER_SUBJECTS);
    assert.equal(answer?.more, true);
  });
});

describe("clip matching", () => {
  it("looks up hashes spread over the clip first, without silence or repeats", () => {
    const short = Uint32Array.of(5, SILENCE_HASH, 5, 6);
    assert.deepEqual(lookupOrder(short), [0, 3]);
    const long = Uint32Array.from({ length: MAX_CLIP_HASHES }, (_, i) => i + 1);
    const order = lookupOrder(long);
    assert.equal(order.length, MAX_CLIP_LOOKUPS);
    assert.equal(new Set(order).size, MAX_CLIP_LOOKUPS);
    const first = order.slice(0, FIRST_LOOKUPS);
    assert.equal(first[0], 0);
    assert.ok(first.every((at, i) => i === 0 || at - (first[i - 1] ?? 0) >= 15));
  });

  it("compares a clip with a stretch at the shift that fits best", () => {
    const rand = rng(5);
    const stretch = Uint32Array.from({ length: 200 }, () => Math.floor(rand() * 2 ** 32));
    const clip = stretch.slice(20, 120);
    assert.deepEqual(clipError(clip, stretch, 18), { error: 0, start: 20 });
    assert.equal(clipError(clip, stretch, 40).error > 0.4, true);
    // Too little of the clip lies inside the stretch to judge.
    assert.deepEqual(clipError(clip, stretch, 170), { error: 1, start: 170 });
    assert.deepEqual(clipError(clip, stretch, -60), { error: 1, start: -60 });
    // A clip that starts before the stretch is judged where they overlap.
    assert.deepEqual(clipError(stretch.slice(0, 100), stretch.slice(30), -28), {
      error: 0,
      start: -30,
    });
  });

  it("parses a clip's bounds", () => {
    const body = (n: number) => printBytes(new Uint32Array(n).fill(7));
    assert.equal(parseClip(body(MIN_CLIP_HASHES)).ok, true);
    assert.equal(parseClip(body(MAX_CLIP_HASHES)).ok, true);
    assert.deepEqual(parseClip(body(MIN_CLIP_HASHES - 1)), { ok: false, reason: "too_short" });
    assert.deepEqual(parseClip(body(MAX_CLIP_HASHES + 1)), { ok: false, reason: "too_long" });
    assert.deepEqual(parseClip(new Uint8Array(0)), { ok: false, reason: "empty" });
    assert.deepEqual(parseClip(Uint8Array.of(2, 0, 0, 0, 0)), { ok: false, reason: "algorithm" });
  });

  it("finds the print a clip is from, exact or re-encoded, among others", async () => {
    const prints = await Promise.all([1, 2, 3, 4].map((seed) => randomPrint(seed)));
    for (const [i, print] of prints.entries()) await witness(`isbn:${i}#0/1`, print, "k1", "k2");
    await fold();
    // A second layer, so matching reads more than one.
    const late = await randomPrint(5);
    await witness("isbn:5#0/1", late, "k1", "k2");
    await fold();
    const published = await manifest();
    assert.equal(published.layers.length, 2);
    const footers = new FooterCache();
    const [, second] = prints;
    assert.ok(second !== undefined);

    const exact = await matchClip(clipOf(second, 700, 162), published, readBlock, footers);
    assert.deepEqual(exact, {
      matches: [
        {
          digest: second.digest,
          hashes: 2000,
          subjects: ["isbn:1#0/1"],
          more: false,
          offset: 700,
          error: 0,
        },
      ],
      truncated: false,
    });

    // Half the hashes differ by a bit: an eighth as many lookups hit, and
    // the stretch still agrees closely.
    const worn = await matchClip(clipOf(second, 700, 162, 2), published, readBlock, footers);
    assert.equal(worn.matches.length, 1);
    assert.equal(worn.matches[0]?.digest, second.digest);
    assert.equal(worn.matches[0]?.offset, 700);
    assert.ok((worn.matches[0]?.error ?? 1) < 0.02);

    // Found only by hashes outside the first round's.
    const clip = clipOf(late, 100, 600);
    const firstRound = new Set(lookupOrder(clip).slice(0, FIRST_LOOKUPS));
    for (const at of firstRound) clip[at] = ((clip[at] ?? 0) ^ 0x10) >>> 0;
    const deep = await matchClip(clip, published, readBlock, footers);
    assert.equal(deep.matches[0]?.digest, late.digest);
    assert.equal(deep.matches[0]?.offset, 100);

    // The first round's hashes point at the wrong place in the right
    // print; the second round's move the start, and it is compared again.
    const moved = clipOf(late, 1000, 600);
    const early = lookupOrder(moved).slice(0, FIRST_LOOKUPS);
    for (const [n, at] of early.entries()) {
      // Half of them occur 700 hashes earlier too, in order; the rest miss.
      if (n % 2 === 0) moved[at] = late.hashes[300 + at] ?? 0;
      else moved[at] = ((moved[at] ?? 0) ^ 0x10) >>> 0;
    }
    const again = await matchClip(moved, published, readBlock, footers);
    assert.equal(again.matches[0]?.digest, late.digest);
    assert.equal(again.matches[0]?.offset, 1000);

    // The end of a file: the clip runs past the print.
    const tail = new Uint32Array(162);
    tail.set(second.hashes.slice(1900), 0);
    const rand = rng(77);
    for (let i = 100; i < 162; i++) tail[i] = Math.floor(rand() * 2 ** 32);
    const end = await matchClip(tail, published, readBlock, footers);
    assert.equal(end.matches[0]?.offset, 1900);

    const stranger = await randomPrint(99);
    assert.deepEqual(await matchClip(clipOf(stranger, 0, 162), published, readBlock, footers), {
      matches: [],
      truncated: false,
    });
    // Hashes that occur in a print, in an order no print has.
    const shuffled = clipOf(second, 700, 162).reverse();
    assert.deepEqual((await matchClip(shuffled, published, readBlock, footers)).matches, []);
  });
});

/**
 * Bindings for the route tests.
 *
 * @returns The bindings.
 */
function env(): Env {
  const limiter = { limit: async ({ key: k }: { key: string }) => ({ success: k !== "over" }) };
  return {
    B2_BUCKET: "bookclerk-catalog",
    B2_KEY_ID: "key-id",
    B2_APPLICATION_KEY: "key",
    TOKEN_SECRET: SECRET,
    LIMIT_BASIC: limiter,
    LIMIT_CONTRIBUTOR: limiter,
    LIMIT_STEWARD: limiter,
  };
}

/**
 * A signed bearer header.
 *
 * @param keyId - The token's key.
 * @returns The header value.
 */
async function bearer(keyId = "plugin-1"): Promise<string> {
  return `Bearer ${await signToken(await importSecret(SECRET), { key: keyId, tier: "basic", expires: NOW + 3600 })}`;
}

/**
 * Posts to a route.
 *
 * @param path - The route.
 * @param body - The body.
 * @param headers - The request's headers.
 * @param now - The Worker's clock, moved on to read a manifest again.
 * @returns The response.
 */
function post(
  path: string,
  body: BodyInit,
  headers: Record<string, string>,
  now: number = NOW,
): Promise<Response> {
  const deps: Deps = { bucket, readBlock, readRange: memoryRanges(), now: () => now };
  return handle(
    new Request(`https://api.bookclerk.app${path}`, { method: "POST", headers, body }),
    env(),
    deps,
  );
}

describe("fingerprint routes", () => {
  it("answer 503 until a manifest exists, then lookups and matches", async () => {
    const print = await randomPrint(1);
    const authorization = await bearer();
    const json = { authorization, "content-type": "application/json" };
    const octets = { authorization, "content-type": "application/octet-stream" };
    const prefix = formatPrefix(digestPrefix(digestBytes(print.digest) ?? new Uint8Array()));
    const lookupBody = JSON.stringify({ prefixes: [prefix, "00000"] });
    const clip = printBytes(clipOf(print, 300, 162));
    assert.equal((await post(PRINT_LOOKUP_PATH, lookupBody, json)).status, 503);
    assert.equal((await post(MATCH_PATH, clip, octets)).status, 503);

    await witness("isbn:9780261102217#2/3", print, "k1", "k2");
    await fold();
    // The manifest is read again once its five minutes are over.
    const later = NOW + 301;
    const looked = await post(PRINT_LOOKUP_PATH, lookupBody, json, later);
    assert.equal(looked.status, 200);
    assert.deepEqual(await looked.json(), {
      sequence: 1,
      prints: {
        [prefix]: [[print.digest, 2000, ["isbn:9780261102217#2/3"], false]],
        "00000": [],
      },
      truncated: [],
    });
    const matched = await post(MATCH_PATH, clip, octets, later);
    assert.equal(matched.status, 200);
    assert.deepEqual(await matched.json(), {
      sequence: 1,
      matches: [
        {
          digest: print.digest,
          hashes: 2000,
          offset_ms: Math.round((300 * HASH_MICROS) / 1000),
          error: 0,
          subjects: ["isbn:9780261102217#2/3"],
          more: false,
        },
      ],
      truncated: false,
    });

    assert.equal((await post(PRINT_LOOKUP_PATH, "{}", json, later)).status, 400);
    assert.equal((await post(PRINT_LOOKUP_PATH, lookupBody, octets, later)).status, 415);
    assert.equal(
      (await post(PRINT_LOOKUP_PATH, lookupBody, { "content-type": "application/json" })).status,
      401,
    );
    assert.equal((await post(MATCH_PATH, clip, json, later)).status, 415);
    assert.equal(
      (await post(MATCH_PATH, clip, { "content-type": "application/octet-stream" })).status,
      401,
    );
    assert.equal(
      (await post(MATCH_PATH, clip, { ...octets, authorization: await bearer("over") })).status,
      429,
    );
    const short = await post(MATCH_PATH, printBytes(new Uint32Array(10)), octets, later);
    assert.equal(short.status, 400);
    assert.deepEqual(await short.json(), { error: "too_short" });
    const long = printBytes(new Uint32Array(MAX_CLIP_HASHES + 1));
    assert.equal((await post(MATCH_PATH, long, octets, later)).status, 413);
    assert.equal(
      (
        await post(MATCH_PATH, new Blob([long]).stream(), {
          ...octets,
          // No Content-Length: the body is cut off as it is read.
        })
      ).status,
      413,
    );

    // The tool answers the same match for an agent.
    const args = { hashes: [...clipOf(print, 300, 162)] };
    const reply = await post(
      MCP_PATH,
      JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: {
          name: "identify_audio",
          arguments: args,
          _meta: {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
          },
        },
      }),
      {
        ...json,
        "mcp-method": "tools/call",
        "mcp-name": "identify_audio",
        "mcp-protocol-version": "2026-07-28",
      },
      later,
    );
    assert.equal(reply.status, 200);
    const answer = (await reply.json()) as { result: { structuredContent: unknown } };
    assert.deepEqual(answer.result.structuredContent, {
      matches: [
        {
          files: [{ scheme: "isbn", value: "9780261102217", part: 2, parts: 3 }],
          moreFiles: false,
          offsetSeconds: 37.1,
          durationSeconds: 248,
          error: 0,
        },
      ],
      incomplete: false,
    });
  });

  it("answers the tool with an error while nothing is published", async () => {
    const ctx = { manifest: undefined, readBlock, footers: new FooterCache() };
    const reply = await answerMcp(
      1,
      "tools/call",
      "identify_audio",
      { hashes: Array(60).fill(1) },
      ctx,
    );
    assert.ok("result" in reply);
    assert.equal((reply.result as { isError: boolean }).isError, true);
    const refused = await answerMcp(1, "tools/call", "identify_audio", { hashes: [1.5] }, ctx);
    assert.ok("result" in refused);
    assert.equal((refused.result as { isError: boolean }).isError, true);
  });
});

/** A call of the claims object that takes or renews a lease. */
type Lease = (key: string, holder: string, now: number, seconds: number) => Promise<boolean>;

/**
 * A stand-in for the claims object, whose storage is a map.
 *
 * @returns The lease call, with the renew call as its `renew`.
 */
function leases(): Lease & { renew: Lease } {
  const stored = new Map<string, unknown>();
  const self = {
    ctx: {
      storage: {
        get: async (k: string) => stored.get(k),
        put: async (k: string, value: unknown) => {
          stored.set(k, value);
        },
      },
    },
  };
  const lease: Lease = (...args) => CatalogClaims.prototype.lease.call(self as never, ...args);
  const renew: Lease = (...args) => CatalogClaims.prototype.renew.call(self as never, ...args);
  return Object.assign(lease, { renew });
}

describe("the scheduled fold", () => {
  it("holds a lease others cannot take until it ends", async () => {
    const lease = leases();
    assert.equal(await lease("leases/x", "a", 100, 60), true);
    assert.equal(await lease("leases/x", "b", 159, 60), false);
    assert.equal(await lease("leases/x", "a", 159, 60), true);
    assert.equal(await lease("leases/x", "b", 218, 60), false);
    assert.equal(await lease("leases/x", "b", 219, 60), true);
    assert.equal(await lease("leases/x", "a", 220, 60), false);
    assert.equal(await lease("leases/y", "a", 220, 60), true);
  });

  it("renews a lease only for the holder that took it last", async () => {
    const lease = leases();
    assert.equal(await lease.renew("leases/x", "a", 100, 60), false);
    assert.equal(await lease("leases/x", "a", 100, 60), true);
    // The lease ended, but nobody else took it: the holder may go on.
    assert.equal(await lease.renew("leases/x", "a", 500, 60), true);
    assert.equal(await lease("leases/x", "b", 600, 60), true);
    assert.equal(await lease.renew("leases/x", "a", 601, 60), false);
    // Renewing for no time gives the lease up.
    assert.equal(await lease.renew("leases/x", "b", 602, 0), true);
    assert.equal(await lease("leases/x", "a", 602, 60), true);
  });

  it("runs under the claims object's lease, and not without its bindings", async () => {
    // The cron the Worker folds on is one wrangler.toml schedules.
    const crons = JSON.parse((bindings as unknown as { CRONS: string }).CRONS) as string[];
    for (const cron of [FOLD_CRON, CLAIM_CRON, CONTENT_CRON]) assert.ok(crons.includes(cron), cron);
    await witness("isbn:1#0/1", await randomPrint(1), "k1", "k2");
    const deps = { bucket, now: () => NOW };
    assert.equal(await runFold(env(), deps, "run-1"), undefined);
    assert.equal(await runFold({ ...env(), INTAKE: db }, deps, "run-1"), undefined);
    const lease = leases();
    const CLAIMS = {
      getByName: () => ({ lease, renew: lease.renew }),
    } as unknown as NonNullable<Env["CLAIMS"]>;
    await lease("leases/fingerprint-fold", "other", NOW - 10, 60);
    const busy = await runFold({ ...env(), INTAKE: db, CLAIMS }, deps, "run-1");
    assert.equal(busy?.stopped, "busy");
    const done = await runFold(
      { ...env(), INTAKE: db, CLAIMS },
      { bucket, now: () => NOW + 60 },
      "run-1",
    );
    assert.equal(done?.layer, "l00000000");
    // The run gave the lease up, so the next need not wait for it to end.
    assert.equal(await lease("leases/fingerprint-fold", "other", NOW + 61, 60), true);
  });

  it("merges under the same lease, and gives it up after", async () => {
    const crons = JSON.parse((bindings as unknown as { CRONS: string }).CRONS) as string[];
    assert.ok(crons.includes(MERGE_CRON));
    const deps = { bucket, now: () => NOW };
    assert.equal(await runMerge(env(), deps, "run-1"), undefined);
    const lease = leases();
    const CLAIMS = {
      getByName: () => ({ lease, renew: lease.renew }),
    } as unknown as NonNullable<Env["CLAIMS"]>;
    await lease("leases/fingerprint-fold", "fold", NOW - 10, 60);
    assert.equal((await runMerge({ ...env(), CLAIMS }, deps, "run-1"))?.stopped, "busy");
    // A run that never had the lease does not give up the holder's.
    assert.equal(await lease("leases/fingerprint-fold", "other", NOW, 60), false);
    // Four small layers are merged into one by a run that has the lease.
    for (let i = 1; i <= 4; i++) {
      await witness(`isbn:${i}#0/1`, await randomPrint(i), "k1", "k2");
      const folded = await runFold(
        { ...env(), INTAKE: db, CLAIMS },
        { bucket, now: () => NOW + 60 * i },
        `fold-${i}`,
      );
      assert.equal(folded?.layer, `l0000000${i - 1}`);
    }
    const late = { bucket, now: () => NOW + 600 };
    const merged = await runMerge({ ...env(), CLAIMS }, late, "run-2");
    assert.deepEqual(merged?.finished, ["m00000004"]);
    assert.deepEqual(
      (await manifest()).layers.map((layer) => layer.name),
      ["m00000004"],
    );
    assert.equal(await lease("leases/fingerprint-fold", "other", NOW + 600, 60), true);
    // A failed run gives the lease up too.
    objects.set(FINGERPRINT_MANIFEST_KEY, new TextEncoder().encode("{"));
    await assert.rejects(runMerge({ ...env(), CLAIMS }, { bucket, now: () => NOW + 700 }, "run-3"));
    assert.equal(await lease("leases/fingerprint-fold", "other", NOW + 700, 60), true);
  });

  it("does nothing on its crons while the bindings are missing", async () => {
    for (const cron of [FOLD_CRON, MERGE_CRON, CLAIM_CRON, CONTENT_CRON])
      await worker.scheduled({ cron } as ScheduledController, env(), CONTEXT);
  });
});
