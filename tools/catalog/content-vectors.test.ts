// Content vectors end to end: the route that takes them, the fold that
// publishes what two libraries agree on, and the files a library reads.

import assert from "node:assert/strict";
import { parquetReadObjects } from "hyparquet";
import { beforeEach, describe, it } from "vitest";

import type { CatalogBucket } from "./bucket.ts";
import type { ClaimAnswer } from "./claim-intake.ts";
import type { CatalogClaims } from "./claims.ts";
import {
  CONTENT_MANIFEST_KEY,
  contentManifestBytes,
  FILES_SET,
  NO_CONTENT,
} from "./content-files.ts";
import {
  CONTENT_DAYS,
  CONTENT_LEASE,
  CONTENT_PAGE,
  foldContent,
  MAX_CONTENT_FILES,
  readContentManifest,
  weighVectors,
  type ContentFoldResult,
  type Heard,
} from "./content-fold.ts";
import { answerVectors, MAX_COPY_KEYS, MAX_KEY_FILES, MAX_KEY_VECTORS } from "./content-intake.ts";
import {
  CONTENT_SPACES,
  copyKey,
  fileKey,
  likeness,
  spaceName,
  type ContentVector,
} from "./content-vector.ts";
import { KEY_HEADER, SIGNATURE_HEADER, signedText, TIME_HEADER } from "./contributor.ts";
import { QUEUE_DAYS } from "./fingerprint-fold.ts";
import { RETIRE_SECONDS } from "./fingerprint-merge.ts";
import { RAMP_DAYS, registerKey } from "./intake.ts";
import { base64Url, sessionKeyId } from "./session.ts";
import { seed } from "./test-support/fuzz.ts";
import { emptyIntake } from "./test-support/intake-db.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import { CONTENT_PATH, handle, runContentFold, type Deps, type Env } from "./worker.ts";

/** Fixed clock. */
const NOW = 1_796_800_000;

/** Seconds of a day. */
const DAY = 86_400;

/** The day of NOW. */
const TODAY = Math.floor(NOW / DAY);

/** The space of the tests' vectors. */
const [SPACE = { model: "", format: 0, dims: 0 }] = CONTENT_SPACES;

/** Its name. */
const NAME = spaceName(SPACE);

let db: D1Database;
let objects: Map<string, Uint8Array>;
let bucket: CatalogBucket;

/**
 * A file's digest.
 *
 * @param n - Which file.
 * @returns 43 base64url characters.
 */
function digest(n: number): string {
  const bytes = new Uint8Array(32);
  new DataView(bytes.buffer).setUint32(0, Math.imul(n + 1, 0x9e3779b1));
  bytes[31] = n;
  return base64Url(bytes);
}

/**
 * A book's vector.
 *
 * @param book - Which book: two books' vectors are nothing alike.
 * @param noise - How far it is off, up to about 40 for one that still agrees.
 * @returns The vector.
 */
function vectorOf(book: number, noise = 0): Int8Array<ArrayBuffer> {
  return Int8Array.from({ length: SPACE.dims }, (_, i) =>
    Math.round(80 * Math.sin((book + 1) * (i + 1)) + noise * Math.cos(7.3 * i)),
  );
}

/**
 * What a library heard in a copy.
 *
 * @param files - The copy's files.
 * @param changes - What differs from book 0 heard whole.
 * @returns The vector.
 */
function heardIn(files: readonly string[], changes: Partial<ContentVector> = {}): ContentVector {
  return {
    files,
    space: NAME,
    vector: vectorOf(0),
    sampled: false,
    coveredMs: 36_000_000,
    ...changes,
  };
}

/**
 * Sends a key's vectors.
 *
 * @param key - The key.
 * @param vectors - Its vectors.
 * @param now - The time.
 * @returns The answers.
 */
function send(key: string, vectors: readonly ContentVector[], now = NOW): Promise<ClaimAnswer[]> {
  return answerVectors(db, key, vectors, now);
}

/**
 * Runs the fold.
 *
 * @param now - The time.
 * @param lease - The lease.
 * @returns What it did.
 */
