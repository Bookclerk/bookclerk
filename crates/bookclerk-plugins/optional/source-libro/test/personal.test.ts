/**
 * Listening position and finished mark, both ways, against a fake Libro.fm:
 * the track arithmetic, reads by ISBN and by library page, writes through
 * `sync_library`, and the outcomes the host gets.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import type {
  PersonalFields,
  PersonalStateChange,
  ReadPersonalStateParams,
  WritePersonalStateParams,
} from "@bookclerk/plugin-sdk/workerd";

import { BASE, installFake, type FakeLibro, type Seen } from "./fake-libro.ts";

const personal = await import("../src/personal.ts");
const {
  parseMetadataAnswer,
  parseSyncAnswer,
  positionFromTrack,
  readPersonalState,
  readUserMetadata,
  syncRow,
  trackFromPosition,
  trackLengths,
  writePersonalState,
} = personal;
const { DOWNLOAD_MANIFEST_PATH, LIBRARY_PATH, SYNC_LIBRARY_PATH } =
  await import("../src/client.ts");
const { Storefront } = await import("../src/index.ts");

/** The fake of the running test. */
let fake: FakeLibro | undefined;

afterEach(() => {
  fake?.restore();
  fake = undefined;
});

/** Every field. */
const ALL: PersonalFields = {
  position: true,
  finished: true,
  ratings: true,
  review: true,
  readingStatus: false,
  readingDates: false,
};

/** The account's credential, as the host sends it. */
const CREDENTIAL = {
  accountId: "reader@example.com",
  credentials: new TextEncoder().encode(
    JSON.stringify({ access_token: "tok", email: "reader@example.com", marketplace: "us" }),
  ),
  refreshKeptElsewhere: false,
};

/** Two ISBNs the fake knows. */
const ISBN_A = "9781111111111";
const ISBN_B = "9782222222222";

/** Three tracks: 10 s, 20 s, 30 s. */
const TRACKS = [
  { number: 1, length_msec: 10_000 },
  { number: 2, length_msec: 20_000 },
  { number: 3, length_msec: 30_000 },
];

/**
 * Read params.
 *
 * @param over - Fields to change.
 * @returns The params.
 */
function readParams(over: Partial<ReadPersonalStateParams> = {}): ReadPersonalStateParams {
  return {
    accountId: CREDENTIAL.accountId,
    credential: CREDENTIAL,
    productIds: [],
    syncToken: "",
    cursor: "",
    titles: [],
    fields: ALL,
    ...over,
  };
}

/**
 * Write params.
 *
 * @param changes - The changes.
 * @returns The params.
 */
function writeParams(changes: PersonalStateChange[]): WritePersonalStateParams {
  return { accountId: CREDENTIAL.accountId, credential: CREDENTIAL, changes };
}

/**
 * A `user_metadata` object.
 *
 * @param over - Fields to change.
 * @returns The object.
 */
function meta(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    finished: false,
    hidden: false,
    changed_at: "2026-12-01T10:00:00.000Z",
    last_touched_at: "2026-12-02T10:00:00.000Z",
    // The v12 shape the live API answers: the position at the top.
    track_index: 1,
    track_seconds: 5.5,
    ...over,
  };
}

/**
 * A fake that knows titles' metadata and tracks, and takes sync rows.
 *
 * @param titles - Metadata by ISBN.
 * @param taken - Answers a sync request with the ISBNs it took (default: all).
 * @returns The fake.
 */
function libro(
  titles: Record<string, Record<string, unknown> | null>,
  taken?: (rows: Record<string, unknown>[]) => unknown,
): FakeLibro {
  return installFake((seen: Seen) => {
    const m = /\/users\/metadata\/by_isbn\/([0-9]+[Xx]?)$/.exec(seen.path);
    if (m) {
      const found = titles[m[1] ?? ""];
      return found === undefined ? undefined : { user_metadata: found };
    }
    if (seen.path === DOWNLOAD_MANIFEST_PATH) return { parts: [], tracks: TRACKS };
    if (seen.path === SYNC_LIBRARY_PATH) {
      const rows = (JSON.parse(seen.body) as { audiobooks: Record<string, unknown>[] }).audiobooks;
      return taken === undefined ? { updated_isbns: rows.map((r) => r["isbn"]) } : taken(rows);
    }
    return undefined;
  });
}

