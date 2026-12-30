// Contribution intake against the runtime's own D1: key registration, the
// offer and upload routes, the caps that bound a flood, and vesting.

import assert from "node:assert/strict";
import { beforeEach, describe, it } from "vitest";

import { KEY_HEADER, SIGNATURE_HEADER, signedText, TIME_HEADER } from "./contributor.ts";
import {
  answerOffers,
  ASK_SECONDS,
  inboxKey,
  keyTrust,
  keyWeight,
  MAX_KEY_PRINTS,
  MAX_OPEN_ASKS,
  MAX_SUBJECT_PRINTS,
  RAMP_DAYS,
  registeredDay,
  registerKey,
  standing,
  takePrint,
} from "./intake.ts";
import type { Offer } from "./fingerprint-offer.ts";
import { HASH_MICROS, printBytes } from "./prints.ts";
import { base64Url, sessionKeyId } from "./session.ts";
import { rng, seed } from "./test-support/fuzz.ts";
import { emptyIntake } from "./test-support/intake-db.ts";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";
import { handle, KEYS_PATH, OFFER_PATH, PRINTS_PATH, type Deps, type Env } from "./worker.ts";

/** Fixed clock: the time the seeds were signed at. */
const NOW = 1_796_800_000;

/** The host the seeds were signed for. */
const HOST = "https://api.bookclerk.app";

/** A print and what an offer says of it. */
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
 * @param seedNumber - PRNG seed.
 * @param length - Hashes.
 * @returns The print.
 */
function randomPrint(seedNumber: number, length = 300): Promise<TestPrint> {
  const rand = rng(seedNumber);
  return printOf(Uint32Array.from({ length }, () => Math.floor(rand() * 2 ** 32)));
}

/**
 * The same recording as another print, as a second library decodes it: a
 * bit flipped in every third hash.
 *
 * @param print - The print.
 * @returns Its near twin, with another digest.
 */
function twinOf(print: TestPrint): Promise<TestPrint> {
  return printOf(print.hashes.map((hash, i) => (i % 3 === 0 ? hash ^ (1 << (i % 32)) : hash)));
}

/**
 * An offer of a print for one LibriVox book.
 *
 * @param print - The print.
 * @param book - The book's LibriVox id.
 * @param extra - Fields to change.
 * @returns The offer.
 */
function offerOf(print: TestPrint, book = "2315", extra: Partial<Offer> = {}): Offer {
  return {
    ids: [{ scheme: "librivox", value: book }],
    part: 0,
    parts: 1,
    digest: print.digest,
    hashes: print.hashes.length,
    durationMs: Math.round((print.hashes.length * HASH_MICROS) / 1000),
    ...extra,
  };
}

/** A contributor in a test: a key pair and its id. */
interface Contributor {
  /** The key's id. */
  readonly id: string;
  /** The public key, base64url. */
  readonly key: string;
  /** The private key. */
  readonly secret: CryptoKey;
}

/**
 * Makes a key pair and registers it.
 *
 * @param db - The intake database.
 * @param now - When it registers.
 * @returns The contributor.
 */
async function contributor(db: D1Database, now = NOW): Promise<Contributor> {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, [
    "sign",
    "verify",
  ])) as CryptoKeyPair;
  const raw = new Uint8Array((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer);
  const id = await sessionKeyId(raw);
  const key = base64Url(raw);
  await registerKey(db, id, key, now);
  return { id, key, secret: pair.privateKey };
}

/**
 * All rows of a table, as JSON text.
 *
 * @param db - The intake database.
 * @param sql - The query.
 * @returns The rows.
 */
async function rows(db: D1Database, sql: string): Promise<Record<string, unknown>[]> {
  return (await db.prepare(sql).all<Record<string, unknown>>()).results;
}

/**
 * A database that runs something else just before its next batch of
 * writes, as a request that overlaps this one would.
 *
 * @param db - The intake database.
 * @param first - What lands before the batch, once.
 * @param skip - Batches to let through first: an offer request opens with
 *   one that sweeps the key's lapsed asks, before it reads anything.
 * @returns The database to hand the request that loses the race.
 */