function fold(now = NOW, lease = async (): Promise<boolean> => true): Promise<ContentFoldResult> {
  return foldContent({ db, bucket, now, lease });
}

/**
 * The rows of a query.
 *
 * @param sql - The query.
 * @returns The rows.
 */
async function rows(sql: string): Promise<Record<string, unknown>[]> {
  return (await db.prepare(sql).all<Record<string, unknown>>()).results;
}

/**
 * Records that two files are one recording, or are not.
 *
 * @param a - One's digest.
 * @param b - The other's.
 * @param same - Whether they are.
 */
async function compared(a: string, b: string, same = true): Promise<void> {
  const [low, high] = a < b ? [a, b] : [b, a];
  await db
    .prepare("INSERT INTO fingerprint_comparisons (low, high, same) VALUES (?, ?, ?)")
    .bind(low, high, Number(same))
    .run();
}

/**
 * Every row of a published set.
 *
 * @param set - The set.
 * @returns The rows.
 */
async function readSet(set: string): Promise<Record<string, unknown>[]> {
  const { sets } = await readContentManifest(bucket);
  const out: Record<string, unknown>[] = [];
  for (const { path, first, size } of sets[set] ?? []) {
    const bytes = objects.get(path);
    assert.ok(bytes !== undefined, path);
    assert.equal(bytes.length, size, path);
    const file = bytes.slice().buffer;
    const found = await parquetReadObjects({ file, utf8: false });
    assert.ok(found.length > 0 && found.every((row) => String(row["key"]).startsWith(first)));
    out.push(...found);
  }
  return out;
}

/**
 * The published vector of a copy, found as a library would: by its files
 * alone.
 *
 * @param files - The copy's files.
 * @returns The vector as floats, or undefined when none leads there.
 */
async function published(files: readonly string[]): Promise<number[] | undefined> {
  const leads = await readSet(FILES_SET);
  const homes = files.map(
    (of, part) =>
      new Set(
        leads
          .filter(
            (row) =>
              row["key"] === fileKey(of) && row["part"] === part && row["parts"] === files.length,
          )
          .map((row) => row["copy"]),
      ),
  );
  const home = [...(homes[0] ?? [])].find((copy) => homes.every((set) => set.has(copy)));
  const row = (await readSet(NAME)).find((of) => of["key"] === home);
  if (row === undefined) return undefined;
  const bytes = row["vector"] as Uint8Array;
  return Array.from(new Int8Array(bytes.slice().buffer), (v) => v * Number(row["scale"]));
}

/**
 * Checks that a copy leads to a vector.
 *
 * @param files - The copy's files.
 * @param vector - What it should lead to; its direction is what counts.
 */
async function leadsTo(files: readonly string[], vector: Int8Array): Promise<void> {
  const found = await published(files);
  assert.ok(found !== undefined, "published");
  const length = Math.hypot(...found);
  assert.ok(Math.abs(length - 1) < 1e-6, `length ${length}`);
  const norm = Math.hypot(...vector);
  assert.ok(
    found.every((v, i) => Math.abs(v - (vector[i] ?? 0) / norm) < 1e-6),
    "the same direction",
  );
}

beforeEach(async () => {
  db = await emptyIntake();
  objects = new Map();
  bucket = memoryBucket(objects);
  // Keys old enough to carry their full weight, and two of today.
  for (const key of ["a", "b", "c", "d"]) await registerKey(db, key, key, NOW - RAMP_DAYS * DAY);
  for (const key of ["new1", "new2"]) await registerKey(db, key, key, NOW);
});