test("track arithmetic places a position on the tracks and back", () => {
  const lengths = [10_000, 20_000, 30_000];
  assert.equal(positionFromTrack(0, 0, lengths), 0);
  assert.equal(positionFromTrack(1, 5.5, lengths), 15_500);
  assert.equal(positionFromTrack(2, 99, lengths), 60_000);
  assert.equal(positionFromTrack(3, 0, lengths), undefined);
  assert.equal(positionFromTrack(-1, 0, lengths), undefined);
  assert.deepEqual(trackFromPosition(15_500, lengths), { trackIndex: 1, trackSeconds: 5.5 });
  assert.deepEqual(trackFromPosition(10_000, lengths), { trackIndex: 1, trackSeconds: 0 });
  assert.deepEqual(trackFromPosition(-5, lengths), { trackIndex: 0, trackSeconds: 0 });
  assert.deepEqual(trackFromPosition(99_000, lengths), { trackIndex: 2, trackSeconds: 30 });
  assert.deepEqual(trackFromPosition(5, []), { trackIndex: 0, trackSeconds: 0 });
  assert.deepEqual(trackLengths([{ durationMs: 10 }, { durationMs: 20 }]), [10, 20]);
  assert.equal(trackLengths([]), undefined);
  assert.equal(trackLengths([{ durationMs: 10 }, { durationMs: 0 }]), undefined);
  assert.equal(trackLengths([{ durationMs: 4e12 }]), undefined);
  assert.equal(trackLengths(Array.from({ length: 10_001 }, () => ({ durationMs: 1 }))), undefined);
});

test("the reader takes the position at the top (v12) or in audiobook (v13)", () => {
  const flat = readUserMetadata({ finished: false, track_index: 2, track_seconds: 31.573 });
  assert.equal(flat?.trackIndex, 2);
  assert.equal(flat?.trackSeconds, 31.573);
  const nested = readUserMetadata({ audiobook: { track_index: 3, track_seconds: 1.5 } });
  assert.equal(nested?.trackIndex, 3);
  assert.equal(nested?.trackSeconds, 1.5);
});

test("the readers skip metadata in another shape", () => {
  assert.equal(readUserMetadata(null), undefined);
  assert.equal(readUserMetadata({ finished: "yes" }), undefined);
  assert.equal(readUserMetadata({ hidden: 1 }), undefined);
  assert.equal(readUserMetadata({ audiobook: [] }), undefined);
  assert.equal(readUserMetadata({ audiobook: { track_index: 1.5 } }), undefined);
  assert.equal(readUserMetadata({ audiobook: { track_seconds: -1 } }), undefined);
  assert.equal(readUserMetadata({ track_index: -1 }), undefined);
  assert.equal(readUserMetadata({ track_seconds: "5" }), undefined);
  assert.deepEqual(readUserMetadata({ finished: null, audiobook: null, changed_at: 5 }), {
    finished: false,
    hidden: false,
    trackIndex: 0,
    trackSeconds: 0,
    changedAtMs: 0,
    touchedAtMs: 0,
  });
  assert.equal(parseMetadataAnswer(undefined), undefined);
  assert.equal(parseMetadataAnswer({ user_metadata: null }), undefined);
  assert.throws(() => parseMetadataAnswer([]), PluginError);
  // A shape Libro.fm should not send is a failure to retry, not a missing title.
  assert.throws(() => parseMetadataAnswer({ user_metadata: { finished: "yes" } }), PluginError);
  assert.throws(() => parseMetadataAnswer({ user_metadata: 7 }), PluginError);
  assert.deepEqual(
    [...parseSyncAnswer({ updated_isbns: [ISBN_A, 9782222222222, "x", -1] })],
    [ISBN_A, ISBN_B],
  );
  assert.deepEqual([...parseSyncAnswer({})], []);
  assert.throws(() => parseSyncAnswer({ updated_isbns: "x" }), PluginError);
  assert.throws(() => parseSyncAnswer(null), PluginError);
});