function before(db: D1Database, first: () => Promise<unknown>, skip = 0): D1Database {
  let ran = false;
  let left = skip;
  return new Proxy(db, {
    get(target, property) {
      if (property === "batch")
        return async (statements: D1PreparedStatement[]) => {
          if (left > 0) left--;
          else if (!ran) {
            ran = true;
            await first();
          }
          return target.batch(statements);
        };
      const value: unknown = Reflect.get(target, property);
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
}

describe("intake store", () => {
  let db: D1Database;
  beforeEach(async () => {
    db = await emptyIntake();
  });

  it("registers a key once and keeps its first day", async () => {
    assert.equal(await registeredDay(db, "k"), undefined);
    await registerKey(db, "k", "public", NOW);
    await registerKey(db, "k", "public", NOW + 5 * 86_400);
    assert.equal(await registeredDay(db, "k"), Math.floor(NOW / 86_400));
  });

  it("asks for an unknown print, takes it, and counts a second key without an upload", async () => {
    const bucket = memoryBucket();
    const print = await randomPrint(1);
    const offer = offerOf(print);
    assert.deepEqual(await answerOffers(db, bucket, "a", [offer], NOW), ["send"]);
    // Asked again before the upload: the same ask.
    assert.deepEqual(await answerOffers(db, bucket, "a", [offer], NOW + 1), ["send"]);
    assert.equal((await rows(db, "SELECT * FROM fingerprint_asks")).length, 1);

    // Another key's upload of the same bytes was not asked for.
    assert.equal(
      await takePrint(db, bucket, "b", print.digest, print.body, print.hashes, NOW),
      false,
    );
    // Nor is a print of another length than offered.
    const short = print.hashes.subarray(1);
    assert.equal(await takePrint(db, bucket, "a", print.digest, print.body, short, NOW), false);
    assert.equal(await bucket.get(inboxKey(print.digest)), undefined);

    assert.equal(
      await takePrint(db, bucket, "a", print.digest, print.body, print.hashes, NOW),
      true,
    );
    assert.deepEqual(await bucket.get(inboxKey(print.digest)), print.body);
    assert.deepEqual(await rows(db, "SELECT * FROM fingerprint_asks"), []);
    assert.deepEqual(await rows(db, "SELECT * FROM fingerprint_witnesses"), [
      {
        subject: "librivox:2315#0/1",
        digest: print.digest,
        key_id: "a",
        duration_ms: offer.durationMs,
        witnessed_day: Math.floor(NOW / 86_400),
      },
    ]);
    // The ask is spent.
    assert.equal(
      await takePrint(db, bucket, "a", print.digest, print.body, print.hashes, NOW),
      false,
    );

    assert.deepEqual(await answerOffers(db, bucket, "a", [offer], NOW), ["counted"]);
    assert.deepEqual(await answerOffers(db, bucket, "b", [offer], NOW), ["counted"]);
    assert.deepEqual(await answerOffers(db, bucket, "b", [offer], NOW), ["counted"]);
    assert.equal((await rows(db, "SELECT * FROM fingerprint_witnesses")).length, 2);
  });

  it("lets an ask lapse", async () => {
    const bucket = memoryBucket();
    const print = await randomPrint(2);
    await answerOffers(db, bucket, "a", [offerOf(print)], NOW);
    const late = NOW + ASK_SECONDS;
    assert.equal(
      await takePrint(db, bucket, "a", print.digest, print.body, print.hashes, late),
      false,
    );
    assert.equal(
      await takePrint(db, bucket, "a", print.digest, print.body, print.hashes, late - 1),
      true,
    );
    // A lapsed ask is swept when its key next offers.
    const other = await randomPrint(3);
    await answerOffers(db, bucket, "a", [offerOf(other, "9")], NOW);
    const third = await randomPrint(7);
    await answerOffers(db, bucket, "a", [offerOf(third, "10")], NOW + ASK_SECONDS);
    assert.deepEqual(
      (await rows(db, "SELECT digest FROM fingerprint_asks")).map((row) => row["digest"]),
      [third.digest],
    );
  });

  it("compares a second library's print of the same file and of another book", async () => {
    const bucket = memoryBucket();
    const first = await randomPrint(4);
    const twin = await twinOf(first);
    const other = await randomPrint(5);
    const half = await printOf(first.hashes.subarray(0, 150));
    assert.notEqual(first.digest, twin.digest);
    // What was heard in each of them is waiting for a second opinion.
    const files = [first, twin, other, half].map(({ digest }, i) =>
      db
        .prepare("INSERT INTO content_files (copy, part, parts, digest) VALUES (?, 0, 1, ?)")
        .bind(`copy${i}`, digest),
    );
    await db.batch(files);
    for (const [key, print] of [
      ["a", first],
      ["b", twin],
      ["c", other],
      ["d", half],
    ] as const) {
      assert.deepEqual(await answerOffers(db, bucket, key, [offerOf(print)], NOW), ["send"]);
      assert.equal(
        await takePrint(db, bucket, key, print.digest, print.body, print.hashes, NOW),
        true,
      );
    }
    const verdicts = new Map(
      (await rows(db, "SELECT low, high, same FROM fingerprint_comparisons")).map((row) => [
        `${String(row["low"])} ${String(row["high"])}`,
        row["same"],
      ]),
    );
    const verdict = (a: TestPrint, b: TestPrint): unknown =>
      verdicts.get(a.digest < b.digest ? `${a.digest} ${b.digest}` : `${b.digest} ${a.digest}`);
    assert.equal(verdicts.size, 6);
    assert.equal(verdict(first, twin), 1);
    assert.equal(verdict(first, other), 0);
    assert.equal(verdict(twin, other), 0);
    // Too short to be the same file: decided without reading it.
    assert.equal(verdict(first, half), 0);
    // The two that are one recording are weighed together.
    assert.deepEqual(
      (await rows(db, "SELECT copy FROM content_queue ORDER BY copy")).map(({ copy }) => copy),
      ["copy0", "copy1"],
    );

    // A print gone from the inbox, or spoiled there, is not judged.
    const late = await randomPrint(6);
    await bucket.delete([inboxKey(other.digest)]);
    await bucket.put(inboxKey(twin.digest), Uint8Array.of(7));
    await db.prepare("DELETE FROM fingerprint_witnesses WHERE key_id IN ('a', 'd')").run();
    await answerOffers(db, bucket, "e", [offerOf(late)], NOW);
    assert.equal(await takePrint(db, bucket, "e", late.digest, late.body, late.hashes, NOW), true);
    assert.equal((await rows(db, "SELECT * FROM fingerprint_comparisons")).length, 6);
  });

  it("gives a full subject's youngest print's place to an older key", async () => {
    const bucket = memoryBucket();
    const DAY = 86_400;
    /**
     * The prints the subject holds, with their keys.
     *
     * @param book - The subject's ISBN ending.
     * @returns `digest key` lines, sorted.
     */
    const seated = async (book: string): Promise<string[]> =>
      (
        await rows(
          db,
          `SELECT digest, key_id FROM fingerprint_witnesses WHERE subject LIKE '%${book}#%' ORDER BY digest, key_id`,
        )
      ).map((row) => `${String(row["digest"])} ${String(row["key_id"])}`);
    /**
     * Offers a print and uploads it when asked.
     *
     * @param key - The key.
     * @param print - The print.
     * @param book - The subject's ISBN ending.
     * @returns The answer to the offer.
     */
    const give = async (key: string, print: TestPrint, book: string): Promise<string> => {
      const [answer] = await answerOffers(db, bucket, key, [offerOf(print, book)], NOW);
      if (answer === "send")
        await takePrint(db, bucket, key, print.digest, print.body, print.hashes, NOW);
      return answer ?? "";
    };
    // Four keys made today fill an edition's file.
    const young = await Promise.all([30, 31, 32, 33].map((s) => randomPrint(s)));
    for (const [i, print] of young.entries()) {
      await registerKey(db, `y${i}`, `y${i}`, NOW);
      assert.equal(await give(`y${i}`, print, "88"), "send");
    }
    await registerKey(db, "peer", "peer", NOW);
    await registerKey(db, "old", "old", NOW - 10 * DAY);
    await registerKey(db, "older", "older", NOW - 20 * DAY);
    // A key of the same day finds it full; an older one takes a place.
    assert.equal(await give("peer", await randomPrint(34), "88"), "full");
    const mine = await randomPrint(35);
    assert.equal(await give("old", mine, "88"), "send");
    const ordered = [...young].sort((a, b) => (a.digest < b.digest ? -1 : 1));
    const first = ordered[0] as TestPrint;
    const after = await seated("88");
    assert.equal(after.length, MAX_SUBJECT_PRINTS);
    assert.ok(after.includes(`${mine.digest} old`));
    assert.ok(!after.some((line) => line.startsWith(first.digest)));
    // A print the catalog holds takes a place the same way, without an upload.
    const elsewhere = await randomPrint(36);
    assert.equal(await give("older", elsewhere, "89"), "send");
    assert.equal(await give("older", elsewhere, "88"), "counted");
    assert.equal((await seated("88")).length, MAX_SUBJECT_PRINTS);
    assert.ok((await seated("88")).includes(`${elsewhere.digest} older`));
    // A young print an older key also witnessed keeps its place, and so
    // does a published one: only the last young print alone gives way.
    const [shared, published] = ordered.slice(2) as [TestPrint, TestPrint];
    assert.equal(await give("older", shared, "88"), "counted");
    const subject = String(
      (await rows(db, "SELECT subject FROM fingerprint_witnesses WHERE key_id = 'old'"))[0]?.[
        "subject"
      ],
    );
    await db
      .prepare("INSERT INTO fingerprint_folded (subject, digest, layer) VALUES (?, ?, 'l00000000')")
      .bind(subject, published.digest)
      .run();
    await registerKey(db, "oldest", "oldest", NOW - 30 * DAY);
    assert.equal(await give("oldest", await randomPrint(37), "88"), "send");
    const last = await seated("88");
    assert.ok(last.some((line) => line.startsWith(shared.digest)));
    assert.ok(last.some((line) => line.startsWith(published.digest)));
    assert.ok(!last.includes(`${mine.digest} old`));
    // Now every place is an older key's or published: nobody else gets in.
    await registerKey(db, "mid", "mid", NOW - 15 * DAY);
    assert.equal(await give("mid", await randomPrint(38), "88"), "full");
    // A subject the key's own first offer fills gives way to its second
    // offer of the same request.
    const three = await Promise.all([50, 51, 52].map((s) => randomPrint(s)));
    for (const [i, print] of three.entries())
      assert.equal(await give(`y${i}`, print, "91"), "send");
    const fresh = await randomPrint(53);
    assert.deepEqual(
      await answerOffers(
        db,
        bucket,
        "oldest",
        [offerOf(elsewhere, "91"), offerOf(fresh, "91")],
        NOW,
      ),
      ["counted", "send"],
    );
    // A print whose keys' weights add up to one can vest, and keeps its
    // place: the fold may be publishing it.
    const halves = await Promise.all([60, 61, 62, 63].map((s) => randomPrint(s)));
    for (const [i, print] of halves.entries()) {
      for (const half of [`h${i}a`, `h${i}b`]) {
        await registerKey(db, half, half, NOW - (RAMP_DAYS / 2) * DAY);
        assert.notEqual(await give(half, print, "92"), "full");
      }
    }
    assert.equal(await give("oldest", await randomPrint(64), "92"), "full");
    // A key at its full weight keeps its place whoever asks.
    const grown = await Promise.all([40, 41, 42, 43].map((s) => randomPrint(s)));
    for (const [i, print] of grown.entries()) {
      await registerKey(db, `g${i}`, `g${i}`, NOW - RAMP_DAYS * DAY);
      assert.equal(await give(`g${i}`, print, "90"), "send");
    }
    await registerKey(db, "ancient", "ancient", NOW - 300 * DAY);
    assert.equal(await give("ancient", await randomPrint(44), "90"), "full");
  });

  it("bounds the prints of one subject, of one key, and a key's open asks", async () => {
    const bucket = memoryBucket();
    const prints = await Promise.all([10, 11, 12, 13, 14].map((s) => randomPrint(s)));
    // One key may hold MAX_KEY_PRINTS different prints of a file.
    for (const [i, print] of prints.entries()) {
      const answer = await answerOffers(db, bucket, "a", [offerOf(print)], NOW);
      assert.deepEqual(answer, [i < MAX_KEY_PRINTS ? "send" : "full"], `print ${i}`);
      if (i < MAX_KEY_PRINTS)
        await takePrint(db, bucket, "a", print.digest, print.body, print.hashes, NOW);
    }
    // And a file keeps MAX_SUBJECT_PRINTS over all keys.
    for (const [i, print] of prints.entries()) {
      if (i < MAX_KEY_PRINTS) continue;
      const key = `k${i}`;
      const answer = await answerOffers(db, bucket, key, [offerOf(print)], NOW);
      assert.deepEqual(answer, [i < MAX_SUBJECT_PRINTS ? "send" : "full"], `print ${i}`);
      if (i < MAX_SUBJECT_PRINTS)
        await takePrint(db, bucket, key, print.digest, print.body, print.hashes, NOW);
    }
    // A print that filled up while its ask was open is taken and dropped.
    const racer = await randomPrint(20);
    const winner = await randomPrint(21);
    await answerOffers(db, bucket, "r", [offerOf(racer, "77")], NOW);
    for (const s of [22, 23, 24, 25]) {
      const print = s === 22 ? winner : await randomPrint(s);
      await answerOffers(db, bucket, `w${s}`, [offerOf(print, "77")], NOW);
      await takePrint(db, bucket, `w${s}`, print.digest, print.body, print.hashes, NOW);
    }
    assert.equal(
      await takePrint(db, bucket, "r", racer.digest, racer.body, racer.hashes, NOW),
      true,
    );
    assert.equal(await bucket.get(inboxKey(racer.digest)), undefined);
    assert.deepEqual(await rows(db, "SELECT * FROM fingerprint_asks WHERE key_id = 'r'"), []);

    // Offers past a key's open asks wait; one already asked is asked again.
    const many = Array.from({ length: 50 }, (_, i) =>
      offerOf(prints[0] as TestPrint, String(1000 + i), {
        digest: base64Url(new Uint8Array(32).fill(i)),
      }),
    );
    for (let batch = 0; batch < MAX_OPEN_ASKS / 50; batch++)
      assert.ok(
        (
          await answerOffers(
            db,
            bucket,
            "z",
            many.map((offer, i) => ({
              ...offer,
              digest: base64Url(new Uint8Array(32).fill(i).fill(batch + 100, 16)),
            })),
            NOW,
          )
        ).every((answer) => answer === "send"),
      );
    const again = {
      ...(many[0] as Offer),
      digest: base64Url(new Uint8Array(32).fill(0).fill(100, 16)),
    };
    assert.deepEqual(await answerOffers(db, bucket, "z", [many[1] as Offer, again], NOW), [
      "later",
      "send",
    ]);
  });

  it("compares a held print with the prints of a subject it joins later", async () => {
    const bucket = memoryBucket();
    const first = await randomPrint(40);
    const twin = await twinOf(first);
    const lost = await randomPrint(41);
    // Two libraries send the same recording under different editions.
    for (const [key, print, book] of [
      ["a", first, "500"],
      ["b", twin, "501"],
      ["c", lost, "502"],
    ] as const) {
      await answerOffers(db, bucket, key, [offerOf(print, book)], NOW);
      await takePrint(db, bucket, key, print.digest, print.body, print.hashes, NOW);
    }
    assert.deepEqual(await rows(db, "SELECT * FROM fingerprint_comparisons"), []);
    // The first names the second's edition too: no upload, but a verdict.
    assert.deepEqual(await answerOffers(db, bucket, "a", [offerOf(first, "501")], NOW), [
      "counted",
    ]);
    const [low, high] = first.digest < twin.digest ? [first, twin] : [twin, first];
    assert.deepEqual(await rows(db, "SELECT low, high, same FROM fingerprint_comparisons"), [
      { low: low.digest, high: high.digest, same: 1 },
    ]);

    // A held print gone from the inbox joins a subject without a verdict.
    await bucket.delete([inboxKey(lost.digest)]);
    assert.deepEqual(await answerOffers(db, bucket, "c", [offerOf(lost, "500")], NOW), ["counted"]);
    assert.equal((await rows(db, "SELECT * FROM fingerprint_comparisons")).length, 1);
  });

  it("asks once for a print offered for two editions and witnesses both", async () => {
    const bucket = memoryBucket();
    const print = await randomPrint(42);
    assert.deepEqual(
      await answerOffers(db, bucket, "a", [offerOf(print, "600"), offerOf(print, "601")], NOW),
      ["send", "send"],
    );
    assert.deepEqual(await answerOffers(db, bucket, "a", [offerOf(print, "602")], NOW + 1), [
      "send",
    ]);
    assert.equal((await rows(db, "SELECT * FROM fingerprint_asks")).length, 1);
    assert.equal(
      await takePrint(db, bucket, "a", print.digest, print.body, print.hashes, NOW + 2),
      true,
    );
    assert.deepEqual(
      (await rows(db, "SELECT subject FROM fingerprint_witnesses ORDER BY subject")).map(
        (row) => row["subject"],
      ),
      ["librivox:600#0/1", "librivox:601#0/1", "librivox:602#0/1"],
    );
  });

  it("holds the caps when two uploads race for the last place", async () => {
    const inner = memoryBucket();
    const prints = await Promise.all([50, 51, 52, 53, 54].map((s) => randomPrint(s)));
    const keys = ["a", "b", "c", "d", "e"];
    for (let i = 0; i < 3; i++) {
      const print = prints[i] as TestPrint;
      await answerOffers(db, inner, keys[i] as string, [offerOf(print, "700")], NOW);
      await takePrint(db, inner, keys[i] as string, print.digest, print.body, print.hashes, NOW);
    }
    const [fourth, fifth] = [prints[3] as TestPrint, prints[4] as TestPrint];
    await answerOffers(db, inner, "d", [offerOf(fourth, "700")], NOW);
    await answerOffers(db, inner, "e", [offerOf(fifth, "700")], NOW);
    // The other upload lands whole while this one is storing its print,
    // after this one has read a free place.
    let raced = false;
    const racing: typeof inner = {
      ...inner,
      put: async (key, bytes) => {
        if (!raced) {
          raced = true;
          await takePrint(db, inner, "e", fifth.digest, fifth.body, fifth.hashes, NOW);
        }
        await inner.put(key, bytes);
      },
    };
    await takePrint(db, racing, "d", fourth.digest, fourth.body, fourth.hashes, NOW);
    assert.equal(raced, true);
    const kept = await rows(
      db,
      "SELECT DISTINCT digest FROM fingerprint_witnesses WHERE subject = 'librivox:700#0/1'",
    );
    assert.equal(kept.length, MAX_SUBJECT_PRINTS);
    assert.ok(!kept.some((row) => row["digest"] === fourth.digest));
  });

  it("compares two uploads that race into the same subject", async () => {
    const inner = memoryBucket();
    const first = await randomPrint(60);
    const twin = await twinOf(first);
    await answerOffers(db, inner, "a", [offerOf(first, "800")], NOW);
    await answerOffers(db, inner, "b", [offerOf(twin, "800")], NOW);
    // The twin lands whole after the first has read an empty subject.
    const racing: typeof inner = {
      ...inner,
      put: async (key, bytes) => {
        await takePrint(db, inner, "b", twin.digest, twin.body, twin.hashes, NOW);
        await inner.put(key, bytes);
      },
    };
    await takePrint(db, racing, "a", first.digest, first.body, first.hashes, NOW);
    assert.deepEqual(await rows(db, "SELECT same FROM fingerprint_comparisons"), [{ same: 1 }]);
  });

  it("reaches a verdict that failed at upload when the print is offered again", async () => {
    const inner = memoryBucket();
    const first = await randomPrint(70);
    const twin = await twinOf(first);
    await answerOffers(db, inner, "a", [offerOf(first, "900")], NOW);
    await takePrint(db, inner, "a", first.digest, first.body, first.hashes, NOW);
    await answerOffers(db, inner, "b", [offerOf(twin, "900")], NOW);
    const failing: typeof inner = {
      ...inner,
      get: () => Promise.reject(new Error("storage is away")),
    };
    // The upload is taken although the other print could not be read.
    assert.equal(await takePrint(db, failing, "b", twin.digest, twin.body, twin.hashes, NOW), true);
    assert.deepEqual(await rows(db, "SELECT * FROM fingerprint_comparisons"), []);
    // Offered again while storage is still away: answered all the same.
    assert.deepEqual(await answerOffers(db, failing, "b", [offerOf(twin, "900")], NOW), [
      "counted",
    ]);
    assert.deepEqual(await rows(db, "SELECT * FROM fingerprint_comparisons"), []);
    // The fold has since given up on the subject, as it does after its days.
    await db.prepare("DELETE FROM fold_queue").run();
    assert.deepEqual(
      await answerOffers(db, inner, "b", [offerOf(twin, "900"), offerOf(twin, "900")], NOW),
      ["counted", "counted"],
    );
    assert.deepEqual(await rows(db, "SELECT same FROM fingerprint_comparisons"), [{ same: 1 }]);
    // No witness was added, but the verdict queues the subject again.
    assert.deepEqual(
      await rows(db, "SELECT subject, due_day FROM fold_queue"),
      (await rows(db, "SELECT DISTINCT subject FROM fingerprint_witnesses")).map((row) => ({
        ...row,
        due_day: 0,
      })),
    );
    // Offered once more: the verdict stands and nothing is queued for it.
    await db.prepare("DELETE FROM fold_queue").run();
    await answerOffers(db, inner, "b", [offerOf(twin, "900")], NOW);
    assert.deepEqual(await rows(db, "SELECT * FROM fold_queue"), []);
  });

  it("answers from what the write did when another request got there first", async () => {
    const bucket = memoryBucket();
    const prints = await Promise.all([80, 81, 82, 83, 84].map((s) => randomPrint(s)));
    const keys = ["a", "b", "c", "d", "e"];
    // Five held prints: three under one book, two under two others.
    for (let i = 0; i < 5; i++) {
      const print = prints[i] as TestPrint;
      const book = i < 3 ? "950" : `95${i}`;
      await answerOffers(db, bucket, keys[i] as string, [offerOf(print, book)], NOW);
      await takePrint(db, bucket, keys[i] as string, print.digest, print.body, print.hashes, NOW);
    }
    const [fourth, fifth] = [prints[3] as TestPrint, prints[4] as TestPrint];
    // Both read one free place under the book; the other request writes first.
    const filled = before(db, () => answerOffers(db, bucket, "e", [offerOf(fifth, "950")], NOW), 1);
    // Offered twice in the batch: neither answer may say it was counted.
    assert.deepEqual(
      await answerOffers(
        filled,
        bucket,
        "d",
        [offerOf(fourth, "950"), offerOf(fourth, "950")],
        NOW,
      ),
      ["full", "full"],
    );
    assert.deepEqual(
      await rows(
        db,
        "SELECT 1 FROM fingerprint_witnesses WHERE key_id = 'd' AND subject LIKE '%:950#%'",
      ),
      [],
    );

    // A key one ask short of its cap, asked twice at once for new prints.
    await db.batch(
      Array.from({ length: MAX_OPEN_ASKS - 1 }, (_, i) =>
        db
          .prepare(
            "INSERT INTO fingerprint_asks (key_id, digest, hashes, duration_ms, expires_at) VALUES ('z', ?, 300, 37143, ?)",
          )
          .bind(`filler-${i}`, NOW + ASK_SECONDS),
      ),
    );
    const one = await randomPrint(85);
    const two = await randomPrint(86);
    const taken = before(db, () => answerOffers(db, bucket, "z", [offerOf(one, "960")], NOW), 1);
    assert.deepEqual(await answerOffers(taken, bucket, "z", [offerOf(two, "961")], NOW), ["later"]);
    assert.equal(
      (await rows(db, "SELECT 1 FROM fingerprint_asks WHERE key_id = 'z'")).length,
      MAX_OPEN_ASKS,
    );
  });

  it("keeps every subject of an ask when offers and the upload overlap", async () => {
    const inner = memoryBucket();
    const print = await randomPrint(90);
    const subjects = async (): Promise<unknown[]> =>
      (await rows(db, "SELECT subject FROM fingerprint_witnesses ORDER BY subject")).map(
        (row) => row["subject"],
      );
    // Two requests add different editions to the same ask at once.
    await answerOffers(db, inner, "a", [offerOf(print, "970")], NOW);
    const racing = before(db, () => answerOffers(db, inner, "a", [offerOf(print, "971")], NOW), 1);
    assert.deepEqual(await answerOffers(racing, inner, "a", [offerOf(print, "972")], NOW), [
      "send",
    ]);
    // A fourth edition is offered while the upload is storing the print.
    const storing: typeof inner = {
      ...inner,
      put: async (key, bytes) => {
        assert.deepEqual(await answerOffers(db, inner, "a", [offerOf(print, "973")], NOW), [
          "send",
        ]);
        await inner.put(key, bytes);
      },
    };
    assert.equal(
      await takePrint(db, storing, "a", print.digest, print.body, print.hashes, NOW),
      true,
    );
    assert.deepEqual(await subjects(), [
      "librivox:970#0/1",
      "librivox:971#0/1",
      "librivox:972#0/1",
    ]);
    // The upload that offer was told to send still finds its ask.
    assert.equal(
      await takePrint(db, inner, "a", print.digest, print.body, print.hashes, NOW),
      true,
    );
    assert.equal((await subjects()).length, 4);
    assert.deepEqual(await rows(db, "SELECT * FROM fingerprint_asks"), []);
    assert.deepEqual(await rows(db, "SELECT * FROM fingerprint_ask_subjects"), []);
    assert.equal(
      await takePrint(db, inner, "a", print.digest, print.body, print.hashes, NOW),
      false,
    );
  });

  it("takes an upload although its peers cannot be looked up afterwards", async () => {
    const bucket = memoryBucket();
    const print = await randomPrint(91);
    await answerOffers(db, bucket, "a", [offerOf(print, "980")], NOW);
    // Every read after the upload's writes fails.
    let written = false;
    const failing = new Proxy(db, {
      get(target, property) {
        if (property === "batch")
          return async (statements: D1PreparedStatement[]) => {
            const done = await target.batch(statements);
            written = true;
            return done;
          };
        if (property === "prepare")
          return (text: string) => {
            if (written) throw new Error("the database is away");
            return target.prepare(text);
          };
        const value: unknown = Reflect.get(target, property);
        return typeof value === "function" ? value.bind(target) : value;
      },
    });
    assert.equal(
      await takePrint(failing, bucket, "a", print.digest, print.body, print.hashes, NOW),
      true,
    );
    assert.equal((await rows(db, "SELECT * FROM fingerprint_witnesses")).length, 1);
  });

  it("reads a print's verdicts through an index from either side", async () => {
    const plan = (
      await rows(
        db,
        "EXPLAIN QUERY PLAN SELECT low, high FROM fingerprint_comparisons WHERE low = 'x' OR high = 'x'",
      )
    )
      .map((row) => String(row["detail"]))
      .join("; ");
    assert.ok(!plan.includes("SCAN"), plan);
  });

  it("answers each offer of a batch, also when they repeat", async () => {
    const bucket = memoryBucket();
    const held = await randomPrint(30);
    const fresh = await randomPrint(31);
    await answerOffers(db, bucket, "a", [offerOf(held)], NOW);
    await takePrint(db, bucket, "a", held.digest, held.body, held.hashes, NOW);
    const both: Offer = {
      ...offerOf(held),
      ids: [
        { scheme: "isbn", value: "9780261102217" },
        { scheme: "librivox", value: "2315" },
      ],
    };
    assert.deepEqual(
      await answerOffers(
        db,
        bucket,
        "b",
        [both, both, offerOf(fresh, "2315"), offerOf(fresh, "2315")],
        NOW,
      ),
      ["counted", "counted", "send", "send"],
    );
    assert.deepEqual(
      (await rows(db, "SELECT subject FROM fingerprint_witnesses WHERE key_id = 'b'")).map(
        (row) => row["subject"],
      ),
      ["isbn:9780261102217#0/1", "librivox:2315#0/1"],
    );
    assert.equal((await rows(db, "SELECT * FROM fingerprint_asks")).length, 1);
  });
});

describe("vesting", () => {
  it("ramps a key's weight over thirty days", () => {
    assert.equal(keyWeight(100, 100), 0);
    assert.equal(keyWeight(100, 99), 0);
    assert.equal(keyWeight(100, 100 + RAMP_DAYS / 2), 0.5);
    assert.equal(keyWeight(100, 100 + RAMP_DAYS), 1);
    assert.equal(keyWeight(100, 1000), 1);
  });

  it("vests a recording two weighty keys agree on", () => {
    const never = (): boolean => false;
    const full = (): number => 1;
    const one = [{ digest: "p", keyId: "a" }];
    assert.deepEqual(standing(one, never, full), {
      vested: [],
      conflict: false,
      upheld: [],
      contradicted: [],
    });
    const two = [...one, { digest: "p", keyId: "b" }];
    assert.deepEqual(standing(two, never, full), {
      vested: [["p"]],
      conflict: false,
      upheld: ["a", "b"],
      contradicted: [],
    });
    // Two new keys do not add up to one; a new key beside an old one does.
    assert.deepEqual(standing(two, never, () => 0.4).vested, []);
    // Thirtieths that make one whole but sum, as floats, to a hair less.
    const three = ["a", "b", "c"].map((keyId) => ({ digest: "p", keyId }));
    const days: Record<string, number> = { a: 3, b: 22, c: 5 };
    assert.ok(keyWeight(0, 3) + keyWeight(0, 22) + keyWeight(0, 5) < 1);
    assert.deepEqual(standing(three, never, (key) => keyWeight(0, days[key] ?? 0)).vested, [["p"]]);
    assert.deepEqual(standing(two, never, (key) => (key === "a" ? 1 : 0)).vested, [["p"]]);
    // One key twice is one witness.
    assert.deepEqual(standing([...one, { digest: "q", keyId: "a" }], () => true, full).vested, []);
  });

  it("cuts a key's weight by the share of its editions it was contradicted on", () => {
    assert.equal(keyTrust(0, 0), 1);
    assert.equal(keyTrust(500, 0), 1);
    assert.equal(keyTrust(99, 1), 0.96);
    assert.equal(keyTrust(7, 1), 0.5);
    assert.equal(keyTrust(3, 1), 0);
    assert.equal(keyTrust(0, 1), 0);
    assert.equal(keyTrust(-5, 1), 0);
    assert.equal(keyWeight(100, 100 + RAMP_DAYS, 0.5), 0.5);
    assert.equal(keyWeight(100, 100 + RAMP_DAYS / 2, 0.5), 0.25);
  });

  it("marks as contradicted only keys a quorum outnumbers", () => {
    const never = (): boolean => false;
    const full = (): number => 1;
    const on = (digest: string, ...keys: string[]): { digest: string; keyId: string }[] =>
      keys.map((keyId) => ({ digest, keyId }));
    // Two keys vest a print, but do not make a third key wrong.
    const pair = standing([...on("p", "a", "b"), ...on("q", "z")], never, full);
    assert.deepEqual([pair.upheld, pair.contradicted], [["a", "b"], []]);
    // Three do, of keys whose own recording did not vest.
    const young = (key: string): number => (["x", "y", "z"].includes(key) ? 0.1 : 1);
    const three = standing([...on("p", "a", "b", "c"), ...on("q", "y", "z")], never, young);
    assert.deepEqual(three.vested, [["p"]]);
    assert.deepEqual(
      [three.upheld, three.contradicted],
      [
        ["a", "b", "c"],
        ["y", "z"],
      ],
    );
    // Two recordings that both vest are two editions under one number.
    const both = standing([...on("p", "a", "b", "c"), ...on("q", "x", "y", "z")], never, full);
    assert.deepEqual(both.contradicted, []);
    assert.equal(both.upheld.length, 6);
    // A recording as widely witnessed as the vested one is not wrong for
    // being young, nor is a key that also witnessed the vested one.
    const even = standing([...on("p", "a", "b", "c"), ...on("q", "x", "y", "z")], never, young);
    assert.deepEqual([even.vested, even.contradicted], [[["p"]], []]);
    const half = (key: string): number => (key === "c" ? 0.5 : young(key));
    const twice = standing([...on("p", "a", "b", "c"), ...on("q", "c", "z")], never, half);
    assert.deepEqual(twice.contradicted, ["z"]);
    // A barred key is not one of the two a recording needs, but what it
    // witnessed can be upheld by others.
    const barred = (key: string): boolean => key === "z";
    assert.deepEqual(standing(on("p", "a", "z"), never, full, barred).vested, []);
    const back = standing(on("p", "a", "b", "z"), never, full, barred);
    assert.deepEqual([back.vested, back.upheld], [[["p"]], ["a", "b", "z"]]);
  });

  it("counts prints of one recording together and flags the rest", () => {
    const full = (): number => 1;
    const witnesses = [
      { digest: "p", keyId: "a" },
      { digest: "x", keyId: "c" },
      { digest: "q", keyId: "b" },
      { digest: "r", keyId: "d" },
    ];
    // p and q are one recording only through r, which is seen last.
    const same = (a: string, b: string): boolean => ["pr", "rp", "qr", "rq"].includes(a + b);
    const stood = standing(witnesses, same, full);
    assert.equal(stood.conflict, true);
    assert.deepEqual(
      stood.vested.map((group) => [...group].sort()),
      [["p", "q", "r"]],
    );
  });
});

describe("contribution routes", () => {
  let db: D1Database;
  beforeEach(async () => {
    db = await emptyIntake();
  });

  /** Which keys the rate limiter has seen. */
  const limited: string[] = [];

  /**
   * Bindings with the intake database.
   *
   * @param allow - Whether the rate limiter lets requests through.
   * @returns The bindings.
   */
  function env(allow = true): Env {
    const limit = {
      limit: async ({ key }: { key: string }) => {
        limited.push(key);
        return { success: allow };
      },
    };
    return {
      TOKEN_SECRET: "s".repeat(40),
      LIMIT_BASIC: limit,
      LIMIT_CONTRIBUTOR: limit,
      LIMIT_STEWARD: limit,
      B2_BUCKET: "b",
      INTAKE: db,
    } as unknown as Env;
  }

  const bucket = memoryBucket();
  const deps: Deps = {
    bucket,
    readRange: memoryRanges(),
    readBlock: async () => {
      throw new Error("no block is read");
    },
    now: () => NOW,
  };

  /**
   * A signed POST.
   *
   * @param who - The signer.
   * @param path - The route.
   * @param type - The content type.
   * @param body - The body.
   * @param change - Headers to replace after signing.
   * @returns The request.
   */
  async function signedPost(
    who: Contributor,
    path: string,
    type: string,
    body: Uint8Array<ArrayBuffer>,
    change: Record<string, string> = {},
  ): Promise<Request> {
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", body));
    const text = signedText(`${HOST}${path}`, { key: who.key, at: NOW }, digest);
    const signature = await crypto.subtle.sign(
      "Ed25519",
      who.secret,
      new TextEncoder().encode(text),
    );
    return new Request(`${HOST}${path}?ignored=1`, {
      method: "POST",
      headers: {
        "content-type": type,
        [KEY_HEADER]: who.key,
        [TIME_HEADER]: String(NOW),
        [SIGNATURE_HEADER]: base64Url(new Uint8Array(signature)),
        ...change,
      },
      body,
    });
  }

  /**
   * Posts offers as JSON.
   *
   * @param who - The signer.
   * @param offers - The offers, in the wire's spelling.
   * @returns The response.
   */
  async function postOffers(who: Contributor, offers: unknown): Promise<Response> {
    const body = new TextEncoder().encode(JSON.stringify({ v: 1, offers }));
    return handle(await signedPost(who, OFFER_PATH, "application/json", body), env(), deps);
  }

  /**
   * An offer in the wire's spelling.
   *
   * @param print - The print.
   * @returns The offer.
   */
  function wire(print: TestPrint): Record<string, unknown> {
    const offer = offerOf(print);
    return {
      ids: [["librivox", "2315"]],
      part: 0,
      parts: 1,
      algorithm: "chromaprint-1",
      digest: offer.digest,
      hashes: offer.hashes,
      duration_ms: offer.durationMs,
    };
  }

  it("registers a key that did the work", async () => {
    const register = (body: string, bindings = env()): Promise<Response> =>
      handle(
        new Request(`${HOST}${KEYS_PATH}`, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body,
        }),
        bindings,
        deps,
      );
    const good = seed("register_request", "registered.json");
    const key = (JSON.parse(good) as { key: string }).key;
    const id = await sessionKeyId(
      Uint8Array.from(atob(key.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0)),
    );
    const answer = await register(good);
    assert.equal(answer.status, 200);
    assert.deepEqual(await answer.json(), { key: id });
    assert.equal(await registeredDay(db, id), Math.floor(NOW / 86_400));
    assert.equal((await register(good)).status, 200);

    const lazy = await register(seed("register_request", "no_work.json"));
    assert.equal(lazy.status, 403);
    assert.deepEqual(await lazy.json(), { error: "work" });
    // A sign-in is not a registration.
    assert.equal((await register(seed("register_request", "session_text.json"))).status, 403);
    assert.equal((await register("{}")).status, 400);
    const closed = await register(good, { ...env(), INTAKE: undefined } as unknown as Env);
    assert.equal(closed.status, 503);
    assert.deepEqual(await closed.json(), { error: "closed" });
    assert.equal((await rows(db, "SELECT * FROM contributor_keys")).length, 1);
  });

  it("takes an offer and then the print it asked for", async () => {
    const who = await contributor(db);
    const print = await randomPrint(40);
    const offered = await postOffers(who, [wire(print)]);
    assert.equal(offered.status, 200);
    assert.equal(offered.headers.get("cache-control"), "no-store");
    assert.deepEqual(await offered.json(), { answers: ["send"] });
    assert.equal(limited.at(-1), who.id);

    const upload = (body: Uint8Array<ArrayBuffer>, by = who): Promise<Response> =>
      signedPost(by, PRINTS_PATH, "application/octet-stream", body).then((request) =>
        handle(request, env(), deps),
      );
    const taken = await upload(print.body);
    assert.equal(taken.status, 200);
    assert.deepEqual(await taken.json(), { accepted: true });
    assert.deepEqual(await bucket.get(inboxKey(print.digest)), print.body);

    const again = await upload(print.body);
    assert.equal(again.status, 409);
    assert.deepEqual(await again.json(), { error: "not_asked" });
    const cut = await upload(print.body.slice(0, 7));
    assert.equal(cut.status, 400);
    assert.deepEqual(await cut.json(), { error: "length" });
    assert.deepEqual(await (await postOffers(who, [wire(print)])).json(), { answers: ["counted"] });
    // One bad identifier costs only its own offer.
    const mixed = await postOffers(who, [{ ...wire(print), ids: [["isbn", "1"]] }, wire(print)]);
    assert.deepEqual(await mixed.json(), { answers: ["refused", "counted"] });
    const bad = await postOffers(who, []);
    assert.equal(bad.status, 400);
    assert.deepEqual(await bad.json(), { error: "count" });
  });

  it("refuses what is not signed by a registered key", async () => {
    const who = await contributor(db);
    const body = new TextEncoder().encode(JSON.stringify({ v: 1, offers: [] }));
    const post = async (
      change: Record<string, string>,
      bindings = env(),
      by = who,
      type = "application/json",
      sent = body,
    ): Promise<[number, unknown]> => {
      const response = await handle(
        await signedPost(by, OFFER_PATH, type, sent, change),
        bindings,
        deps,
      );
      const text = await response.text();
      return [response.status, text.startsWith("{") ? JSON.parse(text) : text];
    };
    assert.deepEqual(await post({ [KEY_HEADER]: "x" }), [400, { error: "key" }]);
    assert.deepEqual(await post({ [TIME_HEADER]: "soon" }), [400, { error: "number" }]);
    assert.deepEqual(await post({ [SIGNATURE_HEADER]: "x" }), [400, { error: "sig" }]);
    const counted = limited.length;
    assert.deepEqual(await post({ [TIME_HEADER]: String(NOW + 1) }), [403, { error: "signature" }]);
    // A request that only names a key does not count against it.
    assert.equal(limited.length, counted);
    assert.deepEqual(await post({ [TIME_HEADER]: String(NOW - 301) }), [403, { error: "stale" }]);
    assert.deepEqual(await post({ "content-type": "text/plain" }), [
      415,
      "expected application/json\n",
    ]);
    assert.deepEqual(await post({ "content-length": "70000" }), [413, "body too large\n"]);
    const long = new TextEncoder().encode(" ".repeat(70_000));
    assert.equal((await post({}, env(), who, "application/json", long))[0], 413);
    assert.deepEqual(await post({}, env(false)), [429, "rate limit reached\n"]);
    assert.deepEqual(await post({}, { ...env(), INTAKE: undefined } as unknown as Env), [
      503,
      { error: "closed" },
    ]);

    // A key that never registered is turned away before its body is read.
    const stranger = await contributor(db);
    await db.prepare("DELETE FROM contributor_keys WHERE key_id = ?").bind(stranger.id).run();
    const seen = limited.length;
    assert.deepEqual(await post({}, env(), stranger), [403, { error: "unregistered" }]);
    assert.equal(limited.length, seen);

    const get = await handle(new Request(`${HOST}${OFFER_PATH}`), env(), deps);
    assert.equal(get.status, 405);
  });

  it("verifies a signature made outside this code", async () => {
    const { body, key, at, signature } = JSON.parse(
      seed("signed_headers", "signed.json"),
    ) as Record<string, string>;
    const raw = Uint8Array.from(atob(String(key).replaceAll("-", "+").replaceAll("_", "/")), (c) =>
      c.charCodeAt(0),
    );
    await registerKey(db, await sessionKeyId(raw), String(key), NOW);
    const response = await handle(
      new Request(`${HOST}${OFFER_PATH}`, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          [KEY_HEADER]: String(key),
          [TIME_HEADER]: String(at),
          [SIGNATURE_HEADER]: String(signature),
        },
        body: String(body),
      }),
      env(),
      deps,
    );
    assert.equal(response.status, 200);
    assert.deepEqual(await response.json(), { answers: ["send"] });
  });
});