describe("content vector intake", () => {
  it("keeps one row per key, copy and space, and queues what is new", async () => {
    const files = [digest(1), digest(2)];
    assert.deepEqual(await send("a", [heardIn(files)]), ["accepted"]);
    assert.deepEqual(await rows("SELECT part, parts, digest FROM content_files ORDER BY part"), [
      { part: 0, parts: 2, digest: files[0] },
      { part: 1, parts: 2, digest: files[1] },
    ]);
    await db.prepare("DELETE FROM content_queue").run();
    // Stated again a day later: only the day moves.
    assert.deepEqual(await send("a", [heardIn(files)], NOW + DAY), ["accepted"]);
    assert.deepEqual(await rows("SELECT * FROM content_queue"), []);
    assert.deepEqual(await rows("SELECT stated_day FROM content_vectors"), [
      { stated_day: TODAY + 1 },
    ]);
    // Heard whole after samples, or with another result: weighed again.
    for (const changes of [{ sampled: true }, { coveredMs: 7 }, { vector: vectorOf(3) }]) {
      await db.prepare("DELETE FROM content_queue").run();
      await send("a", [heardIn(files, changes)]);
      assert.equal((await rows("SELECT * FROM content_queue")).length, 1);
    }
    assert.equal((await rows("SELECT * FROM content_vectors")).length, 1);
    // Of two of one copy in one request the later one stays.
    await send("a", [heardIn(files, { coveredMs: 1 }), heardIn(files, { coveredMs: 2 })]);
    assert.deepEqual(await rows("SELECT covered_ms FROM content_vectors"), [{ covered_ms: 2 }]);
  });

  it("bounds what is kept of a copy and of a key", async () => {
    const book = heardIn([digest(1)]);
    for (let i = 0; i < MAX_COPY_KEYS; i++)
      assert.deepEqual(await send(`key${i}`, [book]), ["accepted"]);
    assert.deepEqual(await send("late", [book]), ["known"]);
    assert.deepEqual(await send("key0", [{ ...book, sampled: true }]), ["accepted"]);
    // One that registered before the youngest takes its place.
    for (let i = 0; i < MAX_COPY_KEYS; i++) await registerKey(db, `key${i}`, `key${i}`, NOW);
    assert.deepEqual(await send("new1", [book]), ["known"], "as young as they are");
    assert.deepEqual(await send("a", [book]), ["accepted"]);
    const kept = (await rows("SELECT key_id FROM content_vectors")).map((row) => row["key_id"]);
    assert.equal(kept.length, MAX_COPY_KEYS);
    assert.ok(kept.includes("a"));

    const fill = async (key: string, count: number, parts: number): Promise<void> => {
      await db
        .prepare(
          `WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
           INSERT INTO content_vectors SELECT ?2 || i, ?2, 's', x'01', 0, 1, ?3, 1 FROM n`,
        )
        .bind(count, key, parts)
        .run();
    };
    await fill("many", MAX_KEY_VECTORS, 1);
    assert.deepEqual(await send("many", [heardIn([digest(2)])]), ["later"]);
    await fill("long", 1, MAX_KEY_FILES - 1);
    assert.deepEqual(await send("long", [heardIn([digest(2), digest(3)]), heardIn([digest(4)])]), [
      "later",
      "accepted",
    ]);
  });
});

describe("content vector weighing", () => {
  /** A vector as the fold reads it. */
  const of = (keyId: string, changes: Partial<Heard> = {}): Heard => ({
    keyId,
    vector: vectorOf(0),
    sampled: false,
    coveredMs: 100,
    ...changes,
  });

  it("takes one that two libraries agree on, a whole book's first", () => {
    assert.ok(likeness(vectorOf(0), vectorOf(0, 30)) > 0.9);
    assert.ok(likeness(vectorOf(0), vectorOf(1)) < 0.5);
    const full = () => 1;
    assert.deepEqual(weighVectors([of("a")], full), { best: undefined, waiting: false });
    // One library with two copies is still one library.
    assert.equal(weighVectors([of("a"), of("a")], full).best, undefined);
    assert.equal(weighVectors([of("a"), of("b", { vector: vectorOf(1) })], full).best, undefined);
    const whole = of("b", { vector: vectorOf(0, 30), coveredMs: 90 });
    assert.equal(weighVectors([of("a", { sampled: true }), whole], full).best, whole);
    const longer = of("c", { vector: vectorOf(0, 10), coveredMs: 110 });
    assert.equal(weighVectors([of("a"), whole, longer], full).best, longer);
    // Whatever order they are read in.
    const [x, y] = [of("a"), of("b", { vector: vectorOf(0, 1) })];
    assert.equal(weighVectors([x, y], full).best, weighVectors([y, x], full).best);
  });

  it("waits for young keys only when theirs would go first", () => {
    const pair = [of("a"), of("b")];
    assert.deepEqual(
      weighVectors(pair, () => 0.4),
      { best: undefined, waiting: true },
    );
    assert.equal(weighVectors(pair, () => 0.5).waiting, false);
    const young = [of("c", { vector: vectorOf(1) }), of("d", { vector: vectorOf(1) })];
    const found = weighVectors([...pair, ...young], (key) => (key < "c" ? 1 : 0));
    assert.equal(found.waiting, false);
    assert.ok(found.best !== undefined && found.best.keyId < "c");
    // Unless what they say would be published instead: a whole book's after
    // one of samples, or what more libraries say.
    const old = (key: string): number => (key < "c" ? 1 : 0.1);
    const sampled = pair.map((one) => ({ ...one, sampled: true }));
    const better = weighVectors([...sampled, ...young], old);
    assert.deepEqual([better.best?.sampled, better.waiting], [true, true]);
    const third = of("e", { vector: vectorOf(1) });
    assert.equal(weighVectors([...pair, ...young, third], old).waiting, true);
    // Or what as many libraries heard more of.
    const longer = young.map((one) => ({ ...one, coveredMs: one.coveredMs + 1 }));
    assert.equal(weighVectors([...pair, ...longer], old).waiting, true);
  });
});