test("a read by ISBN maps position over the book and the finished mark", async () => {
  fake = libro({
    [ISBN_A]: meta(),
    [ISBN_B]: meta({ finished: true, track_index: null, track_seconds: null }),
  });
  const out = await readPersonalState(BASE, readParams({ productIds: [ISBN_A, ISBN_B, ISBN_A] }));
  assert.deepEqual(out, {
    entries: [
      {
        productId: ISBN_A,
        finished: "unfinished",
        readingStatus: "none",
        finishedChangedAtUnixMs: Date.parse("2026-12-01T10:00:00Z"),
        positionMs: 15_500,
        positionChangedAtUnixMs: Date.parse("2026-12-02T10:00:00Z"),
        runtimeMs: 60_000,
      },
      {
        productId: ISBN_B,
        finished: "finished",
        readingStatus: "none",
        finishedChangedAtUnixMs: Date.parse("2026-12-01T10:00:00Z"),
      },
    ],
    nextCursor: "",
    syncToken: "",
  });
  // Only the title with a position needs its tracks.
  assert.equal(fake.paths().filter((p) => p === DOWNLOAD_MANIFEST_PATH).length, 1);
  const auth = fake.seen[0]?.headers["authorization"];
  assert.equal(auth, "Bearer tok");
});

test("a read leaves out unknown, hidden and non-ISBN titles and unasked fields", async () => {
  fake = libro({ [ISBN_A]: meta({ hidden: true }), [ISBN_B]: meta() });
  const out = await readPersonalState(
    BASE,
    readParams({
      productIds: [ISBN_A, ISBN_B, "9783333333333", "abc"],
      fields: {
        position: false,
        finished: true,
        ratings: false,
        review: false,
        readingStatus: false,
        readingDates: false,
      },
    }),
  );
  assert.deepEqual(out.entries, [
    {
      productId: ISBN_B,
      finished: "unfinished",
      readingStatus: "none",
      finishedChangedAtUnixMs: Date.parse("2026-12-01T10:00:00Z"),
    },
  ]);
  assert.ok(!fake.paths().includes(DOWNLOAD_MANIFEST_PATH));
  assert.ok(!fake.paths().some((p) => p.endsWith("/abc")));
});

test("ISBN-10s as the scan lists them are read; one ending in X cannot be synced", async () => {
  assert.ok(personal.validIsbn("123456789"), "an ISBN-10 that lost its leading 0");
  assert.ok(personal.validIsbn("080442957X"));
  assert.ok(personal.validIsbn("7120877"), "0007120877 as a number");
  assert.ok(!personal.validIsbn(""));
  assert.ok(!personal.validIsbn("97811111111111"));
  assert.ok(!personal.validIsbn("X123456789"));
  fake = libro({ "080442957X": meta(), "123456789": meta() });
  const read = await readPersonalState(
    BASE,
    readParams({ productIds: ["080442957X", "123456789"] }),
  );
  assert.deepEqual(
    read.entries.map((e) => e.productId),
    ["080442957X", "123456789"],
  );
  const finished = (productId: string): PersonalStateChange => ({
    entry: { productId, finished: "finished", readingStatus: "none" },
    fields: {
      position: false,
      finished: true,
      ratings: false,
      review: false,
      readingStatus: false,
      readingDates: false,
    },
  });
  const out = await writePersonalState(
    BASE,
    writeParams([finished("080442957X"), finished("123456789")]),
  );
  assert.deepEqual(out.outcomes, [
    {
      productId: "080442957X",
      status: "refused",
      code: "invalid_params",
      message: "Libro.fm syncs an ISBN as a number, which one ending in X cannot be",
    },
    { productId: "123456789", status: "applied" },
  ]);
});

test("a place without track lengths is a time alone, and the start no report", async () => {
  fake = installFake((seen) => {
    if (seen.path.includes("/by_isbn/")) {
      return seen.path.endsWith(ISBN_A)
        ? { user_metadata: meta() }
        : { user_metadata: meta({ track_index: 0, track_seconds: 0 }) };
    }
    if (seen.path === DOWNLOAD_MANIFEST_PATH) return new Response("boom", { status: 500 });
    return undefined;
  });
  const out = await readPersonalState(
    BASE,
    readParams({
      productIds: [ISBN_A, ISBN_B],
      fields: {
        position: true,
        finished: false,
        ratings: false,
        review: false,
        readingStatus: false,
        readingDates: false,
      },
    }),
  );
  assert.deepEqual(out.entries, [
    {
      productId: ISBN_A,
      finished: "unknown",
      readingStatus: "none",
      positionChangedAtUnixMs: Date.parse("2026-12-02T10:00:00Z"),
    },
    { productId: ISBN_B, finished: "unknown", readingStatus: "none" },
  ]);
});

