/** Unit tests for the run that contributes fingerprints, and its client. */

import assert from "node:assert/strict";
import { test } from "node:test";

import { contribute, offerIds, RUN_BYTES, type RunResult } from "../src/contribute.ts";
import {
  INTAKE_PATHS,
  IntakeFailure,
  MAX_OFFERS,
  parseOfferAnswers,
  signerOf,
  type IntakeReason,
} from "../src/intake.ts";
import { MAX_SKIPS, parseWalk, RUN_MS, SKIPPED_SECONDS, WALK_MS } from "../src/walk.ts";
import { isbn, KEY, Library, SEED, sha256, standin, type Standin } from "./support/intake.ts";

/**
 * Runs once.
 *
 * @param service - The catalog.
 * @param library - The library.
 * @param stopped - Whether the host asked the run to stop.
 * @returns What the run did.
 */
function run(
  service: Standin,
  library: Library,
  stopped: () => boolean = () => false,
): Promise<RunResult> {
  return contribute({
    intake: service.intake,
    key: KEY,
    prints: library,
    notes: library.notes,
    now: service.now,
    sleep: service.sleep,
    stopped,
  });
}

/**
 * The routes a stand-in was asked, in order.
 *
 * @param service - The stand-in.
 * @returns Their last path parts.
 */
function routes(service: Standin): string[] {
  return service.taken.map(({ path }) => path.slice(path.lastIndexOf("/") + 1));
}

test("the library's secret is an Ed25519 seed", async () => {
  assert.equal((await signerOf(SEED)).key, KEY);
  for (const bad of ["", "short", `${SEED}A`, `${SEED.slice(0, 42)}=`])
    await assert.rejects(signerOf(bad), (err: Error) => {
      assert.ok(err instanceof TypeError);
      assert.ok(bad === "" || !err.message.includes(bad));
      return true;
    });
});

test("a first run registers, offers every file and uploads what is asked for", async () => {
  const service = await standin();
  const library = new Library(service.now);
  library.buy(isbn(1), library.print(1), library.print(2, 9));
  library.buy(isbn(2), library.print(3));
  assert.deepEqual(await run(service, library), { end: "walked", offered: 3, uploaded: 3 });
  assert.deepEqual(routes(service), ["keys", "offer", ...Array(3).fill("fingerprints")]);
  const second = library.copies[0]?.files[1];
  assert.deepEqual(service.taken[1]?.offers[1], {
    ids: [["isbn", isbn(1)]],
    part: 1,
    parts: 2,
    algorithm: "chromaprint-1",
    digest: Buffer.from(second?.digest ?? "", "hex").toString("base64url"),
    hashes: 9,
    duration_ms: second?.durationMs,
  });
  for (const [digest, bytes] of library.bytes)
    assert.deepEqual(service.held.get(Buffer.from(digest, "hex").toString("base64url")), bytes);
});

test("a walk rests a day, and the next offers only what is new", async () => {
  const service = await standin();
  const library = new Library(service.now);
  library.buy(isbn(1), library.print(1));
  await run(service, library);
  library.buy(isbn(2), library.print(2));
  assert.deepEqual(await run(service, library), { end: "resting", offered: 0, uploaded: 0 });
  service.pass(WALK_MS);
  assert.deepEqual(await run(service, library), { end: "walked", offered: 1, uploaded: 1 });
  // Another key has not vouched for anything yet.
  service.pass(WALK_MS);
  const other = await contribute({
    intake: service.intake,
    key: "other",
    prints: library,
    notes: library.notes,
    now: service.now,
    sleep: service.sleep,
    stopped: () => false,
  });
  assert.deepEqual(other, { end: "walked", offered: 2, uploaded: 0 });
});

test("only store copies are offered, under what their store gave", () => {
  const files = [new Library(Date.now).print(1)];
  const asin = { scheme: "asin", value: "b08g9prs1k" };
  const every = [
    { scheme: "openLibraryEdition", value: "OL400M" },
    { scheme: "isbn", value: "1603935479" },
    asin,
    asin,
    { scheme: "isbn", value: "9780000000000" },
    { scheme: "openLibraryWork", value: "OL1W" },
    { scheme: "sourceEdition", value: "librivox:12" },
    { scheme: "hardcoverEdition", value: "12" },
  ];
  assert.deepEqual(offerIds({ store: "audible", storeIdentifiers: every, files }), [
    ["asin", "B08G9PRS1K"],
    ["isbn", "9781603935470"],
  ]);
  // What a lookup found by the title is not what the audio is a copy of.
  assert.deepEqual(offerIds({ store: "audible", storeIdentifiers: [], files }), []);
  assert.deepEqual(offerIds({ store: "audible", files }), [], "a host that does not say");
  assert.deepEqual(offerIds({ storeIdentifiers: every, files }), [], "an upload");
  assert.deepEqual(offerIds({ store: "x", storeIdentifiers: every.slice(4), files }), []);
  assert.deepEqual(offerIds({ store: "x", storeIdentifiers: every, files: [] }), []);
  const many = Array.from({ length: 2001 }, () => files[0] as (typeof files)[number]);
  assert.deepEqual(offerIds({ store: "x", storeIdentifiers: every, files: many }), []);
  const isbns = Array.from({ length: 12 }, (_, n) => ({ scheme: "isbn", value: isbn(n) }));
  assert.equal(offerIds({ store: "x", storeIdentifiers: isbns, files }).length, 8);
});