describe("content vector fold", () => {
  it("publishes a recording's vector once two libraries agree", async () => {
    const files = [digest(1), digest(2)];
    await send("a", [heardIn(files, { sampled: true })]);
    assert.deepEqual(await fold(), { weighed: 1, published: 0, files: 0 });
    assert.equal(objects.size, 0, "one library is not enough");
    assert.deepEqual(await rows("SELECT * FROM content_queue"), []);

    await send("b", [heardIn(files, { vector: vectorOf(0, 20) })]);
    // The vector, and one file for each of the two parts.
    assert.deepEqual(await fold(), { weighed: 1, published: 1, files: 3 });
    await leadsTo(files, vectorOf(0, 20));
    assert.equal(await published([files[1] ?? "", files[0] ?? ""]), undefined, "another order");
    assert.equal(await published(files.slice(0, 1)), undefined, "a part of it");
    // A run with nothing to do writes nothing.
    assert.deepEqual(await fold(), { weighed: 0, published: 0, files: 0 });
    // One that says the same changes nothing either.
    await send("c", [heardIn(files)]);
    assert.deepEqual(await fold(), { weighed: 1, published: 0, files: 0 });
  });

  it("counts copies whose files are one recording together", async () => {
    const [mine, theirs] = [
      [digest(1), digest(2)],
      [digest(11), digest(12)],
    ] as const;
    await send("a", [heardIn(mine)]);
    await send("b", [heardIn(theirs)]);
    await compared(mine[0], theirs[0]);
    assert.equal((await fold()).published, 0, "only the first file is the same");
    await compared(mine[1], theirs[1]);
    await db.prepare("UPDATE content_vectors SET covered_ms = 1 WHERE key_id = 'b'").run();
    await send("b", [heardIn(theirs)]);
    assert.equal((await fold()).published, 1);
    await leadsTo(mine, vectorOf(0));
    await leadsTo(theirs, vectorOf(0));
    assert.equal((await readSet(NAME)).length, 1, "under one copy");

    // A copy no library sent a vector for finds it by its files too.
    const other = [digest(21), digest(22)];
    assert.equal(await published(other), undefined);
    for (const [part, file] of [digest(21), digest(22)].entries())
      for (const copy of [mine, theirs]) await compared(copy[part] ?? "", file);
    await send("c", [heardIn(mine)]);
    await db.prepare("UPDATE content_queue SET due_day = 0").run();
    assert.equal((await fold()).published, 1);
    await leadsTo(other, vectorOf(0));
    // Prints that are not one recording lead nowhere.
    await compared(mine[0], digest(31), false);
    await send("d", [heardIn(mine)]);
    assert.equal((await fold()).published, 0);
  });

  it("weighs a published copy again by what is heard in those the same", async () => {
    const [mine, theirs, other] = [digest(1), digest(2), digest(3)];
    for (const key of ["a", "b"]) await send(key, [heardIn([mine], { sampled: true })]);
    for (const key of ["c", "d"]) await send(key, [heardIn([theirs], { vector: vectorOf(0, 20) })]);
    await compared(theirs, other);
    assert.equal((await fold()).published, 2);
    // Found to be one, both stay, each with the best of what was heard.
    await compared(mine, theirs);
    await db.prepare("INSERT INTO content_queue SELECT copy, 0, 0, 0 FROM content_files").run();
    assert.equal((await fold()).published, 2);
    for (const file of [mine, theirs]) await leadsTo([file], vectorOf(0, 20));
    await leadsTo([other], vectorOf(0, 20));
    // New words about one of them reach the other.
    for (const key of ["a", "b"]) await send(key, [heardIn([mine], { vector: vectorOf(5) })]);
    for (const key of ["c", "d"]) await send(key, [heardIn([theirs], { vector: vectorOf(5) })]);
    await db
      .prepare("DELETE FROM content_queue WHERE copy <> ?")
      .bind(await copyKey([mine]))
      .run();
    assert.equal((await fold()).published, 2);
    for (const file of [mine, theirs]) await leadsTo([file], vectorOf(5));
  });

  it("is not led from one book to another by prints between them", async () => {
    const [mine, near, nearer, theirs] = [digest(1), digest(2), digest(3), digest(4)];
    for (const key of ["a", "b"]) await send(key, [heardIn([mine])]);
    for (const key of ["c", "d"]) await send(key, [heardIn([theirs], { vector: vectorOf(1) })]);
    assert.equal((await fold()).published, 2);
    // A library registered today uploads two prints, each a third of the way
    // from one book's to the other's, so that neighbours are the same.
    await compared(mine, near);
    await compared(near, nearer);
    await compared(nearer, theirs);
    for (const vector of [vectorOf(0), vectorOf(1), vectorOf(2)]) {
      await send(
        "new1",
        [near, nearer].map((file) => heardIn([file], { vector })),
      );
      await db
        .prepare("INSERT OR REPLACE INTO content_queue SELECT copy, 0, 0, 0 FROM content_files")
        .run();
      await fold();
      await leadsTo([mine], vectorOf(0));
      await leadsTo([theirs], vectorOf(1));
    }
    // Nor does it take a book nobody has published yet along.
    const unheard = digest(5);
    await compared(nearer, unheard);
    await send("new1", [heardIn([nearer])]);
    await fold();
    assert.equal(await published([unheard]), undefined);
    assert.equal((await readSet(NAME)).length, 2);
  });

  it("does not take a copy cut into another number of files for the same", async () => {
    await send("a", [heardIn([digest(1)])]);
    await send("b", [heardIn([digest(1), digest(2)])]);
    assert.equal((await fold()).published, 0);
  });

  it("keeps what is published until it no longer agrees or a whole book is heard", async () => {
    const files = [digest(1)];
    for (const key of ["a", "b"]) await send(key, [heardIn(files, { sampled: true })]);
    await fold();
    const say = async (keys: string[], changes: Partial<ContentVector>): Promise<number> => {
      for (const key of keys) await send(key, [heardIn(files, changes)]);
      return (await fold()).published;
    };
    assert.equal(await say(["a", "b"], { sampled: true, vector: vectorOf(0, 5) }), 0);
    await leadsTo(files, vectorOf(0));
    assert.equal(await say(["a"], { vector: vectorOf(0, 10) }), 1, "heard whole");
    await leadsTo(files, vectorOf(0, 10));
    assert.equal(await say(["a", "b"], { vector: vectorOf(4) }), 1, "both say otherwise");
    await leadsTo(files, vectorOf(4));
    // The vectors behind it lapse, and it stays.
    await send("c", [heardIn([digest(9)])]);
    await fold(NOW + (CONTENT_DAYS + 1) * DAY);
    assert.deepEqual(await rows("SELECT * FROM content_vectors"), []);
    assert.deepEqual(await rows("SELECT digest FROM content_files"), [{ digest: files[0] }]);
    await leadsTo(files, vectorOf(4));
  });

  it("weighs young keys again each day until they count, then gives up", async () => {
    for (const key of ["new1", "new2"]) await send(key, [heardIn([digest(1)])]);
    assert.equal((await fold()).published, 0);
    assert.deepEqual(await rows("SELECT due_day FROM content_queue"), [{ due_day: TODAY + 1 }]);
    assert.equal((await fold()).weighed, 0, "not before tomorrow");
    assert.equal((await fold(NOW + RAMP_DAYS * DAY)).published, 1);

    // Keys that never count do not stay queued for good.
    for (const key of ["x", "y"]) await send(key, [heardIn([digest(2)])]);
    await fold();
    assert.equal((await rows("SELECT * FROM content_queue")).length, 1);
    await fold(NOW + (QUEUE_DAYS + 1) * DAY);
    assert.deepEqual(await rows("SELECT * FROM content_queue"), []);
  });

  it("does not count a key whose prints were contradicted too often", async () => {
    await db
      .prepare(
        `INSERT INTO fingerprint_key_marks (subject, key_id, edition, contradicted)
         VALUES ('isbn:1#0/1', 'b', 'isbn:1', 1)`,
      )
      .run();
    for (const key of ["a", "b"]) await send(key, [heardIn([digest(1)])]);
    assert.equal((await fold()).published, 0);
    assert.deepEqual(await rows("SELECT * FROM content_queue"), [], "waiting would not help");
    await send("c", [heardIn([digest(1)])]);
    assert.equal((await fold()).published, 1);
  });

  it("weighs more than a page, and writes only so many files a run", async () => {
    const books = Array.from({ length: 3 * CONTENT_PAGE + 5 }, (_, i) =>
      heardIn([digest(i)], { vector: vectorOf(i) }),
    );
    for (const key of ["a", "b"]) await send(key, books);
    const first = await fold();
    assert.deepEqual([first.weighed, first.published], [books.length, books.length]);
    assert.equal(first.files, MAX_CONTENT_FILES);
    const left = await rows("SELECT * FROM content_shards WHERE version > written");
    assert.ok(left.length > 0 && left.every((row) => row["part"] === FILES_SET), "vectors first");
    assert.equal((await fold()).files, left.length);
    await leadsTo([digest(70)], vectorOf(70));
    assert.equal((await readSet(NAME)).length, books.length);
  });

  it("deletes a replaced file only after readers have moved on", async () => {
    const say = async (book: number): Promise<void> => {
      for (const key of ["a", "b"])
        await send(key, [heardIn([digest(1)], { vector: vectorOf(book) })]);
    };
    await say(0);
    await fold();
    const [old = ""] = [...objects.keys()].filter((key) => key.includes(`/${NAME}-`));
    await say(1);
    await fold(NOW + 60);
    assert.ok(objects.has(old));
    assert.deepEqual((await readContentManifest(bucket)).retired, [{ path: old, at: NOW + 60 }]);
    await fold(NOW + 60 + RETIRE_SECONDS);
    assert.equal(objects.has(old), false);
    assert.deepEqual((await readContentManifest(bucket)).retired, []);
  });

  it("drops the files of a space the catalog no longer takes", async () => {
    for (const key of ["a", "b"]) await send(key, [heardIn([digest(1)], { space: "gone.1" })]);
    const { published: moved, files } = await fold();
    assert.deepEqual([moved, files], [1, 1], "only where its files lead");
    assert.deepEqual(Object.keys((await readContentManifest(bucket)).sets), [FILES_SET]);
  });

  it("does nothing without the lease, and stops on a manifest it cannot read", async () => {
    for (const key of ["a", "b"]) await send(key, [heardIn([digest(1)])]);
    assert.equal((await fold(NOW, async () => false)).stopped, "busy");
    assert.equal((await rows("SELECT * FROM content_queue")).length, 1);
    // A run that loses its lease publishes no manifest, and the next one does.
    let asked = 0;
    const lost = await fold(NOW, async () => ++asked === 1);
    assert.deepEqual(lost, { weighed: 1, published: 1, files: 0, stopped: "busy" });
    assert.deepEqual(await readContentManifest(bucket), NO_CONTENT);
    assert.equal((await fold()).files, 2);
    assert.equal((await readContentManifest(bucket)).sequence, 1);
    for (const bad of ["{", "{}"]) {
      objects.set(CONTENT_MANIFEST_KEY, new TextEncoder().encode(bad));
      await assert.rejects(fold(), /malformed/);
    }
    objects.set(CONTENT_MANIFEST_KEY, contentManifestBytes(NO_CONTENT));
    assert.equal((await fold()).files, 0);
  });

  it("runs under its own lease, and not without its bindings", async () => {
    for (const key of ["a", "b"]) await send(key, [heardIn([digest(1)])]);
    const { bucket: _, ...bindings } = { bucket, TOKEN_SECRET: "e".repeat(40), INTAKE: db };
    const env = bindings as unknown as Env;
    const deps = { bucket, now: () => NOW };
    assert.equal(await runContentFold(env, deps, "run"), undefined);
    const held = new Map<string, string>();
    const stub = {
      lease: async (name: string, holder: string) => {
        held.set(name, holder);
        return true;
      },
      renew: async (name: string, holder: string, _now: number, seconds: number) => {
        if (seconds === 0) held.delete(name);
        return held.get(name) === holder || seconds === 0;
      },
    } satisfies Pick<CatalogClaims, "lease" | "renew">;
    const CLAIMS = { getByName: () => stub } as unknown as NonNullable<Env["CLAIMS"]>;
    assert.equal((await runContentFold({ ...env, CLAIMS }, deps, "run"))?.published, 1);
    assert.equal(held.has(CONTENT_LEASE), false);
  });
});