test("a full read pages the library", async () => {
  fake = installFake((seen) => {
    if (seen.path === LIBRARY_PATH) {
      const page = Number(seen.query.get("page"));
      return {
        total_pages: 2,
        audiobooks:
          page === 1
            ? [
                { isbn: Number(ISBN_A), title: "A", user_metadata: meta({ finished: true }) },
                { isbn: ISBN_A, title: "A again", user_metadata: meta() },
                { isbn: "x1", title: "Not an ISBN", user_metadata: meta() },
                { isbn: ISBN_B, title: "Hidden", user_metadata: meta({ hidden: true }) },
                { isbn: "9784444444444", title: "Odd", user_metadata: "?" },
              ]
            : [],
      };
    }
    if (seen.path === DOWNLOAD_MANIFEST_PATH) return { tracks: TRACKS };
    return undefined;
  });
  const first = await readPersonalState(BASE, readParams());
  assert.equal(first.nextCursor, "2");
  assert.deepEqual(
    first.entries.map((e) => [e.productId, e.finished, e.positionMs]),
    [[ISBN_A, "finished", 15_500]],
  );
  const second = await readPersonalState(BASE, readParams({ cursor: "2" }));
  assert.deepEqual(second, { entries: [], nextCursor: "", syncToken: "" });
  await assert.rejects(readPersonalState(BASE, readParams({ cursor: "zz" })), {
    code: "invalid_cursor",
  });
});

test("a refused token or another account's credential stops the read", async () => {
  fake = installFake(() => new Response("no", { status: 401 }));
  await assert.rejects(readPersonalState(BASE, readParams({ productIds: [ISBN_A] })), {
    code: "unauthorized",
  });
  await assert.rejects(readPersonalState(BASE, readParams({ accountId: "other" })), {
    code: "unauthorized",
  });
  fake.restore();
  fake = installFake(() => new Response("slow", { status: 429, headers: { "retry-after": "3" } }));
  await assert.rejects(readPersonalState(BASE, readParams({ productIds: [ISBN_A] })), {
    code: "rate_limited",
  });
});

test("a position write resends the hidden flag and leaves finished alone", async () => {
  fake = libro({ [ISBN_A]: meta({ hidden: true }) });
  const out = await writePersonalState(
    BASE,
    writeParams([
      {
        entry: {
          productId: ISBN_A,
          finished: "unknown",
          readingStatus: "none",
          positionMs: 42_000,
          positionChangedAtUnixMs: Date.parse("2026-12-10T08:00:00.250Z"),
        },
        fields: {
          position: true,
          finished: false,
          ratings: false,
          review: false,
          readingStatus: false,
          readingDates: false,
        },
      },
    ]),
  );
  assert.deepEqual(out.outcomes, [{ productId: ISBN_A, status: "applied" }]);
  const sync = fake.seen.find((s) => s.path === SYNC_LIBRARY_PATH);
  assert.deepEqual(JSON.parse(sync?.body ?? "{}"), {
    audiobooks: [
      {
        isbn: Number(ISBN_A),
        hide: true,
        finished: null,
        track_seconds: 12,
        track_index: 2,
        last_touched_at: "2026-12-10T08:00:00.250Z",
        changed_at: "2026-12-10T08:00:00.250Z",
      },
    ],
    ebooks: [],
  });
});

test("a restart, which arrives without a position, sends the first track's start", async () => {
  fake = libro({ [ISBN_A]: meta() });
  const out = await writePersonalState(
    BASE,
    writeParams([
      {
        entry: {
          productId: ISBN_A,
          finished: "unknown",
          readingStatus: "none",
          positionChangedAtUnixMs: Date.parse("2026-12-10T08:00:00.000Z"),
        },
        fields: {
          position: true,
          finished: false,
          ratings: false,
          review: false,
          readingStatus: false,
          readingDates: false,
        },
      },
    ]),
  );
  assert.deepEqual(out.outcomes, [{ productId: ISBN_A, status: "applied" }]);
  const sync = fake.seen.find((s) => s.path === SYNC_LIBRARY_PATH);
  const row = JSON.parse(sync?.body ?? "{}").audiobooks?.[0];
  assert.equal(row?.track_seconds, 0);
  assert.equal(row?.track_index, 0);
});