test("a run stops at the host's word and the next goes on from its page", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const library = new Library(service.now, 1);
  for (let n = 1; n <= 3; n++) library.buy(isbn(n), library.print(n));
  const result = await run(service, library, () => service.held.size >= 2);
  assert.deepEqual(result, { end: "paused", offered: 2, uploaded: 2 });
  library.asked.length = 0;
  assert.deepEqual(await run(service, library), { end: "walked", offered: 1, uploaded: 1 });
  assert.deepEqual(library.asked, ["2"]);
});

test("a run ends when its time or its allowance is used up", async () => {
  const slow = await standin();
  slow.keys.add(KEY);
  const library = new Library(slow.now);
  const get = library.get.bind(library);
  library.get = (read) => {
    slow.pass(RUN_MS);
    return get(read);
  };
  library.buy(isbn(1), library.print(1), library.print(2));
  assert.deepEqual(await run(slow, library), { end: "paused", offered: 2, uploaded: 1 });
  assert.ok(![...library.notes.snapshot().keys()].some((key) => key.startsWith("settled:")));
  assert.deepEqual(await run(slow, library), { end: "walked", offered: 2, uploaded: 1 });

  const late = await standin((path) => {
    if (path === INTAKE_PATHS.keys) late.pass(RUN_MS);
    return undefined;
  });
  const next = new Library(late.now);
  for (let n = 1; n <= MAX_OFFERS + 1; n++) next.buy(isbn(n), next.print(n));
  assert.deepEqual(await run(late, next), { end: "paused", offered: MAX_OFFERS, uploaded: 0 });

  const service = await standin();
  service.keys.add(KEY);
  const big = new Library(service.now);
  const hashes = 3_000_000;
  for (let n = 1; n <= 7; n++) big.buy(isbn(n), big.print(n, hashes));
  // The whole at once: five bytes at a time would take the test minutes.
  big.get = async ({ digest }) => {
    const bytes = big.bytes.get(digest) as Uint8Array;
    return { bytes, size: bytes.length };
  };
  const result = await run(service, big);
  assert.deepEqual(result, {
    end: "paused",
    offered: 7,
    uploaded: Math.ceil(RUN_BYTES / (1 + 4 * hashes)),
  });
});

test("the library is asked less than 120 times in any minute", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const library = new Library(service.now);
  library.buy(isbn(1), library.print(1, 300));
  const times: number[] = [];
  const get = library.get.bind(library);
  library.get = (read) => {
    times.push(service.now());
    return get(read);
  };
  await run(service, library);
  assert.ok(times.length > 200);
  for (const [i, time] of times.entries())
    assert.ok(time - (times[i - 119] ?? -Infinity) >= 60_000, `call ${i}`);
});

test("offers go out in batches, and one fingerprint is uploaded once", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const library = new Library(service.now);
  const same = library.print(1);
  library.buy(isbn(1), ...Array.from({ length: MAX_OFFERS + 1 }, () => same));
  library.buy(isbn(2), same);
  const result = await run(service, library);
  assert.deepEqual(result, { end: "walked", offered: MAX_OFFERS + 2, uploaded: 1 });
  assert.deepEqual(routes(service), ["offer", "fingerprints", "offer"]);
});

test("a fingerprint the library lost or changed is left for the next walk", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const library = new Library(service.now);
  const [gone, wrong, empty, long, damaged] = [1, 2, 3, 4, 5].map((n) => library.print(n));
  library.bytes.delete(gone?.digest ?? "");
  library.bytes.set(wrong?.digest ?? "", new Uint8Array(13));
  library.bytes.set(empty?.digest ?? "", new Uint8Array(0));
  [gone, wrong, empty, long, damaged].forEach((file, n) => {
    if (file !== undefined) library.buy(isbn(n), file);
  });
  const get = library.get.bind(library);
  library.get = async (read) => {
    if (read.digest === damaged?.digest)
      throw Object.assign(new Error("does not decode"), { code: "internal" });
    const part = await get(read);
    return read.digest === long?.digest ? { ...part, size: 2 } : part;
  };
  assert.deepEqual(await run(service, library), { end: "walked", offered: 5, uploaded: 0 });
  service.pass(WALK_MS);
  library.get = get;
  assert.deepEqual(await run(service, library), { end: "walked", offered: 5, uploaded: 2 });
});