describe("the content vectors route", () => {
  /**
   * Posts a body signed by a new key pair.
   *
   * @param body - The body.
   * @param registered - Whether the key is registered.
   * @returns The response.
   */
  async function post(body: string, registered = true): Promise<Response> {
    const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, [
      "sign",
      "verify",
    ])) as CryptoKeyPair;
    const raw = new Uint8Array(
      (await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer,
    );
    const key = base64Url(raw);
    if (registered) await registerKey(db, await sessionKeyId(raw), key, NOW);
    const url = `https://api.bookclerk.app${CONTENT_PATH}`;
    const bytes = new TextEncoder().encode(body);
    const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
    const text = new TextEncoder().encode(signedText(url, { key, at: NOW }, hash));
    const signature = new Uint8Array(await crypto.subtle.sign("Ed25519", pair.privateKey, text));
    const limit = { limit: () => Promise.resolve({ success: true }) };
    const env = { TOKEN_SECRET: "e".repeat(40), INTAKE: db, LIMIT_CONTRIBUTOR: limit };
    const deps: Deps = {
      bucket,
      now: () => NOW,
      readBlock: () => Promise.reject(new Error("reads nothing")),
      readRange: () => Promise.reject(new Error("reads nothing")),
    };
    return handle(
      new Request(url, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          [KEY_HEADER]: key,
          [TIME_HEADER]: String(NOW),
          [SIGNATURE_HEADER]: base64Url(signature),
        },
        body: bytes,
      }),
      env as unknown as Env,
      deps,
    );
  }

  it("answers each vector in its place", async () => {
    const response = await post(seed("content_vector", "mixed.json"));
    assert.equal(response.status, 200);
    assert.deepEqual(await response.json(), {
      answers: ["accepted", "refused", "accepted", "refused", "refused"],
    });
    const mixed = JSON.parse(seed("content_vector", "mixed.json")) as {
      vectors: { files: string[] }[];
    };
    const copies = [mixed.vectors[0], mixed.vectors[2]].map((of) => copyKey(of?.files ?? []));
    assert.deepEqual(
      (await rows("SELECT copy FROM content_vectors ORDER BY copy")).map((row) => row["copy"]),
      (await Promise.all(copies)).sort(),
    );
  });

  it("refuses what is not signed by a registered key, and a body it cannot read", async () => {
    assert.equal((await post(seed("content_vector", "one_file.json"), false)).status, 403);
    const bad = await post("{}");
    assert.equal(bad.status, 400);
    assert.deepEqual(await bad.json(), { error: "shape" });
    assert.deepEqual(await rows("SELECT * FROM content_vectors"), []);
  });
});