test("a finished write keeps the stored position and sends nothing when unchanged", async () => {
  fake = libro({ [ISBN_A]: meta(), [ISBN_B]: meta({ finished: true }) });
  const finished = (productId: string): PersonalStateChange => ({
    entry: { productId, finished: "finished", readingStatus: "none" },
    fields: {
      position: false,
      finished: true,
      ratings: false,
      review: false,
      readingStatus: false,
      readingDates: false,
    },
  });
  const out = await writePersonalState(BASE, writeParams([finished(ISBN_A), finished(ISBN_B)]));
  assert.deepEqual(out.outcomes, [
    { productId: ISBN_A, status: "applied" },
    { productId: ISBN_B, status: "applied" },
  ]);
  const body = JSON.parse(fake.seen.find((s) => s.path === SYNC_LIBRARY_PATH)?.body ?? "{}") as {
    audiobooks: Record<string, unknown>[];
  };
  assert.equal(body.audiobooks.length, 1);
  assert.deepEqual(
    [body.audiobooks[0]?.["finished"], body.audiobooks[0]?.["track_index"]],
    ["true", 1],
  );
  assert.equal(body.audiobooks[0]?.["track_seconds"], 5.5);
  assert.ok(!fake.paths().includes(DOWNLOAD_MANIFEST_PATH));

  fake.restore();
  fake = libro({ [ISBN_B]: meta({ finished: true }) });
  const none = await writePersonalState(BASE, writeParams([finished(ISBN_B)]));
  assert.deepEqual(none.outcomes, [{ productId: ISBN_B, status: "applied" }]);
  assert.ok(!fake.paths().includes(SYNC_LIBRARY_PATH));
});

test("write outcomes: unknown and untaken titles are refused, failures fail", async () => {
  fake = libro({ [ISBN_A]: meta(), [ISBN_B]: meta() }, () => ({ updated_isbns: [ISBN_A] }));
  const unfinish = (productId: string): PersonalStateChange => ({
    entry: { productId, finished: "finished", readingStatus: "none" },
    fields: {
      position: false,
      finished: true,
      ratings: false,
      review: false,
      readingStatus: false,
      readingDates: false,
    },
  });
  const out = await writePersonalState(
    BASE,
    writeParams([
      unfinish(ISBN_A),
      unfinish(ISBN_B),
      unfinish("9785555555555"),
      unfinish("nope"),
      unfinish(ISBN_A),
    ]),
  );
  assert.deepEqual(
    out.outcomes.map((o) => [o.productId, o.status, o.code]),
    [
      [ISBN_A, "applied", undefined],
      [ISBN_B, "refused", "forbidden"],
      ["9785555555555", "refused", "not_found"],
      ["nope", "refused", "not_found"],
    ],
  );

  fake.restore();
  fake = installFake((seen) => {
    if (seen.path.includes("/by_isbn/")) return { user_metadata: meta() };
    if (seen.path === DOWNLOAD_MANIFEST_PATH) return { tracks: [{ length_msec: 0 }] };
    return new Response("down", { status: 503 });
  });
  const failed = await writePersonalState(
    BASE,
    writeParams([
      unfinish(ISBN_A),
      {
        entry: { productId: ISBN_B, finished: "unknown", readingStatus: "none", positionMs: 5 },
        fields: {
          position: true,
          finished: false,
          ratings: false,
          review: false,
          readingStatus: false,
          readingDates: false,
        },
      },
    ]),
  );
  assert.deepEqual(
    failed.outcomes.map((o) => [o.productId, o.status, o.code]),
    [
      [ISBN_A, "failed", "unavailable"],
      [ISBN_B, "refused", "unsupported"],
    ],
  );
  assert.ok((failed.outcomes[0]?.message ?? "").includes("503"));
});

test("a failed manifest lookup fails a position write; one past the end is refused", async () => {
  const move = (positionMs: number): PersonalStateChange => ({
    entry: { productId: ISBN_A, finished: "unknown", readingStatus: "none", positionMs },
    fields: {
      position: true,
      finished: false,
      ratings: false,
      review: false,
      readingStatus: false,
      readingDates: false,
    },
  });
  fake = installFake((seen) => {
    if (seen.path.includes("/by_isbn/")) return { user_metadata: meta() };
    return new Response("down", { status: 503 });
  });
  const down = await writePersonalState(BASE, writeParams([move(5)]));
  assert.deepEqual(
    down.outcomes.map((o) => [o.status, o.code]),
    [["failed", "unavailable"]],
  );
  fake.restore();
  // A refused token on the manifest stops the call so the host signs in again.
  fake = installFake((seen) => {
    if (seen.path.includes("/by_isbn/")) return { user_metadata: meta() };
    return new Response("expired", { status: 401 });
  });
  await assert.rejects(writePersonalState(BASE, writeParams([move(5)])), {
    code: "unauthorized",
  });
  fake.restore();
  fake = installFake((seen) => {
    if (seen.path.includes("/by_isbn/")) return { user_metadata: meta() };
    if (seen.path === DOWNLOAD_MANIFEST_PATH) {
      return { tracks: [{ length_msec: 1_000 }, { length_msec: 2_000 }] };
    }
    return { updated_isbns: [ISBN_A] };
  });
  const past = await writePersonalState(BASE, writeParams([move(3_001)]));
  assert.deepEqual(
    past.outcomes.map((o) => [o.status, o.code]),
    [["refused", "invalid_params"]],
  );
  const end = await writePersonalState(BASE, writeParams([move(3_000)]));
  assert.deepEqual(end.outcomes, [{ productId: ISBN_A, status: "applied" }]);
});