test("each refusal ends the run and decides when the next one asks", async () => {
  const cases: [() => Response, IntakeReason, number][] = [
    [() => new Response("", { status: 503 }), "closed", 6],
    [() => new Response("", { status: 404 }), "closed", 6],
    [() => Response.json({ error: "stale" }, { status: 403 }), "clock", 6],
    [() => new Response("", { status: 429 }), "slow", 0],
    [
      () => {
        throw new Error("no route to host");
      },
      "closed",
      6,
    ],
  ];
  for (const [reply, reason, hours] of cases) {
    let broken = true;
    const service = await standin(() => (broken ? reply() : undefined));
    service.keys.add(KEY);
    const library = new Library(service.now);
    library.buy(isbn(1), library.print(1));
    assert.deepEqual(await run(service, library), { end: reason, offered: 0, uploaded: 0 });
    broken = false;
    if (hours > 0) {
      service.pass(hours * 3_600_000 - 1);
      assert.equal((await run(service, library)).end, "resting", reason);
      service.pass(1);
    }
    assert.deepEqual(await run(service, library), { end: "walked", offered: 1, uploaded: 1 });
  }
});

test("a catalog that understands nothing is left alone for a day", async () => {
  const replies = [
    () => Response.json({ error: "signature" }, { status: 403 }),
    () => Response.json({ error: "version" }, { status: 400 }),
    () => new Response("not JSON"),
    () => Response.json({ answers: Array(5).fill("send") }),
    () => new Response("x".repeat(70_000)),
  ];
  for (const reply of replies) {
    let broken = true;
    const service = await standin(() => (broken ? reply() : undefined));
    service.keys.add(KEY);
    const library = new Library(service.now);
    for (let n = 1; n <= MAX_SKIPS + 1; n++) library.buy(isbn(n), library.print(n));
    assert.deepEqual(await run(service, library), {
      end: "rejected",
      offered: 0,
      uploaded: 0,
      skipped: MAX_SKIPS,
    });
    broken = false;
    service.pass(24 * 3_600_000 - 1);
    assert.equal((await run(service, library)).end, "resting");
    service.pass(1);
    assert.deepEqual(await run(service, library), { end: "walked", offered: 1, uploaded: 1 });
    // The copies passed over get another chance.
    service.pass(SKIPPED_SECONDS * 1000);
    assert.deepEqual(await run(service, library), {
      end: "walked",
      offered: MAX_SKIPS,
      uploaded: MAX_SKIPS,
    });
  }
});

test("a fingerprint the catalog does not understand holds no other back", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const { intake } = service;
  const library = new Library(service.now);
  const prints = Array.from({ length: 20 }, (_, n) => library.print(n));
  prints.forEach((print, n) => library.buy(isbn(n), print));
  const named = (n: number): string =>
    Buffer.from(prints[n]?.digest ?? "", "hex").toString("base64url");
  const odd = new Set([0, 7, 8, 19].map(named));
  const offer = intake.offer.bind(intake);
  intake.offer = (offers) =>
    offers.some(({ digest }) => odd.has(digest))
      ? Promise.reject(new IntakeFailure("rejected", "odd offer"))
      : offer(offers);
  const upload = intake.upload.bind(intake);
  intake.upload = (print) =>
    sha256(print, "hex") === prints[12]?.digest
      ? Promise.reject(new IntakeFailure("rejected", "odd print"))
      : upload(print);
  assert.deepEqual(await run(service, library), {
    end: "walked",
    offered: 16,
    uploaded: 15,
    skipped: 5,
  });
  assert.ok([...odd].every((digest) => !service.held.has(digest)));
  // They are not asked about again the next day.
  service.pass(WALK_MS);
  assert.deepEqual(await run(service, library), { end: "walked", offered: 0, uploaded: 0 });
});

test("a catalog that takes nothing costs no proof of work", async () => {
  const paths: string[] = [];
  const service = await standin((path) => {
    paths.push(path);
    return new Response("", { status: 503 });
  });
  const library = new Library(service.now);
  library.buy(isbn(1), library.print(1));
  await run(service, library);
  assert.deepEqual(paths, [INTAKE_PATHS.offer]);
});

test("a registration that finds no proof in time is tried again next run", async () => {
  const service = await standin();
  const library = new Library(service.now);
  library.buy(isbn(1), library.print(1));
  let asked = 0;
  // Asked once for the page, once for the batch, then before each slice.
  const result = await run(service, library, () => ++asked > 2);
  assert.deepEqual(result, { end: "paused", offered: 0, uploaded: 0 });
  assert.equal(service.keys.size, 0);
  assert.deepEqual(await run(service, library), { end: "walked", offered: 1, uploaded: 1 });
});

test("registering goes slice by slice and tries no nonce twice", async (t) => {
  const encode = t.mock.method(TextEncoder.prototype, "encode");
  const signer = await signerOf(SEED);
  const { Intake, SLICE_TRIES } = await import("../src/intake.ts");
  let slices = 0;
  const intake = new Intake({
    signer,
    now: () => 0,
    sleep: async () => {
      slices += 1;
    },
    // No text has this many zero bits.
    workBits: 256,
    fetch: () => assert.fail("nothing is sent without a proof"),
  });
  let left = 2;
  assert.equal(await intake.register(() => left-- > 0), false);
  assert.equal(slices, 2);
  const { calls } = encode.mock;
  assert.equal(calls.length, 2 * SLICE_TRIES);
  for (const nonce of [0, SLICE_TRIES, 2 * SLICE_TRIES - 1])
    assert.ok(String(calls[nonce]?.arguments[0]).endsWith(`:0:${nonce}`));
});

test("an upload the catalog did not ask for is offered again", async () => {
  let lost = true;
  const service = await standin((path) =>
    path === INTAKE_PATHS.prints && lost ? new Response("", { status: 409 }) : undefined,
  );
  service.keys.add(KEY);
  const library = new Library(service.now);
  library.buy(isbn(1), library.print(1));
  assert.deepEqual(await run(service, library), { end: "walked", offered: 1, uploaded: 0 });
  lost = false;
  service.pass(WALK_MS);
  assert.deepEqual(await run(service, library), { end: "walked", offered: 1, uploaded: 1 });
});

test("a catalog that closes during the uploads is left alone", async () => {
  const service = await standin((path) =>
    path === INTAKE_PATHS.prints ? new Response("", { status: 503 }) : undefined,
  );
  service.keys.add(KEY);
  const library = new Library(service.now);
  library.buy(isbn(1), library.print(1));
  assert.deepEqual(await run(service, library), { end: "closed", offered: 1, uploaded: 0 });
});

test("`later` ends the run; `full`, `refused` and unknown words settle a copy", async () => {
  let answers = ["counted", "later"];
  const service = await standin((path) =>
    path === INTAKE_PATHS.offer ? Response.json({ answers }) : undefined,
  );
  service.keys.add(KEY);
  const library = new Library(service.now);
  for (let n = 1; n <= 2; n++) library.buy(isbn(n), library.print(n));
  assert.deepEqual(await run(service, library), { end: "paused", offered: 2, uploaded: 0 });
  answers = ["full"];
  assert.deepEqual(await run(service, library), { end: "walked", offered: 1, uploaded: 0 });
  service.pass(WALK_MS);
  assert.deepEqual(await run(service, library), { end: "walked", offered: 0, uploaded: 0 });
  assert.deepEqual(parseOfferAnswers({ answers: ["refused", "new word", 3] }, 3), [
    "refused",
    "refused",
    "refused",
  ]);
  for (const body of [null, [], {}, { answers: "send" }, { answers: [] }])
    assert.throws(
      () => parseOfferAnswers(body, 1),
      (err) => err instanceof IntakeFailure && err.reason === "rejected",
    );
});

test("a failure of the library starts the walk over and is reported", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const library = new Library(service.now, 1);
  for (let n = 1; n <= 2; n++) library.buy(isbn(n), library.print(n));
  const { list, get } = library;
  library.list = (query) =>
    query.cursor === undefined
      ? list.call(library, query)
      : Promise.reject(new Error("bad cursor"));
  await assert.rejects(run(service, library), /bad cursor/);
  library.list = list;
  library.asked.length = 0;
  library.get = () => Promise.reject(new Error("disk"));
  await assert.rejects(run(service, library), /disk/);
  library.get = get;
  library.asked.length = 0;
  assert.deepEqual(await run(service, library), { end: "walked", offered: 1, uploaded: 1 });
  assert.deepEqual(library.asked, ["", "1"]);
});

test("the walk's note is read with care", () => {
  assert.deepEqual(parseWalk(null), { restUntil: 0 });
  assert.deepEqual(parseWalk("{"), { restUntil: 0 });
  assert.deepEqual(parseWalk('"x"'), { restUntil: 0 });
  assert.deepEqual(parseWalk('{"cursor":"","restUntil":"1"}'), { restUntil: 0 });
  assert.deepEqual(parseWalk('{"cursor":"c","restUntil":5}'), { cursor: "c", restUntil: 5 });
});

test("a rest that a clock set back made too long is not kept", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const library = new Library(service.now);
  await library.notes.put("walk", JSON.stringify({ restUntil: service.now() + 90_000_000 }));
  assert.equal((await run(service, library)).end, "walked");
});