test("a rate limit or refused token during a write stops the call", async () => {
  fake = installFake((seen) => {
    if (seen.path.includes("/by_isbn/")) return { user_metadata: meta() };
    return new Response("slow", { status: 429 });
  });
  const change: PersonalStateChange = {
    entry: { productId: ISBN_A, finished: "finished", readingStatus: "none" },
    fields: {
      position: false,
      finished: true,
      ratings: false,
      review: false,
      readingStatus: false,
      readingDates: false,
    },
  };
  await assert.rejects(writePersonalState(BASE, writeParams([change])), { code: "rate_limited" });
  fake.restore();
  fake = installFake((seen) =>
    seen.path.includes("/by_isbn/")
      ? { user_metadata: meta() }
      : new Response("no", { status: 401 }),
  );
  await assert.rejects(writePersonalState(BASE, writeParams([change])), { code: "unauthorized" });
  fake.restore();
  fake = installFake((seen) =>
    seen.path.includes("/by_isbn/")
      ? { user_metadata: meta() }
      : seen.path === DOWNLOAD_MANIFEST_PATH
        ? new Response("slow", { status: 429 })
        : undefined,
  );
  await assert.rejects(
    writePersonalState(
      BASE,
      writeParams([
        {
          entry: { productId: ISBN_A, finished: "unknown", readingStatus: "none", positionMs: 5 },
          fields: {
            position: true,
            finished: false,
            ratings: false,
            review: false,
            readingStatus: false,
            readingDates: false,
          },
        },
      ]),
    ),
    { code: "rate_limited" },
  );
});

test("a change with no time is dated now", () => {
  const row = syncRow(
    {
      entry: { productId: ISBN_A, finished: "unfinished", readingStatus: "none" },
      fields: {
        position: false,
        finished: true,
        ratings: false,
        review: false,
        readingStatus: false,
        readingDates: false,
      },
    },
    {
      finished: true,
      hidden: false,
      trackIndex: 0,
      trackSeconds: 0,
      changedAtMs: 0,
      touchedAtMs: 0,
    },
    undefined,
    Date.parse("2026-12-17T00:00:00Z"),
  );
  assert.deepEqual(row, {
    isbn: Number(ISBN_A),
    hide: false,
    finished: "false",
    track_seconds: 0,
    track_index: 0,
    last_touched_at: "2026-12-17T00:00:00.000Z",
    changed_at: "2026-12-17T00:00:00.000Z",
  });
});

test("the storefront hands personal-state calls to the configured origin", async () => {
  fake = libro({ [ISBN_A]: meta() });
  const store = new Storefront({} as never, { CONFIG: { base_url: BASE } } as never);
  const read = await store.readPersonalState(
    readParams({
      productIds: [ISBN_A],
      fields: {
        position: false,
        finished: true,
        ratings: false,
        review: false,
        readingStatus: false,
        readingDates: false,
      },
    }),
  );
  assert.equal(read.entries[0]?.finished, "unfinished");
  const write = await store.writePersonalState(
    writeParams([
      {
        entry: { productId: ISBN_A, finished: "finished", readingStatus: "none" },
        fields: {
          position: false,
          finished: true,
          ratings: false,
          review: false,
          readingStatus: false,
          readingDates: false,
        },
      },
    ]),
  );
  assert.deepEqual(write.outcomes, [{ productId: ISBN_A, status: "applied" }]);
  assert.ok(fake.seen.every((s) => s.url.startsWith(BASE)));
});

test("an outcome message is one line within the host's bound", () => {
  assert.equal(personal.outcomeMessage(" a\nb\tc "), "a b c");
  const long = personal.outcomeMessage("é".repeat(600));
  assert.equal(new TextEncoder().encode(long).length, 1024);
});
